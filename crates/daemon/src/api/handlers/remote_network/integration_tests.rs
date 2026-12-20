//! Dois daemons de verdade em `127.0.0.1` (sem Docker): o caso de aceitação do plano — a chave de
//! `servico-z` no rustploy-2 chega ao `servico-y` do rustploy-1 sem o valor passar por cliente.

use crate::bootstrap::state::AppState;
use crate::domain::{RemoteSecretLocation, RemoteServerStatus};
use crate::protocol::{Command, Response, SecretKind, SecretOnExists};
use base64::Engine;

async fn daemon(token: &str) -> (AppState, u16) {
    let tmp = std::env::temp_dir().join(format!("rustploy-rede-{}", ulid::Ulid::new()));
    let mut config = crate::platform::config::RustployConfig::default();
    let port = {
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        probe.local_addr().unwrap().port()
    };
    config.api.bind_address = "127.0.0.1".into();
    config.api.port = port;
    config.api.token = Some(token.into());
    config.api.domain = None;
    let db = std::sync::Arc::new(crate::store::connect(&tmp).await.unwrap());
    db.seed_project_for_test("p1");
    db.seed_service_for_test("p1", "s1");
    db.seed_service_for_test("p1", "s2");
    let secrets =
        std::sync::Arc::new(crate::platform::secrets::SecretsManager::new(db.clone()).unwrap());
    let tls = std::sync::Arc::new(
        crate::features::ingress::TlsManager::new(tmp.join("certs"), config.ingress.acme.clone())
            .unwrap(),
    );
    let state = AppState::new(
        db,
        std::sync::Arc::new(crate::engine::DockerClient::for_tests()),
        std::sync::Arc::new(crate::features::ingress::IngressController::new()),
        std::sync::Arc::new(crate::platform::event_bus::EventBus::new()),
        secrets,
        tls,
        tmp.join("db"),
        tmp.join("backup"),
        30,
        config.api.clone(),
        &config.update,
        None,
        None,
    );
    tokio::spawn(crate::api::http::run(state.clone(), config.api, None));
    for _ in 0..50 {
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    (state, port)
}

fn access_key(port: u16, token: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(format!("127.0.0.1:{port}::{token}"))
}

async fn call(state: &AppState, command: Command) -> Response {
    Box::pin(crate::api::dispatch::dispatch(state.clone(), command)).await
}

#[tokio::test]
async fn cadastra_le_e_copia_a_chave_entre_dois_daemons_sem_revelar() {
    let (rustploy_1, _) = daemon("token-um").await;
    let (rustploy_2, port_2) = daemon("token-dois").await;

    // Token errado: não grava.
    let recusado = call(
        &rustploy_1,
        Command::RemoteServerSave {
            id: None,
            name: None,
            access_key: Some(access_key(port_2, "errado")),
            scheme: None,
        },
    )
    .await;
    assert!(
        matches!(&recusado, Response::Err { code, .. } if code == "RemoteUnauthorized"),
        "{recusado:?}"
    );
    assert!(rustploy_1.db.infra().snapshot().remotes.is_empty());

    // Sem esquema: https não responde (é http puro), cai para http e grava o que respondeu.
    let server = match call(
        &rustploy_1,
        Command::RemoteServerSave {
            id: None,
            name: Some("rustploy-2".into()),
            access_key: Some(access_key(port_2, "token-dois")),
            scheme: None,
        },
    )
    .await
    {
        Response::RemoteServer(server) => *server,
        other => panic!("{other:?}"),
    };
    assert_eq!(server.last_status, RemoteServerStatus::Reachable);
    assert_eq!(server.scheme, crate::domain::RemoteServerScheme::Http);
    assert_eq!(
        server.secrets_public_key.as_deref(),
        Some(rustploy_2.secrets.public_key().as_str())
    );
    let infra = rustploy_1.db.infra().snapshot();
    assert!(crate::platform::secrets::is_enc(
        &infra.remotes[0].api_token_enc
    ));
    let listed =
        serde_json::to_string(&call(&rustploy_1, Command::RemoteServerList).await).unwrap();
    assert!(!listed.contains("token-dois"), "a lista não leva o token");

    // Leitura remota.
    match call(
        &rustploy_1,
        Command::RemoteRpc {
            remote_server_id: server.id.clone(),
            command: Box::new(Command::ServiceList {
                project_id: "p1".into(),
            }),
        },
    )
    .await
    {
        Response::Services(services) => assert_eq!(services.len(), 2),
        other => panic!("{other:?}"),
    }
    // Revelar não atravessa.
    let revelar = call(
        &rustploy_1,
        Command::RemoteRpc {
            remote_server_id: server.id.clone(),
            command: Box::new(Command::SecretReveal {
                project_id: "p1".into(),
                service_id: None,
                job_id: None,
                name: "X".into(),
            }),
        },
    )
    .await;
    assert!(matches!(&revelar, Response::Err { code, .. } if code == "RemoteCommandNotAllowed"));

    // A chave nasce em rustploy-2/s1 e chega a rustploy-1/s2.
    let copied = match call(
        &rustploy_1,
        Command::RemoteSecretCopy {
            source: RemoteSecretLocation {
                remote_server_id: Some(server.id.clone()),
                project_id: "p1".into(),
                service_id: Some("s1".into()),
            },
            destination: RemoteSecretLocation {
                remote_server_id: None,
                project_id: "p1".into(),
                service_id: Some("s2".into()),
            },
            name: "SERVICE_Z_API_KEY".into(),
            destination_name: None,
            generate_if_missing: true,
            kind: SecretKind::Hex,
            on_exists: SecretOnExists::Fail,
        },
    )
    .await
    {
        Response::RemoteSecretCopied(result) => result,
        other => panic!("{other:?}"),
    };
    assert!(copied.generated_at_source && copied.created);
    assert_eq!(
        copied.steps,
        ["public_key", "generate", "seal", "store", "verify"]
    );
    let na_origem = rustploy_2
        .secrets
        .get_scoped("p1", Some("s1"), "SERVICE_Z_API_KEY")
        .await
        .unwrap();
    let no_destino = rustploy_1
        .secrets
        .get_scoped("p1", Some("s2"), "SERVICE_Z_API_KEY")
        .await
        .unwrap();
    assert_eq!(na_origem, no_destino);
    assert!(
        !format!("{copied:?}").contains(&na_origem),
        "a resposta não leva o valor"
    );

    // E o caminho inverso: daqui para lá, mantendo (Keep confere a impressão).
    match call(
        &rustploy_1,
        Command::RemoteSecretCopy {
            source: RemoteSecretLocation {
                remote_server_id: None,
                project_id: "p1".into(),
                service_id: Some("s2".into()),
            },
            destination: RemoteSecretLocation {
                remote_server_id: Some(server.id.clone()),
                project_id: "p1".into(),
                service_id: Some("s1".into()),
            },
            name: "SERVICE_Z_API_KEY".into(),
            destination_name: None,
            generate_if_missing: false,
            kind: SecretKind::Hex,
            on_exists: SecretOnExists::Keep,
        },
    )
    .await
    {
        Response::RemoteSecretCopied(result) => {
            assert!(!result.created);
            assert_eq!(result.fingerprint, copied.fingerprint);
        }
        other => panic!("{other:?}"),
    }

    // Remote link em s2: prévia, gravação e as variáveis que o deploy entrega.
    let plan = match call(
        &rustploy_1,
        Command::RemoteLinkPlan {
            service_id: "s2".into(),
            remote_server_id: server.id.clone(),
            remote_project_id: "p1".into(),
            remote_service_id: "s1".into(),
            endpoint: Some(crate::domain::RemoteEndpoint {
                kind: crate::domain::RemoteEndpointKind::HttpsDomain,
                host: "rustploy-2.example.com".into(),
                port: 443,
            }),
            env_prefix: Some("SERVICE_Z".into()),
            env_names: Default::default(),
            secret_name: None,
        },
    )
    .await
    {
        Response::RemoteLinkPlan(plan) => *plan,
        other => panic!("{other:?}"),
    };
    assert!(plan.local_secret_exists, "a chave já foi copiada");
    assert_eq!(plan.link.secret_name, "SERVICE_Z_API_KEY");
    let names: Vec<&str> = plan.env.iter().map(|env| env.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "SERVICE_Z_URL",
            "SERVICE_Z_HOST",
            "SERVICE_Z_PORT",
            "SERVICE_Z_API_KEY"
        ]
    );
    assert!(
        plan.env
            .iter()
            .all(|env| env.value.as_deref() != Some(na_origem.as_str()))
    );
    match call(
        &rustploy_1,
        Command::RemoteLinkSet {
            service_id: "s2".into(),
            link: plan.link.clone(),
            allow_plain: false,
        },
    )
    .await
    {
        Response::Service(service) => assert_eq!(service.spec.remote_links.len(), 1),
        other => panic!("{other:?}"),
    }
    let s2 = crate::store::services::get(&rustploy_1.db, "s2")
        .await
        .unwrap()
        .unwrap();
    let env: std::collections::HashMap<String, String> =
        crate::features::deploy::env_resolve::remote_link_env(&rustploy_1.secrets, &s2)
            .await
            .unwrap()
            .into_iter()
            .collect();
    assert_eq!(env["SERVICE_Z_URL"], "https://rustploy-2.example.com");
    assert_eq!(env["SERVICE_Z_API_KEY"], na_origem);
    let yml: String = {
        let tree = rustploy_1.db.infra().tree();
        tree.list()
            .unwrap()
            .iter()
            .map(|rel| String::from_utf8_lossy(&tree.read(rel).unwrap().unwrap()).into_owned())
            .collect()
    };
    assert!(
        !yml.contains(&na_origem) && !yml.contains("token-dois"),
        "nada em claro no YAML"
    );

    // Cadastro removido: os comandos remotos dizem que não existe.
    assert!(matches!(
        call(
            &rustploy_1,
            Command::RemoteServerDelete {
                id: server.id.clone()
            }
        )
        .await,
        Response::Ok
    ));
    assert!(matches!(
        call(&rustploy_1, Command::RemoteServerTest { id: server.id }).await,
        Response::Err { code, .. } if code == "RemoteServerNotFound"
    ));
}

