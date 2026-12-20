//! `RemoteLinkPlan`, `RemoteLinkSet` e `RemoteLinkDelete`: o remote link de um serviço local. A
//! gravação passa pelo mesmo caminho do `ServiceUpdate` (validação, release, snapshot).

use crate::bootstrap::state::AppState;
use crate::domain::{RemoteEndpoint, RemoteLink, Service};
use crate::features::remote_network::links;
use crate::protocol::{Command, Response};
use std::collections::BTreeMap;

async fn local_service(state: &AppState, service_id: &str) -> Result<Service, Response> {
    match crate::store::services::get(&state.db, service_id).await {
        Ok(Some(service)) => Ok(service),
        Ok(None) => Err(Response::err("NotFound", "serviço não encontrado")),
        Err(e) => Err(Response::err("DatabaseError", e.to_string())),
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn plan(
    state: AppState,
    service_id: String,
    remote_server_id: String,
    remote_project_id: String,
    remote_service_id: String,
    endpoint: Option<RemoteEndpoint>,
    env_prefix: Option<String>,
    env_names: BTreeMap<String, String>,
    secret_name: Option<String>,
) -> Response {
    let service = match local_service(&state, &service_id).await {
        Ok(service) => service,
        Err(resp) => return resp,
    };
    match links::plan(
        &state.remote_network_ctx(),
        &service,
        &remote_server_id,
        &remote_project_id,
        &remote_service_id,
        endpoint,
        env_prefix,
        env_names,
        secret_name,
    )
    .await
    {
        Ok(plan) => Response::RemoteLinkPlan(Box::new(plan)),
        Err(e) => e.into_response(),
    }
}

pub async fn set(
    state: AppState,
    service_id: String,
    link: RemoteLink,
    allow_plain: bool,
) -> Response {
    if let Err(e) = links::validate(&link, allow_plain) {
        return e.into_response();
    }
    let known = state
        .db
        .infra()
        .snapshot()
        .remotes
        .iter()
        .any(|remote| remote.server.id == link.remote_server_id);
    if !known {
        return Response::err(
            "RemoteServerNotFound",
            format!(
                "servidor remoto '{}' não está cadastrado",
                link.remote_server_id
            ),
        );
    }
    let service = match local_service(&state, &service_id).await {
        Ok(service) => service,
        Err(resp) => return resp,
    };
    let spec = links::with_link(service.spec, link);
    Box::pin(crate::api::dispatch::dispatch(
        state,
        Command::ServiceUpdate {
            id: service_id,
            spec,
        },
    ))
    .await
}

pub async fn delete(
    state: AppState,
    service_id: String,
    remote_server_id: String,
    remote_service_id: String,
) -> Response {
    let service = match local_service(&state, &service_id).await {
        Ok(service) => service,
        Err(resp) => return resp,
    };
    let mut spec = service.spec;
    let before = spec.remote_links.len();
    spec.remote_links.retain(|link| {
        !(link.remote_server_id == remote_server_id && link.remote_service_id == remote_service_id)
    });
    if spec.remote_links.len() == before {
        return Response::err("NotFound", "o serviço não tem esse remote link");
    }
    Box::pin(crate::api::dispatch::dispatch(
        state,
        Command::ServiceUpdate {
            id: service_id,
            spec,
        },
    ))
    .await
}
