//! `Command::GitRepoRefList` e `Command::GitRepoRefPin`: conferir e gravar o ID dos repositórios que já
//! estavam em uso só pela URL (`rustploy-cli repos check|fix`).

use crate::bootstrap::state::AppState;
use crate::domain::{GitRepoPin, GitRepoPinResult};
use crate::features::git_providers::repo_ref;
use crate::protocol::Response;

pub async fn list(state: AppState) -> Response {
    // Quem confere costuma ter acabado de consertar algo: as telas acompanham.
    state.repo_monitor.recheck_unsettled();
    Response::GitRepoRefs(repo_ref::check_all(&state.db, &state.secrets).await)
}

pub async fn pin(state: AppState, pins: Vec<GitRepoPin>) -> Response {
    let results = repo_ref::pin_reviewed(&state.db, &state.secrets, &pins)
        .await
        .into_iter()
        .map(|(pin, result)| GitRepoPinResult {
            id: pin.id,
            is_job: pin.is_job,
            error: result.err().map(|e| e.to_string()),
        })
        .collect();
    state.repo_monitor.recheck_unsettled();
    Response::GitRepoPins(results)
}
