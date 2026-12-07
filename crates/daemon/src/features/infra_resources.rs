//! Recursos dentro de um item de infra além de database: vhost (RabbitMQ) e bucket (S3).

use crate::domain::{InfraResourceKind, Service, infra_kind};
use crate::engine::{DockerClient, containers};
use crate::features::databases::shared_db::{self, Engine};
use crate::features::deploy::shared_net;
use crate::platform::connection::{self, ConnTarget};
use crate::platform::secrets::{SecretsManager, is_enc};
use crate::store::{Db, infra::model::ManagedDatabaseInfra};
use anyhow::{Result, anyhow, bail};
use std::collections::HashMap;

pub fn default_env_var(svc: &Service) -> Option<&'static str> {
    match infra_kind(svc.spec.product.as_deref())?.1 {
        InfraResourceKind::Database => {
            Engine::from_kind(svc.spec.product.as_deref()).map(Engine::default_env_var)
        }
        InfraResourceKind::Vhost => Some("RABBITMQ_URL"),
        InfraResourceKind::Bucket => Some("S3_BUCKET"),
        InfraResourceKind::Instance => None,
    }
}

async fn admin_env(
    db: &Db,
    secrets: &SecretsManager,
    svc: &Service,
) -> Result<HashMap<String, String>> {
    crate::features::deploy::env_resolve::resolve_stored(db, secrets, svc).await
}

fn s3_keys(svc: &Service, env: &HashMap<String, String>) -> Result<(String, String)> {
    crate::features::deploy::executor::s3_credentials(svc.spec.product.as_deref(), env)
        .ok_or_else(|| anyhow!("não achei as credenciais do S3 em \"{}\"", svc.spec.name))
}

/// As variáveis que um recurso entrega ao projeto.
pub async fn env_of(
    db: &Db,
    secrets: &SecretsManager,
    svc: &Service,
    project_id: &str,
    m: &ManagedDatabaseInfra,
) -> Result<Vec<(String, String)>> {
    let password = if is_enc(&m.password) {
        secrets.decrypt(&m.password)?
    } else {
        m.password.clone()
    };
    let host = if svc.spec.project_id == project_id {
        match &svc.spec.source {
            crate::domain::ServiceSource::Compose(c) => connection::compose_host(
                &c.content,
                c.ingress_service.as_deref(),
                svc.spec.product.as_deref(),
            )
            .unwrap_or_else(|| shared_net::alias_of(svc)),
            _ => shared_net::alias_of(svc),
        }
    } else {
        shared_net::alias_of(svc)
    };
    let port = svc.spec.port;
    let url = |product: Option<&str>| {
        connection::connection_url(
            product,
            &ConnTarget {
                host: &host,
                port,
                database: Some(&m.name),
                user: Some(&m.name),
                password: Some(&password),
                auth_source: Some(&m.name),
            },
        )
    };
    match infra_kind(svc.spec.product.as_deref()).map(|k| k.1) {
        Some(InfraResourceKind::Database) => {
            let engine = Engine::from_kind(svc.spec.product.as_deref())
                .ok_or_else(|| anyhow!("motor de banco não suportado"))?;
            Ok(vec![(m.env_var.clone(), url(Some(engine.kind_id())))])
        }
        Some(InfraResourceKind::Vhost) => Ok(vec![(
            m.env_var.clone(),
            format!(
                "amqp://{name}:{password}@{host}:{port}/{name}",
                name = m.name
            ),
        )]),
        // O bucket entrega o nome na variável escolhida, e o endereço e a chave da instância.
        Some(InfraResourceKind::Bucket) => {
            let (access, secret) = s3_keys(svc, &admin_env(db, secrets, svc).await?)?;
            Ok(vec![
                (m.env_var.clone(), m.name.clone()),
                ("S3_ENDPOINT".into(), format!("http://{host}:{port}")),
                ("S3_ACCESS_KEY_ID".into(), access),
                ("S3_SECRET_ACCESS_KEY".into(), secret),
            ])
        }
        _ => bail!("este item não tem recursos"),
    }
}

/// Nome de bucket: as regras do S3 (minúsculas, dígitos e hífen, 3 a 63).
pub fn validate_bucket(name: &str) -> Result<()> {
    let ok = (3..=63).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-')
        && !name.ends_with('-');
    if !ok {
        bail!("nome de bucket inválido: [a-z0-9-], de 3 a 63 caracteres");
    }
    Ok(())
}

/// Script `sh` do vhost. A senha vem pelo stdin; o nome já passou por `validate_name`.
pub fn vhost_script(name: &str) -> String {
    format!(
        "read -r P && rabbitmqctl -q add_vhost {name} && printf '%s' \"$P\" | rabbitmqctl -q add_user {name} && rabbitmqctl -q set_permissions -p {name} {name} '.*' '.*' '.*'"
    )
}

/// Cria o vhost (com usuário próprio) ou o bucket dentro do container da instância.
#[allow(clippy::too_many_arguments)]
pub async fn create(
    db: &Db,
    secrets: &SecretsManager,
    docker: &DockerClient,
    svc: &Service,
    container: &str,
    kind: InfraResourceKind,
    name: &str,
    password: &str,
) -> Result<()> {
    let work = async {
        match kind {
            InfraResourceKind::Vhost => {
                // `exec_sh` só usa o motor para interpretar a saída (Mongo).
                shared_db::exec_sh(
                    Engine::Postgres,
                    container,
                    &vhost_script(name),
                    &format!("{password}\n"),
                )
                .await?;
            }
            InfraResourceKind::Bucket => {
                let env = admin_env(db, secrets, svc).await?;
                let (access_key, secret_key) = s3_keys(svc, &env)?;
                let network =
                    crate::store::projects::network_name(db, &svc.spec.project_id).await?;
                let ip = containers::get_container_ip(&docker.inner, container, &network).await?;
                crate::platform::s3::ensure_bucket(&crate::platform::s3::S3Config {
                    endpoint: format!("http://{ip}:{}", svc.spec.port),
                    region: "us-east-1".into(),
                    bucket: name.to_string(),
                    access_key,
                    secret_key,
                    path_style: true,
                })
                .await?;
            }
            _ => bail!("tipo de recurso não suportado aqui"),
        }
        anyhow::Ok(())
    };
    tokio::time::timeout(std::time::Duration::from_secs(60), work)
        .await
        .map_err(|_| anyhow!("a instância não respondeu em 60 s"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vhost_nao_poe_a_senha_no_script_e_bucket_valida_nome() {
        let s = vhost_script("loja");
        assert!(s.contains("add_vhost loja") && s.contains("read -r P"));
        assert!(validate_bucket("meus-uploads").is_ok());
        assert!(validate_bucket("Com_Maiuscula").is_err());
        assert!(validate_bucket("ab").is_err());
    }
}
