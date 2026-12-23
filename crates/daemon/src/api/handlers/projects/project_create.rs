//! `Command::ProjectCreate`: cria um projeto.

use crate::bootstrap::state::AppState;
use crate::protocol::Response as RpResponse;

pub async fn handle(state: AppState, name: String, description: Option<String>) -> RpResponse {
    if let Some(reserved) = crate::domain::reserved_project_name(&name) {
        return RpResponse::err(
            "InvalidInput",
            crate::domain::reserved_project_name_error(reserved),
        );
    }
    match crate::store::projects::create(&state.db, name, description).await {
        Ok(p) => RpResponse::Project(Box::new(p)),
        Err(e) => RpResponse::err(
            "DatabaseError",
            crate::platform::errors::humanize_db_error(&e, "projeto"),
        ),
    }
}
