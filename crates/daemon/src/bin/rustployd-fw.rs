//! `rustployd-fw` — helper privilegiado de firewall do rustploy.
//!
//! O daemon (`rustployd`) roda sem privilégios (`NoNewPrivileges=yes`) e não
//! pode tocar no ufw. Este binário roda como root, ativado pelo systemd via
//! socket (`rustployd-fw.socket` → `/run/rustploy/fw.sock`, root:rustploy
//! 0660), e tem superfície mínima por construção:
//!
//! - só três verbos: liberar/bloquear uma porta TCP e conferir as regras dos
//!   containers do Podman (`sync_containers`);
//! - `sync_containers` não recebe parâmetro nenhum: roda o script fixo do pacote
//!   ([`CONTAINERS_SCRIPT`]), que descobre as faixas sozinho;
//! - só portas dentro da faixa `[external_ports]` de
//!   `/etc/rustploy/config.toml` (default 20000-20999) — mesmo um daemon
//!   comprometido não abre a porta 22 nem fecha a 443;
//! - nenhuma string do cliente chega a um shell (argv direto, porta é u16).
//!
//! Protocolo: uma linha JSON por requisição, uma de resposta:
//!   → {"op":"allow","port":20001}
//!   ← {"ok":true,"backend":"ufw"}
//!   → {"op":"sync_containers"}
//!   ← {"ok":true,"backend":"ufw","changed":true}
//!
//! `backend:"none"` = nenhum firewall ativo no host (nada a liberar, sucesso).
//! Para desenvolvimento sem systemd: `RUSTPLOY_FW_SOCKET=/tmp/fw.sock` faz o
//! próprio helper criar o socket.

use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::os::fd::FromRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::Command;

#[derive(Deserialize)]
struct Request {
    op: String,
    /// Obrigatória em `allow`/`deny`; `sync_containers` não tem porta.
    #[serde(default)]
    port: Option<u16>,
}

/// Libera DNS e saída dos containers do Podman no ufw (idempotente).
const CONTAINERS_SCRIPT: &str = "/usr/libexec/rustploy-podman-ufw";
/// O que o script diz na última linha quando as regras já estavam certas.
const CONTAINERS_UNCHANGED: &str = "nada mudou";

#[derive(Serialize)]
struct Response {
    ok: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    backend: String,
    /// `sync_containers`: alguma regra foi criada ou refeita agora.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    changed: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    error: String,
}

impl Response {
    fn ok(backend: &str) -> Self {
        Self {
            ok: true,
            backend: backend.into(),
            changed: false,
            error: String::new(),
        }
    }
    fn err(msg: String) -> Self {
        Self {
            ok: false,
            backend: String::new(),
            changed: false,
            error: msg,
        }
    }
}

#[derive(Deserialize)]
struct PortRange {
    #[serde(default = "default_range_start")]
    range_start: u16,
    #[serde(default = "default_range_end")]
    range_end: u16,
}

fn default_range_start() -> u16 {
    20000
}
fn default_range_end() -> u16 {
    20999
}

impl Default for PortRange {
    fn default() -> Self {
        Self {
            range_start: default_range_start(),
            range_end: default_range_end(),
        }
    }
}

/// Lê só a seção `[external_ports]` da config do rustploy — o resto do arquivo
/// não interessa ao helper (e manter o parse mínimo evita depender da crate
/// `shared` inteira num binário root).
fn load_range() -> PortRange {
    #[derive(Deserialize)]
    struct PartialConfig {
        #[serde(default)]
        external_ports: PortRange,
    }
    let path =
        std::env::var("RUSTPLOY_CONFIG").unwrap_or_else(|_| "/etc/rustploy/config.toml".into());
    std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| toml::from_str::<PartialConfig>(&s).ok())
        .map(|c| c.external_ports)
        .unwrap_or_default()
}

/// Socket herdado do systemd (LISTEN_FDS, fd 3) ou, em dev,
/// criado pelo próprio helper em `$RUSTPLOY_FW_SOCKET`.
fn listener() -> UnixListener {
    if std::env::var("LISTEN_FDS").ok().as_deref() == Some("1") {
        // SAFETY: contrato do sd_listen_fds — com LISTEN_FDS=1 o primeiro (e
        // único) socket herdado é sempre o fd 3, aberto e em modo listen.
        return unsafe { UnixListener::from_raw_fd(3) };
    }
    let path = std::env::var("RUSTPLOY_FW_SOCKET").unwrap_or_else(|e| {
        eprintln!("rustployd-fw: sem LISTEN_FDS do systemd nem RUSTPLOY_FW_SOCKET ({e})");
        std::process::exit(1);
    });
    let _ = std::fs::remove_file(&path);
    UnixListener::bind(&path).unwrap_or_else(|e| {
        eprintln!("rustployd-fw: falha ao criar socket {path}: {e}");
        std::process::exit(1);
    })
}

fn main() {
    let range = load_range();
    eprintln!(
        "rustployd-fw: atendendo (faixa gerenciada {}-{})",
        range.range_start, range.range_end
    );
    let listener = listener();
    for conn in listener.incoming() {
        match conn {
            Ok(stream) => handle_conn(stream, &range),
            Err(e) => eprintln!("rustployd-fw: accept: {e}"),
        }
    }
}

