//! O cadastro dos servidores remotos (`remotes.yml`): salvar, testar, remover e abrir um cliente.
//!
//! O token da API do remoto entra pelo token de conexão (`base64(host:porta::token)`), é cifrado
//! com a identidade deste daemon e não sai mais: as respostas levam só o [`RemoteServer`].

use super::client::{RemoteCallError, RemoteClient};
use super::{RemoteError, RemoteNetworkContext};
use crate::domain::{RemoteServer, RemoteServerScheme, RemoteServerStatus};
use crate::protocol::{Command, Response};
use crate::store::infra::model::RemoteServerInfra;
use chrono::Utc;

/// O token de conexão do remoto já decodificado (a borda `api` decodifica `base64(host:porta::token)`).
#[derive(Clone)]
pub struct RemoteAccess {
    /// `host:porta`.
    pub address: String,
    /// O `[api].token` do remoto.
    pub token: String,
}

/// Os servidores cadastrados, sem credencial, na ordem de cadastro.
pub fn list(ctx: &RemoteNetworkContext) -> Vec<RemoteServer> {
    ctx.db
        .infra()
        .snapshot()
        .remotes
        .iter()
        .map(|remote| remote.server.clone())
        .collect()
}

/// Um servidor cadastrado e um cliente pronto para ele.
pub fn client_for(
    ctx: &RemoteNetworkContext,
    remote_server_id: &str,
) -> Result<(RemoteServer, RemoteClient), RemoteError> {
    let snapshot = ctx.db.infra().snapshot();
    let remote = snapshot
        .remotes
        .iter()
        .find(|remote| remote.server.id == remote_server_id)
        .ok_or_else(|| {
            RemoteError::new(
                "RemoteServerNotFound",
                format!("servidor remoto '{remote_server_id}' não está cadastrado"),
            )
        })?;
    let token = ctx.secrets.decrypt(&remote.api_token_enc).map_err(|e| {
        RemoteError::new(
            "RemoteTokenUnreadable",
            format!("o token do servidor remoto não abre com a identidade deste daemon: {e}"),
        )
    })?;
    let client = RemoteClient::new(remote.server.base_url(), token)
        .map_err(|e| RemoteError::new("RemoteClientFailed", e))?;
    Ok((remote.server.clone(), client))
}

/// O que uma verificação descobriu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    pub status: RemoteServerStatus,
    pub daemon_version: Option<String>,
    pub secrets_public_key: Option<String>,
    pub error: Option<String>,
}

/// Fala com o remoto: `DaemonStatus` confere alcance e token; `SecretsPublicKey` confere se ele
/// entende a rede de servidores (versão antiga = `Unsupported`, mas ainda dá para ler).
pub async fn probe(client: &RemoteClient) -> Probe {
    let daemon_version = match client.rpc(&Command::DaemonStatus).await {
        Ok(Response::DaemonStatus(status)) => status.version,
        Ok(Response::Err { code, message }) => {
            return Probe {
                status: RemoteServerStatus::Unreachable,
                daemon_version: None,
                secrets_public_key: None,
                error: Some(super::client::first_line(
                    &format!("{code}: {message}"),
                    200,
                )),
            };
        }
        Ok(_) => {
            return Probe {
                status: RemoteServerStatus::Unreachable,
                daemon_version: None,
                secrets_public_key: None,
                error: Some("DaemonStatus devolveu outra resposta".into()),
            };
        }
        Err(RemoteCallError::Unauthorized) => {
            return Probe {
                status: RemoteServerStatus::Unauthorized,
                daemon_version: None,
                secrets_public_key: None,
                error: Some(RemoteCallError::Unauthorized.message()),
            };
        }
        Err(e) => {
            return Probe {
                status: RemoteServerStatus::Unreachable,
                daemon_version: None,
                secrets_public_key: None,
                error: Some(e.message()),
            };
        }
    };
    match client.rpc(&Command::SecretsPublicKey).await {
        Ok(Response::SecretsPublicKey { public_key }) => Probe {
            status: RemoteServerStatus::Reachable,
            daemon_version: Some(daemon_version),
            secrets_public_key: Some(public_key),
            error: None,
        },
        // Daemon de antes da rede de servidores: recusa o comando (400) ou diz que não conhece.
        Ok(_) | Err(RemoteCallError::Rejected(_)) => Probe {
            status: RemoteServerStatus::Unsupported,
            daemon_version: Some(daemon_version),
            secrets_public_key: None,
            error: Some(
                "o servidor remoto é de uma versão sem a rede de servidores: atualize o rustployd de lá".into(),
            ),
        },
        Err(e) => Probe {
            status: RemoteServerStatus::Unreachable,
            daemon_version: Some(daemon_version),
            secrets_public_key: None,
            error: Some(e.message()),
        },
    }
}

