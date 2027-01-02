//! Ciclo de vida de um container: criar o staging, start, stop, rename, remover e alias de rede.

use crate::domain::ServiceSpec;
use anyhow::{Result, anyhow};
use bollard::{
    Docker,
    container::{
        Config, CreateContainerOptions, InspectContainerOptions, NetworkingConfig,
        RemoveContainerOptions, RenameContainerOptions, StartContainerOptions,
        StopContainerOptions,
    },
    errors::Error as BollardError,
    models::{
        EndpointSettings, HostConfig, Mount, MountTypeEnum, RestartPolicy, RestartPolicyNameEnum,
    },
};
use std::collections::HashMap;
use tracing::{debug, info, warn};

/// Dá ao container o alias `alias` na rede `network`, reconectando-o
/// (`disconnect` + `connect`): o Docker não altera aliases de um endpoint
/// existente. A reconexão **pede o mesmo IPv4** que o container tinha: com IP novo, toda
/// conexão que o app abriu no staging (RabbitMQ, banco, Redis…) ficava muda — o IP de origem
/// mudou — e só morria por timeout de heartbeat 2–3 min depois (visto no Chiquitos; reproduzido
/// com podman + RabbitMQ). E pede o **mesmo MAC**: o healthcheck acabou de gravar o par IP → MAC
/// no cache ARP do host; com MAC novo no mesmo IP, os SYNs do ingress iam para um endereço que já
/// não existe até o cache expirar (~40 s de domínio mudo a cada deploy, medido em produção). O
/// netavark só avisa a troca (`arp_notify`) a partir da 1.9; o Ubuntu 24.04 traz a 1.4. Para
/// reproduzir, fixe o MAC da bridge: quando ele muda (rede com poucos containers), o kernel limpa
/// o cache e esconde o defeito.
/// Se o engine recusar o MAC ou o IP fixo, reconecta sem ele (o deploy não pode falhar por isso)
/// — quem guardou o IP (ingress) deve relê-lo de qualquer forma. Não faz nada se o alias já estiver
/// lá (retomada de deploy pela recovery).
pub async fn attach_network_alias(
    docker: &Docker,
    container_id: &str,
    network: &str,
    alias: &str,
) -> Result<()> {
    use bollard::network::{ConnectNetworkOptions, DisconnectNetworkOptions};
    let info = docker
        .inspect_container(container_id, None::<InspectContainerOptions>)
        .await?;
    let ja_tem = info
        .network_settings
        .as_ref()
        .and_then(|n| n.networks.as_ref())
        .and_then(|n| n.get(network))
        .and_then(|e| e.aliases.as_ref())
        .is_some_and(|a| a.iter().any(|x| x == alias));
    if ja_tem {
        debug!(container_id = %container_id, alias = %alias, "alias já presente");
        return Ok(());
    }
    let endpoint = info
        .network_settings
        .as_ref()
        .and_then(|n| n.networks.as_ref())
        .and_then(|n| n.get(network));
    let ipv4 = endpoint
        .and_then(|e| e.ip_address.clone())
        .filter(|ip| !ip.is_empty());
    let mac = endpoint
        .and_then(|e| e.mac_address.clone())
        .filter(|mac| !mac.is_empty());
    docker
        .disconnect_network(
            network,
            DisconnectNetworkOptions {
                container: container_id.to_string(),
                force: true,
            },
        )
        .await
        .map_err(|e| anyhow!("falha ao desconectar {container_id} de {network}: {e}"))?;
    let mut attempts = vec![(ipv4.clone(), mac.clone()), (ipv4, None), (None, None)];
    attempts.dedup();
    let last = attempts.len() - 1;
    for (i, (ip, mac)) in attempts.into_iter().enumerate() {
        let options = ConnectNetworkOptions {
            container: container_id.to_string(),
            endpoint_config: endpoint_with_alias(alias, ip.clone(), mac.clone()),
        };
        match docker.connect_network(network, options).await {
            Ok(()) => break,
            Err(e) if i == last => {
                return Err(anyhow!(
                    "falha ao reconectar {container_id} a {network} com alias {alias}: {e}"
                ));
            }
            Err(e) => {
                warn!(container_id = %container_id, ?ip, ?mac, error = %e, "engine recusou manter o endereço; tentando com menos exigências");
            }
        }
    }
    info!(container_id = %container_id, network = %network, alias = %alias, "alias de rede atribuído");
    Ok(())
}

