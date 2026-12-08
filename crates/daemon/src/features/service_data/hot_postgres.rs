//! Cópia **no ar** do volume de um Postgres compartilhado (`pg_basebackup`).
//!
//! Um servidor compartilhado não sai por dump lógico (são vários databases), e copiar o volume exigia
//! pará-lo, derrubando os apps de todos os projetos que o usam. O `pg_basebackup` produz uma cópia
//! física consistente com o servidor no ar; o tar sai com o **mesmo desenho do volume**, então o
//! pacote e a restauração são os de sempre.

use crate::domain::Service;
use crate::engine::DockerClient;
use crate::features::databases::shared_db::Engine;
use anyhow::{Result, anyhow, bail};
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub struct HotCopy {
    pub container: String,
    pub volume: String,
    /// Onde o `PGDATA` fica **dentro** do volume (`18/docker`; vazio = a raiz).
    pub data_dir: String,
}

/// `PGDATA` relativo ao ponto de montagem do volume; `None` se não estiver dentro dele.
pub fn relative_data_dir(pgdata: &str, mount: &str) -> Option<String> {
    let rest = pgdata
        .trim_end_matches('/')
        .strip_prefix(mount.trim_end_matches('/'))?;
    if !(rest.is_empty() || rest.starts_with('/')) {
        return None;
    }
    let rest = rest.trim_start_matches('/');
    let safe = rest
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '.'))
        && !rest.split('/').any(|p| p == "..");
    safe.then(|| rest.to_string())
}

/// O servidor é um Postgres compartilhado no ar cujo `PGDATA` está no volume `volume`?
pub async fn plan(docker: &DockerClient, svc: &Service, volume: &str) -> Option<HotCopy> {
    if svc.spec.shared.is_none()
        || Engine::from_kind(svc.spec.product.as_deref()) != Some(Engine::Postgres)
    {
        return None;
    }
    let container =
        crate::features::deploy::shared_net::server_container(&docker.inner, svc).await?;
    let info = docker
        .inner
        .inspect_container(
            &container,
            None::<bollard::container::InspectContainerOptions>,
        )
        .await
        .ok()?;
    let pgdata = info
        .config?
        .env?
        .into_iter()
        .find_map(|e| e.strip_prefix("PGDATA=").map(str::to_string))?;
    let data_dir = info
        .mounts?
        .into_iter()
        .filter(|m| m.name.as_deref() == Some(volume))
        .find_map(|m| relative_data_dir(&pgdata, m.destination.as_deref()?))?;
    Some(HotCopy {
        container,
        volume: volume.to_string(),
        data_dir,
    })
}

/// Script (como usuário `postgres`): copia para uma pasta temporária e devolve o tar no stdout.
fn script(data_dir: &str) -> String {
    format!(
        r#"set -e; T=$(mktemp -d); trap 'rm -rf "$T"' EXIT; chmod 755 "$T"; D="$T/{data_dir}"; mkdir -p "$D"; PGPASSWORD="$POSTGRES_PASSWORD" pg_basebackup -U "${{POSTGRES_USER:-postgres}}" -D "$D" -X stream -c fast >&2; chmod 700 "$D" 2>/dev/null || true; tar cf - -C "$T" ."#
    )
}

