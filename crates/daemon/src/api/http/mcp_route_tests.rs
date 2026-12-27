//! O `/mcp` pela porta HTTPS do ingress, com TLS e API de verdade (sem Docker).

use super::*;
use crate::features::ingress::{IngressController, TlsManager, proxy::start_proxy};
use crate::platform::config::RustployConfig;
use std::time::Duration;

const DOMAIN: &str = "rp.exemplo.test";
const TOKEN: &str = "token-da-api";

struct Server {
    ingress: Arc<IngressController>,
    https_port: u16,
    http_port: u16,
    client: reqwest::Client,
}

fn free_port() -> u16 {
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    probe.local_addr().unwrap().port()
}

/// Ingress com certificado autoassinado para `DOMAIN` e a API montada a partir de `[api]`.
async fn server(change: impl FnOnce(&mut ApiConfig)) -> Server {
    let tmp = std::env::temp_dir().join(format!("rustploy-mcp-443-{}", ulid::Ulid::new()));
    let cert_dir = tmp.join("certs").join(DOMAIN);
    std::fs::create_dir_all(&cert_dir).unwrap();
    let cert = rcgen::generate_simple_self_signed(vec![DOMAIN.to_string()]).unwrap();
    std::fs::write(cert_dir.join("cert.pem"), cert.cert.pem()).unwrap();
    std::fs::write(cert_dir.join("key.pem"), cert.signing_key.serialize_pem()).unwrap();

    let mut config = RustployConfig::default();
    config.api.bind_address = "0.0.0.0".into();
    config.api.token = Some(TOKEN.into());
    config.api.domain = Some(DOMAIN.into());
    config.api.mcp_on_https = true;
    change(&mut config.api);

    let db = Arc::new(crate::store::connect(&tmp).await.unwrap());
    let secrets = Arc::new(crate::platform::secrets::SecretsManager::new(db.clone()).unwrap());
    let tls = Arc::new(TlsManager::new(tmp.join("certs"), config.ingress.acme.clone()).unwrap());
    let ingress = Arc::new(IngressController::new());
    let state = AppState::new(
        db,
        Arc::new(crate::engine::DockerClient::for_tests()),
        ingress.clone(),
        Arc::new(crate::platform::event_bus::EventBus::new()),
        secrets,
        tls.clone(),
        tmp.join("db"),
        tmp.join("backup"),
        30,
        config.api.clone(),
        &config.update,
        None,
        None,
    );
    let (http_port, https_port) = (free_port(), free_port());
    let route = mcp_route(state, &config.api, build_auth(&config.api));
    tokio::spawn(start_proxy(
        ingress.table_handle(),
        http_port,
        https_port,
        Some(tls),
        route,
        None,
    ));
    for port in [http_port, https_port] {
        for _ in 0..100 {
            if tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .is_ok()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    let client = reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .redirect(reqwest::redirect::Policy::none())
        .resolve(DOMAIN, ([127, 0, 0, 1], 0).into())
        .build()
        .unwrap();
    Server {
        ingress,
        https_port,
        http_port,
        client,
    }
}

impl Server {
    async fn list_tools(&self, token: Option<&str>) -> (u16, String) {
        let mut req = self
            .client
            .post(format!("https://{DOMAIN}:{}/mcp", self.https_port))
            .header("content-type", "application/json")
            .body(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#);
        if let Some(token) = token {
            req = req.bearer_auth(token);
        }
        let resp = req.send().await.unwrap();
        (resp.status().as_u16(), resp.text().await.unwrap())
    }

    async fn get(&self, path: &str) -> u16 {
        let url = format!("https://{DOMAIN}:{}{path}", self.https_port);
        let req = self.client.get(url).bearer_auth(TOKEN);
        req.send().await.unwrap().status().as_u16()
    }
}

#[tokio::test]
async fn mcp_responde_na_https_com_o_token_da_api() {
    let server = server(|_| {}).await;
    let (status, body) = server.list_tools(Some(TOKEN)).await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("list_services"), "{body}");
    assert_eq!(server.list_tools(None).await.0, 401);
    assert_eq!(server.list_tools(Some("errado")).await.0, 401);
}

#[tokio::test]
async fn so_o_mcp_sai_pela_https() {
    let server = server(|_| {}).await;
    for path in [
        "/",
        "/index.html",
        "/api/rpc",
        "/api/version",
        "/api/access-key",
        "/api/login",
        "/.well-known/oauth-protected-resource",
        "/.well-known/oauth-authorization-server",
        "/mcp/",
        "/mcp/x",
        "//mcp",
    ] {
        assert_eq!(server.get(path).await, 404, "{path}");
    }
    // Existe, mas só por POST.
    assert_eq!(server.get("/mcp").await, 405);
}

/// O token não pode passar em claro: na porta HTTP só há o redirecionamento de sempre.
#[tokio::test]
async fn na_porta_http_o_mcp_so_redireciona() {
    let server = server(|_| {}).await;
    let url = format!("http://{DOMAIN}:{}/mcp", server.http_port);
    let resp = server.client.post(url).bearer_auth(TOKEN).send().await;
    assert_eq!(resp.unwrap().status().as_u16(), 301);
}

#[tokio::test]
async fn sem_as_condicoes_o_mcp_nao_e_publicado() {
    let off: [fn(&mut ApiConfig); 5] = [
        |api| api.mcp_on_https = false,
        |api| api.bind_address = "127.0.0.1".into(),
        |api| api.token = None,
        |api| api.enabled = false,
        |api| api.token = Some("  ".into()),
    ];
    for change in off {
        let server = server(change).await;
        assert_eq!(server.list_tools(Some(TOKEN)).await.0, 404);
    }
    let mut api = ApiConfig {
        bind_address: "0.0.0.0".into(),
        token: Some(TOKEN.into()),
        mcp_on_https: true,
        ..Default::default()
    };
    assert_eq!(api.mcp_https_url(443), None, "sem domínio não há endereço");
    api.domain = Some(DOMAIN.into());
    let url = api.mcp_https_url(443);
    assert_eq!(url.as_deref(), Some("https://rp.exemplo.test/mcp"));
}

/// Quem já tem um serviço no domínio da API continua com ele; sem o serviço, a API assume na hora.
#[tokio::test]
async fn servico_no_mesmo_dominio_vem_antes_e_a_api_assume_quando_ele_sai() {
    let server = server(|_| {}).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let backend = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let svc = service_fn(|_: Request<Incoming>| async {
                Ok::<_, Infallible>(text(StatusCode::OK, "do servico"))
            });
            tokio::spawn(
                hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), svc),
            );
        }
    });
    server.ingress.upsert_route(DOMAIN, vec![backend], "svc_1");
    let (_, body) = server.list_tools(Some(TOKEN)).await;
    assert_eq!(body, "do servico");

    server.ingress.remove_route(DOMAIN);
    let (status, body) = server.list_tools(Some(TOKEN)).await;
    assert_eq!(status, 200);
    assert!(body.contains("list_services"), "{body}");
}

