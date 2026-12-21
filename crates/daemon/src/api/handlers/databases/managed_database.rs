//! `Command::ManagedDatabase{List,Create,Update,Delete}`: databases (com usuário
//! próprio) dentro de um servidor de banco compartilhado.

use crate::domain::{
    InfraResourceKind, ManagedDatabaseCreateReq, ManagedDatabaseUpdateReq, Service,
};
use crate::features::infra_resources;
use crate::protocol::Response as RpResponse;
use crate::{
    bootstrap::state::AppState,
    features::databases::env_switch,
    features::databases::{
        managed_view::to_view,
        shared_db::{self, Engine},
    },
    features::deploy::shared_net,
    store::{self, managed_database::Row},
};
use chrono::Utc;

async fn server(state: &AppState, id: &str) -> Result<(Service, Engine), RpResponse> {
    let svc = match store::services::get(&state.db, id).await {
        Ok(Some(s)) => s,
        Ok(None) => return Err(RpResponse::err("NotFound", "service not found")),
        Err(e) => return Err(RpResponse::err("DatabaseError", e.to_string())),
    };
    if svc.spec.shared.is_none() {
        return Err(RpResponse::err(
            "NotShared",
            "este serviço não é um servidor compartilhado",
        ));
    }
    let Some(engine) = Engine::from_kind(svc.spec.product.as_deref()) else {
        return Err(RpResponse::err(
            "Unsupported",
            "motor de banco não suportado",
        ));
    };
    Ok((svc, engine))
}

async fn views(state: &AppState, svc: &Service, engine: Engine) -> RpResponse {
    match store::managed_database::list(&state.db, &svc.id).await {
        Ok(rows) => match open_views(state, svc, engine, rows) {
            Ok(views) => RpResponse::ManagedDatabases(views),
            Err(e) => RpResponse::err("DatabaseError", e.to_string()),
        },
        Err(e) => RpResponse::err("DatabaseError", e.to_string()),
    }
}

/// As linhas viram visões (com a connection URL): a senha é aberta aqui, só em memória.
fn open_views(
    state: &AppState,
    svc: &Service,
    engine: Engine,
    rows: Vec<Row>,
) -> anyhow::Result<Vec<crate::domain::ManagedDatabase>> {
    rows.into_iter()
        .map(|r| {
            let r = store::managed_database::open(&state.secrets, r)?;
            Ok(to_view(svc, engine, &r))
        })
        .collect()
}

pub async fn list(state: AppState, server_service_id: String) -> RpResponse {
    match server(&state, &server_service_id).await {
        Ok((svc, engine)) => views(&state, &svc, engine).await,
        Err(r) => r,
    }
}

