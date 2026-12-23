//! Handlers de databases: o `dispatch` recebe os `Command` da seção e chama o handler certo.

pub mod infra;
pub mod managed_database;
pub mod migration;
pub mod shared_access;

use crate::bootstrap::state::AppState;
use crate::protocol::{Command, Response as RpResponse};

pub async fn dispatch(state: AppState, cmd: Command) -> RpResponse {
    match cmd {
        Command::InfraList => infra::list(state).await,
        Command::DependencyGraph => infra::dependency_graph(state).await,
        Command::InfraCreate(req) => infra::create(state, req).await,
        Command::InfraAdoptPlan { service_id } => infra::plan(state, service_id).await,
        Command::InfraAdopt { service_id } => infra::adopt(state, service_id).await,
        Command::InfraRelease { service_id } => infra::release(state, service_id).await,
        Command::InfraProjectEnv { project_id } => infra::delivered_env(state, project_id).await,
        Command::SharedAccessList { server_service_id } => {
            shared_access::list(state, server_service_id).await
        }
        Command::SharedAccessGrant {
            server_service_id,
            project_id,
        } => shared_access::grant(state, server_service_id, project_id).await,
        Command::SharedAccessRevoke {
            server_service_id,
            project_id,
        } => shared_access::revoke(state, server_service_id, project_id).await,
        Command::ManagedDatabaseList { server_service_id } => {
            managed_database::list(state, server_service_id).await
        }
        Command::ManagedDatabaseCreate(req) => managed_database::create(state, req).await,
        Command::ManagedDatabaseDelete { id } => managed_database::delete(state, id).await,
        Command::ManagedDatabaseUpdate(req) => managed_database::update(state, req).await,
        Command::ManagedDatabaseListAll => managed_database::list_all(state).await,
        Command::MigrationStart(req) => migration::start(state, req).await,
        Command::MigrationGet { id } => migration::get(state, id).await,
        Command::MigrationList { project_id } => migration::list(state, project_id).await,
        Command::MigrationRollback { id } => migration::rollback(state, id).await,
        Command::MigrationDiscard { id } => migration::discard(state, id).await,
        _ => RpResponse::err("NotImplemented", "command not yet implemented"),
    }
}
