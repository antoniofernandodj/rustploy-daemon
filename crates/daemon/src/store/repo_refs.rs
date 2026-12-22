//! Gravação da referência de um repositório (`url` + `repo_id`) num serviço ou job, sem mexer no resto.

use crate::domain::ServiceSource;
use crate::features::git_providers::repo_ref::RepoOwner;
use crate::store::Db;
use anyhow::Result;

/// Grava `new_url` e `repo_id`, **só se** a URL gravada ainda for `expected_url`: uma edição feita
/// enquanto o provedor era consultado vence. `false`: nada foi gravado.
pub async fn set(
    db: &Db,
    owner: &RepoOwner,
    expected_url: &str,
    new_url: &str,
    repo_id: &str,
) -> Result<bool> {
    db.infra().update(|st| {
        for project in st.projects.iter_mut() {
            let (url, id) = match owner {
                RepoOwner::Service(service_id) => {
                    let Some(service) = project.services.iter_mut().find(|s| s.id == *service_id)
                    else {
                        continue;
                    };
                    let ServiceSource::Git(git) = &mut service.spec.source else {
                        return Ok(false);
                    };
                    (&mut git.url, &mut git.repo_id)
                }
                RepoOwner::Job(job_id) => {
                    let Some(job) = project.jobs.iter_mut().find(|j| j.id == *job_id) else {
                        continue;
                    };
                    let Some(git) = &mut job.git_source else {
                        return Ok(false);
                    };
                    (&mut git.url, &mut git.repo_id)
                }
            };
            if url != expected_url {
                return Ok(false);
            }
            *url = new_url.to_string();
            *id = Some(repo_id.to_string());
            return Ok(true);
        }
        Ok(false)
    })
}
