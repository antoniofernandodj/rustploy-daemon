//! `Command::ServiceCreate`: cria um serviço, alocando a porta externa
//! automática e liberando-a no firewall.

use crate::domain::{ServiceSource, ServiceSpec};
use crate::features::services::ServicesContext;
use crate::protocol::Response as RpResponse;
use tracing::info;

pub async fn handle(state: ServicesContext, mut spec: ServiceSpec) -> RpResponse {
    match crate::domain::normalize_description(spec.description.as_deref()) {
        Ok(description) => spec.description = description,
        Err(reason) => return RpResponse::err("InvalidInput", reason),
    }
    if let Some(reason) = crate::platform::env_validation::validate(&spec.env_vars) {
        return RpResponse::err("InvalidInput", reason);
    }
    if let Err(resp) = crate::features::services::check_depends_on(&state.db, &spec, None).await {
        return resp;
    }
    // Sentinela 0 → aloca porta externa da faixa configurada; porta manual
    // duplicada → erro antes de persistir.
    if let Err(e) =
        crate::features::ingress::external_ports::resolve_host_port(&state.db, &mut spec, None)
            .await
    {
        return RpResponse::err("PortAllocationError", e);
    }

    info!(
        name = %spec.name,
        project_id = %spec.project_id,
        source = match &spec.source {
            ServiceSource::Registry { image } => format!("registry:{image}"),
            ServiceSource::Git(g) => format!("git:{}", g.url),
            ServiceSource::Archive(a) => format!("archive:{}", a.archive_id),
            ServiceSource::Compose(c) => format!("compose:{}", c.content),
        },
        port = spec.port,
        env_vars = spec.env_vars.len(),
        volumes = spec.volumes.len(),
        "service_create: criando serviço"
    );

    match crate::store::services::create(&state.db, spec).await {
        Ok(s) => {
            info!(service_id = %s.id, name = %s.spec.name, "service_create: serviço criado no banco");
            for port in crate::features::ingress::external_ports::host_ports(&s.spec) {
                crate::features::ingress::firewall::ensure_allowed_bg(port);
            }
            crate::features::services::adopt_repo_id(&state, None, &s);
            RpResponse::Service(Box::new(s))
        }
        Err(e) => {
            tracing::error!(error = %e, "service_create: falha ao criar serviço");
            RpResponse::err(
                "DatabaseError",
                crate::platform::errors::humanize_db_error(&e, "serviço"),
            )
        }
    }
}
