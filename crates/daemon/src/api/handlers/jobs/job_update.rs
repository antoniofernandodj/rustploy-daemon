//! `Command::JobUpdate`: edita um job (compose ou fonte git, serviço principal,
//! env, recorrência, ligado/desligado).

use crate::bootstrap::state::AppState;
use crate::domain::{EnvComment, EnvVar, JobGitSource, Recurrence};
use crate::features::git_providers::repo_ref::{RepoOrigin, is_former_address};
use crate::protocol::Response as RpResponse;

#[allow(clippy::too_many_arguments)]
pub async fn handle(
    state: AppState,
    id: String,
    name: String,
    description: Option<String>,
    compose: String,
    mut git_source: Option<JobGitSource>,
    main_service: String,
    env_vars: Vec<EnvVar>,
    env_comments: Vec<EnvComment>,
    enabled: bool,
    recurrence: Option<Recurrence>,
) -> RpResponse {
    if let Some(git) = &git_source
        && (git.url.trim().is_empty() || git.branch.trim().is_empty())
    {
        return RpResponse::err(
            "InvalidInput",
            "URL e branch do repositório são obrigatórios",
        );
    }

    let description = match description {
        Some(text) => match crate::domain::normalize_description(Some(&text)) {
            Ok(normalized) => Some(normalized),
            Err(reason) => return RpResponse::err("InvalidInput", reason),
        },
        None => None,
    };

    if let Some(reason) = crate::platform::env_validation::validate(&env_vars) {
        return RpResponse::err("InvalidInput", reason);
    }

    let stored = crate::store::job::get(&state.db, &id).await.ok().flatten();
    // Formulário aberto antes de um rename: a URL é o nome antigo do mesmo repositório. Fica a gravada.
    if let Some(job) = &stored
        && let (Some(old), Some(new)) = (&job.git_source, &mut git_source)
        && is_former_address(
            &state.db,
            &state.secrets,
            &RepoOrigin::of_job(old, &job.project_id),
            &RepoOrigin::of_job(new, &job.project_id),
        )
        .await
    {
        new.url = old.url.clone();
        new.repo_id = old.repo_id.clone();
    }
    let updated = crate::store::job::update(
        &state.db,
        &id,
        &name,
        &compose,
        git_source.as_ref(),
        &main_service,
        &env_vars,
        &env_comments,
        enabled,
        recurrence,
    )
    .await;
    let updated = match (updated, description) {
        (Ok(Some(_)), Some(text)) => crate::store::job::set_description(&state.db, &id, text).await,
        (result, _) => result,
    };
    match updated {
        Ok(Some(job)) => {
            super::adopt_repo_id(&state, stored.as_ref(), &job);
            RpResponse::Job(Box::new(job))
        }
        Ok(None) => RpResponse::err("NotFound", "job not found"),
        Err(e) => RpResponse::err(
            "DatabaseError",
            crate::platform::errors::humanize_db_error(&e, "job"),
        ),
    }
}
