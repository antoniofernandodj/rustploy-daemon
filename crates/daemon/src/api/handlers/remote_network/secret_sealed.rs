//! Os comandos internos da cópia de secret entre servidores: `SecretsPublicKey`,
//! `SecretSealedExport` (abre aqui e sela para o destino) e `SecretSealedSet` (abre o envelope
//! com a identidade daqui e grava). Nenhum devolve o valor em claro.

use crate::bootstrap::state::AppState;
use crate::platform::secrets::Scope;
use crate::protocol::{Response, SecretOnExists};

pub fn public_key(state: AppState) -> Response {
    Response::SecretsPublicKey {
        public_key: state.secrets.public_key(),
    }
}

pub async fn export(
    state: AppState,
    project_id: String,
    service_id: Option<String>,
    name: String,
    recipient_public_key: String,
) -> Response {
    let scope = match Scope::from_ids(service_id.as_deref().filter(|id| !id.is_empty()), None) {
        Ok(scope) => scope,
        Err(e) => return Response::err("InvalidScope", e.to_string()),
    };
    match state
        .secrets
        .seal_for(&project_id, scope, &name, &recipient_public_key)
        .await
    {
        Ok((envelope, generated)) => Response::SecretSealed {
            name,
            envelope,
            length: generated.length,
            fingerprint: generated.fingerprint,
        },
        Err(e) => Response::err("SecretSealFailed", e.to_string()),
    }
}

pub async fn set(
    state: AppState,
    project_id: String,
    service_id: Option<String>,
    name: String,
    envelope: String,
    on_exists: SecretOnExists,
) -> Response {
    let scope = match Scope::from_ids(service_id.as_deref().filter(|id| !id.is_empty()), None) {
        Ok(scope) => scope,
        Err(e) => return Response::err("InvalidScope", e.to_string()),
    };
    match state
        .secrets
        .store_sealed(&project_id, scope, &name, &envelope, on_exists)
        .await
    {
        Ok((created, generated)) => Response::SecretGenerated {
            name,
            created,
            length: generated.length,
            fingerprint: generated.fingerprint,
        },
        Err(e) => Response::err("SecretStoreFailed", e.to_string()),
    }
}
