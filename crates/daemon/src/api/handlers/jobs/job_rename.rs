//! `Command::JobRename`: troca só o nome do job. O pré-deploy aponta para o job por id.

use crate::bootstrap::state::AppState;
use crate::protocol::Response as RpResponse;

pub async fn handle(state: AppState, job_id: String, name: String) -> RpResponse {
    let name = name.trim();
    if name.is_empty() {
        return RpResponse::err("InvalidInput", "o nome do job não pode ficar vazio");
    }
    match crate::store::job::set_name(&state.db, &job_id, name).await {
        Ok(Some(job)) => RpResponse::Job(Box::new(job)),
        Ok(None) => RpResponse::err("NotFound", "job not found"),
        Err(e) => RpResponse::err(
            "DatabaseError",
            crate::platform::errors::humanize_db_error(&e, "job"),
        ),
    }
}
