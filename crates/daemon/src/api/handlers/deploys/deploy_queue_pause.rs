//! `Command::DeployQueuePause`: pausa/retoma a fila global de deploys.

use crate::bootstrap::state::AppState;
use crate::protocol::{Event, Response as RpResponse};

/// Pausa (`true`) ou retoma (`false`) a fila global. Pausada, o worker não puxa
/// o próximo deploy; o que já estiver rodando segue até o fim.
pub async fn handle(state: AppState, paused: bool) -> RpResponse {
    // Grava antes: responder "ok" a uma pausa que um restart desfaria seria enganar quem pausou.
    if let Err(e) = crate::features::deploy::queue_state::save_paused(&state.db, paused).await {
        return RpResponse::err("DatabaseError", e.to_string());
    }
    state.deploy_queue.set_paused(paused);
    state.bus.publish(Event::DeployQueueChanged);
    RpResponse::Ok
}
