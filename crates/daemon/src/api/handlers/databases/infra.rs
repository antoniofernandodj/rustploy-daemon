//! `Command::Infra*`: a seção Infra.

use crate::bootstrap::state::AppState;
use crate::domain::{WizardCreateReq, infra_kind};
use crate::features::infra;
use crate::protocol::Response as RpResponse;
use crate::store;

pub async fn list(state: AppState) -> RpResponse {
    match infra::list(&state.db, Some(&state.secrets)).await {
        Ok(v) => RpResponse::Infra(v),
        Err(e) => RpResponse::err("DatabaseError", e.to_string()),
    }
}

/// `Command::DependencyGraph`.
pub async fn dependency_graph(state: AppState) -> RpResponse {
    match crate::features::dependency_graph::build(&state.db, Some(&state.secrets)).await {
        Ok(graph) => RpResponse::DependencyGraph(Box::new(graph)),
        Err(e) => RpResponse::err("DatabaseError", e.to_string()),
    }
}

pub async fn plan(state: AppState, service_id: String) -> RpResponse {
    match infra::adopt_plan(&state.db, &service_id).await {
        Ok(p) => RpResponse::InfraAdoptPlan(p),
        Err(e) => RpResponse::err("NotFound", e.to_string()),
    }
}

pub async fn adopt(state: AppState, service_id: String) -> RpResponse {
    match infra::adopt(&state.db, &service_id).await {
        Ok(()) => list(state).await,
        Err(e) => RpResponse::err("InvalidRequest", e.to_string()),
    }
}

pub async fn release(state: AppState, service_id: String) -> RpResponse {
    match infra::release(&state.db, &service_id).await {
        Ok(()) => list(state).await,
        Err(e) => RpResponse::err("DatabaseError", e.to_string()),
    }
}

pub async fn delivered_env(state: AppState, project_id: String) -> RpResponse {
    RpResponse::InfraDeliveredEnv(infra::delivered_names(&state.db, &project_id).await)
}

/// Cria um item novo: o wizard de sempre, dentro do projeto hospedeiro, já marcado como infra.
pub async fn create(state: AppState, mut req: WizardCreateReq) -> RpResponse {
    if !matches!(req.kind.as_str(), "database" | "broker" | "storage") {
        return RpResponse::err(
            "InvalidRequest",
            "a Infra cria banco, broker ou armazenamento",
        );
    }
    let projects = match store::projects::list(&state.db).await {
        Ok(v) => v,
        Err(e) => return RpResponse::err("DatabaseError", e.to_string()),
    };
    let (host, created_now) = match projects.iter().find(|p| p.infra_host) {
        Some(p) => (p.id.clone(), false),
        None => match store::projects::create(
            &state.db,
            "Infra".into(),
            Some("Hospeda os itens da seção Infra".into()),
        )
        .await
        {
            Ok(p) => (p.id, true),
            Err(e) => return RpResponse::err("DatabaseError", e.to_string()),
        },
    };
    req.project_id = host.clone();
    let resp = crate::api::handlers::services::wizard::create(state.clone(), req).await;
    let RpResponse::Service(svc) = &resp else {
        if created_now {
            let _ = store::projects::delete(&state.db, &host).await;
        }
        return resp;
    };
    if infra_kind(svc.spec.product.as_deref()).is_none() {
        return resp;
    }
    if let Err(e) = infra::mark(&state.db, &svc.id, true, true) {
        return RpResponse::err("DatabaseError", e.to_string());
    }
    match store::services::get(&state.db, &svc.id).await {
        Ok(Some(s)) => RpResponse::Service(Box::new(s)),
        _ => resp,
    }
}
