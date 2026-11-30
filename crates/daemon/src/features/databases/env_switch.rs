//! Troca de uma env var de conexão (`DATABASE_URL`…) num projeto, com o valor
//! antigo guardado para rollback.
//!
//! Uma chave pode estar no **projeto** e/ou em **serviços** (o serviço
//! sobrescreve o projeto no deploy). Trocar só um dos lugares deixaria o outro
//! apontando para o banco antigo — a falha silenciosa que o doc de desenho
//! descreve. Então a troca vai em todo lugar onde a chave já existe; se não
//! existe em lugar nenhum, entra no projeto.

use crate::domain::{EnvChange, EnvVar, EnvVarValue};
use crate::store::Db;
use anyhow::Result;

/// A chave já está definida no projeto ou em algum serviço dele?
pub async fn is_defined(db: &Db, project_id: &str, key: &str) -> Result<bool> {
    if let Some(p) = crate::store::projects::get(db, project_id).await?
        && p.env_vars.iter().any(|e| e.key == key)
    {
        return Ok(true);
    }
    Ok(crate::store::services::list(db, project_id)
        .await?
        .iter()
        .any(|s| s.spec.env_vars.iter().any(|e| e.key == key)))
}

/// Grava `value` (Plain) em todo lugar onde `key` existe; se em nenhum, no projeto.
pub async fn switch(db: &Db, project_id: &str, key: &str, value: &str) -> Result<Vec<EnvChange>> {
    let new = EnvVarValue::Plain(value.to_string());
    let mut changes = vec![];

    for svc in crate::store::services::list(db, project_id).await? {
        let mut spec = svc.spec.clone();
        let Some(e) = spec.env_vars.iter_mut().find(|e| e.key == key) else {
            continue;
        };
        changes.push(EnvChange {
            service_id: Some(svc.id.clone()),
            key: key.to_string(),
            previous: Some(std::mem::replace(&mut e.value, new.clone())),
        });
        crate::store::services::update_spec(db, &svc.id, spec).await?;
    }

    let Some(project) = crate::store::projects::get(db, project_id).await? else {
        anyhow::bail!("projeto não encontrado");
    };
    let mut vars = project.env_vars.clone();
    let project_has = vars.iter().any(|e| e.key == key);
    if project_has || changes.is_empty() {
        let previous = match vars.iter_mut().find(|e| e.key == key) {
            Some(e) => Some(std::mem::replace(&mut e.value, new.clone())),
            None => {
                vars.push(EnvVar {
                    key: key.to_string(),
                    value: new.clone(),
                });
                None
            }
        };
        crate::store::projects::update_env_vars(db, project_id, vars, project.env_comments).await?;
        changes.push(EnvChange {
            service_id: None,
            key: key.to_string(),
            previous,
        });
    }
    Ok(changes)
}

/// Tira `key` do projeto e dos serviços **só onde o valor ainda é `value`** (Plain). Serve para
/// renomear a env var de um database gerenciado sem apagar o que alguém escreveu à mão por cima.
/// Devolve quantos lugares mudaram.
pub async fn remove_if_value(db: &Db, project_id: &str, key: &str, value: &str) -> Result<usize> {
    let ours = |v: &EnvVarValue| matches!(v, EnvVarValue::Plain(s) if s == value);
    let mut removed = 0;
    for svc in crate::store::services::list(db, project_id).await? {
        if !svc
            .spec
            .env_vars
            .iter()
            .any(|e| e.key == key && ours(&e.value))
        {
            continue;
        }
        let mut spec = svc.spec.clone();
        spec.env_vars.retain(|e| !(e.key == key && ours(&e.value)));
        crate::store::services::update_spec(db, &svc.id, spec).await?;
        removed += 1;
    }
    if let Some(project) = crate::store::projects::get(db, project_id).await?
        && project
            .env_vars
            .iter()
            .any(|e| e.key == key && ours(&e.value))
    {
        let mut vars = project.env_vars.clone();
        vars.retain(|e| !(e.key == key && ours(&e.value)));
        crate::store::projects::update_env_vars(db, project_id, vars, project.env_comments).await?;
        removed += 1;
    }
    Ok(removed)
}

/// Desfaz [`switch`]: devolve o valor antigo (ou remove a chave criada).
pub async fn restore(db: &Db, project_id: &str, changes: &[EnvChange]) -> Result<()> {
    for c in changes {
        match &c.service_id {
            Some(sid) => {
                let Some(svc) = crate::store::services::get(db, sid).await? else {
                    continue;
                };
                let mut spec = svc.spec.clone();
                match &c.previous {
                    Some(v) => {
                        if let Some(e) = spec.env_vars.iter_mut().find(|e| e.key == c.key) {
                            e.value = v.clone();
                        }
                    }
                    None => spec.env_vars.retain(|e| e.key != c.key),
                }
                crate::store::services::update_spec(db, sid, spec).await?;
            }
            None => {
                let Some(project) = crate::store::projects::get(db, project_id).await? else {
                    continue;
                };
                let mut vars = project.env_vars.clone();
                match &c.previous {
                    Some(v) => {
                        if let Some(e) = vars.iter_mut().find(|e| e.key == c.key) {
                            e.value = v.clone();
                        }
                    }
                    None => vars.retain(|e| e.key != c.key),
                }
                crate::store::projects::update_env_vars(db, project_id, vars, project.env_comments)
                    .await?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(k: &str, v: &str) -> EnvVar {
        EnvVar {
            key: k.into(),
            value: EnvVarValue::Plain(v.into()),
        }
    }

    #[tokio::test]
    async fn remove_if_value_so_tira_o_que_e_nosso() {
        let db = Db::memory_for_test().await;
        db.seed_project_for_test("p");
        db.seed_service_for_test("p", "s1");
        db.seed_service_for_test("p", "s2");
        crate::store::projects::update_env_vars(
            &db,
            "p",
            vec![plain("OLD", "url"), plain("KEEP", "x")],
            vec![],
        )
        .await
        .unwrap();
        for (id, v) in [("s1", "url"), ("s2", "outra-coisa")] {
            let mut spec = crate::store::services::get(&db, id)
                .await
                .unwrap()
                .unwrap()
                .spec;
            spec.env_vars.push(plain("OLD", v));
            crate::store::services::update_spec(&db, id, spec)
                .await
                .unwrap();
        }
        assert_eq!(remove_if_value(&db, "p", "OLD", "url").await.unwrap(), 2);
        let p = crate::store::projects::get(&db, "p")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            p.env_vars
                .iter()
                .map(|e| e.key.as_str())
                .collect::<Vec<_>>(),
            ["KEEP"]
        );
        let s1 = crate::store::services::get(&db, "s1")
            .await
            .unwrap()
            .unwrap();
        assert!(!s1.spec.env_vars.iter().any(|e| e.key == "OLD"));
        let s2 = crate::store::services::get(&db, "s2")
            .await
            .unwrap()
            .unwrap();
        assert!(
            s2.spec.env_vars.iter().any(|e| e.key == "OLD"),
            "valor escrito à mão fica"
        );
    }
}
