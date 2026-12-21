//! O que a fila de deploys guarda no banco para sobreviver a um restart: a pausa e as dependências
//! dos deploys de um lote. A ordem não é guardada: o `recovery` a refaz pela criação dos `Pending`.
//!
//! São chaves de runtime em `daemon_settings` (não vão para o YAML de infra).

use anyhow::Result;

use crate::domain::DeployState;
use crate::features::deploy::queue::DeployQueue;
use crate::store::{Db, daemon_settings};

const KEY_PAUSED: &str = "deploy_queue_paused";
const KEY_WAITS_PREFIX: &str = "deploy_waits:";

fn waits_key(deployment_id: &str) -> String {
    format!("{KEY_WAITS_PREFIX}{deployment_id}")
}

pub async fn save_paused(db: &Db, paused: bool) -> Result<()> {
    if paused {
        daemon_settings::set(db, KEY_PAUSED, "1").await
    } else {
        daemon_settings::delete(db, KEY_PAUSED).await
    }
}

pub async fn save_waits(db: &Db, deployment_id: &str, waits: &[String]) -> Result<()> {
    if waits.is_empty() {
        return Ok(());
    }
    let value = serde_json::to_string(waits)?;
    daemon_settings::set(db, &waits_key(deployment_id), &value).await
}

/// Esquece as dependências de um deploy que já teve a sua vez. Se ele continua `Pending` (o daemon
/// está encerrando antes de ele começar), elas ficam para o próximo boot.
pub async fn forget_waits(db: &Db, deployment_id: &str) -> Result<()> {
    if let Some(deployment) = crate::store::deployments::get(db, deployment_id).await?
        && matches!(deployment.state, DeployState::Pending)
    {
        return Ok(());
    }
    daemon_settings::delete(db, &waits_key(deployment_id)).await
}

/// No boot, **antes** do worker: devolve à fila a pausa e as dependências dos deploys que voltam
/// para ela (`requeued`) e apaga o que sobrou dos outros.
pub async fn restore(db: &Db, queue: &DeployQueue, requeued: &[String]) -> Result<()> {
    if daemon_settings::get(db, KEY_PAUSED).await?.is_some() {
        queue.set_paused(true);
    }
    for key in daemon_settings::keys_with_prefix(db, KEY_WAITS_PREFIX).await? {
        let deployment_id = &key[KEY_WAITS_PREFIX.len()..];
        if !requeued.iter().any(|id| id == deployment_id) {
            daemon_settings::delete(db, &key).await?;
            continue;
        }
        if let Some(value) = daemon_settings::get(db, &key).await? {
            queue.set_waits(deployment_id, serde_json::from_str(&value)?);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn pausa_e_dependencias_voltam_num_daemon_novo() {
        let db = Db::memory_for_test().await;
        save_paused(&db, true).await.unwrap();
        save_waits(&db, "dep_app", &["dep_banco".into()])
            .await
            .unwrap();
        save_waits(&db, "dep_velho", &["dep_outro".into()])
            .await
            .unwrap();

        let queue = DeployQueue::new();
        restore(&db, &queue, &["dep_app".into()]).await.unwrap();

        assert!(queue.snapshot().2, "a fila volta pausada");
        assert_eq!(queue.take_waits("dep_app"), ["dep_banco"]);
        assert!(queue.take_waits("dep_velho").is_empty());
        let left = daemon_settings::keys_with_prefix(&db, KEY_WAITS_PREFIX)
            .await
            .unwrap();
        assert_eq!(left, ["deploy_waits:dep_app"], "o que não volta é apagado");
    }

    #[tokio::test]
    async fn retomar_apaga_a_pausa() {
        let db = Db::memory_for_test().await;
        save_paused(&db, true).await.unwrap();
        save_paused(&db, false).await.unwrap();

        let queue = DeployQueue::new();
        restore(&db, &queue, &[]).await.unwrap();
        assert!(!queue.snapshot().2);
    }
}
