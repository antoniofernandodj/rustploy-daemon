use super::*;
use crate::domain::{GitSource, JobGitSource, merge_repo_id};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const URL: &str = "https://git.exemplo.com/dono/antigo.git";

fn found(id: &str, name: &str) -> Lookup {
    Lookup::Found(Found {
        id: id.into(),
        full_name: name.into(),
    })
}

#[test]
fn separa_e_troca_o_nome_na_url() {
    assert_eq!(full_name_of(URL).as_deref(), Some("dono/antigo"));
    assert_eq!(
        full_name_of("https://github.com/o/r/").as_deref(),
        Some("o/r")
    );
    assert_eq!(
        with_full_name("https://h.com:3000/git/o/r.git", "x/y").as_deref(),
        Some("https://h.com:3000/git/x/y.git")
    );
    assert_eq!(
        with_full_name("https://github.com/o/r", "x/y").as_deref(),
        Some("https://github.com/x/y")
    );
    for sem_nome in [
        "git@github.com:o/r.git",
        "file:///srv/r",
        "https://github.com/r",
        "https://github.com",
        "https://github.com/../r",
        "https://github.com/o/r?x=1",
    ] {
        assert_eq!(full_name_of(sem_nome), None, "{sem_nome}");
    }
    assert!(!is_full_name("a/b/c"));
    assert!(!is_full_name("a@evil.com/b"));
}

#[test]
fn usuario_e_senha_nao_saem_na_listagem() {
    let limpa = super::super::without_userinfo;
    assert_eq!(
        limpa("https://u:tok@h.com/o/r.git"),
        "https://h.com/o/r.git"
    );
    assert_eq!(limpa("https://h.com/o/r@v1"), "https://h.com/o/r@v1");
    assert_eq!(limpa("git@h.com:o/r.git"), "git@h.com:o/r.git");
}

#[test]
fn decide_o_que_clonar() {
    let igual = decide(URL, "7", found("7", "Dono/Antigo"), None).unwrap();
    assert_eq!((igual.url.as_str(), igual.notice), (URL, None));

    let renomeado = decide(URL, "7", found("7", "org/novo"), None).unwrap();
    assert_eq!(renomeado.url, "https://git.exemplo.com/org/novo.git");
    assert!(renomeado.notice.unwrap().contains("renomeado"));

    // Falha passageira ou de credencial: segue pela URL, com aviso.
    for falha in [Lookup::Unavailable("HTTP 502".into()), Lookup::Unauthorized] {
        let r = decide(URL, "7", falha, None).unwrap();
        assert_eq!(r.url, URL);
        assert!(r.notice.is_some());
    }
    // 404 sozinho pode ser só falta de acesso.
    for by_name in [Lookup::NotFound, found("7", "dono/antigo")] {
        let r = decide(URL, "7", Lookup::NotFound, Some(by_name)).unwrap();
        assert_eq!(r.url, URL);
        assert!(r.notice.is_some());
    }
    // O nome passou a ser de outro repositório: não publica.
    let erro = decide(URL, "7", Lookup::NotFound, Some(found("99", "dono/antigo"))).unwrap_err();
    assert!(erro.to_string().contains("OUTRO repositório"), "{erro}");
}

#[test]
fn regravar_mantem_ou_descarta_o_id() {
    let id = |s: &str| Some(s.to_string());
    // App antigo devolve sem o campo.
    assert_eq!(merge_repo_id("u", Some("7"), "u", None), id("7"));
    assert_eq!(merge_repo_id("u", Some("7"), "u", id("7")), id("7"));
    assert_eq!(merge_repo_id("u", None, "u", None), None);
    // Trocou a URL e o cliente devolveu o ID antigo junto.
    assert_eq!(merge_repo_id("u", Some("7"), "v", id("7")), None);
    assert_eq!(merge_repo_id("u", Some("7"), "v", None), None);
    assert_eq!(merge_repo_id("u", Some("7"), "v", id("8")), id("8"));
}