/// Endpoint de rede com o alias e, se houver, o IPv4 e o MAC fixos.
fn endpoint_with_alias(alias: &str, ipv4: Option<String>, mac: Option<String>) -> EndpointSettings {
    EndpointSettings {
        aliases: Some(vec![alias.to_string()]),
        ipam_config: ipv4.map(|ip| bollard::models::EndpointIpamConfig {
            ipv4_address: Some(ip),
            ..Default::default()
        }),
        mac_address: mac,
        ..Default::default()
    }
}

/// O `CMD` do container: o programa e os argumentos do spec, cada um como uma parte. `None` = o da imagem.
fn container_command(run_command: Option<&str>, run_args: &[String]) -> Option<Vec<String>> {
    let parts: Vec<String> = run_command
        .filter(|command| !command.trim().is_empty())
        .map(str::to_string)
        .into_iter()
        .chain(run_args.iter().cloned())
        .collect();
    (!parts.is_empty()).then_some(parts)
}

/// Cria o container de staging de uma réplica já na rede do projeto
/// (`network_mode` e `NetworkingConfig`, como o `docker run --network`), com
/// labels, env, volumes e limites do spec.
#[allow(clippy::too_many_arguments)]
pub async fn create_staging(
    docker: &Docker,
    spec: &ServiceSpec,
    image: &str,
    service_id: &str,
    deployment_id: &str,
    network_id: &str,
    resolved_env: &[(String, String)],
    container_name: &str,
    replica: u32,
) -> Result<String> {
    let name = container_name;
    info!(
        name = %name,
        image = %image,
        network = %network_id,
        service_id = %service_id,
        port = spec.port,
        volumes = spec.volumes.len(),
        "criando container"
    );

    let env: Vec<String> = resolved_env
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect();

    debug!(
        name = %name,
        env_keys = ?resolved_env
            .iter()
            .map(
                |(k, _)| k.as_str()
            )
            .collect::<Vec<_>>(),
        "env vars configuradas"
    );

    let mounts: Vec<Mount> = spec
        .volumes
        .iter()
        .map(|v| {
            debug!(
                host = %v.host_path,
                container = %v.container_path,
                ro = v.read_only,
                "montando volume"
            );
            Mount {
                target: Some(v.container_path.clone()),
                source: Some(v.host_path.clone()),
                // Caminho absoluto = pasta do servidor (bind); nome = volume nomeado do motor. Era
                // sempre bind, e um nome quebrava o deploy nos dois motores ("must be absolute" no
                // Docker; pasta relativa ao serviço de API no Podman).
                typ: Some(if crate::domain::is_named_volume(&v.host_path) {
                    MountTypeEnum::VOLUME
                } else {
                    MountTypeEnum::BIND
                }),
                read_only: Some(v.read_only),
                ..Default::default()
            }
        })
        .collect();

    // Volume nomeado: criado antes, com a etiqueta do serviço dono (o motor criaria sozinho, mas sem
    // etiqueta, e a lista de volumes não saberia de quem é). Já existir não é erro: fica como está.
    for volume in spec
        .volumes
        .iter()
        .filter(|v| crate::domain::is_named_volume(&v.host_path))
    {
        let mut volume_labels = HashMap::new();
        volume_labels.insert(
            crate::features::service_data::parts::SERVICE_LABEL.to_string(),
            service_id.to_string(),
        );
        if let Err(e) = docker
            .create_volume(bollard::volume::CreateVolumeOptions {
                name: volume.host_path.clone(),
                labels: volume_labels,
                ..Default::default()
            })
            .await
        {
            warn!(volume = %volume.host_path, error = %e, "não criei o volume nomeado; o motor cria ao montar");
        }
    }

    let mut labels = HashMap::new();
    labels.insert("rustploy.managed".to_string(), "true".to_string());

    labels.insert("rustploy.service_id".to_string(), service_id.to_string());

    labels.insert(
        "rustploy.deployment_id".to_string(),
        deployment_id.to_string(),
    );

    labels.insert("rustploy.replica".to_string(), replica.to_string());

    let mem_limit = if spec.resources.mem_limit_bytes > 0 {
        Some(spec.resources.mem_limit_bytes as i64)
    } else {
        None
    };
    let cpu_shares = if spec.resources.cpu_shares > 0 {
        Some(spec.resources.cpu_shares as i64)
    } else {
        None
    };

    debug!(
        name = %name,
        mem_limit = ?mem_limit,
        cpu_shares = ?cpu_shares,
        "limites de recurso"
    );

    let host_config = HostConfig {
        // network_mode substitui a bridge padrão pela rede user-defined do projeto.
        // Equivalente a `docker run --network <rede>`: o Docker configura o DNS
        // embebido (127.0.0.11) imediatamente, sem depender de network connect.
        network_mode: Some(network_id.to_string()),
        mounts: Some(mounts),
        memory: mem_limit,
        cpu_shares,
        restart_policy: Some(RestartPolicy {
            name: Some(RestartPolicyNameEnum::NO),
            maximum_retry_count: None,
        }),
        ..Default::default()
    };

    let cmd = container_command(spec.run_command.as_deref(), &spec.run_args);

    // Replica o comportamento de `docker run --network <rede>`:
    // a CLI envia TANTO network_mode no HostConfig COMO o endpoint em NetworkingConfig.
    // Sem NetworkingConfig, o Docker pode não configurar o DNS embebido (127.0.0.11)
    // correctamente mesmo com network_mode definido.
    let mut endpoints = HashMap::new();
    endpoints.insert(network_id.to_string(), EndpointSettings::default());

    let config = Config {
        image: Some(image.to_string()),
        env: Some(env),
        labels: Some(labels),
        host_config: Some(host_config),
        cmd,
        exposed_ports: Some({
            let mut m = HashMap::new();
            m.insert(format!("{}/tcp", spec.port), HashMap::new());
            m
        }),
        networking_config: Some(NetworkingConfig {
            endpoints_config: endpoints,
        }),
        ..Default::default()
    };

    let opts = CreateContainerOptions {
        name,
        platform: None,
    };
    let response = docker.create_container(Some(opts), config).await?;
    info!(
        name = %name,
        container_id = %response.id,
        "container criado com sucesso"
    );
    if !response.warnings.is_empty() {
        warn!(
            name = %name,
            warnings = ?response.warnings,
            "Docker retornou warnings"
        );
    }
    Ok(response.id)
}

