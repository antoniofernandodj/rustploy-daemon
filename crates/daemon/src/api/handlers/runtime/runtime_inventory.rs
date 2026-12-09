//! Docker-wide inventory for the Runtime tab: every image/volume/network on
//! the host (not just rustploy-managed resources), plus a robust "stop
//! everything rustploy manages" command.

use crate::bootstrap::state::AppState;
use crate::domain::{
    RuntimeContainerInfo, RuntimeImageInfo, RuntimeNetworkInfo, RuntimeVolumeInfo, ServiceSource,
    ServiceStatus,
};
use crate::protocol::Response as RpResponse;
use std::collections::HashMap;

/// Best-effort project/service ownership lookup, built once per request from
/// the current DB state. Two ways a Docker resource points back to a service:
/// - Git-built images/containers are tagged `rp_<safe_name>:...` (see
///   `deploy/executor.rs`'s `BuildingImage` step) — matched by `safe_name`.
/// - Registry-sourced services reference the image string verbatim.
/// - Project networks are matched by the name stored in
///   `project.network_name` (`db::projects::network_names`).
struct ServiceIndex {
    by_safe_name: HashMap<String, (String, String)>,
    by_registry_image: HashMap<String, (String, String)>,
    /// nome da rede Docker (gravado em `project.network_name`) → nome do projeto.
    by_network: HashMap<String, String>,
    /// service_id → (nome do projeto, nome do serviço), para atribuir um
    /// container pelo label `rustploy.service_id` (exato). Ver `list_containers`.
    by_service_id: HashMap<String, (String, String)>,
    /// Nome da stack Compose → service_id (dono dos volumes etiquetados pelo Compose).
    by_compose_project: HashMap<String, String>,
    /// Volume nomeado que o spec monta → service_id.
    by_named_volume: HashMap<String, String>,
    /// Volume emprestado (`external: true` num Compose) → service_id de quem usa.
    by_external_volume: HashMap<String, String>,
    /// Quem monta cada volume e onde (Application pelo spec, Compose pelo arquivo).
    mounts_by_volume: HashMap<String, Vec<crate::domain::VolumeMountUse>>,
    /// Serviços com backup automático ligado.
    with_backup: std::collections::HashSet<String>,
}

/// Serviços que **sumiram do estado por um commit externo** (marca `state_git_removed`), para
/// apontar os containers que ficaram órfãos. Um serviço normal é reconhecido pelo label
/// `rustploy.service_id`; um Compose (os bancos do assistente, por exemplo) só pelo nome da stack
/// (`com.docker.compose.project`), por isso a marca guarda os dois.
#[derive(Default)]
struct OrphanIndex {
    /// id do serviço → nome.
    by_service_id: HashMap<String, String>,
    /// nome da stack Compose → nome do serviço.
    by_compose_project: HashMap<String, String>,
}

impl OrphanIndex {
    async fn build(state: &AppState) -> Self {
        let mut o = Self::default();
        for r in crate::store::state_git_marks::list_removed(&state.db)
            .await
            .unwrap_or_default()
        {
            if let Some(id) = r.id.strip_prefix("serviço:") {
                o.by_service_id.insert(id.to_string(), r.name.clone());
                if let Some(cp) = r.compose_project {
                    o.by_compose_project.insert(cp, r.name);
                }
            }
        }
        o
    }

    fn lookup(&self, labels: &HashMap<String, String>) -> Option<String> {
        if let Some(sid) = labels.get("rustploy.service_id")
            && let Some((_, name)) = self
                .by_service_id
                .iter()
                .find(|(id, _)| crate::engine::containers::label_owned_by(sid, id))
        {
            return Some(name.clone());
        }
        // O Rustploy usa o `docker-compose` nos dois engines (no Podman também, falando com o socket
        // do Podman), então o rótulo da stack é sempre este.
        labels
            .get("com.docker.compose.project")
            .and_then(|cp| self.by_compose_project.get(cp))
            .cloned()
    }
}

