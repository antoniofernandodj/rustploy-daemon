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
    // Nenhum projeto passa a ter o nome de uma pasta do sistema. O hospedeiro da
    // Infra pode se chamar "Infra", e um projeto que JÁ tinha o nome (criado
    // antes da regra) continua editável: trocar a descrição dele manda o mesmo nome.
    if let Some(reserved) = crate::domain::reserved_project_name(&name) {
        let keeps = matches!(
            crate::store::projects::get(&state.db, &id).await,
            Ok(Some(project))
                if (project.infra_host && reserved == "Infra")
                    || crate::domain::reserved_project_name(&project.name) == Some(reserved)
        );
        if !keeps {
            return RpResponse::err(
                "InvalidInput",
                crate::domain::reserved_project_name_error(reserved),
            );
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
