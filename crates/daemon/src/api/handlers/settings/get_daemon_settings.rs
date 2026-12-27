//! `Command::GetDaemonSettings`: e-mail ACME, domínio do registry e a URL
//! pública derivada de `[api]`.

use crate::platform::config::RustployConfig;
use crate::protocol::Response as RpResponse;
use crate::{bootstrap::state::AppState, store::daemon_settings};

pub async fn handle(state: AppState) -> RpResponse {
    let acme_email = daemon_settings::get(&state.db, daemon_settings::KEY_ACME_EMAIL)
        .await
        .ok()
        .flatten();

    let registry_domain = daemon_settings::get(&state.db, daemon_settings::KEY_REGISTRY_DOMAIN)
        .await
        .ok()
        .flatten();

    RpResponse::DaemonSettings {
        // Derivada de `[api]`, não persistida: a GUI a exibe (é a base das URLs
        // de webhook e do redirect OAuth), mas não tem como editá-la — muda-se
        // configurando `api.domain`/`api.port` no daemon.
        public_base_url: state.public_base_url(),
        acme_email,
        registry_domain,
        mcp_https_url: state
            .api
            .mcp_https_url(RustployConfig::global().ingress.https_port),
    }
}
