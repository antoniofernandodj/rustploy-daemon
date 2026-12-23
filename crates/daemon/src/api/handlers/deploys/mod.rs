//! Handlers de deploys: o `dispatch` recebe os `Command` da seção e chama o handler certo.

pub mod deploy_abort;
pub mod deploy_delete;
pub mod deploy_engine_status;
pub mod deploy_history;
pub mod deploy_queue_pause;
pub mod deploy_queue_promote;
pub mod deploy_queue_reorder;
pub mod deploy_rollback;
pub mod get_build_logs;
pub mod recent_deployments;
pub mod reconcile;
pub mod releases;

use crate::bootstrap::state::AppState;
use crate::protocol::{Command, Response as RpResponse};

pub async fn dispatch(state: AppState, cmd: Command) -> RpResponse {
    match cmd {
        Command::DeployEngineStatus => deploy_engine_status::handle(state).await,
        Command::DeployStart { service_id } => {
            crate::features::deploy::start::handle(state.deploy_ctx(), service_id).await
        }
        Command::DeployWithDependencies {
            service_id,
            skip_running,
            skip,
        } => {
            crate::features::deploy::tree::deploy_with_dependencies(
                state.deploy_ctx(),
                service_id,
                skip_running,
                &skip,
            )
            .await
        }
        Command::ProjectDeploy {
            project_id,
            skip_running,
            skip,
        } => {
            crate::features::deploy::tree::project_deploy(
                state.deploy_ctx(),
                project_id,
                skip_running,
                &skip,
            )
            .await
        }
        Command::DeployWithDependenciesPlan {
            service_id,
            skip_running,
            skip,
        } => {
            crate::features::deploy::tree::plan_for_service(
                state.deploy_ctx(),
                service_id,
                skip_running,
                &skip,
            )
            .await
        }
        Command::ProjectDeployPlan {
            project_id,
            skip_running,
            skip,
        } => {
            crate::features::deploy::tree::plan_for_project(
                state.deploy_ctx(),
                project_id,
                skip_running,
                &skip,
            )
            .await
        }
        Command::DeployAbort { deployment_id } => deploy_abort::handle(state, deployment_id).await,
        Command::DeployQueuePromote { deployment_id } => {
            deploy_queue_promote::handle(state, deployment_id).await
        }
        Command::DeployQueueReorder { order } => deploy_queue_reorder::handle(state, order).await,
        Command::DeployQueuePause { paused } => deploy_queue_pause::handle(state, paused).await,
        Command::DeployDelete { deployment_id } => {
            deploy_delete::handle(state, deployment_id).await
        }
        Command::DeployHistory { service_id, limit } => {
            deploy_history::handle(state, service_id, limit).await
        }
        Command::DeployRollback { service_id } => deploy_rollback::handle(state, service_id).await,
        Command::ReleaseList { service_id } => releases::list(state, service_id).await,
        Command::ReleaseDiff {
            release_id,
            against_release_id,
        } => releases::diff(state, release_id, against_release_id).await,
        Command::ReleaseRollback { release_id } => releases::rollback(state, release_id).await,
        Command::RecentDeployments { limit } => recent_deployments::handle(state, limit).await,
        Command::GetBuildLogs { deployment_id } => {
            get_build_logs::handle(state, deployment_id).await
        }
        _ => RpResponse::err("NotImplemented", "command not yet implemented"),
    }
}