/// Fontes gravadas antes do campo abrem, e sem ID o que se grava é idêntico ao de antes.
#[test]
fn fonte_antiga_abre_e_nao_ganha_campo() {
    let velha = serde_json::to_value(GitSource::default()).unwrap();
    assert!(velha.get("repo_id").is_none());
    let lida: GitSource = serde_json::from_value(velha).unwrap();
    assert_eq!(lida.repo_id, None);
    let job = serde_json::to_value(JobGitSource::default()).unwrap();
    assert!(job.get("repo_id").is_none());
}

/// Provedor de mentira: caminho → (status, corpo). Guarda os `Authorization` recebidos.
async fn fake(routes: &[(&str, u16, &str)]) -> (String, Arc<Mutex<Vec<String>>>) {
    let routes: HashMap<String, (u16, String)> = routes
        .iter()
        .map(|(p, s, b)| (p.to_string(), (*s, b.to_string())))
        .collect();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (seen2, base2) = (seen.clone(), base.clone());
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buffer = vec![0u8; 8192];
            let n = socket.read(&mut buffer).await.unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..n]).to_string();
            let path = request.split(' ').nth(1).unwrap_or("").to_string();
            seen2.lock().unwrap().extend(
                request
                    .lines()
                    .filter(|l| l.to_lowercase().starts_with("authorization:"))
                    .map(String::from),
            );
            let (status, body) = routes.get(&path).cloned().unwrap_or((404, "{}".into()));
            let location = if status == 301 {
                format!("Location: {base2}{body}\r\n")
            } else {
                String::new()
            };
            let _ = socket
                .write_all(
                    format!(
                        "HTTP/1.1 {status} X\r\n{location}Content-Type: application/json\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await;
        }
    });
    (base, seen)
}

fn api(base: &str, kind: GitProviderKind) -> RepoApi {
    RepoApi {
        kind,
        api_base: base.into(),
        token: Some("segredo".into()),
    }
}

