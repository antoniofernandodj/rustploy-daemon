//! Remote links: os endereços que um serviço remoto oferece, a prévia do que o link entrega e as
//! variáveis que o deploy injeta (`<PREFIXO>_URL`, `_HOST`, `_PORT`, `_API_KEY`).
//!
//! O deploy **não** fala com o remoto: o endereço foi decidido e gravado no link. Um remoto fora
//! do ar não muda o que o container recebe.

use super::{RemoteError, RemoteNetworkContext, registry};
use crate::domain::{
    REMOTE_LINK_ENV_SUFFIXES, RemoteEndpoint, RemoteEndpointKind, RemoteLink, RemoteLinkEnvPreview,
    RemoteLinkPlan, RemoteServer, Service, remote_link_env_prefix,
};
use crate::protocol::{Command, Response};
use std::collections::BTreeMap;

/// O host do endereço do servidor (`rustploy-2.exemplo.com:9797` → `rustploy-2.exemplo.com`).
fn server_host(server: &RemoteServer) -> String {
    registry::default_name(&server.address)
}

/// Os endereços que o serviço remoto oferece, na ordem de preferência: domínio HTTPS, domínio
/// HTTP (em claro), porta do host com TLS, porta do host em claro.
pub fn endpoint_options(server: &RemoteServer, service: &Service) -> Vec<RemoteEndpoint> {
    let mut secure_domains = vec![];
    let mut plain_domains = vec![];
    for route in service.spec.domain_routes() {
        let domain = route.domain.trim().to_string();
        if domain.is_empty() {
            continue;
        }
        if route.tls {
            secure_domains.push(RemoteEndpoint {
                kind: RemoteEndpointKind::HttpsDomain,
                host: domain,
                port: 443,
            });
        } else {
            plain_domains.push(RemoteEndpoint {
                kind: RemoteEndpointKind::PlainHostPort,
                host: domain,
                port: 80,
            });
        }
    }
    let host = server_host(server);
    let mut secure_ports = vec![];
    let mut plain_ports = vec![];
    for route in service.spec.tcp_routes() {
        if route.host_port == 0 {
            continue;
        }
        if route.tls == Some(true) {
            secure_ports.push(RemoteEndpoint {
                kind: RemoteEndpointKind::HttpsHostPort,
                host: host.clone(),
                port: route.host_port,
            });
        } else {
            plain_ports.push(RemoteEndpoint {
                kind: RemoteEndpointKind::PlainHostPort,
                host: host.clone(),
                port: route.host_port,
            });
        }
    }
    secure_domains
        .into_iter()
        .chain(secure_ports)
        .chain(plain_domains)
        .chain(plain_ports)
        .collect()
}

/// As variáveis que o link entrega, com o valor quando não é secret.
pub fn env_preview(link: &RemoteLink) -> Vec<RemoteLinkEnvPreview> {
    let mut out = vec![];
    for suffix in REMOTE_LINK_ENV_SUFFIXES {
        let Some(name) = link.env_name(suffix) else {
            continue;
        };
        let (value, secret_name) = match suffix {
            "URL" => (Some(link.endpoint.url()), None),
            "HOST" => (Some(link.endpoint.host.clone()), None),
            "PORT" => (Some(link.endpoint.effective_port().to_string()), None),
            "API_KEY" => {
                if link.secret_name.trim().is_empty() {
                    continue;
                }
                (None, Some(link.secret_name.trim().to_string()))
            }
            _ => continue,
        };
        out.push(RemoteLinkEnvPreview {
            suffix: suffix.to_string(),
            name,
            value,
            secret_name,
        });
    }
    out
}

/// `(nome da variável, nome do secret local)` da chave de um link.
pub type SecretEnv = (String, String);

/// As variáveis em claro de um link e, à parte, `(nome da variável, nome do secret local)` da
/// chave — quem chama resolve o secret.
pub fn materialize(link: &RemoteLink) -> (Vec<(String, String)>, Option<SecretEnv>) {
    let mut plain = vec![];
    let mut secret = None;
    for preview in env_preview(link) {
        match (preview.value, preview.secret_name) {
            (Some(value), _) => plain.push((preview.name, value)),
            (None, Some(secret_name)) => secret = Some((preview.name, secret_name)),
            _ => {}
        }
    }
    (plain, secret)
}

