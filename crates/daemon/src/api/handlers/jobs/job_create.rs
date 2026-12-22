//! `Command::JobCreate`: cria um job one-shot de um projeto.

use crate::bootstrap::state::AppState;
use crate::domain::{EnvComment, EnvVar, JobGitSource, Recurrence};
use crate::protocol::Response as RpResponse;

#[allow(clippy::too_many_arguments)]
pub async fn handle(
    state: AppState,
    project_id: String,
    trigger_service_id: String,
    name: String,
    description: Option<String>,
    compose: String,
    git_source: Option<JobGitSource>,
    main_service: String,
    env_vars: Vec<EnvVar>,
    env_comments: Vec<EnvComment>,
    recurrence: Option<Recurrence>,
) -> RpResponse {
    // String vazia (sentinel no wire, ver db/job.rs) = job autônomo, sem
    // serviço gatilho — nada a validar nesse caso.
    let trigger_service_id = if trigger_service_id.is_empty() {
        None
    } else {
        Some(trigger_service_id)
    };

    if let Some(sid) = &trigger_service_id
        && crate::store::services::get(&state.db, sid)
            .await
            .ok()
            .flatten()
            .is_none()
    {
        return RpResponse::err("NotFound", "serviço gatilho não encontrado");
    }

    // Antes de criar: um texto grande demais não pode deixar um job pela metade.
    let description = match crate::domain::normalize_description(description.as_deref()) {
        Ok(description) => description,
        Err(reason) => return RpResponse::err("InvalidInput", reason),
    };

    if let Some(reason) = crate::platform::env_validation::validate(&env_vars) {
        return RpResponse::err("InvalidInput", reason);
    }

    if let Some(git) = &git_source
        && (git.url.trim().is_empty() || git.branch.trim().is_empty())
    {
        return RpResponse::err(
            "InvalidInput",
            "URL e branch do repositório são obrigatórios",
        );
    }

    let created = crate::store::job::create(
        &state.db,
        &project_id,
        trigger_service_id.as_deref(),
        &name,
        &compose,
        git_source.as_ref(),
        &main_service,
        &env_vars,
        &env_comments,
        recurrence,
    )
    .await;
    let created = match (created, description) {
        (Ok(job), Some(text)) => crate::store::job::set_description(&state.db, &job.id, Some(text))
            .await
            .map(|described| described.unwrap_or(job)),
        (result, _) => result,
    };
    match created {
        Ok(job) => {
            super::adopt_repo_id(&state, None, &job);
            RpResponse::Job(Box::new(job))
        }
        Err(e) => RpResponse::err(
            "DatabaseError",
            crate::platform::errors::humanize_db_error(&e, "job"),
        ),
    }
}