impl ServiceIndex {
    async fn build(state: &AppState) -> Self {
        let projects = crate::store::projects::list(&state.db)
            .await
            .unwrap_or_default();
        let project_names: HashMap<String, String> = projects
            .iter()
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect();
        let network_of = crate::store::projects::network_names(&state.db)
            .await
            .unwrap_or_default();
        let by_network = projects
            .iter()
            .filter_map(|p| Some((network_of.get(&p.id)?.clone(), p.name.clone())))
            .collect();

        let services = crate::store::services::list_all(&state.db)
            .await
            .unwrap_or_default();
        let mut by_safe_name = HashMap::new();
        let mut by_registry_image = HashMap::new();
        let mut by_service_id = HashMap::new();
        let mut by_compose_project = HashMap::new();
        let mut by_named_volume = HashMap::new();
        let mut by_external_volume = HashMap::new();
        let mut mounts_by_volume: HashMap<String, Vec<crate::domain::VolumeMountUse>> =
            HashMap::new();
        for s in &services {
            let project_name = project_names
                .get(&s.spec.project_id)
                .cloned()
                .unwrap_or_else(|| s.spec.project_id.clone());
            if let ServiceSource::Compose(compose) = &s.spec.source {
                by_compose_project.insert(s.compose_project_name(), s.id.clone());
                for used in crate::features::service_data::compose_volumes::compose_volume_uses(
                    &compose.content,
                    &s.compose_project_name(),
                ) {
                    if used.external {
                        by_external_volume.insert(used.volume_name.clone(), s.id.clone());
                    }
                    mounts_by_volume.entry(used.volume_name).or_default().push(
                        crate::domain::VolumeMountUse {
                            service_id: s.id.clone(),
                            service: s.spec.name.clone(),
                            project: project_name.clone(),
                            container_path: used.container_path,
                            borrowed: used.external,
                        },
                    );
                }
                // Externo declarado mas não montado ainda: também é de quem declara.
                for name in crate::features::service_data::compose_volumes::external_volume_names(
                    &compose.content,
                    &s.compose_project_name(),
                ) {
                    by_external_volume
                        .entry(name)
                        .or_insert_with(|| s.id.clone());
                }
            }
            for volume in &s.spec.volumes {
                if crate::domain::is_named_volume(&volume.host_path) {
                    by_named_volume.insert(volume.host_path.clone(), s.id.clone());
                    mounts_by_volume
                        .entry(volume.host_path.clone())
                        .or_default()
                        .push(crate::domain::VolumeMountUse {
                            service_id: s.id.clone(),
                            service: s.spec.name.clone(),
                            project: project_name.clone(),
                            container_path: volume.container_path.clone(),
                            borrowed: false,
                        });
                }
            }
            let project_name = project_names
                .get(&s.spec.project_id)
                .cloned()
                .unwrap_or_else(|| s.spec.project_id.clone());
            by_service_id.insert(s.id.clone(), (project_name.clone(), s.spec.name.clone()));
            match &s.spec.source {
                ServiceSource::Git(_) | ServiceSource::Archive(_) => {
                    by_safe_name.insert(s.spec.safe_name(), (project_name, s.spec.name.clone()));
                }
                ServiceSource::Registry { image } => {
                    by_registry_image.insert(image.clone(), (project_name, s.spec.name.clone()));
                }
                ServiceSource::Compose(_) => {}
            }
        }
        let with_backup = state
            .db
            .infra()
            .snapshot()
            .projects
            .iter()
            .flat_map(|project| project.services.iter())
            .filter(|service| service.backup.is_some())
            .map(|service| service.id.clone())
            .collect();
        Self {
            by_safe_name,
            by_registry_image,
            by_network,
            by_service_id,
            by_compose_project,
            by_named_volume,
            by_external_volume,
            mounts_by_volume,
            with_backup,
        }
    }

    /// O serviço dono de um volume: pela etiqueta `rustploy.service_id`, pela stack Compose ou pelo
    /// nome que um spec monta. Só serviços que existem.
    fn volume_owner(&self, name: &str, labels: &HashMap<String, String>) -> Option<String> {
        labels
            .get(crate::features::service_data::parts::SERVICE_LABEL)
            .filter(|service_id| self.by_service_id.contains_key(*service_id))
            .cloned()
            .or_else(|| {
                labels
                    .get("com.docker.compose.project")
                    .and_then(|project| self.by_compose_project.get(project))
                    .cloned()
            })
            .or_else(|| self.by_named_volume.get(name).cloned())
            .or_else(|| self.by_external_volume.get(name).cloned())
    }

