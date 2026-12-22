//! Ciclo de vida de um serviço: criar, atualizar (com a sincronização do firewall) e remover.

mod context;
pub mod create;
pub mod delete;
pub mod description;
pub mod links;
pub mod update;
pub mod volumes;

pub use context::ServicesContext;

/// `(id, nome, depends_on)` de todos os serviços do projeto, para a validação de dependências.
pub(crate) async fn project_deps(
    db: &crate::store::Db,
    project_id: &str,
) -> anyhow::Result<Vec<(String, String, Vec<String>)>> {
    Ok(crate::store::services::list(db, project_id)
        .await?
        .into_iter()
        .map(|s| (s.id, s.spec.name, s.spec.depends_on))
        .collect())
}

/// Valida o `depends_on` de um spec que vai ser gravado (`self_id`: `None` na criação).
pub(crate) async fn check_depends_on(
    db: &crate::store::Db,
    spec: &crate::domain::ServiceSpec,
    self_id: Option<&str>,
) -> Result<(), crate::protocol::Response> {
    if spec.depends_on.is_empty() {
        return Ok(());
    }
    let others = project_deps(db, &spec.project_id)
        .await
        .map_err(|e| crate::protocol::Response::err("DatabaseError", e.to_string()))?;
    crate::features::deploy::deps::validate(&others, self_id, &spec.depends_on)
        .map_err(|e| crate::protocol::Response::err(e.code, e.message))?;

    // Um ciclo que passa pelo banco compartilhado (entre projetos) só aparece no grafo completo.
    let all = crate::store::services::list_all(db)
        .await
        .map_err(|e| crate::protocol::Response::err("DatabaseError", e.to_string()))?;
    let access = crate::store::shared_access::all(db)
        .await
        .unwrap_or_default();
    let implicit = crate::features::deploy::autostart::implicit_edges(&access, &all);
    let tuples: Vec<(String, String, Vec<String>)> = all
        .into_iter()
        .map(|s| (s.id, s.spec.name, s.spec.depends_on))
        .collect();
    crate::features::deploy::deps::shared_cycle(&tuples, &implicit, self_id, &spec.depends_on)
        .map_err(|nomes| {
            crate::protocol::Response::err(
                "DependencyCycle",
                format!(
                    "essa dependência cria um ciclo que passa por um banco compartilhado entre: {}",
                    if nomes.is_empty() {
                        "(o serviço novo)".to_string()
                    } else {
                        nomes.join(", ")
                    }
                ),
            )
        })
}

/// Referencia por ID o repositório que acabou de ser escolhido: serviço novo, ou URL trocada. Um serviço
/// antigo salvo com a mesma URL fica como está (é o `rustploy-cli repos fix`, com conferência, que o grava).
pub(crate) fn adopt_repo_id(
    state: &ServicesContext,
    stored: Option<&crate::domain::ServiceSpec>,
    saved: &crate::domain::Service,
) {
    use crate::domain::ServiceSource;
    use crate::features::git_providers::repo_ref::{self, RepoOrigin, RepoOwner};
    let ServiceSource::Git(git) = &saved.spec.source else {
        return;
    };
    if let Some(ServiceSource::Git(old)) = stored.map(|spec| &spec.source)
        && old.url == git.url
    {
        return;
    }
    repo_ref::adopt_in_background(
        state.db.clone(),
        state.deploy.secrets.clone(),
        RepoOwner::Service(saved.id.clone()),
        RepoOrigin::of_service(git, &saved.spec.project_id),
    );
}