pub async fn start(docker: &Docker, container_id: &str) -> Result<()> {
    info!(
        container_id = %format!(
            "...{}",
            &container_id[..container_id.len().min(10)]
        ),
        "iniciando container"
    );

    docker
        .start_container(container_id, None::<StartContainerOptions<String>>)
        .await?;

    info!(
        container_id = %format!(
            "...{}",
            &container_id[..container_id.len().min(10)]
        ),
        "container em execução"
    );
    Ok(())
}

/// Retorna `true` se o erro do bollard for um 404 (container inexistente).
///
/// Um `container_id`/nome desatualizado no DB (ex.: após uma promoção que
/// removeu o container antigo mas não persistiu o novo id a tempo) não deve
/// ser tratado como falha ao parar/remover — o estado desejado já é
/// satisfeito.
pub(super) fn is_not_found(e: &BollardError) -> bool {
    matches!(
        e,
        BollardError::DockerResponseServerError {
            status_code: 404,
            ..
        }
    )
}

pub async fn stop_graceful(docker: &Docker, container_id: &str, timeout: i64) -> Result<()> {
    info!(
        container_id = %format!(
            "...{}",
            &container_id[..container_id.len().min(10)]
        ),
        timeout = timeout,
        "parando container"
    );

    let opts = StopContainerOptions { t: timeout };
    if let Err(e) = docker.stop_container(container_id, Some(opts)).await {
        if is_not_found(&e) {
            warn!(
                container_id = %format!(
                    "...{}",
                    &container_id[..container_id.len().min(10)]
                ),
                "container já não existe, ignorando"
            );
            return Ok(());
        }
        return Err(e.into());
    }

    info!(
        container_id = %format!(
            "...{}",
            &container_id[..container_id.len().min(10)]
        ),
        "container parado"
    );

    Ok(())
}

pub async fn rename(docker: &Docker, container_id: &str, new_name: &str) -> Result<()> {
    info!(
        container_id = %format!(
            "...{}",
            &container_id[..container_id.len().min(10)]
        ),
        new_name = %new_name, "renomeando container"
    );

    let opts = RenameContainerOptions {
        name: new_name.to_string(),
    };

    docker.rename_container(container_id, opts).await?;
    info!(
        container_id = %format!(
            "...{}",
            &container_id[..container_id.len().min(10)]
        ),
        new_name = %new_name, "renomeado"
    );
    Ok(())
}

