//! "Importar de outro servidor" (`RemoteEnvImportPlan` / `RemoteEnvImport`): as variáveis e os
//! secrets de um projeto ou serviço de um servidor da Rede vão para um projeto ou serviço daqui.
//! Os secrets pelo caminho selado do `RemoteSecretCopy` (o valor não passa por cliente nenhum);
//! as variáveis com o valor da origem. Plano: `docs/plano-importar-env-e-secrets-entre-servidores.md`.

use super::service_secrets::{referenced_secrets, remote_call};
use super::{RemoteError, RemoteNetworkContext, secret_transfer};
use crate::domain::{
    EnvVar, RemoteEnvHere, RemoteEnvImportItem, RemoteEnvImportOutcome, RemoteEnvImportPlan,
    RemoteEnvImportSecret, RemoteEnvImportVariable, RemoteSecretLocation,
};
use crate::platform::secrets::{EnvImportResult, Scope};
use crate::protocol::{Command, Response, SecretKind, SecretOnExists};
use std::collections::BTreeSet;

/// O que a origem tem: as variáveis e, por secret, de que escopo dela ele sai.
struct Source {
    project_id: String,
    service_id: Option<String>,
    variables: Vec<EnvVar>,
    /// (nome, escopo na origem: `service` ou `project`)
    secrets: Vec<(String, &'static str)>,
}

fn remote_id(location: &RemoteSecretLocation) -> Result<String, RemoteError> {
    location.remote_id().map(str::to_string).ok_or_else(|| {
        RemoteError::new(
            "InvalidInput",
            "a origem precisa ser um servidor da Rede (remote_server_id)",
        )
    })
}

fn check_destination(location: &RemoteSecretLocation) -> Result<(), RemoteError> {
    if location.remote_id().is_some() {
        return Err(RemoteError::new(
            "InvalidInput",
            "o destino é sempre este servidor (remote_server_id vazio)",
        ));
    }
    Ok(())
}

async fn secret_names(
    ctx: &RemoteNetworkContext,
    server: &str,
    project_id: &str,
    service_id: Option<&str>,
) -> Result<BTreeSet<String>, RemoteError> {
    match remote_call(
        ctx,
        server,
        Command::SecretList {
            project_id: project_id.to_string(),
            service_id: service_id.map(str::to_string),
            job_id: None,
        },
    )
    .await?
    {
        Response::SecretNames(names) => Ok(names.into_iter().collect()),
        _ => Err(RemoteError::new(
            "RemoteProtocolError",
            "o remoto não devolveu a lista de secrets",
        )),
    }
}

async fn read_source(
    ctx: &RemoteNetworkContext,
    location: &RemoteSecretLocation,
) -> Result<Source, RemoteError> {
    let server = remote_id(location)?;
    if let Some(service_id) = location.service_id.as_deref().filter(|s| !s.is_empty()) {
        let service = match remote_call(
            ctx,
            &server,
            Command::ServiceGet {
                id: service_id.to_string(),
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
        let project_id = service.spec.project_id.clone();
        let own = secret_names(ctx, &server, &project_id, Some(&service.id)).await?;
        let of_project = secret_names(ctx, &server, &project_id, None).await?;
        // Os do serviço; depois os do projeto que a env do serviço usa (a ordem do deploy).
        let mut secrets: Vec<(String, &'static str)> =
            own.iter().map(|n| (n.clone(), "service")).collect();
        for name in referenced_secrets(&service) {
            if !own.contains(&name) && of_project.contains(&name) {
                secrets.push((name, "project"));
            }
        }
        return Ok(Source {
            project_id,
            service_id: Some(service.id.clone()),
            variables: service.spec.env_vars.clone(),
            secrets,
        });
    }
    let projects = match remote_call(ctx, &server, Command::ProjectList).await? {
        Response::Projects(projects) => projects,
        _ => {
            return Err(RemoteError::new(
                "RemoteProtocolError",
                "o remoto não devolveu os projetos",
            ));
        }
    };
    let project = projects
        .into_iter()
        .find(|p| p.id == location.project_id)
        .ok_or_else(|| {
            RemoteError::new(
                "NotFound",
                format!(
                    "o projeto '{}' não existe no servidor de origem",
                    location.project_id
                ),
            )
        })?;
    let secrets = secret_names(ctx, &server, &project.id, None)
        .await?
        .into_iter()
        .map(|n| (n, "project"))
        .collect();
    Ok(Source {
        project_id: project.id,
        service_id: None,
        variables: project.env_vars,
        secrets,
    })
}

/// As variáveis e os nomes de secret que o destino (daqui) já tem, no escopo exato dele.
async fn read_destination(
    ctx: &RemoteNetworkContext,
    location: &RemoteSecretLocation,
) -> Result<(Vec<EnvVar>, BTreeSet<String>), RemoteError> {
    let project = crate::store::projects::get(&ctx.db, &location.project_id)
        .await
        .ok()
        .flatten()
        .ok_or_else(|| {
            RemoteError::new(
                "NotFound",
                format!(
                    "projeto '{}' não encontrado neste servidor",
                    location.project_id
                ),
            )
        })?;
    let service_id = location.service_id.as_deref().filter(|s| !s.is_empty());
    let variables = match service_id {
        None => project.env_vars,
        Some(sid) => {
            let service = crate::store::services::get(&ctx.db, sid)
                .await
                .ok()
                .flatten()
                .filter(|s| s.spec.project_id == project.id)
                .ok_or_else(|| {
                    RemoteError::new(
                        "NotFound",
                        format!("serviço '{sid}' não encontrado neste projeto"),
                    )
                })?;
            service.spec.env_vars
        }
    };
    let names = ctx
        .secrets
        .list_names_scoped(&project.id, Scope::from(service_id))
        .await
        .map_err(|e| RemoteError::new("SecretsError", e.to_string()))?;
    Ok((variables, names.into_iter().collect()))
}

fn here(existing: &[EnvVar], var: &EnvVar) -> RemoteEnvHere {
    match existing.iter().find(|e| e.key == var.key) {
        None => RemoteEnvHere::Absent,
        Some(e) if e.value == var.value => RemoteEnvHere::Same,
        Some(_) => RemoteEnvHere::Different,
    }
}

pub async fn plan(
    ctx: &RemoteNetworkContext,
    source: &RemoteSecretLocation,
    destination: &RemoteSecretLocation,
) -> Result<RemoteEnvImportPlan, RemoteError> {
    check_destination(destination)?;
    let (existing, secrets_here) = read_destination(ctx, destination).await?;
    let origin = read_source(ctx, source).await?;
    Ok(RemoteEnvImportPlan {
        variables: origin
            .variables
            .iter()
            .map(|v| RemoteEnvImportVariable {
                key: v.key.clone(),
                value: v.value.clone(),
                here: here(&existing, v),
            })
            .collect(),
        secrets: origin
            .secrets
            .iter()
            .map(|(name, scope)| RemoteEnvImportSecret {
                name: name.clone(),
                source_scope: scope.to_string(),
                exists_here: secrets_here.contains(name),
            })
            .collect(),
    })
}

fn item(
    kind: &str,
    name: &str,
    outcome: RemoteEnvImportOutcome,
    error: Option<String>,
) -> RemoteEnvImportItem {
    RemoteEnvImportItem {
        kind: kind.to_string(),
        name: name.to_string(),
        outcome,
        error,
    }
}

pub async fn import(
    ctx: &RemoteNetworkContext,
    source: &RemoteSecretLocation,
    destination: &RemoteSecretLocation,
    variables: &[String],
    secrets: &[String],
    on_exists: SecretOnExists,
) -> Result<Vec<RemoteEnvImportItem>, RemoteError> {
    check_destination(destination)?;
    let replace = matches!(on_exists, SecretOnExists::Replace);
    let (_, secrets_here) = read_destination(ctx, destination).await?;
    let origin = read_source(ctx, source).await?;
    let server = remote_id(source)?;
    let mut items = Vec::new();

    // Os secrets antes: uma variável que aponta para um deles precisa encontrá-lo aqui.
    for name in secrets {
        let Some((_, scope)) = origin.secrets.iter().find(|(n, _)| n == name) else {
            items.push(item(
                "secret",
                name,
                RemoteEnvImportOutcome::Failed,
                Some("não existe na origem".into()),
            ));
            continue;
        };
        let exists = secrets_here.contains(name);
        if exists && !replace {
            items.push(item("secret", name, RemoteEnvImportOutcome::Kept, None));
            continue;
        }
        let from = RemoteSecretLocation {
            remote_server_id: Some(server.clone()),
            project_id: origin.project_id.clone(),
            service_id: (*scope == "service")
                .then(|| origin.service_id.clone())
                .flatten(),
        };
        let to = RemoteSecretLocation {
            remote_server_id: None,
            project_id: destination.project_id.clone(),
            service_id: destination.service_id.clone().filter(|s| !s.is_empty()),
        };
        let mode = if exists {
            SecretOnExists::Replace
        } else {
            SecretOnExists::Fail
        };
        let result = secret_transfer::copy(
            ctx,
            from,
            to,
            name.clone(),
            None,
            false,
            SecretKind::default(),
            mode,
        )
        .await;
        items.push(match result {
            Ok(_) if exists => item("secret", name, RemoteEnvImportOutcome::Replaced, None),
            Ok(_) => item("secret", name, RemoteEnvImportOutcome::Imported, None),
            Err(e) => item(
                "secret",
                name,
                RemoteEnvImportOutcome::Failed,
                Some(e.message),
            ),
        });
    }

    let mut chosen: Vec<EnvVar> = Vec::new();
    for key in variables {
        match origin.variables.iter().find(|v| &v.key == key) {
            Some(var) => chosen.push(var.clone()),
            None => items.push(item(
                "variable",
                key,
                RemoteEnvImportOutcome::Failed,
                Some("não existe na origem".into()),
            )),
        }
    }
    if !chosen.is_empty() {
        let scope = Scope::from(destination.service_id.as_deref().filter(|s| !s.is_empty()));
        let results = ctx
            .secrets
            .import_env_vars(&destination.project_id, scope, &chosen, replace)
            .await
            .map_err(|e| RemoteError::new("EnvImportFailed", e.to_string()))?;
        for (key, result) in results {
            items.push(match result {
                EnvImportResult::Imported => {
                    item("variable", &key, RemoteEnvImportOutcome::Imported, None)
                }
                EnvImportResult::Replaced => {
                    item("variable", &key, RemoteEnvImportOutcome::Replaced, None)
                }
                EnvImportResult::Kept => item("variable", &key, RemoteEnvImportOutcome::Kept, None),
                EnvImportResult::Failed(reason) => item(
                    "variable",
                    &key,
                    RemoteEnvImportOutcome::Failed,
                    Some(reason),
                ),
            });
        }
    }
    Ok(items)
}