fn apply_probe(server: &mut RemoteServer, probe: &Probe) {
    server.last_checked_at = Some(Utc::now());
    server.last_status = probe.status;
    server.last_error = probe.error.clone();
    if probe.daemon_version.is_some() {
        server.daemon_version = probe.daemon_version.clone();
    }
    if probe.status == RemoteServerStatus::Reachable {
        server.secrets_public_key = probe.secrets_public_key.clone();
        server.supports_remote_network = true;
    } else if probe.status == RemoteServerStatus::Unsupported {
        server.secrets_public_key = None;
        server.supports_remote_network = false;
    }
}

/// O nome padrão: o host do endereço (`rustploy-2.exemplo.com:9797` → `rustploy-2.exemplo.com`).
pub fn default_name(address: &str) -> String {
    address
        .rsplit_once(':')
        .map(|(host, _)| host)
        .unwrap_or(address)
        .trim_matches(['[', ']'])
        .to_string()
}

fn valid_name(name: &str) -> Result<String, RemoteError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(RemoteError::new(
            "InvalidName",
            "o nome do servidor precisa ter de 1 a 80 caracteres",
        ));
    }
    Ok(name.to_string())
}

/// Cadastra ou atualiza. Cadastro novo (ou token novo) **testa antes de gravar**: token recusado
/// ou servidor que não responde não é gravado.
pub async fn save(
    ctx: &RemoteNetworkContext,
    id: Option<String>,
    name: Option<String>,
    access: Option<RemoteAccess>,
    scheme: Option<RemoteServerScheme>,
) -> Result<RemoteServer, RemoteError> {
    let id = id
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty());
    let access_key = access;
    let existing = id.as_deref().map(|id| {
        ctx.db
            .infra()
            .snapshot()
            .remotes
            .iter()
            .find(|remote| remote.server.id == id)
            .cloned()
    });
    if let Some(None) = existing {
        return Err(RemoteError::new(
            "RemoteServerNotFound",
            "servidor remoto não está cadastrado",
        ));
    }
    let existing = existing.flatten();

    // Só renomear: nada de rede.
    if let (Some(current), None) = (&existing, &access_key) {
        let new_name = valid_name(name.as_deref().unwrap_or(&current.server.name))?;
        let remote_server_id = current.server.id.clone();
        let mut renamed = current.server.clone();
        renamed.name = new_name.clone();
        if let Some(scheme) = scheme {
            renamed.scheme = scheme;
        }
        let stored = renamed.clone();
        ctx.db
            .infra()
            .update(|st| {
                if let Some(remote) = st
                    .remotes
                    .iter_mut()
                    .find(|remote| remote.server.id == remote_server_id)
                {
                    remote.server = stored;
                }
                Ok(())
            })
            .map_err(|e| RemoteError::new("InfraWriteFailed", e.to_string()))?;
        return Ok(renamed);
    }

    let Some(access_key) = access_key else {
        return Err(RemoteError::new(
            "MissingAccessKey",
            "cole o token de conexão do servidor remoto (rustployd access-key, lá)",
        ));
    };
    let key = access_key;
    let address = key.address.trim().to_ascii_lowercase();

    // O mesmo endereço não entra duas vezes (a não ser atualizando o próprio cadastro).
    let snapshot = ctx.db.infra().snapshot();
    if let Some(other) = snapshot.remotes.iter().find(|remote| {
        remote.server.address.eq_ignore_ascii_case(&address)
            && Some(remote.server.id.as_str()) != id.as_deref()
    }) {
        return Err(RemoteError::new(
            "RemoteServerExists",
            format!("{address} já está cadastrado como '{}'", other.server.name),
        ));
    }
    let own_address = ctx.own_address.to_ascii_lowercase();
    if !own_address.is_empty() && own_address == address {
        return Err(RemoteError::new(
            "RemoteServerIsSelf",
            "este token de conexão é do próprio servidor",
        ));
    }

    let schemes: Vec<RemoteServerScheme> = match scheme {
        Some(scheme) => vec![scheme],
        None => vec![RemoteServerScheme::Https, RemoteServerScheme::Http],
    };
    let mut chosen: Option<(RemoteServerScheme, Probe)> = None;
    for candidate in schemes {
        let base_url = format!("{}://{}", candidate.as_str(), address);
        let client = RemoteClient::new(base_url, key.token.clone())
            .map_err(|e| RemoteError::new("RemoteClientFailed", e))?;
        let result = probe(&client).await;
        let answered = result.status != RemoteServerStatus::Unreachable;
        chosen = Some((candidate, result));
        if answered {
            break;
        }
    }
    let (scheme, result) = chosen.expect("ao menos um esquema");
    match result.status {
        RemoteServerStatus::Reachable | RemoteServerStatus::Unsupported => {}
        RemoteServerStatus::Unauthorized => {
            return Err(RemoteError::new(
                "RemoteUnauthorized",
                RemoteCallError::Unauthorized.message(),
            ));
        }
        _ => {
            return Err(RemoteError::new(
                "RemoteUnreachable",
                result
                    .error
                    .unwrap_or_else(|| "o servidor remoto não respondeu".into()),
            ));
        }
    }

    let api_token_enc = ctx
        .secrets
        .encrypt(&key.token)
        .map_err(|e| RemoteError::new("EncryptFailed", e.to_string()))?;
    let mut server = match &existing {
        Some(current) => current.server.clone(),
        None => RemoteServer {
            id: format!("rserver_{}", ulid::Ulid::new().to_string().to_lowercase()),
            name: String::new(),
            address: String::new(),
            scheme,
            daemon_version: None,
            secrets_public_key: None,
            last_checked_at: None,
            last_status: RemoteServerStatus::Unknown,
            last_error: None,
            supports_remote_network: false,
            created_at: Utc::now(),
        },
    };
    let explicit_name = name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty());
    server.name = match (explicit_name, existing.is_some()) {
        (Some(name), _) => valid_name(name)?,
        (None, true) => server.name.clone(),
        (None, false) => default_name(&address),
    };
    server.address = address;
    server.scheme = scheme;
    apply_probe(&mut server, &result);

    let stored = RemoteServerInfra {
        server: server.clone(),
        api_token_enc,
    };
    ctx.db
        .infra()
        .update(|st| {
            match st
                .remotes
                .iter_mut()
                .find(|remote| remote.server.id == stored.server.id)
            {
                Some(remote) => *remote = stored,
                None => st.remotes.push(stored),
            }
            Ok(())
        })
        .map_err(|e| RemoteError::new("InfraWriteFailed", e.to_string()))?;
    tracing::info!(target: "audit", remote_server_id = %server.id, address = %server.address, "servidor remoto cadastrado");
    Ok(server)
}

