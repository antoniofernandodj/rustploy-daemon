//! Cliente do helper privilegiado de firewall (`rustployd-fw`).
//!
//! O daemon roda sem privilégios (`NoNewPrivileges=yes`), então quem toca no
//! ufw é um binário root separado, ativado por socket do systemd em
//! `/run/rustploy/fw.sock` (dono root:rustploy, modo 0660). O protocolo é uma
//! linha JSON por conexão: `{"op":"allow"|"deny","port":N}` →
//! `{"ok":bool,"backend":"ufw"|"none","error":...}`.
//!
//! `{"op":"sync_containers"}` confere as regras que dão DNS e saída aos containers
//! do Podman ([`sync_containers`]). O daemon pede no boot, antes de cada deploy e a
//! cada [`CONTAINERS_INTERVAL`]: o ufw pode ser ativado muito depois da instalação.
//!
//! Política de erro: falha de firewall NUNCA aborta criação/atualização/deploy
//! de serviço — o pior caso é o comportamento antigo (porta bloqueada, admin
//! libera à mão), nunca pior que ele.

use serde::Deserialize;
use std::sync::Mutex;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tracing::{info, warn};

const DEFAULT_SOCKET: &str = "/run/rustploy/fw.sock";
/// `ufw` normalmente responde em milissegundos; o timeout largo cobre o
/// primeiro start do helper via socket activation.
const TIMEOUT: Duration = Duration::from_secs(10);
/// A primeira aplicação cria várias regras, uma chamada do `ufw` para cada.
const CONTAINERS_TIMEOUT: Duration = Duration::from_secs(30);
/// De quanto em quanto tempo as regras dos containers são conferidas.
const CONTAINERS_INTERVAL: Duration = Duration::from_secs(300);

#[derive(Deserialize)]
struct FwResponse {
    ok: bool,
    #[serde(default)]
    backend: String,
    #[serde(default)]
    changed: bool,
    #[serde(default)]
    error: String,
}

/// O que aconteceu com as regras dos containers do Podman.
#[derive(Debug, Clone, PartialEq)]
pub enum ContainerRules {
    /// Motor Docker, ufw inativo, desligado pelo dono ou daemon sem o auxiliar (desenvolvimento).
    NotNeeded,
    Unchanged,
    Applied,
    Failed(String),
}

/// A última falha avisada, para a conferência periódica não repetir o mesmo aviso no log.
static LAST_CONTAINER_FAILURE: Mutex<Option<String>> = Mutex::new(None);

fn socket_path() -> String {
    std::env::var("RUSTPLOY_FW_SOCKET").unwrap_or_else(|_| DEFAULT_SOCKET.into())
}

/// Libera `port`/tcp no firewall do host. `Ok(backend)` informa quem aplicou
/// ("ufw", ou "none" quando não há firewall ativo — nada a liberar).
pub async fn ensure_allowed(port: u16) -> Result<String, String> {
    request("allow", port).await
}

/// Remove a liberação de `port`/tcp.
pub async fn ensure_denied(port: u16) -> Result<String, String> {
    request("deny", port).await
}

/// Variante fire-and-forget para handlers de RPC: não atrasa a resposta ao
/// cliente; o resultado vai para o log estruturado.
pub fn ensure_allowed_bg(port: u16) {
    tokio::spawn(async move {
        let _ = ensure_allowed(port).await;
    });
}

pub fn ensure_denied_bg(port: u16) {
    tokio::spawn(async move {
        let _ = ensure_denied(port).await;
    });
}

/// Garante no ufw o DNS e a saída dos containers do Podman (no Docker não é preciso). Nunca é
/// fatal: quem chama segue em frente, com o pior caso igual ao de antes.
pub async fn sync_containers() -> ContainerRules {
    if crate::engine::engine() != crate::engine::Engine::Podman {
        return ContainerRules::NotNeeded;
    }
    sync_containers_at(&socket_path()).await
}

