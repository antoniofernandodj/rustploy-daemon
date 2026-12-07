//! `Command::JobDescriptionSet`: grava só a descrição do job. Não muda o que roda nem o agendamento.

use crate::bootstrap::state::AppState;
use crate::protocol::Response as RpResponse;

pub async fn handle(state: AppState, job_id: String, description: String) -> RpResponse {
    let description = match crate::domain::normalize_description(Some(&description)) {
        Ok(description) => description,
        Err(reason) => return RpResponse::err("InvalidInput", reason),
    };
    match crate::store::job::set_description(&state.db, &job_id, description).await {
        Ok(Some(job)) => RpResponse::Job(Box::new(job)),
        Ok(None) => RpResponse::err("NotFound", "job not found"),
        Err(e) => RpResponse::err(
            "DatabaseError",
            crate::platform::errors::humanize_db_error(&e, "job"),
        ),
    }
}
