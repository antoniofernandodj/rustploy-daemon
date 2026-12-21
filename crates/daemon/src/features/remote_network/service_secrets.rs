//! `RemoteServiceSecretsCopy`: o "Exportar para cá" leva junto os secrets que o serviço remoto
//! usa. Cada um passa pelo mesmo caminho selado do `RemoteSecretCopy` (o valor não passa por
//! cliente nenhum); aqui ele cai no escopo do **projeto**, que o serviço importado enxerga.

use super::{RemoteError, RemoteNetworkContext, registry, secret_transfer};
use crate::domain::{EnvVarValue, RemoteSecretLocation, RemoteServiceSecretCopy, Service};
use crate::protocol::{Command, Response, SecretKind, SecretOnExists};
use std::collections::BTreeSet;

/// Os nomes de secret que o serviço usa: env `secret:NOME` e a chave dos remote links dele.
pub fn referenced_secrets(service: &Service) -> Vec<String> {
    let mut names = BTreeSet::new();
    for var in &service.spec.env_vars {
        if let EnvVarValue::Secret(name) = &var.value {
            names.insert(name.trim().to_string());
        }
    }
    for link in &service.spec.remote_links {
        names.insert(link.secret_name.trim().to_string());
    }
    names.remove("");
    names.into_iter().collect()
}

pub(super) async fn remote_call(
    ctx: &RemoteNetworkContext,
    remote_server_id: &str,
    command: Command,
) -> Result<Response, RemoteError> {
    let (server, client) = registry::client_for(ctx, remote_server_id)?;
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

pub async fn copy(
    ctx: &RemoteNetworkContext,
    remote_server_id: &str,
    remote_service_id: &str,
    project_id: &str,
    on_exists: SecretOnExists,
) -> Result<Vec<RemoteServiceSecretCopy>, RemoteError> {
    if crate::store::projects::get(&ctx.db, project_id)
        .await
        .ok()
        .flatten()
        .is_none()
    {
        return Err(RemoteError::new(
            "NotFound",
            format!("projeto '{project_id}' não encontrado neste servidor"),
        ));
    }
    let service = match remote_call(
        ctx,
        remote_server_id,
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
    let names = referenced_secrets(&service);
    if names.is_empty() {
        return Ok(vec![]);
    }
    let remote_project = service.spec.project_id.clone();
    // Os secrets do serviço remoto valem antes dos do projeto remoto (a mesma ordem do deploy).
    let service_names: BTreeSet<String> = match remote_call(
        ctx,
        remote_server_id,
        Command::SecretList {
            project_id: remote_project.clone(),
            service_id: Some(service.id.clone()),
            job_id: None,
        },
    )
    .await?
    {
        Response::SecretNames(names) => names.into_iter().collect(),
        _ => BTreeSet::new(),
    };

    let mut items = Vec::with_capacity(names.len());
    for name in names {
        let from_service = service_names.contains(&name);
        let source = RemoteSecretLocation {
            remote_server_id: Some(remote_server_id.to_string()),
            project_id: remote_project.clone(),
            service_id: from_service.then(|| service.id.clone()),
        };
        let destination = RemoteSecretLocation {
            remote_server_id: None,
            project_id: project_id.to_string(),
            service_id: None,
        };
        let source_scope = if from_service { "service" } else { "project" }.to_string();
        let result = secret_transfer::copy(
            ctx,
            source,
            destination,
            name.clone(),
            None,
            false,
            SecretKind::default(),
            on_exists,
        )
        .await;
        items.push(match result {
            Ok(copied) => RemoteServiceSecretCopy {
                name,
                source_scope,
                created: copied.created,
                fingerprint: Some(copied.fingerprint),
                error: None,
            },
            Err(e) => RemoteServiceSecretCopy {
                name,
                source_scope,
                created: false,
                fingerprint: None,
                error: Some(e.message),
            },
        });
    }
    Ok(items)
}