async fn sync_containers_at(socket: &str) -> ContainerRules {
    if !std::path::Path::new(socket).exists() {
        return ContainerRules::NotNeeded;
    }
    let reply = tokio::time::timeout(
        CONTAINERS_TIMEOUT,
        exchange(socket, "{\"op\":\"sync_containers\"}\n"),
    )
    .await
    .unwrap_or_else(|_| Err("timeout aguardando o helper".into()));
    let rules = match reply {
        Ok(resp) if resp.backend == "none" => ContainerRules::NotNeeded,
        Ok(resp) if resp.changed => ContainerRules::Applied,
        Ok(_) => ContainerRules::Unchanged,
        Err(e) => ContainerRules::Failed(e),
    };
    let failure = match &rules {
        ContainerRules::Failed(e) => Some(e.clone()),
        _ => None,
    };
    if rules == ContainerRules::Applied {
        info!("firewall: DNS e saída dos containers do Podman liberados no ufw");
    }
    let mut last = LAST_CONTAINER_FAILURE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(error) = &failure
        && last.as_ref() != Some(error)
    {
        warn!(
            error = %error,
            "firewall: não conferi as regras dos containers do Podman; com o ufw ativo eles podem \
             ficar sem DNS e sem internet (à mão: sudo /usr/libexec/rustploy-podman-ufw apply)"
        );
    }
    *last = failure;
    rules
}

/// Confere as regras dos containers agora e a cada [`CONTAINERS_INTERVAL`].
pub async fn sync_containers_loop() {
    let mut interval = tokio::time::interval(CONTAINERS_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        sync_containers().await;
    }
}

async fn request(op: &str, port: u16) -> Result<String, String> {
    let result = tokio::time::timeout(TIMEOUT, do_request(op, port)).await;
    let outcome = match result {
        Ok(r) => r,
        Err(_) => Err("timeout aguardando o helper".into()),
    };
    match &outcome {
        Ok(backend) => info!(op, port, backend, "firewall: regra aplicada"),
        Err(e) => warn!(
            op,
            port,
            error = %e,
            "firewall: falha ao aplicar regra (pode exigir liberação manual da porta)"
        ),
    }
    outcome
}

async fn do_request(op: &str, port: u16) -> Result<String, String> {
    let req = format!("{{\"op\":\"{op}\",\"port\":{port}}}\n");
    let resp = exchange(&socket_path(), &req).await?;
    Ok(if resp.backend.is_empty() {
        "?".into()
    } else {
        resp.backend
    })
}

/// Uma linha de pedido, uma de resposta. `ok: false` vira `Err` com a causa.
async fn exchange(path: &str, req: &str) -> Result<FwResponse, String> {
    let mut stream = UnixStream::connect(path)
        .await
        .map_err(|e| format!("helper indisponível em {path}: {e}"))?;
    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| format!("falha ao escrever no helper: {e}"))?;

    let mut line = String::new();
    BufReader::new(stream)
        .read_line(&mut line)
        .await
        .map_err(|e| format!("falha ao ler resposta do helper: {e}"))?;
    let resp: FwResponse = serde_json::from_str(line.trim())
        .map_err(|e| format!("resposta inválida do helper: {e}"))?;
    if resp.ok {
        Ok(resp)
    } else {
        Err(if resp.error.is_empty() {
            "erro não informado".into()
        } else {
            resp.error
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::UnixListener;

    /// Auxiliar de mentira: responde `reply` e devolve o pedido que chegou.
    async fn ask(reply: &'static str) -> (ContainerRules, String) {
        let path = std::env::temp_dir().join(format!("rustploy-fw-{}.sock", ulid::Ulid::new()));
        let listener = UnixListener::bind(&path).unwrap();
        let helper = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            reader.write_all(reply.as_bytes()).await.unwrap();
            line
        });
        let rules = sync_containers_at(path.to_str().unwrap()).await;
        let _ = std::fs::remove_file(&path);
        (rules, helper.await.unwrap())
    }

    #[tokio::test]
    async fn regras_dos_containers_traduzem_a_resposta_do_auxiliar() {
        let (rules, sent) = ask("{\"ok\":true,\"backend\":\"ufw\",\"changed\":true}\n").await;
        assert_eq!(rules, ContainerRules::Applied);
        assert_eq!(sent, "{\"op\":\"sync_containers\"}\n");
        let (rules, _) = ask("{\"ok\":true,\"backend\":\"ufw\"}\n").await;
        assert_eq!(rules, ContainerRules::Unchanged);
        let (rules, _) = ask("{\"ok\":true,\"backend\":\"none\"}\n").await;
        assert_eq!(rules, ContainerRules::NotNeeded);
        let (rules, _) = ask("{\"ok\":false,\"error\":\"quebrou\"}\n").await;
        assert_eq!(rules, ContainerRules::Failed("quebrou".into()));
    }

    #[tokio::test]
    async fn sem_o_auxiliar_instalado_nao_ha_aviso() {
        assert_eq!(
            sync_containers_at("/nao/existe/fw.sock").await,
            ContainerRules::NotNeeded
        );
    }
}