/// Remove o cadastro (o remoto não é tocado).
pub fn delete(ctx: &RemoteNetworkContext, remote_server_id: &str) -> Result<(), RemoteError> {
    let removed = ctx
        .db
        .infra()
        .update(|st| {
            let before = st.remotes.len();
            st.remotes
                .retain(|remote| remote.server.id != remote_server_id);
            Ok(before != st.remotes.len())
        })
        .map_err(|e| RemoteError::new("InfraWriteFailed", e.to_string()))?;
    if !removed {
        return Err(RemoteError::new(
            "RemoteServerNotFound",
            "servidor remoto não está cadastrado",
        ));
    }
    tracing::info!(target: "audit", remote_server_id, "servidor remoto removido");
    Ok(())
}

/// Verifica de novo e grava o resultado.
pub async fn test(
    ctx: &RemoteNetworkContext,
    remote_server_id: &str,
) -> Result<RemoteServer, RemoteError> {
    let (mut server, client) = client_for(ctx, remote_server_id)?;
    let result = probe(&client).await;
    apply_probe(&mut server, &result);
    let stored = server.clone();
    ctx.db
        .infra()
        .update(|st| {
            if let Some(remote) = st
                .remotes
                .iter_mut()
                .find(|remote| remote.server.id == remote_server_id)
            {
                remote.server = stored;
            }
            Ok(())
        })
        .map_err(|e| RemoteError::new("InfraWriteFailed", e.to_string()))?;
    Ok(server)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nome_padrao_e_o_host() {
        assert_eq!(
            default_name("rustploy-2.exemplo.com:9797"),
            "rustploy-2.exemplo.com"
        );
        assert_eq!(default_name("10.0.0.2:9797"), "10.0.0.2");
        assert_eq!(default_name("[::1]:9797"), "::1");
    }
}
