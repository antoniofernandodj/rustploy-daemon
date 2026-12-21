//! Montagem do `rustployd`: config e diretórios, banco, Docker, ingress, `AppState`, recuperação
//! de boot, tarefas de fundo e listeners.

pub mod state;

mod config;
mod listeners;
mod workers;

use crate::api;
use crate::bootstrap::state::AppState;
use crate::engine;
use crate::features::ingress::{IngressController, TlsManager};
use crate::features::{deploy, jobs, registry};
use crate::platform::config::RustployConfig;
use crate::platform::{event_bus::EventBus, secrets, shutdown};
use crate::protocol::Event;
use crate::store;
use anyhow::Result;
use std::{path::PathBuf, sync::Arc};
use tracing::{error, info, warn};

/// Sobe o daemon inteiro e segura o processo até o SIGTERM/SIGINT.
pub async fn run() -> Result<()> {
    let config = RustployConfig::global();

    // `rustployd access-key`: imprime o token de conexão (endereço + token) e sai,
    // sem subir nada. Ver api::agent e docs/arquivo/plano-chave-de-acesso-e-mcp.md.
    if std::env::args().nth(1).as_deref() == Some("access-key") {
        api::agent::print_access_key_and_exit(config);
    }

    config::init_logging(&config.daemon.log_level);

    // rustls pulls in both `ring` and `aws-lc-rs` providers transitively, so it
    // cannot pick a process-level CryptoProvider on its own and panics on the
    // first TLS use (ACME). Install one explicitly before any TLS work.
    rustls::crypto::ring::default_provider()
        .install_default()
        .expect("failed to install rustls ring CryptoProvider");

    info!(version = env!("CARGO_PKG_VERSION"), "rustployd starting");
    info!(
        "executando versão {} ({})",
        env!("CARGO_PKG_VERSION"),
        env!("RUSTPLOY_GIT_SHA")
    );

    // Database — resolve path with fallback
    let db_path = config::resolve_data_path(&config.daemon.db_path);
    let db = Arc::new(store::connect(&db_path).await?);
    info!("database connected");

    // Directório de backups de env vars: config ou <db_path>/env_backups/
    let backup_dir = config
        .env_backup
        .dir
        .as_deref()
        .map(PathBuf::from)
        .unwrap_or_else(|| db_path.join("env_backups"));

    // Docker
    let docker = Arc::new(engine::DockerClient::connect(&config.docker.socket_path)?);
    if let Err(e) = docker.ping().await {
        error!(error = %e, "docker engine unreachable");
        std::process::exit(1);
    }
    info!("docker engine connected");

    let bus = Arc::new(EventBus::new());
    let ingress = Arc::new(IngressController::new());

    let age_key = config::resolve_age_key_path(&config.secrets);
    let secrets = Arc::new(secrets::SecretsManager::open(
        &age_key,
        db.clone(),
        &config.secrets,
        RustployConfig::global_path(),
    )?);
    info!(public_key = %secrets.public_key(), "identidade age dos segredos");
    // O que a migração SQL → YAML deixou em claro (token de webhook, client_secret) é cifrado
    // aqui, sem mudar o valor. Sem isso o sync com o git recusa ligar (`PlaintextFound`). Falhar
    // não impede o boot: o daemon funciona com o legado em claro, só o sync segue bloqueado.
    match store::infra::seal::seal_plaintext(db.infra(), &secrets) {
        Ok(0) => {}
        Ok(n) => info!(
            valores = n,
            "infra: valores em claro do legado cifrados no lugar"
        ),
        Err(e) => warn!(error = %e, "infra: não consegui cifrar os valores em claro do legado"),
    }
    // Os tokens de login dos providers Git ficam no SQLite (fora do YAML e do InfraAudit); em claro,
    // `usable_token` os recusa e o sync com o git falha com "valor não está no formato ENC[age:…]".
    match store::infra::seal::seal_provider_tokens(&db, &secrets).await {
        Ok(0) => {}
        Ok(n) => info!(
            valores = n,
            "git: tokens de login em claro do legado cifrados no lugar"
        ),
        Err(e) => warn!(error = %e, "git: não consegui cifrar os tokens de login do legado"),
    }
    if config
        .secrets
        .recovery_recipient
        .as_deref()
        .is_none_or(|s| s.trim().is_empty())
    {
        warn!(
            "[secrets] recovery_recipient não está configurada: perder a age_identity deste servidor \
             torna todos os segredos ilegíveis. Gere um par com `age-keygen`, guarde a privada fora \
             do servidor e ponha a chave pública (age1…) em recovery_recipient."
        );
    }

    // TLS / ACME — email do banco tem precedência sobre o config
    let acme_config = {
        let mut acme = config.ingress.acme.clone();
        if let Ok(Some(email)) =
            store::daemon_settings::get(&db, store::daemon_settings::KEY_ACME_EMAIL).await
            && !email.trim().is_empty()
        {
            info!(email = %email, "ACME: usando email do banco de dados");
            acme.email = Some(email);
            acme.enabled = true;
        }
        acme
    };
    let certs_dir = config::resolve_data_path(&config.daemon.db_path).join("certs");
    let tls = Arc::new(
        TlsManager::new(certs_dir, acme_config.clone()).expect("failed to initialize TLS manager"),
    );
    // Portas TCP com HTTPS (`TcpPortRoute.tls`): cliente sem nome cai no certificado da API.
    tls.set_port_fallback_domain(config.api.domain.clone());
    ingress.set_tls(tls.clone());

    // Token interno usado pelo deploy executor pra puxar imagens do próprio
    // registry embutido, sem ação manual do usuário (Fase 3 do plano do
    // registry). Regenerado a cada boot (ver db/registry_tokens.rs) — não
    // pode ser fatal: um erro aqui não deve derrubar o boot do daemon inteiro.
    let registry_internal_token = if config.registry.enabled {
        match registry::internal_token::ensure(&db).await {
            Ok(t) => Some(t),
            Err(e) => {
                tracing::warn!(error = %e, "registry: falha ao gerar token interno, pull de imagens do registry embutido vai falhar até o próximo restart");
                None
            }
        }
    } else {
        None
    };

    // Grava o nome da stack Compose dos serviços que ainda não têm, com o que já
    // está no Docker (nada muda de nome). Antes da recovery, que já lê o gravado.
    match engine::containers::list_compose_projects(&docker.inner).await {
        Ok(live) => {
            if let Err(e) = store::services::backfill_compose_projects(&db, &live).await {
                error!(error = %e, "falha ao gravar o nome das stacks Compose");
            }
        }
        Err(e) => {
            warn!(error = %e, "não listei as stacks Compose; nomes seguem pela fórmula legada")
        }
    }

    // Recovery — devolve os deploys que estavam na fila (Pending) para
    // re-enfileirar depois que o AppState/DeployQueue existir.
    let deploys_to_requeue = deploy::recovery::recover(
        db.clone(),
        docker.clone(),
        ingress.clone(),
        bus.clone(),
        secrets.clone(),
        tls.clone(),
        db_path.clone(),
        config.deploy.drain_secs,
        registry_internal_token.clone(),
    )
    .await;
    // Rotas próprias (domínio → caminhos/redirect/senha) depois das dos serviços: o recover já
    // registrou os IPs de quem está no ar.
    crate::features::ingress::routes::sync(&db, &secrets, &ingress, &tls);

    // Log de runtime persistido (`[logs]`): antes dos laços que o alimentam. Pastas de serviços que
    // não existem mais (apagados com o daemon fora do ar) são limpas aqui.
    if let Some(log_store) = crate::platform::log_store::init(db_path.join("logs"), &config.logs) {
        info!(
            retention_days = config.logs.retention_days,
            max_bytes_per_service = config.logs.max_bytes_per_service,
            "log de runtime persistido ligado"
        );
        if let Ok(all) = store::services::list_all(&db).await {
            log_store.retain_services(all.into_iter().map(|s| s.id).collect());
        }
    }

    workers::spawn_standalone(config, &db, &docker, &bus, &backup_dir);

    bus.publish(Event::DaemonReady {
        version: env!("CARGO_PKG_VERSION").to_string(),
    });

    let registry_storage = listeners::prepare_registry_storage(config, &db_path);
    if registry_storage.is_some() {
        listeners::publish_registry_route(config, &db, &ingress, &tls).await;
    }

    let state = AppState::new(
        db,
        docker,
        ingress.clone(),
        bus,
        secrets,
        tls.clone(),
        db_path,
        backup_dir,
        config.deploy.drain_secs,
        config.api.clone(),
        &config.update,
        registry_storage.clone(),
        registry_internal_token.clone(),
    );

    // Um deploy que termina cria ou troca containers, imagens e volumes: o inventário do Docker
    // (cache de 5 min) deixa de valer. Sem isto, um volume novo demorava minutos para aparecer.
    {
        let mut events = state.bus.subscribe();
        let docker_cache = state.docker_cache.clone();
        tokio::spawn(async move {
            loop {
                match events.recv().await {
                    Ok(crate::protocol::Event::DeployStateChanged { state, .. })
                        if state.is_terminal() =>
                    {
                        docker_cache.df.invalidate().await;
                    }
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        docker_cache.df.invalidate().await;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
    }

    // Execuções de job que ficaram sem fim num restart (rodando, ou esperando a
    // vez numa fila que só existia em memória): viram "interrompidas". Antes do
    // agendador, que só dispara um job sem execução em andamento.
    match jobs::recover_interrupted(&state.db).await {
        Ok(0) => {}
        Ok(n) => info!(
            n,
            "execuções de job interrompidas pelo restart foram fechadas"
        ),
        Err(e) => warn!(error = %e, "falha ao fechar execuções de job interrompidas"),
    }

    // A pausa e as dependências de lote voltam antes dos deploys (e do worker).
    if let Err(e) =
        deploy::queue_state::restore(&state.db, &state.deploy_queue, &deploys_to_requeue).await
    {
        warn!(error = %e, "não restaurei a pausa/dependências da fila de deploys");
    }

    // Re-enfileira os deploys que estavam na fila antes do restart (na ordem de criação
    // devolvida pelo recovery); o worker é spawnado em `workers::spawn_stateful`.
    for dep_id in deploys_to_requeue {
        state.deploy_queue.enqueue(dep_id);
    }

    // Migração deixada "Running" por um daemon que caiu: não retoma, vira Failed.
    if let Ok(n) = store::migration::fail_orphans(&state.db).await
        && n > 0
    {
        tracing::warn!(
            n,
            "migrações interrompidas pelo restart marcadas como Failed"
        );
    }

    workers::spawn_stateful(&state, registry_storage.clone(), &tls);
    // Religa, na ordem das dependências, o que estava no ar antes do reboot (e não foi parado à
    // mão). Depois do worker da fila de deploys: serviço sem container passa por ela.
    deploy::autostart::spawn_boot(state.deploy_ctx());
    // Servidor limpo que acabou de restaurar o estado do git: sobe o restaurado do mesmo jeito.
    {
        let ctx = state.deploy_ctx();
        state
            .state_git
            .set_after_restore(move || deploy::autostart::spawn_boot(ctx.clone()));
    }
    listeners::spawn(config, &state, &ingress, &tls, registry_storage);

    // Todo listener do daemon roda em `tokio::spawn`: a `main` fica aqui até o sinal de parada.
    let mut signals = shutdown::StopSignals::listen()?;
    let received = signals.recv().await;
    info!(signal = received, "encerrando");
    tokio::select! {
        () = stop(&state) => info!("rustployd encerrado"),
        _ = signals.recv() => warn!("segundo sinal: saindo sem esperar"),
    }
    // `exit` e não `return`: derrubar o runtime esperaria as tarefas bloqueantes em andamento.
    std::process::exit(0)
}

/// Para de aceitar trabalho, espera os pedidos em andamento e descarrega o que está em buffer.
async fn stop(state: &AppState) {
    // Só em memória (a pausa do usuário não muda): o worker não puxa o próximo.
    state.deploy_queue.set_paused(true);
    // O deploy em andamento é interrompido aqui e fica no estado em que está; o `recovery` do
    // próximo boot decide o que fazer com ele.
    if let Ok(active) = state.active_deploys.lock() {
        active.values().for_each(|task| task.abort());
    }
    let shutdown = shutdown::global();
    shutdown.trigger();
    if !shutdown.drain(shutdown::DRAIN_TIMEOUT).await {
        warn!("prazo de encerramento esgotado com conexões ainda abertas");
    }
    if let Some(log_store) = crate::platform::log_store::global() {
        let _ = tokio::task::spawn_blocking(move || log_store.flush()).await;
    }
}