/// Confere um link antes de gravar.
pub fn validate(link: &RemoteLink, allow_plain: bool) -> Result<(), RemoteError> {
    for (field, value) in [
        ("remote_server_id", &link.remote_server_id),
        ("remote_project_id", &link.remote_project_id),
        ("remote_service_id", &link.remote_service_id),
    ] {
        if value.trim().is_empty() {
            return Err(RemoteError::new(
                "InvalidRemoteLink",
                format!("o remote link precisa de {field}"),
            ));
        }
    }
    let host = link.endpoint.host.trim();
    if host.is_empty() || host.contains('/') || host.contains(' ') || host.contains("://") {
        return Err(RemoteError::new(
            "InvalidRemoteLink",
            "o endereço do remote link precisa de um host (sem esquema nem caminho)",
        ));
    }
    if link.endpoint.kind == RemoteEndpointKind::PlainHostPort && !allow_plain {
        return Err(RemoteError::new(
            "PlainEndpointNotConfirmed",
            "endereço em claro (http) só numa rede privada entre os servidores: confirme com allow_plain",
        ));
    }
    let valid_env = |name: &str| {
        !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    for suffix in REMOTE_LINK_ENV_SUFFIXES {
        if let Some(name) = link.env_name(suffix)
            && !valid_env(&name)
        {
            return Err(RemoteError::new(
                "InvalidRemoteLink",
                format!("'{name}' não é um nome de variável válido"),
            ));
        }
    }
    Ok(())
}

async fn remote_call(
    server: &RemoteServer,
    client: &super::client::RemoteClient,
    command: Command,
) -> Result<Response, RemoteError> {
    match client.rpc(&command).await {
        Ok(Response::Err { code, message }) => Err(RemoteError::new_owned(
            code,
            format!("no servidor '{}': {message}", server.name),
        )),
        Ok(response) => Ok(response),
        Err(e) => Err(RemoteError::new(
            e.code(),
            format!("servidor '{}': {}", server.name, e.message()),
        )),
    }
}

/// A prévia de `RemoteLinkSet` (sem gravar). Lê o serviço e o projeto no remoto.
#[allow(clippy::too_many_arguments)]
pub async fn plan(
    ctx: &RemoteNetworkContext,
    local_service: &Service,
    remote_server_id: &str,
    remote_project_id: &str,
    remote_service_id: &str,
    endpoint: Option<RemoteEndpoint>,
    env_prefix: Option<String>,
    env_names: BTreeMap<String, String>,
    secret_name: Option<String>,
) -> Result<RemoteLinkPlan, RemoteError> {
    let (server, client) = registry::client_for(ctx, remote_server_id)?;
    let remote_service = match remote_call(
        &server,
        &client,
        Command::ServiceGet {
            id: remote_service_id.to_string(),
        },
    )
    .await?
    {
        Response::Service(service) => *service,
        _ => {
            return Err(RemoteError::new(
                "RemoteProtocolError",
                "o remoto não devolveu o serviço",
            ));
        }
    };
    if remote_service.spec.project_id != remote_project_id {
        return Err(RemoteError::new(
            "InvalidRemoteLink",
            "o serviço remoto não é desse projeto",
        ));
    }
    let remote_project_name = match remote_call(&server, &client, Command::ProjectList).await? {
        Response::Projects(projects) => projects
            .into_iter()
            .find(|project| project.id == remote_project_id)
            .map(|project| project.name)
            .unwrap_or_else(|| remote_project_id.to_string()),
        _ => remote_project_id.to_string(),
    };

    let mut endpoint_options = endpoint_options(&server, &remote_service);
    let mut warnings = vec![];
    let endpoint = match endpoint {
        Some(chosen) => {
            endpoint_options.retain(|option| option != &chosen);
            endpoint_options.insert(0, chosen.clone());
            chosen
        }
        None => match endpoint_options.first() {
            Some(first) => first.clone(),
            None => {
                warnings.push(
                    "o serviço remoto não tem domínio nem porta do host: informe o endereço à mão"
                        .into(),
                );
                RemoteEndpoint {
                    kind: RemoteEndpointKind::HttpsDomain,
                    host: server_host(&server),
                    port: 443,
                }
            }
        },
    };
    if endpoint.kind == RemoteEndpointKind::PlainHostPort {
        warnings.push(
            "endereço em claro (http): a chave viaja sem TLS; só numa rede privada entre os servidores"
                .into(),
        );
    }

    let env_prefix = env_prefix
        .map(|prefix| prefix.trim().to_string())
        .filter(|prefix| !prefix.is_empty())
        .unwrap_or_else(|| remote_link_env_prefix(&remote_service.spec.name));
    let secret_name = secret_name
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| format!("{env_prefix}_API_KEY"));
    let link = RemoteLink {
        remote_server_id: server.id.clone(),
        remote_project_id: remote_project_id.to_string(),
        remote_service_id: remote_service_id.to_string(),
        remote_service_name: remote_service.spec.name.clone(),
        endpoint,
        env_prefix,
        env_names,
        secret_name: secret_name.clone(),
        last_fingerprint: local_service
            .spec
            .remote_links
            .iter()
            .find(|link| {
                link.remote_server_id == remote_server_id
                    && link.remote_service_id == remote_service_id
            })
            .and_then(|link| link.last_fingerprint.clone()),
    };
    let env = env_preview(&link);
    let own_keys: std::collections::HashSet<&str> = local_service
        .spec
        .env_vars
        .iter()
        .map(|env| env.key.as_str())
        .collect();
    for preview in &env {
        if own_keys.contains(preview.name.as_str()) {
            warnings.push(format!(
                "{} já é uma variável do serviço: a variável digitada ganha do remote link",
                preview.name
            ));
        }
    }
    let local_secret_exists = ctx
        .secrets
        .resolve(
            &local_service.spec.project_id,
            Some(&local_service.id),
            &secret_name,
        )
        .await
        .is_ok();
    Ok(RemoteLinkPlan {
        link,
        remote_server_name: server.name.clone(),
        remote_project_name,
        remote_service_name: remote_service.spec.name,
        endpoint_options,
        env,
        local_secret_exists,
        warnings,
    })
}

