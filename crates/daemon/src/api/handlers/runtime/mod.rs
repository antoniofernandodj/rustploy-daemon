//! Handlers de runtime: o `dispatch` recebe os `Command` da seção e chama o handler certo.

pub mod runtime_cleanup;
pub mod runtime_inventory;
pub mod runtime_prune;
pub mod runtime_remove;

use crate::bootstrap::state::AppState;
use crate::protocol::{Command, Response as RpResponse};

pub async fn dispatch(state: AppState, cmd: Command) -> RpResponse {
    match cmd {
        Command::PruneContainers => runtime_prune::prune_containers(state).await,
        Command::PruneVolumes { all } => runtime_prune::prune_volumes(state, all).await,
        Command::PruneImages { all } => runtime_prune::prune_images(state, all).await,
        Command::PruneBuildCache => runtime_prune::prune_build_cache(state).await,
        Command::PruneNetworks => runtime_prune::prune_networks(state).await,
        Command::RuntimeCleanupConfigGet => runtime_cleanup::get_config(state).await,
        Command::RuntimeCleanupConfigSet { config } => {
            runtime_cleanup::set_config(state, config).await
        }
        Command::RuntimeCleanupRunNow => runtime_cleanup::run_now(state).await,
        Command::WarmAfterCleanupTargets => runtime_cleanup::warm_targets(state).await,
        Command::WarmAfterCleanupChoiceSet { id, warm } => {
            runtime_cleanup::warm_choice_set(state, id, warm).await
        }
        Command::ServiceWarmStatusList => runtime_cleanup::service_warm_status_list(state).await,
        Command::ServiceWarm { service_id, force } => {
            runtime_cleanup::service_warm(state, service_id, force).await
        }
        Command::RuntimeImages => runtime_inventory::list_images(state).await,
        Command::RuntimeVolumes => runtime_inventory::list_volumes(state).await,
        Command::RuntimeNetworks => runtime_inventory::list_networks(state).await,
        Command::RuntimeContainers => runtime_inventory::list_containers(state).await,
        Command::StopContainer { id } => runtime_remove::stop_container(state, id).await,
        Command::RemoveContainer { id } => runtime_remove::remove_container(state, id).await,
        Command::RemoveImage { id } => runtime_remove::remove_image(state, id).await,
        Command::RemoveVolume { name } => runtime_remove::remove_volume(state, name).await,
        Command::VolumeList => runtime_inventory::list_volume_info(state).await,
        Command::ComposeInsertExternalVolume {
            content,
            volume_name,
        } => match crate::features::service_data::compose_volumes::insert_external_volume(
            &content,
            &volume_name,
        ) {
            Ok((content, key)) => RpResponse::ComposeWithVolume { content, key },
            Err(cause) => RpResponse::err("InvalidInput", cause),
        },
        Command::RemoveNetwork { id } => runtime_remove::remove_network(state, id).await,
        Command::StopAllManaged => runtime_inventory::stop_all_managed(state).await,
        _ => RpResponse::err("NotImplemented", "command not yet implemented"),
    }
}