#[tokio::test]
async fn exportar_para_ca_leva_os_secrets_do_servico_remoto() {
    use crate::domain::{EnvVar, EnvVarValue};
    let (rustploy_1, _) = daemon("token-um").await;
    let (rustploy_2, port_2) = daemon("token-dois").await;
    let server = match call(
        &rustploy_1,
        Command::RemoteServerSave {
            id: None,
            name: Some("rustploy-2".into()),
            access_key: Some(access_key(port_2, "token-dois")),
            scheme: None,
        },
    )
    .await
    {
        Response::RemoteServer(server) => *server,
        other => panic!("{other:?}"),
    };

    // s1 lá usa três secrets: um do serviço, um do projeto, um que já existe aqui diferente.
    rustploy_2
        .db
        .infra()
        .update(|st| {
            let service = st.projects[0]
                .services
                .iter_mut()
                .find(|s| s.id == "s1")
                .unwrap();
            for (key, name) in [
                ("DB_PASSWORD", "DB_PASSWORD"),
                ("SENTRY_DSN", "SENTRY_DSN"),
                ("TOKEN", "SHARED_TOKEN"),
            ] {
                service.spec.env_vars.push(EnvVar {
                    key: key.into(),
                    value: EnvVarValue::Secret(name.into()),
                });
            }
            service.spec.env_vars.push(EnvVar {
                key: "PLAIN".into(),
                value: EnvVarValue::Plain("x".into()),
            });
            Ok(())
        })
        .unwrap();
    let secrets_2 = &rustploy_2.secrets;
    secrets_2
        .set_scoped("p1", Some("s1"), "DB_PASSWORD", "senha-do-servico")
        .await
        .unwrap();
    secrets_2
        .set("p1", "DB_PASSWORD", "senha-do-projeto")
        .await
        .unwrap();
    secrets_2.set("p1", "SENTRY_DSN", "dsn-lá").await.unwrap();
    secrets_2
        .set("p1", "SHARED_TOKEN", "o-de-lá")
        .await
        .unwrap();
    rustploy_1
        .secrets
        .set("p1", "SHARED_TOKEN", "o-daqui")
        .await
        .unwrap();

    let items = match call(
        &rustploy_1,
        Command::RemoteServiceSecretsCopy {
            remote_server_id: server.id.clone(),
            remote_service_id: "s1".into(),
            project_id: "p1".into(),
            on_exists: None,
        },
    )
    .await
    {
        Response::RemoteServiceSecretsCopied(items) => items,
        other => panic!("{other:?}"),
    };
    let names: Vec<&str> = items.iter().map(|item| item.name.as_str()).collect();
    assert_eq!(names, ["DB_PASSWORD", "SENTRY_DSN", "SHARED_TOKEN"]);
    assert_eq!(items[0].source_scope, "service");
    assert_eq!(items[1].source_scope, "project");
    assert!(items[0].created && items[1].created && items[0].error.is_none());
    assert!(items[2].error.as_deref().unwrap().contains("outro valor"));
    let local = &rustploy_1.secrets;
    assert_eq!(
        local.get_raw("p1", "DB_PASSWORD").await.unwrap(),
        "senha-do-servico",
        "o do serviço vale antes do do projeto"
    );
    assert_eq!(local.get_raw("p1", "SENTRY_DSN").await.unwrap(), "dsn-lá");
    assert_eq!(
        local.get_raw("p1", "SHARED_TOKEN").await.unwrap(),
        "o-daqui"
    );
    assert!(!format!("{items:?}").contains("senha-do-servico"));

    // De novo: idempotente (Keep confere e não regrava).
    match call(
        &rustploy_1,
        Command::RemoteServiceSecretsCopy {
            remote_server_id: server.id,
            remote_service_id: "s1".into(),
            project_id: "p1".into(),
            on_exists: None,
        },
    )
    .await
    {
        Response::RemoteServiceSecretsCopied(items) => {
            assert!(!items[0].created && items[0].error.is_none());
        }
        other => panic!("{other:?}"),
    }
}