    /// Resolves an image's owner from its tags: exact match for registry
    /// images, `rp_<safe_name>:...` prefix match for Git-built ones.
    fn image_owner(&self, tags: &[String]) -> (Option<String>, Option<String>) {
        for tag in tags {
            if let Some((proj, svc)) = self.by_registry_image.get(tag) {
                return (Some(proj.clone()), Some(svc.clone()));
            }
            if let Some(safe) = tag
                .split(':')
                .next()
                .and_then(|repo| repo.strip_prefix("rp_"))
                && let Some((proj, svc)) = self.by_safe_name.get(safe)
            {
                return (Some(proj.clone()), Some(svc.clone()));
            }
        }
        (None, None)
    }

    /// Resolves a network's owning project from the stored network name.
    /// `None` for non-rustploy networks.
    fn network_project(&self, name: &str) -> Option<String> {
        self.by_network.get(name).cloned()
    }
}

/// Lists every image on the host via `docker system df`, the one Docker
/// Engine endpoint that always computes `Containers` (in-use count) — the
/// plain image-list endpoint leaves it `-1` unless separately requested.
/// Served from the TTL cache (`state.docker_cache.df`) so the 2s status poll
/// doesn't re-run `docker system df` every tick.
pub async fn list_images(state: AppState) -> RpResponse {
    match state
        .docker_cache
        .df
        .get_or_refresh(|| compute_df_inventory(&state))
        .await
    {
        Ok((images, _)) => RpResponse::RuntimeImages(images),
        Err(e) => RpResponse::err("RuntimeError", e),
    }
}

/// Lists every volume on the host via `docker system df`, which (unlike the
/// plain volume-list endpoint) populates `UsageData` — the reference count
/// that determines whether a volume is "in use". Shares the cached `df` snapshot
/// with [`list_images`].
pub async fn list_volumes(state: AppState) -> RpResponse {
    match state
        .docker_cache
        .df
        .get_or_refresh(|| compute_df_inventory(&state))
        .await
    {
        Ok((_, volumes)) => RpResponse::RuntimeVolumes(volumes),
        Err(e) => RpResponse::err("RuntimeError", e),
    }
}

/// Runs `docker system df` once and turns it into both the image and volume
/// inventories (ownership attributed from the current DB state). The cache
/// miss-path of [`list_images`]/[`list_volumes`].
async fn compute_df_inventory(
    state: &AppState,
) -> Result<(Vec<RuntimeImageInfo>, Vec<RuntimeVolumeInfo>), String> {
    let df = state.docker.inner.df().await.map_err(|e| e.to_string())?;
    let idx = ServiceIndex::build(state).await;
    // O `df` do Podman devolve UMA entrada por tag da mesma imagem (mesmo `id`
    // repetido); a lista e a remoção trabalham por imagem, então funde-as.
    let mut images: Vec<bollard::models::ImageSummary> = Vec::new();
    for img in df.images.unwrap_or_default() {
        match images.iter_mut().find(|seen| seen.id == img.id) {
            Some(seen) => {
                for tag in img.repo_tags {
                    if !seen.repo_tags.contains(&tag) {
                        seen.repo_tags.push(tag);
                    }
                }
                seen.containers = seen.containers.max(img.containers);
            }
            None => images.push(img),
        }
    }
    let images: Vec<RuntimeImageInfo> = images
        .into_iter()
        .map(|img| {
            let (project, service) = idx.image_owner(&img.repo_tags);
            RuntimeImageInfo {
                id: img.id,
                tags: img.repo_tags,
                size_bytes: img.size.max(0) as u64,
                created: chrono::DateTime::from_timestamp(img.created, 0).unwrap_or_default(),
                containers: img.containers,
                project,
                service,
            }
        })
        .collect();
    let orphans = crate::store::orphan_volumes::all(&state.db)
        .await
        .unwrap_or_default();
    // O `system df` do Podman não traz as etiquetas dos volumes (o do Docker traz): elas vêm da
    // listagem de volumes, casadas pelo nome.
    let labels_by_volume: HashMap<String, HashMap<String, String>> = state
        .docker
        .inner
        .list_volumes(None::<bollard::volume::ListVolumesOptions<String>>)
        .await
        .ok()
        .and_then(|listing| listing.volumes)
        .unwrap_or_default()
        .into_iter()
        .map(|volume| (volume.name, volume.labels))
        .collect();
    let volumes: Vec<RuntimeVolumeInfo> = df
        .volumes
        .unwrap_or_default()
        .into_iter()
        .map(|v| {
            let ref_count = v.usage_data.as_ref().map(|u| u.ref_count).unwrap_or(-1);
            let labels = if v.labels.is_empty() {
                labels_by_volume.get(&v.name).cloned().unwrap_or_default()
            } else {
                v.labels.clone()
            };
            let owner = idx.volume_owner(&v.name, &labels);
            let (project, service) = owner
                .as_ref()
                .and_then(|service_id| idx.by_service_id.get(service_id))
                .map(|(project, service)| (Some(project.clone()), Some(service.clone())))
                .unwrap_or((None, None));
            let orphan_of = if owner.is_none() {
                orphans.get(&v.name).map(|orphan| {
                    format!(
                        "{} ({}), {}",
                        orphan.service_name,
                        orphan.project_name,
                        orphan.deleted_at.format("%d/%m/%Y")
                    )
                })
            } else {
                None
            };
            RuntimeVolumeInfo {
                has_backup_policy: owner
                    .as_ref()
                    .is_some_and(|service_id| idx.with_backup.contains(service_id)),
                service_id: owner,
                service,
                project,
                orphan_of,
                name: v.name,
                driver: v.driver,
                mountpoint: v.mountpoint,
                in_use: ref_count > 0,
                ref_count,
                size_bytes: v.usage_data.map(|u| u.size).unwrap_or(-1),
            }
        })
        .collect();
    Ok((images, volumes))
}

