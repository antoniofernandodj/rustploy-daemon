//! `RemoteServerList`, `RemoteServerSave`, `RemoteServerDelete` e `RemoteServerTest`.

use crate::api::agent::access_key::AccessKey;
use crate::bootstrap::state::AppState;
use crate::domain::RemoteServerScheme;
use crate::features::remote_network::registry::{self, RemoteAccess};
use crate::protocol::Response;

pub fn list(state: AppState) -> Response {
    Response::RemoteServers(registry::list(&state.remote_network_ctx()))
}

pub async fn save(
    state: AppState,
    id: Option<String>,
    name: Option<String>,
    access_key: Option<String>,
    scheme: Option<RemoteServerScheme>,
) -> Response {
    let access = match access_key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty())
    {
        None => None,
        Some(raw) => match AccessKey::decode(raw) {
            Ok(key) => Some(RemoteAccess {
                address: key.address,
                token: key.token,
            }),
            Err(e) => return Response::err(e.code(), e.message()),
        },
    };
    match registry::save(&state.remote_network_ctx(), id, name, access, scheme).await {
        Ok(server) => Response::RemoteServer(Box::new(server)),
        Err(e) => e.into_response(),
    }
}

pub fn delete(state: AppState, id: String) -> Response {
    match registry::delete(&state.remote_network_ctx(), &id) {
        Ok(()) => Response::Ok,
        Err(e) => e.into_response(),
    }
}

pub async fn test(state: AppState, id: String) -> Response {
    match registry::test(&state.remote_network_ctx(), &id).await {
        Ok(server) => Response::RemoteServer(Box::new(server)),
        Err(e) => e.into_response(),
    }
}
