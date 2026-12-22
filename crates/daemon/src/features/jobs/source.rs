//! Checkout do repositório de um job git-sourced, compartilhado pela execução
//! (`runner`) e pelo aquecimento (`warm`): a mesma resolução de credenciais do
//! deploy de serviço git-sourced.

use crate::domain::{Job, JobGitSource};
use crate::features::deploy::git::{self, CloneOptions, CloneProgress};
use crate::features::git_providers::repo_ref::{self, RepoOrigin, RepoOwner};
use crate::platform::secrets::SecretsManager;
use crate::store::Db;
use anyhow::Result;
use std::path::Path;

/// Clona `git` para dentro de `build_dir` (vira o checkout do job).
pub(crate) async fn clone_git_source(
    db: &Db,
    secrets: &SecretsManager,
    job: &Job,
    git: &JobGitSource,
    build_dir: &Path,
    mut on_progress: impl FnMut(CloneProgress),
) -> Result<()> {
    let resolved = repo_ref::resolve_for_clone(
        db,
        secrets,
        &RepoOwner::Job(job.id.clone()),
        &RepoOrigin::of_job(git, &job.project_id),
    )
    .await?;
    if let Some(notice) = resolved.notice {
        on_progress(CloneProgress {
            _phase: "Cloning".into(),
            percent: 0,
            description: notice,
        });
    }
    let (token, username) = git::resolve_clone_credentials(
        db,
        secrets,
        &resolved.url,
        git.provider_id.as_deref(),
        git.credentials.as_deref(),
        git.username.as_deref(),
        &job.project_id,
    )
    .await;

    git::clone(
        CloneOptions {
            url: &resolved.url,
            branch: &git.branch,
            token: token.as_deref(),
            username: username.as_deref(),
            dir: build_dir,
        },
        on_progress,
    )
    .await
}