pub async fn create(state: AppState, req: ManagedDatabaseCreateReq) -> RpResponse {
    let svc = match store::services::get(&state.db, &req.server_service_id).await {
        Ok(Some(s)) if s.spec.shared.is_some() => s,
        Ok(_) => {
            return RpResponse::err("NotShared", "este serviço não é um servidor compartilhado");
        }
        Err(e) => return RpResponse::err("DatabaseError", e.to_string()),
    };
    let kind = match crate::domain::infra_kind(svc.spec.product.as_deref()) {
        Some((_, k)) if k != InfraResourceKind::Instance => k,
        _ => return RpResponse::err("Unsupported", "este item não tem recursos"),
    };
    let engine = Engine::from_kind(svc.spec.product.as_deref());
    let valid = match kind {
        InfraResourceKind::Bucket => infra_resources::validate_bucket(&req.name),
        _ => shared_db::validate_name(&req.name),
    };
    if let Err(e) = valid {
        return RpResponse::err("InvalidName", e.to_string());
    }
    match store::projects::get(&state.db, &req.project_id).await {
        Ok(Some(_)) => {}
        Ok(None) => return RpResponse::err("NotFound", "project not found"),
        Err(e) => return RpResponse::err("DatabaseError", e.to_string()),
    }
    let env_var = if req.env_var.trim().is_empty() {
        infra_resources::default_env_var(&svc)
            .unwrap_or("DATABASE_URL")
            .to_string()
    } else {
        req.env_var.trim().to_string()
    };
    if !env_var
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return RpResponse::err("InvalidName", "nome de env var inválido");
    }
    // Entregar no deploy e gravar na env são excludentes (a gravada ganharia).
    // Vhost e bucket só existem entregues no deploy.
    let deliver = req.deliver || kind != InfraResourceKind::Database;
    let skip_env = req.skip_env || deliver;
    let defined = if skip_env {
        Ok(false)
    } else {
        env_switch::is_defined(&state.db, &req.project_id, &env_var).await
    };
    match defined {
        Ok(true) if !req.overwrite_env => {
            return RpResponse::err(
                "EnvVarExists",
                format!(
                    "o projeto já tem a env var {env_var}; escolha outro nome ou confirme a sobrescrita"
                ),
            );
        }
        Ok(_) => {}
        Err(e) => return RpResponse::err("DatabaseError", e.to_string()),
    }
    if store::managed_database::list(&state.db, &svc.id)
        .await
        .is_ok_and(|l| l.iter().any(|r| r.name == req.name))
    {
        return RpResponse::err(
            "AlreadyExists",
            "já existe um database com esse nome neste servidor",
        );
    }
    let Some(cid) = shared_net::server_container(&state.docker.inner, &svc).await else {
        return RpResponse::err("NotRunning", "o servidor compartilhado não está no ar");
    };
    let password = match shared_db::generate_password() {
        Ok(p) => p,
        Err(e) => return RpResponse::err("Internal", e.to_string()),
    };

    // 1. Rede: o servidor entra na rede do projeto (antes de criar qualquer
    // coisa, para que um alias em conflito aborte sem efeito colateral).
    if req.project_id != svc.spec.project_id {
        if let Err(e) =
            shared_net::connect_to_project(&state.db, &state.docker, &svc, &cid, &req.project_id)
                .await
        {
            return RpResponse::err("NetworkError", e.to_string());
        }
        let _ = store::shared_access::grant(&state.db, &svc.id, &req.project_id).await;
    }

    // 2. O recurso na instância (espera o init da imagem, se for banco).
    if let Some(engine) = engine {
        if let Err(e) = shared_db::wait_ready(engine, &cid, 30).await {
            return RpResponse::err("NotReady", e.to_string());
        }
        let script = shared_db::create_script(
            engine,
            &req.name,
            &password,
            req.connection_limit,
            req.statement_timeout_ms,
        );
        if let Err(e) = shared_db::exec(engine, &cid, &script).await {
            return RpResponse::err("ProvisionError", e.to_string());
        }
    } else if let Err(e) = infra_resources::create(
        &state.db,
        &state.secrets,
        &state.docker,
        &svc,
        &cid,
        kind,
        &req.name,
        &password,
    )
    .await
    {
        return RpResponse::err("ProvisionError", e.to_string());
    }

    // 3. Registro + env var do projeto.
    // No estado a senha vai cifrada; a URL de conexão (abaixo) usa a em claro, só em memória.
    let sealed_password = match state.secrets.encrypt(&password) {
        Ok(v) => v,
        Err(e) => return RpResponse::err("Internal", e.to_string()),
    };
    let row = Row {
        id: String::new(),
        server_service_id: svc.id.clone(),
        project_id: req.project_id.clone(),
        name: req.name.clone(),
        password: sealed_password,
        env_var: env_var.clone(),
        deliver,
        connection_limit: req.connection_limit,
        statement_timeout_ms: req.statement_timeout_ms,
        created_at: Utc::now(),
    };
    let row = match store::managed_database::insert(&state.db, &row).await {
        Ok(r) => r,
        Err(e) => return RpResponse::err("DatabaseError", e.to_string()),
    };
    let Some(engine) = engine else {
        return super::infra::list(state).await;
    };
    let url = to_view(
        &svc,
        engine,
        &Row {
            password,
            ..row.clone()
        },
    )
    .connection_url;
    if !skip_env
        && let Err(e) = env_switch::switch(&state.db, &req.project_id, &env_var, &url).await
    {
        return RpResponse::err("DatabaseError", e.to_string());
    }
    views(&state, &svc, engine).await
}