#[tokio::test]
async fn le_as_respostas_do_provedor() {
    let (base, seen) = fake(&[
        (
            "/repositories/7",
            200,
            r#"{"id":7,"full_name":"org/novo","x":1}"#,
        ),
        // Rename: o nome antigo redireciona para o ID, como no GitHub.
        ("/repos/dono/antigo", 301, "/repositories/7"),
        ("/repositories/8", 403, "{}"),
        ("/repositories/9", 401, "{}"),
        (
            "/repositories/10",
            200,
            r#"{"id":10,"full_name":"a@evil.com/b"}"#,
        ),
        ("/repositories/11", 200, "<html>"),
        ("/repositories/13", 429, "{}"),
    ])
    .await;
    let gh = api(&base, GitProviderKind::Github);
    assert_eq!(gh.by_id("7").await, found("7", "org/novo"));
    assert_eq!(gh.by_name("dono/antigo").await, found("7", "org/novo"));
    assert!(matches!(gh.by_id("8").await, Lookup::Unavailable(_)));
    assert_eq!(gh.by_id("9").await, Lookup::Unauthorized);
    assert!(matches!(gh.by_id("10").await, Lookup::Unavailable(_)));
    assert!(matches!(gh.by_id("11").await, Lookup::Unavailable(_)));
    assert_eq!(gh.by_id("12").await, Lookup::NotFound);
    let Lookup::Unavailable(motivo) = gh.by_id("13").await else {
        panic!("429 não diz nada sobre o repositório");
    };
    assert!(motivo.contains("limite de consultas"), "{motivo}");
    assert!(matches!(gh.by_id("../user").await, Lookup::Unavailable(_)));
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .all(|h| h.ends_with("Bearer segredo"))
    );

    let (base, seen) = fake(&[("/repositories/7", 200, r#"{"id":7,"full_name":"o/r"}"#)]).await;
    api(&base, GitProviderKind::Gitea).by_id("7").await;
    assert!(seen.lock().unwrap()[0].ends_with("token segredo"));

    let fora_do_ar = api("http://127.0.0.1:1", GitProviderKind::Github);
    assert!(matches!(
        fora_do_ar.by_id("7").await,
        Lookup::Unavailable(_)
    ));
}

async fn db_with(url: &str, repo_id: Option<&str>) -> Arc<Db> {
    let db = Db::memory_for_test().await;
    db.seed_project_for_test("p1");
    db.seed_service_for_test("p1", "s1");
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
    crate::store::job::create(
        &db,
        "p1",
        None,
        "bkp",
        "x",
        Some(&JobGitSource {
            url: url.into(),
            repo_id: repo_id.map(String::from),
            ..JobGitSource::default()
        }),
        "main",
        &[],
        &[],
        None,
    )
    .await
    .unwrap();
    db.into()
}

fn stored(db: &Db) -> Vec<(String, Option<String>)> {
    origins(db)
        .into_iter()
        .map(|(_, _, o)| (o.url, o.repo_id))
        .collect()
}

#[tokio::test]
async fn grava_a_referencia_sem_atropelar_uma_edicao() {
    let db = db_with(URL, None).await;
    for (owner, _, _) in origins(&db) {
        assert!(
            crate::store::repo_refs::set(&db, &owner, URL, "https://h/o/n", "7")
                .await
                .unwrap()
        );
        // A URL já não é a esperada: não grava.
        assert!(
            !crate::store::repo_refs::set(&db, &owner, URL, "https://h/x/y", "8")
                .await
                .unwrap()
        );
    }
    assert_eq!(
        stored(&db),
        vec![("https://h/o/n".to_string(), Some("7".to_string())); 2]
    );
}

/// O caminho inteiro de um cliente antigo: lê, descarta o campo que não conhece e salva.
#[tokio::test]
async fn cliente_antigo_nao_apaga_o_id() {
    let db = db_with(URL, Some("7")).await;
    let salvar = async |url: &str| {
        let mut spec = crate::store::services::get(&db, "s1")
            .await
            .unwrap()
            .unwrap()
            .spec;
        if let ServiceSource::Git(git) = &mut spec.source {
            git.repo_id = None;
            git.url = url.into();
        }
        crate::store::services::update_spec(&db, "s1", spec)
            .await
            .unwrap();
        let job = crate::store::job::list_all(&db).await.unwrap().remove(0);
        let source = JobGitSource {
            url: url.into(),
            ..JobGitSource::default()
        };
        crate::store::job::update(
            &db,
            &job.id,
            "bkp",
            "x",
            Some(&source),
            "main",
            &[],
            &[],
            true,
            None,
        )
        .await
        .unwrap();
        stored(&db)
    };
    assert_eq!(
        salvar(URL).await,
        vec![(URL.to_string(), Some("7".to_string())); 2]
    );
    let outra = "https://git.exemplo.com/dono/outro.git";
    assert_eq!(salvar(outra).await, vec![(outra.to_string(), None); 2]);
}

/// Sem ID, ou num endereço que não dá para consultar, o clone é o de sempre e nada vai à rede.
#[tokio::test]
async fn sem_id_o_clone_e_o_de_sempre() {
    for (url, id) in [
        (URL, None),
        ("git@github.com:o/r.git", Some("7")),
        ("file:///srv/r", Some("7")),
        (URL, Some("7")), // servidor sem conta conectada
    ] {
        let db = db_with(url, id).await;
        let secrets = SecretsManager::new(db.clone()).unwrap();
        for (owner, _, origin) in origins(&db) {
            let r = resolve_for_clone(&db, &secrets, &owner, &origin)
                .await
                .unwrap();
            assert_eq!((r.url.as_str(), r.notice), (url, None));
        }
    }
}

#[tokio::test]
async fn listagem_e_gravacao_do_que_nao_tem_suporte() {
    let db = db_with("git@github.com:o/r.git", None).await;
    let secrets = SecretsManager::new(db.clone()).unwrap();
    let rows = check_all(&db, &secrets).await;
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.status == GitRepoRefStatus::UrlOnly));
    assert!(rows[1].is_job);
    let pin = |id: &str| GitRepoPin {
        id: id.into(),
        is_job: false,
        repo_id: "7".into(),
    };
    let results = pin_reviewed(&db, &secrets, &[pin("s1"), pin("nao_existe")]).await;
    assert!(results.iter().all(|(_, r)| r.is_err()));
}