/// Lists every network on the host. `in_use` is computed by cross-referencing
/// every container's attached networks (by name) — the plain network-list
/// endpoint never populates its own `Containers` field (only `network
/// inspect` does, and doing that per-network would be an N+1 round trip).
/// Served from the TTL cache (`state.docker_cache.networks`).
pub async fn list_networks(state: AppState) -> RpResponse {
    match state
        .docker_cache
        .networks
        .get_or_refresh(|| compute_networks(&state))
        .await
    {
        Ok(infos) => RpResponse::RuntimeNetworks(infos),
        Err(e) => RpResponse::err("RuntimeError", e),
    }
}

/// The cache miss-path of [`list_networks`]: lists networks and cross-references
/// container attachments to compute each network's in-use count.
async fn compute_networks(state: &AppState) -> Result<Vec<RuntimeNetworkInfo>, String> {
    use bollard::{container::ListContainersOptions, network::ListNetworksOptions};

    let networks = state
        .docker
        .inner
        .list_networks(None::<ListNetworksOptions<String>>)
        .await
        .map_err(|e| e.to_string())?;

    let containers = state
        .docker
        .inner
        .list_containers(Some(ListContainersOptions::<String> {
            all: true,
            ..Default::default()
        }))
        .await
        .unwrap_or_default();
    let mut attached: HashMap<String, usize> = HashMap::new();
    for c in &containers {
        if let Some(nets) = c
            .network_settings
            .as_ref()
            .and_then(|ns| ns.networks.as_ref())
        {
            for name in nets.keys() {
                *attached.entry(name.clone()).or_insert(0) += 1;
            }
        }
    }

    let idx = ServiceIndex::build(state).await;
    Ok(networks
        .into_iter()
        .map(|n| {
            let name = n.name.unwrap_or_default();
            let container_count = attached.get(&name).copied().unwrap_or(0);
            RuntimeNetworkInfo {
                id: n.id.unwrap_or_default(),
                project: idx.network_project(&name),
                name,
                driver: n.driver.unwrap_or_default(),
                scope: n.scope.unwrap_or_default(),
                in_use: container_count > 0,
                container_count,
            }
        })
        .collect())
}

/// Lists every container on the host (running + stopped) for the Runtime tab's
/// Containers sub-tab. Host-wide, não só rustploy: `managed`/`project`/`service`
/// são atribuição best-effort pelo label `rustploy.service_id` (exato, quando
/// presente). Não é cacheado — estado de container muda a cada start/stop.
pub async fn list_containers(state: AppState) -> RpResponse {
    use bollard::container::ListContainersOptions;
    let containers = match state
        .docker
        .inner
        .list_containers(Some(ListContainersOptions::<String> {
            all: true,
            ..Default::default()
        }))
        .await
    {
        Ok(c) => c,
        Err(e) => return RpResponse::err("RuntimeError", e.to_string()),
    };
    let idx = ServiceIndex::build(&state).await;
    let orphans = OrphanIndex::build(&state).await;
    let infos: Vec<RuntimeContainerInfo> = containers
        .into_iter()
        .map(|c| {
            let name = c
                .names
                .as_ref()
                .and_then(|n| n.first())
                .map(|n| n.trim_start_matches('/').to_string())
                .unwrap_or_default();
            let labels = c.labels.unwrap_or_default();
            let managed = labels
                .get("rustploy.managed")
                .map(|v| v == "true")
                .unwrap_or(false);
            let (project, service) = labels
                .get("rustploy.service_id")
                .and_then(|sid| idx.by_service_id.get(sid))
                .map(|(p, s)| (Some(p.clone()), Some(s.clone())))
                .unwrap_or((None, None));
            let removed_in_git = orphans.lookup(&labels);
            RuntimeContainerInfo {
                id: c.id.unwrap_or_default(),
                name,
                image: c.image.unwrap_or_default(),
                state: c.state.unwrap_or_default(),
                status: c.status.unwrap_or_default(),
                managed,
                project,
                service,
                removed_in_git,
            }
        })
        .collect();
    RpResponse::RuntimeContainers(infos)
}