pub async fn copy_to(h: &HotCopy, out: &Path) -> Result<()> {
    let mut cmd = crate::engine::cli();
    cmd.args([
        "exec",
        "-u",
        "postgres",
        &h.container,
        "sh",
        "-c",
        &script(&h.data_dir),
    ]);
    super::stream::run(cmd, None, Some(out))
        .await
        .map_err(|e| anyhow!("a cópia do Postgres no ar falhou: {e}"))?;
    if std::fs::metadata(out)?.len() == 0 {
        bail!("a cópia do Postgres no ar saiu vazia");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasta_de_dados_dentro_do_volume() {
        let m = "/var/lib/postgresql";
        assert_eq!(
            relative_data_dir("/var/lib/postgresql/18/docker", m).as_deref(),
            Some("18/docker")
        );
        assert_eq!(
            relative_data_dir("/var/lib/postgresql/data", "/var/lib/postgresql/data").as_deref(),
            Some("")
        );
        assert_eq!(relative_data_dir("/var/lib/postgresql-x", m), None);
        assert_eq!(relative_data_dir("/dados", m), None);
    }

    /// Postgres de verdade: copia no ar, sobe um segundo servidor com a cópia e confere as linhas.
    /// `cargo test -p rustploy hot_copy -- --ignored`
    #[tokio::test]
    #[ignore = "precisa de um engine Docker/Podman rodando"]
    async fn hot_copy_restaura_num_servidor_novo() {
        let socket = std::env::var("RP_TEST_SOCKET")
            .unwrap_or_else(|_| "/run/user/1000/podman/podman.sock".into());
        DockerClient::connect(&socket).expect("engine");
        for (image, mount, data_dir) in [
            (
                "docker.io/library/postgres:18",
                "/var/lib/postgresql",
                "18/docker",
            ),
            (
                "docker.io/library/postgres:16-alpine",
                "/var/lib/postgresql/data",
                "",
            ),
        ] {
            let id = ulid::Ulid::new().to_string().to_lowercase();
            let (a, b) = (format!("rp_test_hot_a_{id}"), format!("rp_test_hot_b_{id}"));
            let (va, vb) = (format!("{a}_v"), format!("{b}_v"));
            async fn run(args: &[&str]) -> String {
                let o = crate::engine::cli().args(args).output().await.unwrap();
                assert!(
                    o.status.success(),
                    "{args:?}: {}",
                    String::from_utf8_lossy(&o.stderr)
                );
                String::from_utf8_lossy(&o.stdout).trim().to_string()
            }
            let up = async |name: &str, volume: &str| {
                let v = format!("{volume}:{mount}");
                run(&[
                    "run",
                    "-d",
                    "--name",
                    name,
                    "-v",
                    &v,
                    "-e",
                    "POSTGRES_PASSWORD=p",
                    image,
                ])
                .await;
                for _ in 0..60 {
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    let o = crate::engine::cli()
                        .args([
                            "exec",
                            name,
                            "psql",
                            "-h",
                            "127.0.0.1",
                            "-U",
                            "postgres",
                            "-c",
                            "select 1",
                        ])
                        .env("PGPASSWORD", "p")
                        .output()
                        .await
                        .unwrap();
                    // a conexão TCP só é aceita depois do init terminar (pede senha = no ar)
                    if o.status.success() || String::from_utf8_lossy(&o.stderr).contains("password")
                    {
                        return;
                    }
                }
                panic!("{name} não ficou pronto");
            };
            let sql = async |name: &str, q: &str| {
                run(&[
                    "exec", name, "psql", "-U", "postgres", "-d", "app", "-tAc", q,
                ])
                .await
            };
            up(&a, &va).await;
            run(&[
                "exec",
                &a,
                "psql",
                "-U",
                "postgres",
                "-c",
                "create database app",
            ])
            .await;
            sql(&a, "create table t as select generate_series(1,5000) n").await;
            let started = run(&["inspect", &a, "--format", "{{.State.StartedAt}}"]).await;
            let dir = tempfile::tempdir().unwrap();
            let tar = dir.path().join("v.tar");
            let h = HotCopy {
                container: a.clone(),
                volume: va.clone(),
                data_dir: data_dir.into(),
            };
            copy_to(&h, &tar).await.unwrap();
            assert_eq!(
                started,
                run(&["inspect", &a, "--format", "{{.State.StartedAt}}"]).await,
                "o servidor de origem não pode ter sido reiniciado"
            );
            // Restaura como o daemon restaura um volume: tar na raiz.
            run(&["volume", "create", &vb]).await;
            let mut cmd = crate::engine::cli();
            cmd.args([
                "run",
                "--rm",
                "-i",
                "-v",
                &format!("{vb}:/data"),
                "docker.io/library/busybox",
                "tar",
                "xf",
                "-",
                "-C",
                "/data",
            ]);
            crate::features::service_data::stream::run(cmd, Some(&tar), None)
                .await
                .unwrap();
            up(&b, &vb).await;
            assert_eq!(sql(&b, "select count(*) from t").await, "5000", "{image}");
            run(&["rm", "-f", &a, &b]).await;
            run(&["volume", "rm", &va, &vb]).await;
        }
    }
}
