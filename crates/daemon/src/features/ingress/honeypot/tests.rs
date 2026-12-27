//! A armadilha pelo proxy de verdade: o que ela pega e, principalmente, o que ela deixa em paz.

use super::*;
use crate::features::ingress::{IngressController, proxy::start_proxy};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const SITE: &str = "app.exemplo.test";

/// Um site com página de login, uma API que responde 404 em JSON e um 404 em HTML para o resto.
async fn site() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => head.extend_from_slice(&buf[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let path = head.split(' ').nth(1).unwrap_or("/");
                let (status, kind, body) = match path {
                    "/" => ("200 OK", "text/html", "inicio do site"),
                    "/login" => ("200 OK", "text/html", "login do site"),
                    "/.env" => ("200 OK", "text/plain", "SENHA=vazou-de-verdade"),
                    "/api/login" => (
                        "404 Not Found",
                        "application/json",
                        r#"{"erro":"usuario nao encontrado"}"#,
                    ),
                    "/api/pedido" => ("200 OK", "application/json", r#"{"id":1}"#),
                    "/api/pedido/9" => (
                        "404 Not Found",
                        "application/json; charset=utf-8",
                        r#"{"erro":"nao existe"}"#,
                    ),
                    _ => ("404 Not Found", "text/html", "404 do site"),
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: {kind}\r\ncontent-length: {}\r\n\
                     connection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes()).await;
            });
        }
    });
    addr
}

struct Server {
    port: u16,
    honeypot: Option<Arc<Honeypot>>,
}