fn valid_env_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Edita sem apagar dados: limites no servidor (só se mudaram), depois a env var (a nova recebe a
/// URL; a antiga sai só onde ainda tem esta URL), depois o registro.
pub async fn update(state: AppState, req: ManagedDatabaseUpdateReq) -> RpResponse {
    let row = match store::managed_database::get(&state.db, &req.id).await {
        Ok(Some(r)) => r,
        Ok(None) => return RpResponse::err("NotFound", "database not found"),
        Err(e) => return RpResponse::err("DatabaseError", e.to_string()),
    };
    let (svc, engine) = match server(&state, &row.server_service_id).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let env_var = match req.env_var.trim() {
        "" => row.env_var.clone(),
        v => v.to_string(),
    };
    if !valid_env_name(&env_var) {
        return RpResponse::err("InvalidName", "nome de env var inválido");
    }
    let rename = !req.skip_env && env_var != row.env_var;
    if rename {
        match env_switch::is_defined(&state.db, &row.project_id, &env_var).await {
            Ok(true) if !req.overwrite_env => {
                return RpResponse::err(
                    "EnvVarExists",
                    format!(
                        "o projeto já tem a env var {env_var}; escolha outro nome ou confirme a sobrescrita"
                    ),
                );
            }
            Ok(_) => {}
            Err(e) => return RpResponse::err("DatabaseError", e.to_string()),
        }
    }

    // 1. Limites no servidor, só se mudaram (editar só a env var não exige o servidor no ar).
    let limits_changed = req.connection_limit != row.connection_limit
        || req.statement_timeout_ms != row.statement_timeout_ms;
    if limits_changed
        && let Some(script) = shared_db::alter_script(
            engine,
            &row.name,
            req.connection_limit,
            req.statement_timeout_ms,
        )
    {
        let Some(cid) = shared_net::server_container(&state.docker.inner, &svc).await else {
            return RpResponse::err("NotRunning", "o servidor compartilhado não está no ar");
        };
        if let Err(e) = shared_db::exec(engine, &cid, &script).await {
            return RpResponse::err("ProvisionError", e.to_string());
        }
    }

    // 2. Env var: a nova recebe a URL; a antiga sai só onde ainda é esta URL.
    if rename {
        let opened = match store::managed_database::open(&state.secrets, row.clone()) {
            Ok(r) => r,
            Err(e) => return RpResponse::err("Internal", e.to_string()),
        };
        let url = to_view(&svc, engine, &opened).connection_url;
        if let Err(e) = env_switch::switch(&state.db, &row.project_id, &env_var, &url).await {
            return RpResponse::err("DatabaseError", e.to_string());
        }
        if let Err(e) =
            env_switch::remove_if_value(&state.db, &row.project_id, &row.env_var, &url).await
        {
            return RpResponse::err("DatabaseError", e.to_string());
        }
    }

    // 3. Registro.
    if let Err(e) = store::managed_database::update(
        &state.db,
        &row.id,
        &env_var,
        req.connection_limit,
        req.statement_timeout_ms,
    )
    .await
    {
        return RpResponse::err("DatabaseError", e.to_string());
    }
    views(&state, &svc, engine).await
}

/// Por que não dá para excluir o recurso agora, e as duas saídas.
fn stopped_message(server: &crate::domain::Service, resource: &str) -> String {
    format!(
        "\"{server}\" está parado e \"{resource}\" mora dentro dele: faça o deploy de \"{server}\" \
         para excluir só \"{resource}\", ou exclua \"{server}\" inteiro",
        server = server.spec.name,
    )
}

pub async fn delete(state: AppState, id: String) -> RpResponse {
    let row = match store::managed_database::get(&state.db, &id).await {
        Ok(Some(r)) => r,
        Ok(None) => return RpResponse::err("NotFound", "database not found"),
        Err(e) => return RpResponse::err("DatabaseError", e.to_string()),
    };
    if let Ok(Some(svc)) = store::services::get(&state.db, &row.server_service_id).await
        && let Err(e) = crate::features::infra::ensure_not_in_use(
            &state.db,
            Some(&state.secrets),
            &svc,
            &row.project_id,
        )
        .await
    {
        return RpResponse::err("InUse", e.to_string());
    }
    // Bucket: só o registro sai; o bucket e os objetos ficam no armazenamento.
    // Vhost: removido com o usuário (apaga filas e mensagens).
    if let Ok(Some(svc)) = store::services::get(&state.db, &row.server_service_id).await
        && let Some((_, kind)) = crate::domain::infra_kind(svc.spec.product.as_deref())
        && kind != InfraResourceKind::Database
    {
        if kind == InfraResourceKind::Vhost {
            let Some(cid) = shared_net::server_container(&state.docker.inner, &svc).await else {
                return RpResponse::err("NotRunning", stopped_message(&svc, &row.name));
            };
            let sh = format!(
                "rabbitmqctl -q delete_vhost {n} && rabbitmqctl -q delete_user {n}",
                n = row.name
            );
            if let Err(e) = shared_db::exec_sh(Engine::Postgres, &cid, &sh, "").await {
                return RpResponse::err("ProvisionError", e.to_string());
            }
        }
        if let Err(e) = store::managed_database::delete(&state.db, &id).await {
            return RpResponse::err("DatabaseError", e.to_string());
        }
        return super::infra::list(state).await;
    }
    let (svc, engine) = match server(&state, &row.server_service_id).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    // Parado, o banco não tem como ser apagado lá dentro; tirar só o registro deixaria os dados
    // órfãos no servidor. A mensagem diz as duas saídas.
    let Some(cid) = shared_net::server_container(&state.docker.inner, &svc).await else {
        return RpResponse::err("NotRunning", stopped_message(&svc, &row.name));
    };
    if let Err(e) = shared_db::exec(engine, &cid, &shared_db::drop_script(engine, &row.name)).await
    {
        return RpResponse::err("ProvisionError", e.to_string());
    }
    if let Err(e) = store::managed_database::delete(&state.db, &id).await {
        return RpResponse::err("DatabaseError", e.to_string());
    }
    views(&state, &svc, engine).await
}

pub async fn list_all(state: AppState) -> RpResponse {
    let servers = match store::services::list_all(&state.db).await {
        Ok(v) => v,
        Err(e) => return RpResponse::err("DatabaseError", e.to_string()),
    };
    let mut out = vec![];
    for svc in servers.iter().filter(|s| s.spec.shared.is_some()) {
        let Some(engine) = Engine::from_kind(svc.spec.product.as_deref()) else {
            continue;
        };
        if let Ok(rows) = store::managed_database::list(&state.db, &svc.id).await
            && let Ok(views) = open_views(&state, svc, engine, rows)
        {
            out.extend(views);
        }
    }
    RpResponse::ManagedDatabases(out)
}
