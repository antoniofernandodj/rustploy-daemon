//! `Command::RemoteSecretCopy`: o único comando de alto nível que a GUI, a webui e o agente usam
//! para levar um secret de um servidor a outro. Ver `features::remote_network::secret_transfer`.

use crate::bootstrap::state::AppState;
use crate::domain::RemoteSecretLocation;
use crate::features::remote_network::secret_transfer;
use crate::protocol::{Response, SecretKind, SecretOnExists};

#[allow(clippy::too_many_arguments)]
pub async fn handle(
    state: AppState,
    source: RemoteSecretLocation,
    destination: RemoteSecretLocation,
    name: String,
    destination_name: Option<String>,
    generate_if_missing: bool,
    kind: SecretKind,
    on_exists: SecretOnExists,
) -> Response {
    match secret_transfer::copy(
        &state.remote_network_ctx(),
        source,
        destination,
        name,
        destination_name,
        generate_if_missing,
        kind,
        on_exists,
    )
    .await
    {
        Ok(result) => Response::RemoteSecretCopied(result),
        Err(e) => e.into_response(),
    }
}

/// `Command::RemoteServiceSecretsCopy`: o "Exportar para cá" leva os secrets do serviço remoto.
/// Ver `features::remote_network::service_secrets`.
pub async fn service_secrets(
    state: AppState,
    remote_server_id: String,
    remote_service_id: String,
    project_id: String,
    on_exists: Option<SecretOnExists>,
) -> Response {
    match crate::features::remote_network::service_secrets::copy(
        &state.remote_network_ctx(),
        &remote_server_id,
        &remote_service_id,
        &project_id,
        on_exists.unwrap_or(SecretOnExists::Keep),
    )
    .await
    {
        Ok(items) => Response::RemoteServiceSecretsCopied(items),
        Err(e) => e.into_response(),
    }
}

/// `Command::RemoteEnvImportPlan`: a prévia do "Importar de outro servidor".
/// Ver `features::remote_network::env_import`.
pub async fn env_import_plan(
    state: AppState,
    source: RemoteSecretLocation,
    destination: RemoteSecretLocation,
) -> Response {
    match crate::features::remote_network::env_import::plan(
        &state.remote_network_ctx(),
        &source,
        &destination,
    )
    .await
    {
        Ok(plan) => Response::RemoteEnvImportPlan(plan),
        Err(e) => e.into_response(),
    }
}

/// `Command::RemoteEnvImport`: traz as variáveis e os secrets escolhidos.
pub async fn env_import(
    state: AppState,
    source: RemoteSecretLocation,
    destination: RemoteSecretLocation,
    variables: Vec<String>,
    secrets: Vec<String>,
    on_exists: Option<SecretOnExists>,
) -> Response {
    match crate::features::remote_network::env_import::import(
        &state.remote_network_ctx(),
        &source,
        &destination,
        &variables,
        &secrets,
        on_exists.unwrap_or(SecretOnExists::Keep),
    )
    .await
    {
        Ok(items) => Response::RemoteEnvImported(items),
        Err(e) => e.into_response(),
    }
}