/// Stops every rustploy-managed service, regardless of what the DB's status
/// column currently claims — reuses `service_stop::handle` (which does the
/// real Docker-level container lookup by label/name, not just
/// `live_container_id`) instead of only touching services already marked
/// `Running`/`Degraded`, so nothing is missed due to state drift. Scoped to
/// rustploy's own services; never touches unrelated containers on the host.
pub async fn stop_all_managed(state: AppState) -> RpResponse {
    let services = match crate::store::services::list_all(&state.db).await {
        Ok(s) => s,
        Err(e) => return RpResponse::err("DatabaseError", e.to_string()),
    };
    let mut count = 0u32;
    for svc in services {
        if matches!(svc.status, ServiceStatus::Stopped) {
            continue;
        }
        let resp = crate::features::deploy::stop::handle(state.deploy_ctx(), svc.id).await;
        if matches!(resp, RpResponse::Ok) {
            count += 1;
        }
    }
    RpResponse::StopAllResult { count }
}

/// `Command::VolumeList`: a tela **Volumes**. O inventário do motor (do cache) com o dono, o órfão,
/// o backup e **quem monta** cada volume (Application pelo spec, Compose pelo arquivo, marcando os
/// emprestados). Ver `docs/arquivo/plano-volumes-tela-e-emprestados.md`.
pub async fn list_volume_info(state: AppState) -> RpResponse {
    let volumes = match state
        .docker_cache
        .df
        .get_or_refresh(|| compute_df_inventory(&state))
        .await
    {
        Ok((_, volumes)) => volumes,
        Err(e) => return RpResponse::err("RuntimeError", e),
    };
    let idx = ServiceIndex::build(&state).await;
    let mut infos: Vec<crate::domain::VolumeInfo> = volumes
        .into_iter()
        .map(|volume| {
            let anonymous =
                volume.name.len() == 64 && volume.name.chars().all(|c| c.is_ascii_hexdigit());
            crate::domain::VolumeInfo {
                mounts: idx
                    .mounts_by_volume
                    .get(&volume.name)
                    .cloned()
                    .unwrap_or_default(),
                anonymous,
                name: volume.name,
                size_bytes: volume.size_bytes,
                in_use: volume.in_use,
                service_id: volume.service_id,
                service: volume.service,
                project: volume.project,
                orphan_of: volume.orphan_of,
                has_backup_policy: volume.has_backup_policy,
            }
        })
        .collect();
    infos.sort_by(|left, right| left.name.cmp(&right.name));
    RpResponse::Volumes(infos)
}

#[cfg(test)]
mod orphan_tests {
    use super::*;

    fn labels(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn orfao_e_reconhecido_pelo_id_e_pela_stack_compose() {
        let mut o = OrphanIndex::default();
        o.by_service_id.insert("svc_api".into(), "api".into());
        o.by_compose_project
            .insert("rp_ab12cd34_db".into(), "banco".into());
        assert_eq!(
            o.lookup(&labels(&[("rustploy.service_id", "svc_api")]))
                .as_deref(),
            Some("api")
        );
        assert_eq!(
            o.lookup(&labels(&[("com.docker.compose.project", "rp_ab12cd34_db")]))
                .as_deref(),
            Some("banco")
        );
        // o que não é órfão não ganha marca
        assert_eq!(
            o.lookup(&labels(&[("rustploy.service_id", "svc_vivo")])),
            None
        );
        assert_eq!(o.lookup(&labels(&[])), None);
    }
}