pub async fn remove(docker: &Docker, container_id: &str) -> Result<()> {
    info!(
        container_id = %format!(
            "...{}",
            &container_id[..container_id.len().min(10)]
        ),
        "removendo container"
    );

    let opts = RemoveContainerOptions {
        force: true,
        v: true,
        ..Default::default()
    };
    if let Err(e) = docker.remove_container(container_id, Some(opts)).await {
        if is_not_found(&e) {
            warn!(
                container_id = %format!(
                    "...{}",
                    &container_id[..container_id.len().min(10)]
                ),
                "container já não existe, ignorando"
            );
            return Ok(());
        }
        return Err(e.into());
    }
    info!(
    container_id = %format!(
        "...{}",
        &container_id[..container_id.len().min(10)]),
        "removido"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comando_leva_os_argumentos_separados_e_vazio_e_o_da_imagem() {
        let args = ["--log=debug".to_string()];
        assert_eq!(
            container_command(Some("/app/worker"), &args),
            Some(vec!["/app/worker".to_string(), "--log=debug".to_string()])
        );
        assert_eq!(container_command(None, &args), Some(args.to_vec()));
        assert_eq!(container_command(None, &[]), None);
        assert_eq!(container_command(Some(""), &[]), None);
    }

    #[test]
    fn endpoint_leva_o_alias_o_ip_e_o_mac_fixos_quando_ha() {
        let e = endpoint_with_alias(
            "rp_api",
            Some("10.89.2.8".into()),
            Some("02:00:00:00:00:01".into()),
        );
        assert_eq!(e.mac_address.as_deref(), Some("02:00:00:00:00:01"));
        assert_eq!(e.aliases, Some(vec!["rp_api".to_string()]));
        assert_eq!(
            e.ipam_config.and_then(|i| i.ipv4_address).as_deref(),
            Some("10.89.2.8")
        );
        let solto = endpoint_with_alias("rp_api", None, None);
        assert!(solto.ipam_config.is_none());
        assert!(solto.mac_address.is_none());
    }

    /// Contra um engine de verdade (Docker ou Podman): o alias entra e o **IP e o MAC não mudam**.
    /// `cargo test -p rustploy alias_mantem_o_ip_e_o_mac -- --ignored --nocapture`
    /// (imagem local qualquer em `RP_TEST_IMAGE`, padrão `redis:alpine`).
    #[tokio::test]
    #[ignore = "precisa de um engine Docker/Podman rodando"]
    async fn alias_mantem_o_ip_e_o_mac() {
        use bollard::network::CreateNetworkOptions;
        let docker = Docker::connect_with_local_defaults().expect("engine");
        let image = std::env::var("RP_TEST_IMAGE").unwrap_or_else(|_| "redis:alpine".into());
        let pid = std::process::id();
        let (net, name) = (
            format!("rp_teste_ip_net_{pid}"),
            format!("rp_teste_ip_{pid}"),
        );
        docker
            .create_network(CreateNetworkOptions {
                name: net.clone(),
                ..Default::default()
            })
            .await
            .expect("rede");
        // O 2º container mantém a rede (e o netns rootless) de pé quando o 1º desconecta;
        // sem ele, o Podman rootless tenta matar o processo do netns e leva "permission denied".
        let companheiro = format!("{name}_c");
        // `RP_TEST_SEM_COMPANHEIRO=1`: só o container testado na rede (o caso do deploy real).
        let sem_companheiro = std::env::var("RP_TEST_SEM_COMPANHEIRO").is_ok();
        let ativos: Vec<&String> = if sem_companheiro {
            vec![&name]
        } else {
            vec![&name, &companheiro]
        };
        for n in ativos {
            docker
                .create_container(
                    Some(CreateContainerOptions {
                        name: n.clone(),
                        platform: None,
                    }),
                    Config {
                        image: Some(image.clone()),
                        host_config: Some(HostConfig {
                            network_mode: Some(net.clone()),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                )
                .await
                .expect("container");
            docker
                .start_container(n, None::<StartContainerOptions<String>>)
                .await
                .expect("start");
        }

        let endereco_de = |docker: Docker, name: String, net: String| async move {
            let i = docker
                .inspect_container(&name, None::<InspectContainerOptions>)
                .await
                .unwrap();
            let ep = i.network_settings.unwrap().networks.unwrap()[&net].clone();
            (
                (
                    ep.ip_address.unwrap_or_default(),
                    ep.mac_address.unwrap_or_default(),
                ),
                ep.aliases.unwrap_or_default(),
            )
        };
        let (antes, _) = endereco_de(docker.clone(), name.clone(), net.clone()).await;
        let r = attach_network_alias(&docker, &name, &net, "rp_teste_alias").await;
        let (depois, aliases) = endereco_de(docker.clone(), name.clone(), net.clone()).await;

        for n in [&name, &companheiro] {
            let _ = docker
                .remove_container(
                    n,
                    Some(RemoveContainerOptions {
                        force: true,
                        ..Default::default()
                    }),
                )
                .await;
        }
        let _ = docker.remove_network(&net).await;

        r.expect("attach_network_alias");
        assert!(!antes.0.is_empty() && !antes.1.is_empty(), "{antes:?}");
        assert_eq!(antes, depois, "o IP ou o MAC mudou na reconexão");
        assert!(aliases.iter().any(|a| a == "rp_teste_alias"), "{aliases:?}");
    }
}
