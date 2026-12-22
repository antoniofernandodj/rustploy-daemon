//! Conferência periódica dos repositórios em uso: grava o ID de quem ainda está só por URL, acompanha
//! renames sem esperar um deploy e guarda a situação de cada um para as telas (`repo_refs` no snapshot).
//!
//! Só grava quando não há dúvida: o provedor devolveu exatamente o nome gravado, ou o ID já era
//! conhecido. Um nome que **redireciona** sem haver ID anterior fica para o `rustploy-cli repos fix`.

use super::repo_ref::{
    LookupCache, RepoOrigin, RepoOwner, inspect, origins, same_name, store_name, to_row,
};
use crate::domain::{GitRepoRef, GitRepoRefHealth, GitRepoRefStatus};
use crate::platform::secrets::SecretsManager;
use crate::store::Db;
use chrono::Utc;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tracing::{info, warn};

const FIRST_DELAY: Duration = Duration::from_secs(30);
/// Quanto demora, no máximo, para um serviço novo ou editado ser conferido.
const TICK: Duration = Duration::from_secs(60);
const HEALTHY_EVERY: Duration = Duration::from_secs(24 * 3600);
/// Quem não está confirmado é conferido mais vezes, para o aviso sumir logo depois do conserto.
const UNSETTLED_EVERY: Duration = Duration::from_secs(3600);

struct Entry {
    /// A origem conferida: se ela mudar, o resultado não vale mais.
    origin: RepoOrigin,
    row: GitRepoRef,
    due: Instant,
}

/// O último resultado de cada origem Git. Só em memória: um boot confere tudo de novo.
#[derive(Default)]
pub struct RepoMonitor {
    entries: Mutex<HashMap<RepoOwner, Entry>>,
    wake: tokio::sync::Notify,
}

impl RepoMonitor {
    pub async fn run(self: Arc<Self>, db: Arc<Db>, secrets: Arc<SecretsManager>) {
        tokio::time::sleep(FIRST_DELAY).await;
        loop {
            self.pass(&db, &secrets).await;
            tokio::select! {
                _ = tokio::time::sleep(TICK) => {}
                _ = self.wake.notified() => {}
            }
        }
    }

    /// Uma conta foi conectada, ou alguém pediu a conferência: o que não estava confirmado é
    /// consultado de novo agora.
    pub fn recheck_unsettled(&self) {
        for entry in self.entries.lock().unwrap().values_mut() {
            if entry.row.status != GitRepoRefStatus::Pinned {
                entry.due = Instant::now();
            }
        }
        self.wake.notify_one();
    }

    /// O que as telas mostram. Uma origem editada depois da conferência fica de fora até a próxima.
    pub fn rows(&self, db: &Db) -> Vec<GitRepoRef> {
        let entries = self.entries.lock().unwrap();
        origins(db)
            .into_iter()
            .filter_map(|(owner, name, origin)| {
                let entry = entries.get(&owner).filter(|e| e.origin == origin)?;
                Some(GitRepoRef {
                    name,
                    ..entry.row.clone()
                })
            })
            .collect()
    }

    fn is_due(&self, owner: &RepoOwner, origin: &RepoOrigin) -> bool {
        self.entries
            .lock()
            .unwrap()
            .get(owner)
            .is_none_or(|e| e.origin != *origin || e.due <= Instant::now())
    }

    /// Confere o que venceu, uma origem por vez (ver `check_all`).
    async fn pass(&self, db: &Db, secrets: &SecretsManager) {
        let all = origins(db);
        self.entries
            .lock()
            .unwrap()
            .retain(|owner, _| all.iter().any(|(o, _, _)| o == owner));
        let mut cache = LookupCache::default();
        for (owner, name, origin) in all {
            if !self.is_due(&owner, &origin) {
                continue;
            }
            let seen = inspect(db, secrets, &origin, &mut cache).await;
            let row = to_row(&owner, name, &origin, seen);
            self.settle(db, owner, origin, row).await;
        }
    }

    /// Grava o que é seguro gravar e guarda o resultado.
    async fn settle(&self, db: &Db, owner: RepoOwner, mut origin: RepoOrigin, mut row: GitRepoRef) {
        let full_name = row.full_name.clone().unwrap_or_default();
        let saved = match (row.status, &row.repo_id) {
            (GitRepoRefStatus::Renamed, _) => store_name(db, &owner, &origin, &full_name).await,
            (GitRepoRefStatus::Ready, Some(id)) if same_name(&origin.url, &full_name) => {
                crate::store::repo_refs::set(db, &owner, &origin.url, &origin.url, id).await
            }
            _ => Ok(false),
        };
        match saved {
            Ok(true) => {
                info!(?owner, repo = %full_name, repo_id = ?row.repo_id, "repositório conferido: referência gravada");
                // A origem mudou por esta gravação: relê, para o resultado valer para ela.
                let current = origins(db).into_iter().find(|(o, _, _)| *o == owner);
                let Some((_, _, current)) = current.filter(|(_, _, o)| o.repo_id == row.repo_id)
                else {
                    return;
                };
                row.url = super::without_userinfo(&current.url);
                row.status = GitRepoRefStatus::Pinned;
                row.detail = None;
                origin = current;
            }
            Ok(false) => {}
            Err(e) => warn!(?owner, error = %e, "não consegui gravar a referência do repositório"),
        }

        let now = Instant::now();
        let mut entries = self.entries.lock().unwrap();
        let previous = entries.get_mut(&owner).filter(|e| e.origin == origin);
        // Provedor fora do ar não diz nada sobre o repositório: vale o que já se sabia.
        if row.status == GitRepoRefStatus::Unavailable
            && row.health == GitRepoRefHealth::Ok
            && let Some(previous) = previous
        {
            previous.due = now + UNSETTLED_EVERY;
            return;
        }
        if row.health == GitRepoRefHealth::Broken
            && previous.is_none_or(|p| p.row.health != GitRepoRefHealth::Broken)
        {
            warn!(service = %row.name, detail = ?row.detail, "repositório inacessível: o próximo deploy vai falhar");
        }
        row.checked_at = Some(Utc::now());
        let every = if row.status == GitRepoRefStatus::Pinned {
            HEALTHY_EVERY
        } else {
            UNSETTLED_EVERY
        };
        entries.insert(
            owner,
            Entry {
                origin,
                row,
                due: now + every,
            },
        );
    }
}

#[cfg(test)]
#[path = "repo_monitor_tests.rs"]
mod tests;
