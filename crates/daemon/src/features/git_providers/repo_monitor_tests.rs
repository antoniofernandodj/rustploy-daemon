use super::*;
use crate::domain::{GitSource, ServiceSource};

const URL: &str = "https://git.exemplo.com/dono/repo.git";

async fn db_with(url: &str, repo_id: Option<&str>) -> Arc<Db> {
    let db = Db::memory_for_test().await;
    db.seed_project_for_test("p1");
    db.seed_service_for_test("p1", "s1");
    edit(&db, url, repo_id);
    db.into()
}

fn edit(db: &Db, url: &str, repo_id: Option<&str>) {
    db.infra()
        .update(|st| {
            st.projects[0].services[0].spec.source = ServiceSource::Git(GitSource {
                url: url.into(),
                repo_id: repo_id.map(String::from),
                ..GitSource::default()
            });
            Ok(())
        })
        .unwrap();
}

fn row(status: GitRepoRefStatus, health: GitRepoRefHealth, full_name: Option<&str>) -> GitRepoRef {
    GitRepoRef {
        id: "s1".into(),
        is_job: false,
        name: "p1/s1".into(),
        url: URL.into(),
        status,
        repo_id: Some("7".into()),
        full_name: full_name.map(String::from),
        detail: None,
        health,
        checked_at: None,
    }
}

async fn settle(monitor: &RepoMonitor, db: &Db, row: GitRepoRef) {
    let (owner, _, origin) = origins(db).remove(0);
    monitor.settle(db, owner, origin, row).await;
}

fn stored(db: &Db) -> (String, Option<String>) {
    let (_, _, origin) = origins(db).remove(0);
    (origin.url, origin.repo_id)
}

#[tokio::test]
async fn grava_o_id_so_quando_o_nome_confere() {
    use GitRepoRefHealth::{Attention, Ok};
    let db = db_with(URL, None).await;
    let monitor = RepoMonitor::default();
    let redirecionado = row(GitRepoRefStatus::Ready, Attention, Some("org/outro"));
    settle(&monitor, &db, redirecionado).await;
    assert_eq!(stored(&db), (URL.into(), None));
    assert_eq!(monitor.rows(&db)[0].health, Attention);

    settle(
        &monitor,
        &db,
        row(GitRepoRefStatus::Ready, Ok, Some("Dono/Repo")),
    )
    .await;
    assert_eq!(stored(&db), (URL.into(), Some("7".into())));
    let rows = monitor.rows(&db);
    assert_eq!(rows[0].status, GitRepoRefStatus::Pinned);
    assert!(rows[0].checked_at.is_some());
    let (owner, _, origin) = origins(&db).remove(0);
    assert!(!monitor.is_due(&owner, &origin));
}

#[tokio::test]
async fn acompanha_o_rename_de_quem_ja_tem_id() {
    let db = db_with(URL, Some("7")).await;
    let monitor = RepoMonitor::default();
    let renomeado = row(
        GitRepoRefStatus::Renamed,
        GitRepoRefHealth::Ok,
        Some("org/novo"),
    );
    settle(&monitor, &db, renomeado).await;
    let novo = "https://git.exemplo.com/org/novo.git";
    assert_eq!(stored(&db), (novo.into(), Some("7".into())));
    let rows = monitor.rows(&db);
    assert_eq!(
        (rows[0].status, rows[0].url.as_str()),
        (GitRepoRefStatus::Pinned, novo)
    );
}

#[tokio::test]
async fn aviso_some_quando_a_origem_muda_e_volta_a_ser_conferido() {
    let db = db_with(URL, Some("7")).await;
    let monitor = RepoMonitor::default();
    let quebrado = row(GitRepoRefStatus::NotFound, GitRepoRefHealth::Broken, None);
    settle(&monitor, &db, quebrado).await;
    assert_eq!(monitor.rows(&db)[0].health, GitRepoRefHealth::Broken);
    let (owner, _, origin) = origins(&db).remove(0);
    assert!(!monitor.is_due(&owner, &origin));
    monitor.recheck_unsettled();
    assert!(monitor.is_due(&owner, &origin));

    edit(&db, "https://git.exemplo.com/dono/certo.git", None);
    assert!(monitor.rows(&db).is_empty());
    let (owner, _, origin) = origins(&db).remove(0);
    assert!(monitor.is_due(&owner, &origin));
}

#[tokio::test]
async fn provedor_fora_do_ar_nao_apaga_o_que_se_sabia() {
    use GitRepoRefHealth::{Broken, Ok};
    let db = db_with(URL, Some("7")).await;
    let monitor = RepoMonitor::default();
    let fora = || row(GitRepoRefStatus::Unavailable, Ok, None);
    settle(&monitor, &db, fora()).await;
    assert_eq!(monitor.rows(&db)[0].status, GitRepoRefStatus::Unavailable);
    settle(&monitor, &db, row(GitRepoRefStatus::NotFound, Broken, None)).await;
    settle(&monitor, &db, fora()).await;
    assert_eq!(monitor.rows(&db)[0].health, Broken);
    assert_eq!(stored(&db), (URL.into(), Some("7".into())));
}

/// Contra o GitHub de verdade: uma passada grava o ID, e a seguinte não tem o que fazer.
#[tokio::test]
#[ignore = "usa a rede"]
async fn github_de_verdade_uma_passada_grava_o_id() {
    let db = db_with("https://github.com/cli/cli.git", None).await;
    let secrets = SecretsManager::new(db.clone()).unwrap();
    let monitor = RepoMonitor::default();
    monitor.pass(&db, &secrets).await;
    assert_eq!(stored(&db).1.as_deref(), Some("212613049"));
    assert_eq!(monitor.rows(&db)[0].status, GitRepoRefStatus::Pinned);

    edit(&db, "https://github.com/cli/nao-existe-mesmo-xyz.git", None);
    monitor.pass(&db, &secrets).await;
    assert_eq!(monitor.rows(&db)[0].health, GitRepoRefHealth::Broken);
}
