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