fn conta() -> StoredProvider {
    StoredProvider {
        id: "gp".into(),
        kind: "Gitea".into(),
        name: "t".into(),
        base_url: "https://git.exemplo.com".into(),
        auth_mode: "Pat".into(),
        oauth_client_id: None,
        oauth_client_secret_enc: None,
        access_token_enc: None,
        refresh_token_enc: None,
        account_login: None,
        account_avatar: None,
        created_at: chrono::Utc::now(),
    }
}

/// Listar os repositórios da conta atualiza quem já é por ID; quem é só por URL, ou de outro servidor, não.
#[tokio::test]
async fn listar_repositorios_atualiza_os_nomes() {
    let lista = [GitRepo {
        id: Some("7".into()),
        full_name: "org/novo".into(),
        clone_url: "http://interno/org/novo.git".into(),
        default_branch: "main".into(),
        private: true,
    }];
    let novo = "https://git.exemplo.com/org/novo.git";
    let outro_servidor = "https://github.com/dono/antigo.git";
    for (url, id, esperado) in [
        (URL, Some("7"), novo),
        (URL, Some("8"), URL),
        (URL, None, URL),
        (outro_servidor, Some("7"), outro_servidor),
    ] {
        let db = db_with(url, id).await;
        sync_names(&db, &conta(), &lista).await;
        assert_eq!(
            stored(&db),
            vec![(esperado.to_string(), id.map(String::from)); 2]
        );
    }
}

#[test]
fn situacao_na_listagem() {
    let status = |stored, lookup| describe(stored, URL, lookup, None, true).status;
    assert_eq!(
        status(None, found("7", "dono/antigo")),
        GitRepoRefStatus::Ready
    );
    assert_eq!(
        status(Some("7"), found("7", "dono/antigo")),
        GitRepoRefStatus::Pinned
    );
    assert_eq!(
        status(Some("7"), found("7", "org/novo")),
        GitRepoRefStatus::Renamed
    );
    assert_eq!(
        status(Some("7"), Lookup::NotFound),
        GitRepoRefStatus::NotFound
    );
    assert_eq!(
        status(Some("7"), Lookup::Unauthorized),
        GitRepoRefStatus::Unavailable
    );
}

#[test]
fn so_avisa_quando_o_deploy_vai_mesmo_falhar() {
    use GitRepoRefHealth::{Attention, Broken, Ok};
    let health = |stored, lookup, by_name, conclusive| {
        describe(stored, URL, lookup, by_name, conclusive).health
    };
    let fora = || Lookup::Unavailable("sem rede".into());
    assert_eq!(health(Some("7"), found("7", "org/novo"), None, true), Ok);
    assert_eq!(health(None, found("7", "org/novo"), None, true), Attention);
    assert_eq!(health(Some("7"), fora(), None, true), Ok);
    for recusa in [Lookup::NotFound, Lookup::Unauthorized] {
        assert_eq!(health(Some("7"), recusa.clone(), None, true), Broken);
        // O clone usa outra credencial: a recusa não prova nada.
        assert_eq!(health(Some("7"), recusa, None, false), Ok);
    }
    let outro = Some(found("8", "dono/antigo"));
    assert_eq!(health(Some("7"), Lookup::NotFound, outro, false), Broken);
}

#[test]
fn recusa_so_vale_com_a_credencial_do_clone() {
    let origem = |url: &str, credentials: Option<&str>| RepoOrigin {
        url: url.into(),
        repo_id: None,
        provider_id: None,
        credentials: credentials.map(String::from),
        project_id: "p1".into(),
    };
    let access = |kind| Access {
        api: api("http://x", kind),
        provider: None,
    };
    let (gh, gitea) = (GitProviderKind::Github, GitProviderKind::Gitea);
    assert!(is_conclusive(&access(gh), &origem(URL, None)));
    assert!(is_conclusive(&access(gh), &origem(URL, Some("TOKEN"))));
    assert!(!is_conclusive(&access(gitea), &origem(URL, Some("SENHA"))));
    let com_senha = origem("https://u:s@github.com/o/r.git", None);
    assert!(!is_conclusive(&access(gh), &com_senha));
}