/// Com uma chave mestra, o `token` é a chave de visitante e tem os limites dela também aqui.
#[tokio::test]
async fn chave_de_visitante_tem_os_mesmos_limites() {
    let server = server(|api| {
        api.master_token = Some("chave-mestra".into());
        api.visitor_level = Some("observer".into());
    })
    .await;
    let create = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"rpc","arguments":{"command":{"ProjectCreate":{"name":"p","description":null}}}}}"#;
    let mut refused = Vec::new();
    for token in [TOKEN, "chave-mestra"] {
        let resp = server
            .client
            .post(format!("https://{DOMAIN}:{}/mcp", server.https_port))
            .bearer_auth(token)
            .body(create)
            .send()
            .await
            .unwrap();
        let reply: serde_json::Value = resp.json().await.unwrap();
        refused.push(reply["result"]["isError"].as_bool().unwrap_or(false));
    }
    assert_eq!(refused, [true, false], "visitante recusado, mestra aceita");
}

/// O aviso de 401 tem de mostrar quem tentou, não o próprio servidor.
#[tokio::test]
async fn a_api_recebe_o_endereco_do_cliente() {
    let seen = Arc::new(std::sync::Mutex::new(None));
    let route = {
        let seen = seen.clone();
        ApiRoute::new(DOMAIN, move |_, peer| {
            *seen.lock().unwrap() = Some(peer);
            async { text(StatusCode::OK, "ok") }
        })
    };
    let tmp = std::env::temp_dir().join(format!("rustploy-mcp-peer-{}", ulid::Ulid::new()));
    let cert_dir = tmp.join(DOMAIN);
    std::fs::create_dir_all(&cert_dir).unwrap();
    let cert = rcgen::generate_simple_self_signed(vec![DOMAIN.to_string()]).unwrap();
    std::fs::write(cert_dir.join("cert.pem"), cert.cert.pem()).unwrap();
    std::fs::write(cert_dir.join("key.pem"), cert.signing_key.serialize_pem()).unwrap();
    let acme = RustployConfig::default().ingress.acme;
    let tls = Arc::new(TlsManager::new(tmp, acme).unwrap());
    let ingress = IngressController::new();
    let port = free_port();
    tokio::spawn(start_proxy(
        ingress.table_handle(),
        free_port(),
        port,
        Some(tls),
        Some(route),
        None,
    ));
    let client = reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .local_address(std::net::IpAddr::from([127, 0, 0, 9]))
        .resolve(DOMAIN, ([127, 0, 0, 1], 0).into())
        .build()
        .unwrap();
    for _ in 0..100 {
        let sent = client.post(format!("https://{DOMAIN}:{port}/mcp")).send();
        if sent.await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let peer: std::net::SocketAddr = seen.lock().unwrap().expect("a API não foi chamada");
    assert_eq!(peer.ip().to_string(), "127.0.0.9");
}
