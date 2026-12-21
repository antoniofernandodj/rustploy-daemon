//! `Command::ProjectUpdate`: renomeia/redescreve um projeto.

use crate::bootstrap::state::AppState;
use crate::protocol::Response as RpResponse;

pub async fn handle(
    state: AppState,
    id: String,
    name: String,
    description: Option<String>,
) -> RpResponse {
    if name.trim().is_empty() {
        return RpResponse::err("InvalidInput", "nome do projeto não pode ser vazio");
    }
    // Nenhum projeto passa a se chamar "Infra". O hospedeiro da Infra guarda o
    // nome, e um projeto que JÁ se chamava assim (criado antes da regra, como o
    // "Infra" sem `infra_host` de um servidor em produção) continua editável:
    // trocar a descrição dele manda o mesmo nome.
    if crate::domain::is_reserved_project_name(&name) {
        let keeps = matches!(
            crate::store::projects::get(&state.db, &id).await,
            Ok(Some(project))
                if project.infra_host || crate::domain::is_reserved_project_name(&project.name)
        );
        if !keeps {
            return RpResponse::err("InvalidInput", crate::domain::RESERVED_PROJECT_NAME);
        }
    }
    match crate::store::projects::update(&state.db, &id, name, description).await {
        Ok(Some(p)) => RpResponse::Project(Box::new(p)),
        Ok(None) => RpResponse::err("NotFound", "project not found"),
        Err(e) => RpResponse::err(
            "DatabaseError",
            crate::platform::errors::humanize_db_error(&e, "projeto"),
        ),
    }
}