#[tokio::test]
async fn mesmo_repositorio_custa_uma_consulta() {
    let (base, seen) = fake(&[("/repositories/7", 200, r#"{"id":7,"full_name":"o/r"}"#)]).await;
    let db = db_with(URL, None).await;
    let secrets = SecretsManager::new(db.clone()).unwrap();
    let mut cache = LookupCache::default();
    for _ in 0..3 {
        let mut access = Access {
            api: api(&base, GitProviderKind::Github),
            provider: None,
        };
        let got = cache.get(&db, &secrets, &mut access, Wanted::Id("7")).await;
        assert_eq!(got, found("7", "o/r"));
    }
    assert_eq!(seen.lock().unwrap().len(), 1);
}

/// Contra o GitHub de verdade: `repos fix` acompanha o rename, e um formulário velho não o desfaz.
#[tokio::test]
#[ignore = "usa a rede"]
async fn github_de_verdade_acompanha_o_nome() {
    // `github/hub` foi `defunkt/hub`: o nome antigo redireciona para o mesmo ID.
    let velha = "https://github.com/defunkt/hub.git";
    let db = db_with(velha, None).await;
    let secrets = SecretsManager::new(db.clone()).unwrap();
    let id = check_all(&db, &secrets).await[0].repo_id.clone().unwrap();
    // Só por URL e já renomeado: uma passada grava o ID e o nome.
    let pin = GitRepoPin {
        id: "s1".into(),
        is_job: false,
        repo_id: id.clone(),
    };
    pin_reviewed(&db, &secrets, &[pin]).await[0]
        .1
        .as_ref()
        .unwrap();
    assert_ne!(stored(&db)[0].0, velha);
    assert_eq!(stored(&db)[0].1.as_deref(), Some(id.as_str()));
    let db = db_with(velha, Some(&id)).await;
    let rows = check_all(&db, &secrets).await;
    assert_eq!(rows[0].status, GitRepoRefStatus::Renamed, "{rows:?}");
    let pins: Vec<_> = rows
        .iter()
        .map(|r| GitRepoPin {
            id: r.id.clone(),
            is_job: r.is_job,
            repo_id: id.clone(),
        })
        .collect();
    for (_, result) in pin_reviewed(&db, &secrets, &pins).await {
        result.unwrap();
    }
    let atual = stored(&db)[0].0.clone();
    assert_ne!(atual, velha);

    let (_, _, gravada) = origins(&db).remove(0);
    let com = |url: &str| RepoOrigin {
        url: url.into(),
        ..gravada.clone()
    };
    assert!(is_former_address(&db, &secrets, &gravada, &com(velha)).await);
    assert!(
        !is_former_address(
            &db,
            &secrets,
            &gravada,
            &com("https://github.com/cli/cli.git")
        )
        .await
    );
    assert!(!is_former_address(&db, &secrets, &gravada, &com(&atual)).await);
}

/// Contra o GitHub de verdade (`cargo test -- --ignored`): grava pelo nome e resolve um rename pelo ID.
#[tokio::test]
#[ignore = "usa a rede"]
async fn github_de_verdade_acha_o_repositorio_pelo_id() {
    let db = db_with("https://github.com/cli/cli.git", None).await;
    let secrets = SecretsManager::new(db.clone()).unwrap();
    let rows = check_all(&db, &secrets).await;
    assert_eq!(rows[0].status, GitRepoRefStatus::Ready, "{rows:?}");
    let pins: Vec<_> = rows
        .iter()
        .map(|r| GitRepoPin {
            id: r.id.clone(),
            is_job: r.is_job,
            repo_id: r.repo_id.clone().unwrap(),
        })
        .collect();
    for (_, result) in pin_reviewed(&db, &secrets, &pins).await {
        result.unwrap();
    }
    assert_eq!(stored(&db)[0].1.as_deref(), Some("212613049"));

    // Faz de conta que a URL gravada é de antes de um rename.
    let velha = "https://github.com/cli/nome-antigo-que-nao-existe.git";
    let db = db_with(velha, Some("212613049")).await;
    for (owner, _, origin) in origins(&db) {
        let r = resolve_for_clone(&db, &secrets, &owner, &origin)
            .await
            .unwrap();
        assert_eq!(r.url, "https://github.com/cli/cli.git");
    }
    assert!(
        stored(&db)
            .iter()
            .all(|(url, _)| url == "https://github.com/cli/cli.git")
    );
}
