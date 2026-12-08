//! Seção **Infra**. Um item é um servidor compartilhado marcado com `shared.infra`; nada muda de
//! lugar no estado (`docs/plano-infra-gerenciada.md` §0).

use crate::domain::{
    InfraAdoptPlan, InfraDeliveredEnv, InfraItem, InfraResource, InfraResourceKind, Service,
    infra_kind,
};
use crate::platform::connection::{self, ConnTarget};
use crate::platform::secrets::SecretsManager;
use crate::store::{self, Db};
use anyhow::{Result, anyhow, bail};

pub fn is_item(svc: &Service) -> bool {
    svc.spec.shared.as_ref().is_some_and(|s| s.infra)
}

/// Serviços no ar do projeto `project_id`, fora o próprio item.
fn running_in(all: &[Service], project_id: &str, item_id: &str) -> Vec<String> {
    all.iter()
        .filter(|s| s.spec.project_id == project_id && s.id != item_id)
        .filter(|s| crate::features::service_data::is_running(&s.status))
        .map(|s| s.spec.name.clone())
        .collect()
}

/// Recusa excluir o que `project_id` usa do item enquanto houver serviço dele no ar. Só vale para
/// itens da Infra; os demais compartilhamentos se comportam como antes.
pub async fn ensure_not_in_use(db: &Db, item: &Service, project_id: &str) -> Result<()> {
    if !is_item(item) {
        return Ok(());
    }
    let names = running_in(&store::services::list_all(db).await?, project_id, &item.id);
    if !names.is_empty() {
        bail!(
            "há serviço no ar usando \"{}\": {}. Pare antes de excluir",
            item.spec.name,
            names.join(", ")
        );
    }
    Ok(())
}

/// O mesmo para o item inteiro: nenhum projeto com acesso pode ter serviço no ar.
pub async fn ensure_item_unused(db: &Db, item: &Service) -> Result<()> {
    if !is_item(item) {
        return Ok(());
    }
    for (server, project_id) in store::shared_access::all(db).await? {
        if server == item.id {
            ensure_not_in_use(db, item, &project_id).await?;
        }
    }
    Ok(())
}