/// O spec com o link gravado (troca o que já existia para o mesmo serviço remoto).
pub fn with_link(
    mut spec: crate::domain::ServiceSpec,
    link: RemoteLink,
) -> crate::domain::ServiceSpec {
    match spec.remote_links.iter_mut().find(|current| {
        current.remote_server_id == link.remote_server_id
            && current.remote_service_id == link.remote_service_id
    }) {
        Some(current) => *current = link,
        None => spec.remote_links.push(link),
    }
    spec
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link() -> RemoteLink {
        RemoteLink {
            remote_server_id: "rserver_1".into(),
            remote_project_id: "prj_2".into(),
            remote_service_id: "svc_z".into(),
            remote_service_name: "service-z".into(),
            endpoint: RemoteEndpoint {
                kind: RemoteEndpointKind::HttpsDomain,
                host: "rustploy-2.example.com".into(),
                port: 443,
            },
            env_prefix: "SERVICE_Z".into(),
            env_names: BTreeMap::new(),
            secret_name: "SERVICE_Z_API_KEY".into(),
            last_fingerprint: None,
        }
    }

    #[test]
    fn materializa_as_quatro_variaveis_do_caso_de_aceitacao() {
        let (plain, secret) = materialize(&link());
        assert_eq!(
            plain,
            vec![
                (
                    "SERVICE_Z_URL".to_string(),
                    "https://rustploy-2.example.com".to_string()
                ),
                (
                    "SERVICE_Z_HOST".to_string(),
                    "rustploy-2.example.com".to_string()
                ),
                ("SERVICE_Z_PORT".to_string(), "443".to_string()),
            ]
        );
        assert_eq!(
            secret,
            Some((
                "SERVICE_Z_API_KEY".to_string(),
                "SERVICE_Z_API_KEY".to_string()
            ))
        );
    }

    #[test]
    fn sem_secret_nao_entrega_chave_e_nome_vazio_tira_a_variavel() {
        let mut l = link();
        l.secret_name.clear();
        l.env_names.insert("HOST".into(), String::new());
        let (plain, secret) = materialize(&l);
        assert!(secret.is_none());
        assert!(plain.iter().all(|(name, _)| name != "SERVICE_Z_HOST"));
    }

    #[test]
    fn porta_em_claro_exige_confirmacao() {
        let mut l = link();
        l.endpoint.kind = RemoteEndpointKind::PlainHostPort;
        l.endpoint.port = 8080;
        assert!(validate(&l, false).is_err());
        assert!(validate(&l, true).is_ok());
        l.endpoint.host = "http://x".into();
        assert!(validate(&l, true).is_err());
    }

    #[test]
    fn regravar_troca_o_link_do_mesmo_servico_remoto() {
        let spec = crate::features::wizard::app_spec("y".into(), "prj_1".into());
        let spec = with_link(spec, link());
        let mut second = link();
        second.env_prefix = "Z".into();
        let spec = with_link(spec, second);
        assert_eq!(spec.remote_links.len(), 1);
        assert_eq!(spec.remote_links[0].env_prefix, "Z");
    }
}