fn handle_conn(stream: UnixStream, range: &PortRange) {
    let mut writer = match stream.try_clone() {
        Ok(w) => w,
        Err(e) => {
            eprintln!("rustployd-fw: clone do stream: {e}");
            return;
        }
    };
    let reader = BufReader::new(stream);
    for line in reader.lines() {
        let Ok(line) = line else { return };
        if line.trim().is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<Request>(&line) {
            Ok(req) => handle_request(&req, range),
            Err(e) => Response::err(format!("requisição inválida: {e}")),
        };
        let mut out = serde_json::to_string(&resp).unwrap_or_else(|_| "{\"ok\":false}".into());
        out.push('\n');
        if writer.write_all(out.as_bytes()).is_err() {
            return;
        }
    }
}

fn handle_request(req: &Request, range: &PortRange) -> Response {
    let allow = match req.op.as_str() {
        "allow" => true,
        "deny" => false,
        "sync_containers" => return sync_containers(),
        other => return Response::err(format!("operação desconhecida: {other}")),
    };
    let Some(port) = req.port else {
        return Response::err(format!("`{}` exige `port`", req.op));
    };
    if port < range.range_start || port > range.range_end {
        return Response::err(format!(
            "porta {port} fora da faixa gerenciada ({}-{})",
            range.range_start, range.range_end
        ));
    }

    // TODO: detectar firewalld (`firewall-cmd --state`) como segundo backend.
    match ufw_active() {
        Some(true) => apply_ufw(port, allow),
        // ufw inativo ou ausente: sem firewall filtrando INPUT, a porta já é
        // alcançável — nada a fazer.
        Some(false) | None => Response::ok("none"),
    }
}

/// Regras dos containers do Podman (DNS e saída). Desligadas pelo dono ou sem ufw ativo = `none`.
fn sync_containers() -> Response {
    if std::env::var("RUSTPLOY_PODMAN_UFW").as_deref() == Ok("0") {
        return Response::ok("none");
    }
    if ufw_active() != Some(true) {
        return Response::ok("none");
    }
    run_containers_script(CONTAINERS_SCRIPT)
}

fn run_containers_script(script: &str) -> Response {
    match Command::new(script).arg("apply").output() {
        Ok(out) if out.status.success() => {
            let changed = !String::from_utf8_lossy(&out.stdout).contains(CONTAINERS_UNCHANGED);
            if changed {
                eprintln!("rustployd-fw: regras dos containers do Podman aplicadas no ufw");
            }
            Response {
                changed,
                ..Response::ok("ufw")
            }
        }
        Ok(out) => Response::err(format!(
            "{script} falhou: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )),
        Err(e) => Response::err(format!("não executei {script}: {e}")),
    }
}

/// `Some(true)` = ufw instalado e ativo; `Some(false)` = instalado e inativo;
/// `None` = não instalado.
fn ufw_active() -> Option<bool> {
    let out = Command::new("ufw").arg("status").output().ok()?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    Some(stdout.lines().any(|l| l.trim() == "Status: active"))
}

fn apply_ufw(port: u16, allow: bool) -> Response {
    let rule = format!("{port}/tcp");
    let args: Vec<&str> = if allow {
        vec!["allow", &rule, "comment", "rustploy"]
    } else {
        vec!["--force", "delete", "allow", &rule]
    };
    match Command::new("ufw").args(&args).output() {
        Ok(out) if out.status.success() => {
            eprintln!(
                "rustployd-fw: ufw {} {} ok",
                if allow { "allow" } else { "delete" },
                rule
            );
            Response::ok("ufw")
        }
        Ok(out) => {
            let combined = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            // Deny de regra que já não existe = objetivo atingido.
            if !allow && combined.contains("Could not delete non-existent rule") {
                return Response::ok("ufw");
            }
            Response::err(format!("ufw falhou: {}", combined.trim()))
        }
        Err(e) => Response::err(format!("falha ao executar ufw: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn request(json: &str) -> Response {
        handle_request(
            &serde_json::from_str::<Request>(json).unwrap(),
            &PortRange::default(),
        )
    }

    /// Script de mentira que imprime `line` e sai com `code`.
    fn script(name: &str, line: &str, code: u8) -> String {
        let path =
            std::env::temp_dir().join(format!("rustployd-fw-{}-{name}.sh", std::process::id()));
        std::fs::write(
            &path,
            format!("#!/bin/sh\n[ \"$1\" = apply ] || exit 9\necho \"{line}\"\necho \"{line}\" >&2\nexit {code}\n"),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn porta_e_obrigatoria_e_continua_presa_na_faixa() {
        assert!(request(r#"{"op":"allow"}"#).error.contains("exige `port`"));
        assert!(
            request(r#"{"op":"allow","port":22}"#)
                .error
                .contains("fora da faixa")
        );
        assert!(
            request(r#"{"op":"apagar_tudo"}"#)
                .error
                .contains("desconhecida")
        );
    }

    #[test]
    fn regras_dos_containers_dizem_se_algo_mudou() {
        let path = script("mudou", "ufw liberado para os containers", 0);
        let changed = run_containers_script(&path);
        assert!(changed.ok && changed.changed, "{}", changed.error);
        assert_eq!(changed.backend, "ufw");

        let path = script("igual", "rustploy-podman-ufw: nada mudou (10.89.0.0/16)", 0);
        let unchanged = run_containers_script(&path);
        assert!(unchanged.ok && !unchanged.changed);

        let path = script("falha", "sem faixa", 1);
        let failed = run_containers_script(&path);
        assert!(!failed.ok && failed.error.contains("sem faixa"));
    }

    /// O script do pacote e o auxiliar combinam pela frase da última linha.
    #[test]
    fn script_do_pacote_usa_a_mesma_frase() {
        let packaged = include_str!("../../../../packaging/rustploy-podman-ufw");
        assert!(packaged.contains(&format!("rustploy-podman-ufw: {CONTAINERS_UNCHANGED}")));
    }
}
