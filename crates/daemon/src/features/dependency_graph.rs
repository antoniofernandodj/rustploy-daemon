//! Monta o mapa de dependências (`Command::DependencyGraph`): só lê o estado, e nenhum valor de
//! variável entra na resposta. Um par de serviços pode ter mais de uma ligação (vínculo e
//! `depends_on`), cada uma com o seu motivo.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;

use crate::domain::{
    DependencyEdge, DependencyGraph, DependencyKind, DependencyProject, DependencyService, Service,
};
use crate::features::infra;
use crate::platform::secrets::SecretsManager;
use crate::store::{self, Db};

pub async fn build(db: &Db, secrets: Option<&SecretsManager>) -> Result<DependencyGraph> {
    let services = store::services::list_all(db).await?;
    let mut edges = declared_edges(&services);

    for (server_id, project_id) in store::shared_access::all(db).await? {
        let Some(server) = services.iter().find(|s| s.id == server_id) else {
            continue;
        };
        if server.spec.project_id == project_id {
            continue;
        }
        let view = infra::project_view(db, &project_id, server).await?;
        let mut is_used = false;
        for svc in services.iter().filter(|s| s.spec.project_id == project_id) {
            if edges
                .iter()
                .any(|e| e.from_service.as_ref() == Some(&svc.id) && e.to_service == server.id)
            {
                is_used = true;
            } else if infra::uses(secrets, svc, server, &view).await {
                is_used = true;
                edges.insert(edge(svc, server, DependencyKind::Uses));
            }
        }
        if !is_used {
            edges.insert(DependencyEdge {
                from_project: project_id.clone(),
                from_service: None,
                to_project: server.spec.project_id.clone(),
                to_service: server.id.clone(),
                kind: DependencyKind::Access,
            });
        }
    }

    let projects = db
        .infra()
        .snapshot()
        .projects
        .iter()
        .map(|project| DependencyProject {
            id: project.id.clone(),
            name: project.name.clone(),
            infra_host: project.infra_host,
            services: services
                .iter()
                .filter(|s| s.spec.project_id == project.id)
                .map(|s| DependencyService {
                    id: s.id.clone(),
                    name: s.spec.name.clone(),
                    is_running: crate::features::service_data::is_running(&s.status),
                })
                .collect(),
        })
        .collect();
    Ok(DependencyGraph {
        projects,
        edges: edges.into_iter().collect(),
    })
}

/// O que está escrito no próprio serviço: vínculos e `depends_on`, entre serviços que existem.
fn declared_edges(services: &[Service]) -> BTreeSet<DependencyEdge> {
    let by_id: BTreeMap<&str, &Service> = services.iter().map(|s| (s.id.as_str(), s)).collect();
    let mut edges = BTreeSet::new();
    for svc in services {
        let links = svc
            .spec
            .links
            .iter()
            .map(|link| (link.service_id.as_str(), DependencyKind::Link));
        let depends_on = svc
            .spec
            .depends_on
            .iter()
            .map(|id| (id.as_str(), DependencyKind::DependsOn));
        for (target, kind) in links.chain(depends_on) {
            if target != svc.id
                && let Some(target) = by_id.get(target)
            {
                edges.insert(edge(svc, target, kind));
            }
        }
    }
    edges
}

fn edge(from: &Service, to: &Service, kind: DependencyKind) -> DependencyEdge {
    DependencyEdge {
        from_project: from.spec.project_id.clone(),
        from_service: Some(from.id.clone()),
        to_project: to.spec.project_id.clone(),
        to_service: to.id.clone(),
        kind,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{EnvVar, EnvVarValue, ServiceLink};

    /// `svc_pg` é compartilhado; `loja` o cita numa variável; `blog` só tem acesso; `api` tem um
    /// vínculo com ele e depende de um serviço apagado.
    async fn state() -> Db {
        let db = Db::memory_for_test().await;
        for project in ["prj_host", "prj_loja", "prj_blog"] {
            db.seed_project_for_test(project);
        }
        for (project, service) in [
            ("prj_host", "svc_pg"),
            ("prj_loja", "svc_loja"),
            ("prj_loja", "svc_api"),
            ("prj_blog", "svc_blog"),
        ] {
            db.seed_service_for_test(project, service);
        }
        let services = store::services::list_all(&db).await.unwrap();
        let server = services.iter().find(|s| s.id == "svc_pg").unwrap();
        let alias = crate::features::deploy::shared_net::alias_of(server);
        db.infra()
            .update(|st| {
                for svc in st.projects.iter_mut().flat_map(|p| &mut p.services) {
                    match svc.id.as_str() {
                        "svc_loja" => svc.spec.env_vars.push(EnvVar {
                            key: "DB".into(),
                            value: EnvVarValue::Plain(format!("postgres://{alias}:5432/loja")),
                        }),
                        "svc_api" => {
                            svc.spec.links.push(ServiceLink {
                                service_id: "svc_pg".into(),
                                ..Default::default()
                            });
                            svc.spec.depends_on =
                                vec!["svc_apagado".into(), "svc_loja".into(), "svc_api".into()];
                        }
                        _ => {}
                    }
                }
                Ok(())
            })
            .unwrap();
        for project in ["prj_loja", "prj_blog"] {
            store::shared_access::grant(&db, "svc_pg", project)
                .await
                .unwrap();
        }
        db
    }

    #[tokio::test]
    async fn cada_ligacao_tem_o_seu_motivo() {
        let graph = build(&state().await, None).await.unwrap();
        let mut found: Vec<_> = graph
            .edges
            .iter()
            .map(|e| {
                (
                    e.from_service.as_deref().unwrap_or("(projeto)"),
                    e.from_project.as_str(),
                    e.to_service.as_str(),
                    e.kind,
                )
            })
            .collect();
        found.sort();
        assert_eq!(
            found,
            [
                ("(projeto)", "prj_blog", "svc_pg", DependencyKind::Access),
                ("svc_api", "prj_loja", "svc_loja", DependencyKind::DependsOn),
                ("svc_api", "prj_loja", "svc_pg", DependencyKind::Link),
                ("svc_loja", "prj_loja", "svc_pg", DependencyKind::Uses),
            ]
        );
        assert_eq!(graph.projects.len(), 3);
    }

    #[tokio::test]
    async fn nenhum_valor_de_variavel_entra_na_resposta() {
        let graph = build(&state().await, None).await.unwrap();
        let json = serde_json::to_string(&graph).unwrap();
        assert!(!json.contains("postgres://"), "{json}");
    }
}
