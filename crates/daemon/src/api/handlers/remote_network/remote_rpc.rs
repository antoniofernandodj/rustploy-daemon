//! `Command::RemoteRpc`: um `Command` da lista permitida executado num servidor remoto, com o
//! token cadastrado. A resposta é a do remoto. A política de visitante **local** já olhou o
//! comando interno antes de chegar aqui (`api::agent::policy::required_level`).

use crate::bootstrap::state::AppState;
use crate::features::remote_network::{allowlist, registry};
use crate::protocol::{Command, Response};

pub async fn handle(state: AppState, remote_server_id: String, command: Command) -> Response {
    if let Err(reason) = allowlist::check(&command) {
        return Response::err("RemoteCommandNotAllowed", reason);
    }
    let (server, client) =
        match registry::client_for(&state.remote_network_ctx(), &remote_server_id) {
            Ok(found) => found,
            Err(e) => return e.into_response(),
        };
    match client.rpc(&command).await {
        Ok(response) => response,
        Err(e) => Response::err(
            e.code(),
            format!("servidor '{}': {}", server.name, e.message()),
        ),
    }
}