pub async fn list(db: &Db) -> Result<Vec<InfraItem>> {
    let access = store::shared_access::all(db).await?;
    let mut out = Vec::new();
    let all = store::services::list_all(db).await?;
    for svc in &all {
        if !is_item(svc) {
            continue;
        }
        let Some((category, resource_kind)) = infra_kind(svc.spec.product.as_deref()) else {
            continue;
        };
        let resources = store::managed_database::list(db, &svc.id)
            .await?
            .into_iter()
            .map(|r| InfraResource {
                id: r.id,
                name: r.name,
                project_id: r.project_id,
                env_var: r.env_var,
                deliver: r.deliver,
            })
            .collect();
        out.push(InfraItem {
            service_id: svc.id.clone(),
            project_id: svc.spec.project_id.clone(),
            name: svc.spec.name.clone(),
            product: svc.spec.product.clone().unwrap_or_default(),
            category,
            resource_kind,
            status: svc.status.to_string(),
            running_by_project: access
                .iter()
                .filter(|(server, _)| *server == svc.id)
                .map(|(_, p)| (p.clone(), running_in(&all, p, &svc.id)))
                .filter(|(_, names)| !names.is_empty())
                .collect(),
            resources,
            project_ids: access
                .iter()
                .filter(|(server, _)| *server == svc.id)
                .map(|(_, p)| p.clone())
                .collect(),
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

pub async fn adopt_plan(db: &Db, service_id: &str) -> Result<InfraAdoptPlan> {
    let svc = store::services::get(db, service_id)
        .await?
        .ok_or_else(|| anyhow!("serviço não encontrado"))?;
    let mut blockers = Vec::new();
    if infra_kind(svc.spec.product.as_deref()).is_none() {
        blockers.push("o produto não é um banco, broker ou armazenamento conhecido".into());
    }
    if !matches!(svc.spec.source, crate::domain::ServiceSource::Compose(_)) {
        blockers.push("o item de infra precisa ser um serviço Compose".into());
    }
    if is_item(&svc) {
        blockers.push("já está na Infra".into());
    }
    let mut changes = vec![format!("\"{}\" passa a aparecer em Infra", svc.spec.name)];
    if host_only(db, &svc.spec.project_id, service_id) {
        changes.push("o projeto que o hospeda deixa de aparecer na lista de projetos".into());
    }
    let mut unchanged = vec![
        format!("id: {}", svc.id),
        format!("stack e volumes: {}", svc.compose_project_name()),
        format!(
            "alias na rede: {}",
            crate::features::deploy::shared_net::alias_of(&svc)
        ),
        "container: não é recriado nem reiniciado".into(),
        "variáveis dos projetos: não mudam".into(),
    ];
    if let Some(port) = svc.spec.host_port {
        unchanged.push(format!("porta no host: {port}"));
    }
    for r in store::managed_database::list(db, service_id).await? {
        unchanged.push(format!(
            "recurso {} (mesma senha e env {})",
            r.name, r.env_var
        ));
    }
    Ok(InfraAdoptPlan {
        service_id: svc.id,
        changes,
        unchanged,
        blockers,
    })
}

/// O projeto não tem nada além de itens de infra e do serviço em adoção?
fn host_only(db: &Db, project_id: &str, adopting: &str) -> bool {
    db.infra()
        .snapshot()
        .projects
        .iter()
        .find(|p| p.id == project_id)
        .is_some_and(|p| {
            p.jobs.is_empty()
                && p.services
                    .iter()
                    .all(|s| s.id == adopting || s.spec.shared.as_ref().is_some_and(|c| c.infra))
        })
}

/// Liga a marca. Não toca em container, stack, rede, volume, env nem secret.
pub async fn adopt(db: &Db, service_id: &str) -> Result<()> {
    let plan = adopt_plan(db, service_id).await?;
    if !plan.blockers.is_empty() {
        bail!("{}", plan.blockers.join("; "));
    }
    let svc = store::services::get(db, service_id)
        .await?
        .ok_or_else(|| anyhow!("serviço não encontrado"))?;
    let hide = host_only(db, &svc.spec.project_id, service_id);
    mark(db, service_id, true, hide)
}

/// Desfaz a adoção: o item volta a ser um serviço (compartilhado) do projeto.
pub async fn release(db: &Db, service_id: &str) -> Result<()> {
    mark(db, service_id, false, false)
}

pub fn mark(db: &Db, service_id: &str, infra: bool, hide_host: bool) -> Result<()> {
    db.infra().update(|st| {
        let Some(project) = st
            .projects
            .iter_mut()
            .find(|p| p.services.iter().any(|s| s.id == service_id))
        else {
            bail!("serviço não encontrado");
        };
        if let Some(s) = project.services.iter_mut().find(|s| s.id == service_id) {
            let mut shared = s.spec.shared.clone().unwrap_or_default();
            shared.infra = infra;
            s.spec.shared = Some(shared);
        }
        project.infra_host = hide_host;
        Ok(())
    })
}

/// As variáveis que a Infra entrega a um projeto: `(nome, valor, origem)`.
pub async fn delivered(
    db: &Db,
    secrets: Option<&SecretsManager>,
    project_id: &str,
) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let services = store::services::list_all(db).await.unwrap_or_default();
    let state = db.infra().snapshot();
    let Some(project) = state.projects.iter().find(|p| p.id == project_id) else {
        return out;
    };
    for m in project.managed_databases.iter().filter(|m| m.deliver) {
        let Some(svc) = services.iter().find(|s| s.id == m.server_service_id) else {
            continue;
        };
        let source = format!("{} › {}", svc.spec.name, m.name);
        let Some(secrets) = secrets else {
            out.push((m.env_var.clone(), String::new(), source));
            continue;
        };
        match crate::features::infra_resources::env_of(db, secrets, svc, project_id, m).await {
            Ok(vars) => out.extend(vars.into_iter().map(|(k, v)| (k, v, source.clone()))),
            Err(e) => {
                tracing::warn!(resource = %m.name, error = %e, "infra: variável não entregue")
            }
        }
    }
    for a in project.shared_access.iter().filter(|a| a.deliver) {
        let Some(svc) = services.iter().find(|s| s.id == a.server_service_id) else {
            continue;
        };
        if infra_kind(svc.spec.product.as_deref()).map(|k| k.1) != Some(InfraResourceKind::Instance)
        {
            continue;
        }
        let password = match secrets {
            Some(secrets) => crate::features::deploy::env_resolve::resolve_stored(db, secrets, svc)
                .await
                .ok()
                .and_then(|mut env| env.remove("REDIS_PASSWORD")),
            None => None,
        };
        let host = crate::features::deploy::shared_net::alias_of(svc);
        let url = connection::connection_url(
            svc.spec.product.as_deref(),
            &ConnTarget {
                host: &host,
                port: svc.spec.port,
                database: None,
                user: None,
                password: password.as_deref(),
                auth_source: None,
            },
        );
        out.push(("REDIS_URL".into(), url, svc.spec.name.clone()));
    }
    out
}

pub async fn delivered_names(db: &Db, project_id: &str) -> Vec<InfraDeliveredEnv> {
    delivered(db, None, project_id)
        .await
        .into_iter()
        .map(|(key, _, source)| InfraDeliveredEnv { key, source })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::SharedServerConfig;
    use crate::store::infra::model::ManagedDatabaseInfra;

    async fn estado() -> Db {
        let db = Db::memory_for_test().await;
        db.seed_project_for_test("prj_host");
        db.seed_project_for_test("prj_app");
        db.seed_service_for_test("prj_host", "svc_pg");
        db.infra()
            .update(|st| {
                for p in &mut st.projects {
                    for s in &mut p.services {
                        s.spec.product = Some("postgres".into());
                        s.spec.shared = Some(SharedServerConfig::default());
                        s.spec.source = crate::domain::ServiceSource::Compose(
                            serde_json::from_value(serde_json::json!({
                                "content": "services:\n  rp_pg:\n    image: postgres:18\n"
                            }))?,
                        );
                    }
                    if p.id == "prj_app" {
                        p.managed_databases.push(ManagedDatabaseInfra {
                            id: "mdb_1".into(),
                            server_service_id: "svc_pg".into(),
                            name: "loja".into(),
                            password: "senha".into(),
                            env_var: "DATABASE_URL".into(),
                            deliver: false,
                            connection_limit: None,
                            statement_timeout_ms: None,
                            created_at: chrono::Utc::now(),
                        });
                    }
                }
                Ok(())
            })
            .unwrap();
        db
    }

    #[tokio::test]
    async fn adotar_so_liga_as_marcas_e_liberar_volta_ao_que_era() {
        let db = estado().await;
        let before = db.infra().snapshot();
        let plan = adopt_plan(&db, "svc_pg").await.unwrap();
        assert!(plan.blockers.is_empty(), "{:?}", plan.blockers);
        assert!(list(&db).await.unwrap().is_empty(), "a prévia não grava");

        adopt(&db, "svc_pg").await.unwrap();
        let items = list(&db).await.unwrap();
        assert_eq!(items[0].resources[0].name, "loja");
        // Quem já existia não passa a receber variável nenhuma.
        assert!(delivered_names(&db, "prj_app").await.is_empty());
        assert!(adopt(&db, "svc_pg").await.is_err(), "não adota duas vezes");

        release(&db, "svc_pg").await.unwrap();
        assert!(db.infra().snapshot() == before, "voltar restaura o estado");
    }

    #[tokio::test]
    async fn nao_exclui_o_que_um_servico_no_ar_usa() {
        let db = estado().await;
        db.seed_service_for_test("prj_app", "svc_api");
        let item = || async { store::services::get(&db, "svc_pg").await.unwrap().unwrap() };
        let running = crate::domain::ServiceStatus::Running;
        store::services::update_status(&db, "svc_api", &running, None)
            .await
            .unwrap();
        // fora da Infra: como sempre foi
        ensure_not_in_use(&db, &item().await, "prj_app")
            .await
            .unwrap();
        adopt(&db, "svc_pg").await.unwrap();
        assert!(
            ensure_not_in_use(&db, &item().await, "prj_app")
                .await
                .is_err()
        );
        let stopped = crate::domain::ServiceStatus::Stopped;
        store::services::update_status(&db, "svc_api", &stopped, None)
            .await
            .unwrap();
        ensure_not_in_use(&db, &item().await, "prj_app")
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn edicao_sem_a_marca_nao_tira_o_item_da_infra() {
        let db = estado().await;
        adopt(&db, "svc_pg").await.unwrap();
        let mut spec = store::services::get(&db, "svc_pg")
            .await
            .unwrap()
            .unwrap()
            .spec;
        spec.shared = Some(SharedServerConfig::default());
        store::services::update_spec(&db, "svc_pg", spec)
            .await
            .unwrap();
        assert_eq!(list(&db).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn recurso_entregue_aparece_para_o_projeto_consumidor() {
        let db = estado().await;
        db.infra()
            .update(|st| {
                for p in &mut st.projects {
                    p.managed_databases
                        .iter_mut()
                        .for_each(|m| m.deliver = true);
                }
                Ok(())
            })
            .unwrap();
        let names = delivered_names(&db, "prj_app").await;
        assert_eq!(names[0].key, "DATABASE_URL");
        assert!(names[0].source.ends_with("› loja"));
    }
}