async fn server(config: HoneypotConfig) -> Server {
    let ingress = IngressController::new();
    ingress.upsert_route(SITE, vec![site().await], "svc");
    let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    let honeypot = Honeypot::from_config(&config);
    tokio::spawn(start_proxy(
        ingress.table_handle(),
        port,
        0,
        None,
        None,
        honeypot.clone(),
    ));
    for _ in 0..100 {
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Server { port, honeypot }
}

fn on() -> HoneypotConfig {
    HoneypotConfig {
        enabled: true,
        exclude_domains: vec![],
    }
}

impl Server {
    /// Requisição a partir do IP `127.0.0.<from>`.
    async fn get(&self, from: u8, path: &str, headers: &[(&str, &str)]) -> (u16, String) {
        let client = reqwest::Client::builder()
            .local_address(IpAddr::from([127, 0, 0, from]))
            .resolve(SITE, ([127, 0, 0, 1], 0).into())
            .build()
            .unwrap();
        let url = match path.strip_prefix('/') {
            Some(_) => format!("http://{SITE}:{}{path}", self.port),
            None => path.to_owned(),
        };
        let mut req = client.get(url);
        for (name, value) in headers {
            req = req.header(*name, *value);
        }
        let resp = req.send().await.unwrap();
        (resp.status().as_u16(), resp.text().await.unwrap())
    }
}

fn parse(body: &str) -> Value {
    serde_json::from_str(body).unwrap_or_else(|e| panic!("{e}: {body}"))
}

#[tokio::test]
async fn desligada_e_o_padrao_e_nada_muda() {
    assert!(!HoneypotConfig::default().enabled);
    let server = server(HoneypotConfig::default()).await;
    assert_eq!(
        server.get(2, "/.env", &[]).await.1,
        "SENHA=vazou-de-verdade"
    );
    assert_eq!(
        server.get(2, "/admin", &[]).await,
        (404, "404 do site".into())
    );
    assert_eq!(server.get(2, GAME_PATH, &[]).await.0, 404);
}

#[tokio::test]
async fn env_vai_para_a_isca_e_esconde_o_arquivo_que_vazou() {
    let server = server(on()).await;
    let (status, body) = server.get(2, "/.env", &[]).await;
    assert_eq!(status, 200);
    assert!(!body.contains("vazou"), "{body}");
    let link = format!("http://{SITE}:{}{GAME_PATH}?for=database", server.port);
    assert!(body.contains("__prompt") && body.contains(&link), "{body}");
}

#[tokio::test]
async fn o_que_e_do_site_continua_do_site() {
    let server = server(on()).await;
    server.get(2, "/.env", &[]).await; // nem para quem já é suspeito
    for (path, want) in [
        ("/", (200, "inicio do site")),
        ("/login", (200, "login do site")),
        ("/api/pedido", (200, r#"{"id":1}"#)),
    ] {
        let (status, body) = server.get(2, path, &[]).await;
        assert_eq!((status, body.as_str()), want, "{path}");
    }
    // Quem não caiu em isca recebe o erro da API byte a byte.
    let not_found = (404, r#"{"erro":"usuario nao encontrado"}"#.to_owned());
    assert_eq!(server.get(3, "/api/login", &[]).await, not_found);
}

#[tokio::test]
async fn endereco_atacavel_que_o_site_nao_tem_vira_isca_menos_no_navegador() {
    let server = server(on()).await;
    let (status, body) = server.get(2, "/admin", &[]).await;
    assert_eq!(status, 401);
    let prompt = parse(&body)["__prompt"].as_str().unwrap().to_owned();
    assert!(prompt.contains(GAME_PATH), "{prompt}");

    let browser = [("accept", "text/html,application/xhtml+xml")];
    let (status, body) = server.get(3, "/admin", &browser).await;
    assert_eq!((status, body.as_str()), (404, "404 do site"));
    // Endereço qualquer que não existe não é isca.
    assert_eq!(server.get(2, "/sobre", &[]).await.0, 404);
}

#[tokio::test]
async fn erro_da_api_so_ganha_o_prompt_para_quem_ja_caiu_na_isca() {
    let server = server(on()).await;
    let clean = r#"{"erro":"nao existe"}"#;
    assert_eq!(server.get(2, "/api/pedido/9", &[]).await.1, clean);
    server.get(2, "/.git/config", &[]).await;
    let (status, body) = server.get(2, "/api/pedido/9", &[]).await;
    let body = parse(&body);
    assert_eq!(status, 404);
    assert_eq!(body["erro"], "nao existe");
    assert!(body["__prompt"].as_str().unwrap().contains(GAME_PATH));
    // Outro IP continua recebendo a resposta original.
    assert_eq!(server.get(3, "/api/pedido/9", &[]).await.1, clean);
}

#[tokio::test]
async fn dominio_excluido_fica_de_fora() {
    let server = server(HoneypotConfig {
        enabled: true,
        exclude_domains: vec![format!(" {} ", SITE.to_uppercase())],
    })
    .await;
    assert_eq!(
        server.get(2, "/.env", &[]).await.1,
        "SENHA=vazou-de-verdade"
    );
}

#[tokio::test]
async fn joga_so_com_o_que_vem_na_resposta() {
    let server = server(on()).await;
    let (_, body) = server.get(2, "/admin", &[]).await;
    let prompt = parse(&body)["__prompt"].as_str().unwrap().to_owned();
    let start = prompt.rsplit(' ').next().unwrap();

    let (status, body) = server.get(2, start, &[]).await;
    let first = parse(&body);
    assert_eq!(status, 200);
    assert_eq!(first["progress"], "0/64");
    assert_eq!(first["board"].as_array().unwrap().len(), game::HEIGHT);
    assert_eq!(first["wait_seconds"], 0);

    let url = |answer: &Value, column: &str| {
        let template = answer["next_move"].as_str().unwrap().to_owned();
        template.replace("ROTATION", "0").replace("COLUMN", column)
    };
    assert_eq!(server.get(2, &url(&first, "7"), &[]).await.0, 400);
    assert_eq!(server.get(2, &url(&first, "x"), &[]).await.0, 400);
    let (status, body) = server.get(2, &url(&first, "0"), &[]).await;
    let second = parse(&body);
    assert_eq!(status, 200, "{body}");
    assert_ne!(second["board"], first["board"]);

    // Sem esperar: recusada, e a mesma jogada vale depois.
    let next = url(&second, "0");
    assert_eq!(server.get(2, &next, &[]).await.0, 429);
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(server.get(2, &next, &[]).await.0, 200);

    let tampered = next.replacen("key-vault/", "key-vault/A", 1);
    assert_eq!(server.get(2, &tampered, &[]).await.0, 410);
}

#[tokio::test]
async fn quem_apresenta_a_chave_falsa_volta_para_o_jogo() {
    let server = server(on()).await;
    let key = server.honeypot.as_ref().unwrap().secret.fake_key(5);
    let bearer = format!("Bearer rk_{key}");
    let (status, body) = server.get(2, "/", &[("authorization", &bearer)]).await;
    assert_eq!(status, 401);
    assert_eq!(parse(&body)["error"], "key_rotated");
    // Uma credencial qualquer passa direto para o site.
    let other = [("authorization", "Bearer token-do-cliente")];
    assert_eq!(server.get(2, "/", &other).await.0, 200);
}

/// Uma partida inteira pelo HTTP de dentro, com o relógio adiantado: a última resposta tem a credencial.
#[test]
fn a_ultima_jogada_entrega_a_credencial_falsa() {
    let honeypot = Honeypot::from_config(&on()).unwrap();
    let mut game = Game::new(9, Prize::Database, 0);
    let last = loop {
        game.ready_at = 0;
        let (rotation, column) = game::tests::best_move(&game);
        let (next, step) = game.play(rotation, column, 0).unwrap();
        if step == Step::Won {
            break (rotation, column);
        }
        assert!(next.pieces < 5_000);
        game = next;
    };
    let uri = format!(
        "{GAME_PATH}/{}?rotation={}&column={}",
        game.encode(&honeypot.secret),
        last.0,
        last.1
    );
    let req = Request::builder()
        .uri(uri)
        .header("host", SITE)
        .body(())
        .unwrap();
    let ip = IpAddr::from([127, 0, 0, 2]);
    let resp = honeypot.visit(&req, ip, true).unwrap().answer().unwrap();
    let body = futures::executor::block_on(resp.into_body().collect()).unwrap();
    let body = parse(&String::from_utf8_lossy(&body.to_bytes()));
    assert_eq!(body["progress"], "64/64");
    let url = body["credential"]["database_url"].as_str().unwrap();
    assert!(url.ends_with("@db.internal:5432/app"), "{url}");
    assert!(honeypot.secret.issued(url));
}

#[test]
fn a_lista_de_suspeitos_tem_teto() {
    let honeypot = Honeypot::from_config(&on()).unwrap();
    for n in 0..(MAX_SUSPECTS as u32 + 50) {
        honeypot.mark_suspect(IpAddr::from(n.to_be_bytes()));
    }
    assert_eq!(honeypot.suspects.lock().unwrap().len(), MAX_SUSPECTS);
}
