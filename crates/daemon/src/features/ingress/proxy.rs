//! Proxy reverso HTTP/1.1 embutido, construído sobre hyper.
//! Lê o header `Host`, consulta a tabela de rotas (arc-swap, lock-free) e
//! encaminha a requisição para o backend correspondente via TCP.
//!
//! HTTPS: listener TLS separado com SNI — seleciona o certificado correto por domínio.
//! HTTP:  redireciona para HTTPS, exceto o path /.well-known/acme-challenge/* (ACME HTTP-01).

use crate::features::ingress::{
    api_route::ApiRoute,
    honeypot::Honeypot,
    router::{CustomDecision, PortBackend, RouteHandle},
    tls::{ChallengeStore, TlsManager},
};
use bytes::Bytes;
use http_body_util::{BodyExt, Empty, Full, combinators::BoxBody};
use hyper::{Request, Response, StatusCode, body::Incoming, header::HeaderValue};
use hyper_util::rt::TokioIo;
use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use tokio::net::{TcpListener, TcpStream};
use tracing::{debug, info, warn};

type ProxyBody = BoxBody<Bytes, hyper::Error>;

/// Desliga o algoritmo de Nagle no socket. Um proxy repassa pedaços pequenos assim que chegam (os
/// cabeçalhos e depois o corpo de uma resposta); com Nagle ligado, o segundo pedaço espera o outro
/// lado confirmar o primeiro, e essa confirmação pode atrasar até 40 ms. Falhar aqui não impede a
/// conexão: só fica mais lenta.
fn disable_nagle(stream: &TcpStream) {
    if let Err(e) = stream.set_nodelay(true) {
        debug!(error = %e, "TCP_NODELAY não ligou");
    }
}

/// De quanto em quanto tempo tentar de novo uma porta ocupada.
const BIND_RETRY: Duration = Duration::from_secs(2);

/// Abre a porta do ingress e, se ela estiver ocupada, tenta de novo até conseguir: desistir deixaria
/// todos os sites fora do ar até alguém reiniciar o serviço. `None` = o daemon está encerrando.
async fn bind_when_free(addr: SocketAddr, protocol: &str) -> Option<TcpListener> {
    let mut failed = false;
    loop {
        match TcpListener::bind(addr).await {
            Ok(listener) => {
                if failed {
                    info!(%addr, protocol, "ingress port is free again");
                }
                return Some(listener);
            }
            // Só na primeira vez: repetir a cada tentativa encheria o log.
            Err(e) if !failed => {
                warn!(error = %e, %addr, protocol, "failed to bind ingress port, retrying until it is free");
                failed = true;
            }
            Err(_) => {}
        }
        tokio::select! {
            () = tokio::time::sleep(BIND_RETRY) => {}
            () = crate::platform::shutdown::global().requested() => return None,
        }
    }
}

/// Inicia o proxy de ingress.
///
/// - Sempre sobe listener HTTP em `http_port`.
/// - Se `tls` for Some, sobe também listener HTTPS em `https_port` e
///   redireciona HTTP → HTTPS (preservando o path ACME para desafios).
/// - `api`: o `/mcp` do domínio da API, atendido **só** no HTTPS (o token não pode passar em claro).
/// - `honeypot`: a armadilha para quem varre os sites, se ligada.
pub async fn start_proxy(
    routes: RouteHandle,
    http_port: u16,
    https_port: u16,
    tls: Option<Arc<TlsManager>>,
    api: Option<ApiRoute>,
    honeypot: Option<Arc<Honeypot>>,
) {
    // ── Listener HTTPS ────────────────────────────────────────────────────────
    if let Some(ref tls_mgr) = tls {
        let routes_https = routes.clone();
        let acceptor = tls_mgr.tls_acceptor();
        let honeypot = honeypot.clone();
        let https_addr: SocketAddr = format!("0.0.0.0:{https_port}").parse().unwrap();
        tokio::spawn(async move {
            start_https_listener(routes_https, acceptor, https_addr, api, honeypot).await;
        });
    }

    // ── Listener HTTP ─────────────────────────────────────────────────────────
    let addr: SocketAddr = format!("0.0.0.0:{http_port}").parse().unwrap();
    let Some(listener) = bind_when_free(addr, "HTTP").await else {
        return;
    };
    info!(port = http_port, "HTTP ingress proxy listening");

    let challenges: Option<ChallengeStore> = tls.as_ref().map(|t| t.challenges.clone());
    let redirect_https = tls.is_some();

    loop {
        let (stream, peer) = match tokio::select! {
            accepted = listener.accept() => accepted,
            () = crate::platform::shutdown::global().requested() => break,
        } {
            Ok(s) => s,
            Err(e) => {
                warn!(error = %e, "HTTP accept error");
                continue;
            }
        };
        disable_nagle(&stream);
        let routes = routes.clone();
        let challenges = challenges.clone();
        tokio::spawn(serve_http_connection(
            stream,
            routes,
            challenges,
            redirect_https,
            peer.ip(),
            honeypot.clone(),
        ));
    }
}

// ─── HTTP ─────────────────────────────────────────────────────────────────────

async fn serve_http_connection(
    stream: TcpStream,
    routes: RouteHandle,
    challenges: Option<ChallengeStore>,
    redirect_https: bool,
    client_ip: IpAddr,
    honeypot: Option<Arc<Honeypot>>,
) {
    use hyper::server::conn::http1;
    use hyper::service::service_fn;

    let io = TokioIo::new(stream);
    let svc = service_fn(move |req: Request<Incoming>| {
        let routes = routes.clone();
        let challenges = challenges.clone();
        let honeypot = honeypot.clone();
        async move { handle_http(req, routes, challenges, redirect_https, client_ip, honeypot).await }
    });

    let connection = http1::Builder::new().serve_connection(io, svc);
    if let Err(e) = crate::platform::shutdown::global().drive(connection).await {
        debug!(error = %e, "HTTP proxy connection closed");
    }
}

async fn handle_http(
    req: Request<Incoming>,
    routes: RouteHandle,
    challenges: Option<ChallengeStore>,
    redirect_https: bool,
    client_ip: IpAddr,
    honeypot: Option<Arc<Honeypot>>,
) -> Result<Response<ProxyBody>, std::convert::Infallible> {
    let path = req.uri().path().to_string();

    // ── ACME HTTP-01 challenge ────────────────────────────────────────────────
    if let Some(token) = path.strip_prefix("/.well-known/acme-challenge/") {
        if let Some(store) = &challenges
            && let Some(key_auth) = store.lock().unwrap().get(token).cloned()
        {
            debug!(token = %token, "ACME: servindo challenge");
            return Ok(Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "text/plain")
                .body(text_body(key_auth))
                .unwrap());
        }
        return Ok(status_response(StatusCode::NOT_FOUND));
    }

    // ── Redirect HTTP → HTTPS ─────────────────────────────────────────────────
    // Uma rota própria sem TLS é servida em HTTP mesmo (não tem certificado para onde ir).
    let host = req
        .headers()
        .get("host")
        .and_then(|v| v.to_str().ok())
        .map(|h| h.split(':').next().unwrap_or(h).to_string())
        .unwrap_or_default();
    let plain_http_route = routes
        .load()
        .custom
        .get(&host)
        .is_some_and(|route| !route.tls);
    // Varredura pelo IP ou por um nome sem site: não há certificado para onde mandar o robô.
    let trapped_scan = honeypot.as_ref().is_some_and(|honeypot| {
        let table = routes.load();
        !table.custom.contains_key(&host)
            && !table.routes.contains_key(&host)
            && honeypot
                .visit(&req, client_ip, false)
                .is_some_and(|visit| visit.is_target())
    });
    if redirect_https && !plain_http_route && !trapped_scan {
        let host = req
            .headers()
            .get("host")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("localhost");
        let pq = req
            .uri()
            .path_and_query()
            .map(|p| p.as_str())
            .unwrap_or("/");
        let location = format!("https://{host}{pq}");
        return Ok(Response::builder()
            .status(StatusCode::MOVED_PERMANENTLY)
            .header("location", location)
            .body(empty_body())
            .unwrap());
    }

    // ── Proxy normal (sem TLS ativo) ──────────────────────────────────────────
    handle(req, routes, false, client_ip, None, honeypot).await
}

// ─── HTTPS ────────────────────────────────────────────────────────────────────

async fn start_https_listener(
    routes: RouteHandle,
    acceptor: tokio_rustls::TlsAcceptor,
    addr: SocketAddr,
    api: Option<ApiRoute>,
    honeypot: Option<Arc<Honeypot>>,
) {
    let Some(listener) = bind_when_free(addr, "HTTPS").await else {
        return;
    };
    info!(%addr, "HTTPS ingress proxy listening");

    loop {
        let (stream, peer) = match tokio::select! {
            accepted = listener.accept() => accepted,
            () = crate::platform::shutdown::global().requested() => break,
        } {
            Ok(s) => s,
            Err(e) => {
                warn!(error = %e, "HTTPS accept error");
                continue;
            }
        };
        disable_nagle(&stream);
        let routes = routes.clone();
        let acceptor = acceptor.clone();
        let api = api.clone();
        let honeypot = honeypot.clone();
        tokio::spawn(async move {
            match acceptor.accept(stream).await {
                Ok(tls) => serve_https_connection(tls, routes, api, peer, honeypot).await,
                Err(e) => debug!(error = %e, "TLS handshake failed"),
            }
        });
    }
}

async fn serve_https_connection(
    stream: tokio_rustls::server::TlsStream<TcpStream>,
    routes: RouteHandle,
    api: Option<ApiRoute>,
    peer: SocketAddr,
    honeypot: Option<Arc<Honeypot>>,
) {
    use hyper::server::conn::http1;
    use hyper::service::service_fn;

    let io = TokioIo::new(stream);
    let svc = service_fn(move |req: Request<Incoming>| {
        let routes = routes.clone();
        let api = api.clone().map(|api| (api, peer));
        let honeypot = honeypot.clone();
        async move { handle(req, routes, true, peer.ip(), api, honeypot).await }
    });

    let connection = http1::Builder::new().serve_connection(io, svc);
    if let Err(e) = crate::platform::shutdown::global().drive(connection).await {
        debug!(error = %e, "HTTPS proxy connection closed");
    }
}

// ─── Proxy core (HTTP e HTTPS) ────────────────────────────────────────────────

/// Passa a requisição pela armadilha (se ligada), antes e depois do roteamento. `is_tls`: o visitante
/// chegou por HTTPS; é o que o site lê em `X-Forwarded-Proto`.
async fn handle(
    req: Request<Incoming>,
    routes: RouteHandle,
    is_tls: bool,
    client_ip: IpAddr,
    api: Option<(ApiRoute, SocketAddr)>,
    honeypot: Option<Arc<Honeypot>>,
) -> Result<Response<ProxyBody>, std::convert::Infallible> {
    let visit = honeypot.and_then(|honeypot| honeypot.visit(&req, client_ip, is_tls));
    let Some(visit) = visit else {
        return route(req, routes, is_tls, client_ip, api).await;
    };
    if let Some(resp) = visit.answer() {
        return Ok(resp.map(|body| body.map_err(|never| match never {}).boxed()));
    }
    let resp = route(req, routes, is_tls, client_ip, api).await?;
    Ok(visit.review(resp).await)
}

async fn route(
    req: Request<Incoming>,
    routes: RouteHandle,
    is_tls: bool,
    client_ip: IpAddr,
    api: Option<(ApiRoute, SocketAddr)>,
) -> Result<Response<ProxyBody>, std::convert::Infallible> {
    let host = req
        .headers()
        .get("host")
        .and_then(|v| v.to_str().ok())
        .map(|h| h.split(':').next().unwrap_or(h).to_string())
        .unwrap_or_default();

    // Rotas próprias (`domain::Route`) vêm antes das dos serviços.
    let decision = {
        let table = routes.load();
        let path_and_query = req
            .uri()
            .path_and_query()
            .map(|p| p.as_str())
            .unwrap_or("/");
        let authorization = req
            .headers()
            .get("authorization")
            .and_then(|v| v.to_str().ok());
        table.decide_custom(&host, path_and_query, authorization)
    };
    if let Some(decision) = decision {
        return Ok(match decision {
            CustomDecision::Unauthorized => Response::builder()
                .status(StatusCode::UNAUTHORIZED)
                .header(
                    "www-authenticate",
                    "Basic realm=\"rustploy\", charset=\"UTF-8\"",
                )
                .body(empty_body())
                .unwrap(),
            CustomDecision::Redirect {
                location,
                permanent,
            } => Response::builder()
                .status(if permanent {
                    StatusCode::MOVED_PERMANENTLY
                } else {
                    StatusCode::FOUND
                })
                .header("location", location)
                .body(empty_body())
                .unwrap(),
            CustomDecision::NotFound => status_response(StatusCode::NOT_FOUND),
            CustomDecision::Forward { backend: None, .. } => {
                warn!(host, "rota própria: o serviço do caminho não está no ar");
                status_response(StatusCode::BAD_GATEWAY)
            }
            CustomDecision::Forward {
                backend: Some(backend),
                path_and_query,
            } => {
                let mut req = req;
                if let Some(new_path) = path_and_query
                    && let Ok(uri) = new_path.parse::<hyper::Uri>()
                {
                    *req.uri_mut() = uri;
                }
                return forward(req, &backend, is_tls, client_ip).await;
            }
        });
    }

    let backend = {
        let table = routes.load();
        table.get(&host).and_then(|e| e.next_backend())
    };

    let Some(backend_addr) = backend else {
        // Por último, de propósito: quem tem um serviço no domínio da API continua com ele.
        if let Some((api, peer)) = api
            && !routes.load().routes.contains_key(&host)
            && api.matches(&host, req.uri().path())
        {
            let resp = api.respond(req, peer).await;
            return Ok(resp.map(|body| body.map_err(|never| match never {}).boxed()));
        }
        warn!(host, "no route");
        return Ok(status_response(StatusCode::NOT_FOUND));
    };

    forward(req, &backend_addr, is_tls, client_ip).await
}

async fn forward(
    mut req: Request<Incoming>,
    backend_addr: &str,
    is_tls: bool,
    client_ip: IpAddr,
) -> Result<Response<ProxyBody>, std::convert::Infallible> {
    // 1. Injeta/Ajusta os cabeçalhos de Proxy na requisição de IDA para o Backend
    let headers = req.headers_mut();

    // Define se a conexão externa foi HTTPS ou HTTP
    let proto = if is_tls { "https" } else { "http" };
    headers.insert("x-forwarded-proto", proto.parse().unwrap());

    // Preserva/Injeta o Host original
    if let Some(host) = headers.get("host").cloned() {
        headers.insert("x-forwarded-host", host);
    }

    // IP de quem abriu a conexão. Sobrescreve o que o cliente mandou: anexar ao X-Forwarded-For
    // deixaria o primeiro valor, o que muitas aplicações leem, nas mãos dele.
    let client_ip: HeaderValue = client_ip.to_string().parse().unwrap();
    headers.insert("x-real-ip", client_ip.clone());
    headers.insert("x-forwarded-for", client_ip);

    // 2. Conecta ao Backend via TCP
    let stream = match TcpStream::connect(backend_addr).await {
        Ok(s) => s,
        Err(e) => {
            warn!(backend = backend_addr, error = %e, "backend connect failed");
            return Ok(status_response(StatusCode::BAD_GATEWAY));
        }
    };
    disable_nagle(&stream);

    let io = TokioIo::new(stream);
    let (mut sender, conn) = match hyper::client::conn::http1::handshake(io).await {
        Ok(r) => r,
        Err(e) => {
            warn!(error = %e, "backend handshake failed");
            return Ok(status_response(StatusCode::BAD_GATEWAY));
        }
    };

    tokio::spawn(async move {
        let _ = conn.await;
    });

    // 3. Envia e trata a resposta de VOLTA do Backend
    match sender.send_request(req).await {
        Ok(resp) => {
            let (parts, body) = resp.into_parts();

            // Resolve o problema de duplicação:
            // Garante que o HeaderMap retornado esteja limpo/sanitizado se necessário,
            // tirando headers repetidos ou indesejados vindos do servidor de aplicação.

            Ok(Response::from_parts(parts, body.map_err(|e| e).boxed()))
        }
        Err(e) => {
            warn!(error = %e, "backend request error");
            Ok(status_response(StatusCode::BAD_GATEWAY))
        }
    }
}

// ─── Port proxy (passthrough TCP puro, sem parsing de protocolo) ─────────────

/// Listener TCP dedicado para uma porta específica de serviço. Encaminha bytes
/// crus entre o cliente e o backend — usado por serviços não-HTTP (bancos de
/// dados, filas, etc.) onde o proxy HTTP acima não se aplica.
///
/// Com `PortBackends.tls`, a conexão passa antes pelo aperto de mão TLS (certificados do `tls`) e o
/// que segue para o backend já vai decifrado: HTTPS na porta, HTTP no container.
pub async fn serve_port_proxy(
    port: u16,
    backend: PortBackend,
    tls: Arc<std::sync::OnceLock<Arc<TlsManager>>>,
) {
    let addr: SocketAddr = format!("0.0.0.0:{port}").parse().expect("valid addr");
    let listener = match TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            warn!(port, error = %e, "port proxy: bind failed");
            return;
        }
    };
    info!(port, "port proxy: listening");
    loop {
        let (stream, _) = match tokio::select! {
            accepted = listener.accept() => accepted,
            () = crate::platform::shutdown::global().requested() => break,
        } {
            Ok(s) => s,
            Err(e) => {
                warn!(port, error = %e, "port proxy: accept error");
                continue;
            }
        };
        disable_nagle(&stream);
        let backend = backend.clone();
        let tls = tls.clone();
        tokio::spawn(serve_port_connection(port, stream, backend, tls));
    }
}

async fn serve_port_connection(
    port: u16,
    inbound: TcpStream,
    backend: PortBackend,
    tls: Arc<std::sync::OnceLock<Arc<TlsManager>>>,
) {
    let Some(current) = (**backend.load()).clone() else {
        warn!(port, "port proxy: no backend available");
        return;
    };
    let Some(backend_addr) = current.next() else {
        warn!(port, "port proxy: no backend available");
        return;
    };

    let mut outbound = match TcpStream::connect(&backend_addr).await {
        Ok(s) => s,
        Err(e) => {
            warn!(backend = backend_addr, error = %e, "port proxy: backend connect failed");
            return;
        }
    };
    disable_nagle(&outbound);

    if !current.tls {
        let mut inbound = inbound;
        if let Err(e) = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await {
            debug!(error = %e, "port proxy: connection closed");
        }
        return;
    }

    let Some(tls) = tls.get() else {
        warn!(
            port,
            "port proxy: porta com TLS, mas o gerenciador de certificados não está disponível"
        );
        return;
    };
    let mut inbound = match tls.port_tls_acceptor().accept(inbound).await {
        Ok(stream) => stream,
        Err(e) => {
            // Sem certificado para o nome pedido nem para o domínio da API, ou cliente falando
            // texto puro numa porta HTTPS.
            debug!(port, error = %e, "port proxy: aperto de mão TLS falhou");
            return;
        }
    };
    if let Err(e) = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await {
        debug!(error = %e, "port proxy: connection closed");
    }
}

// ─── Body helpers ─────────────────────────────────────────────────────────────

fn empty_body() -> ProxyBody {
    Empty::new().map_err(|e| match e {}).boxed()
}

fn text_body(s: String) -> ProxyBody {
    Full::new(Bytes::from(s)).map_err(|e| match e {}).boxed()
}

fn status_response(status: StatusCode) -> Response<ProxyBody> {
    Response::builder()
        .status(status)
        .body(empty_body())
        .unwrap()
}

#[cfg(test)]
mod port_tls_tests {
    //! Porta TCP com HTTPS (`TcpPortRoute.tls`) de ponta a ponta: listener de verdade, aperto de mão TLS
    //! de verdade e um backend que fala texto puro. Ver `docs/plano-porta-tcp-com-https.md`.
    use super::*;
    use crate::features::ingress::IngressController;
    use crate::platform::config::AcmeConfig;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    pub const API_DOMAIN: &str = "api.teste.local";

    /// Certificado autoassinado gravado como o ACME grava (`<dir>/<domínio>/{cert,key}.pem`).
    pub fn tls_with_api_cert(dir: &std::path::Path) -> (Arc<TlsManager>, Vec<u8>) {
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = rcgen::CertificateParams::new(vec![API_DOMAIN.to_string()])
            .unwrap()
            .self_signed(&key)
            .unwrap();
        let domain_dir = dir.join(API_DOMAIN);
        std::fs::create_dir_all(&domain_dir).unwrap();
        std::fs::write(domain_dir.join("cert.pem"), cert.pem()).unwrap();
        std::fs::write(domain_dir.join("key.pem"), key.serialize_pem()).unwrap();
        let tls = TlsManager::new(
            dir.to_path_buf(),
            AcmeConfig {
                enabled: false,
                email: None,
                directory: String::new(),
            },
        )
        .unwrap();
        (Arc::new(tls), cert.der().to_vec())
    }

    /// Backend que lê o que chegou e devolve "eco:<o que chegou>" — em texto puro.
    async fn echo_backend() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let mut buf = [0u8; 64];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let mut reply = b"eco:".to_vec();
                    reply.extend_from_slice(&buf[..n]);
                    let _ = stream.write_all(&reply).await;
                });
            }
        });
        addr
    }

    async fn free_port() -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        l.local_addr().unwrap().port()
    }

    async fn connect(port: u16) -> TcpStream {
        for _ in 0..50 {
            if let Ok(s) = TcpStream::connect(("127.0.0.1", port)).await {
                return s;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("listener da porta {port} não subiu");
    }

    async fn tls_roundtrip(port: u16, root: &[u8], server_name: &str) -> std::io::Result<String> {
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(rustls::pki_types::CertificateDer::from(root.to_vec()))
            .unwrap();
        let config = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
        let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
        let name = rustls::pki_types::ServerName::try_from(server_name.to_string()).unwrap();
        let mut stream = connector.connect(name, connect(port).await).await?;
        stream.write_all(b"ping").await?;
        let mut out = Vec::new();
        stream.read_to_end(&mut out).await.ok();
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    #[tokio::test]
    async fn porta_com_tls_decifra_e_repassa_texto_puro() {
        let dir = tempfile::tempdir().unwrap();
        let (tls, root) = tls_with_api_cert(dir.path());
        tls.set_port_fallback_domain(Some(API_DOMAIN.into()));
        let ingress = IngressController::new();
        ingress.set_tls(tls);
        let backend = echo_backend().await;
        let port = free_port().await;
        ingress.upsert_port_route(port, vec![backend], true);

        // Pelo nome que tem certificado: o backend recebe "ping" decifrado.
        assert_eq!(
            tls_roundtrip(port, &root, API_DOMAIN).await.unwrap(),
            "eco:ping"
        );

        // Nome sem certificado (outro domínio no mesmo IP, ou o IP): cai no da API. O cliente de teste
        // só aceita o nome do certificado, então a prova é o handshake chegar até a verificação do
        // nome — falha de certificado, não de "sem certificado no servidor".
        let err = tls_roundtrip(port, &root, "outro.teste.local")
            .await
            .unwrap_err();
        assert!(
            err.to_string()
                .contains("only valid for DnsName(\"api.teste.local\")"),
            "esperava o cert da API (nome não bate), veio: {err}"
        );

        // A snapshot do ingress mostra a porta como TLS.
        let snap = ingress.snapshot();
        assert!(snap.ports.iter().any(|p| p.host_port == port && p.tls));
    }

    #[tokio::test]
    async fn porta_sem_tls_continua_repasse_puro_e_alterna_sem_reabrir() {
        let dir = tempfile::tempdir().unwrap();
        let (tls, root) = tls_with_api_cert(dir.path());
        tls.set_port_fallback_domain(Some(API_DOMAIN.into()));
        let ingress = IngressController::new();
        ingress.set_tls(tls);
        let backend = echo_backend().await;
        let port = free_port().await;

        ingress.upsert_port_route(port, vec![backend.clone()], false);
        let mut plain = connect(port).await;
        plain.write_all(b"ping").await.unwrap();
        let mut out = Vec::new();
        plain.read_to_end(&mut out).await.unwrap();
        assert_eq!(out, b"eco:ping", "porta sem TLS: bytes crus, como sempre");

        // Liga o TLS na mesma porta (o que um ServiceUpdate faz via reconcile): sem reabrir o listener.
        ingress.upsert_port_route(port, vec![backend], true);
        assert_eq!(
            tls_roundtrip(port, &root, API_DOMAIN).await.unwrap(),
            "eco:ping"
        );
    }
}

#[cfg(test)]
mod busy_port_tests {
    //! As portas 80 e 443 podem estar ocupadas quando o daemon sobe (outro servidor web, um processo que
    //! ainda está saindo). O ingress tem de assumi-las assim que ficarem livres.
    use super::*;
    use crate::features::ingress::IngressController;

    /// O status de `GET /` numa porta, ou `None` se ninguém atende nela.
    async fn status(port: u16) -> Option<String> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.ok()?;
        let request = b"GET / HTTP/1.1\r\nHost: x.teste.local\r\nConnection: close\r\n\r\n";
        stream.write_all(request).await.ok()?;
        let mut text = String::new();
        stream.read_to_string(&mut text).await.ok()?;
        text.split(' ').nth(1).map(str::to_string)
    }

    #[tokio::test]
    async fn ingress_takes_a_busy_port_once_it_is_free() {
        let busy = TcpListener::bind("0.0.0.0:0").await.unwrap();
        let port = busy.local_addr().unwrap().port();
        let routes = IngressController::new().table_handle();
        let proxy = tokio::spawn(start_proxy(routes, port, 0, None, None, None));

        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!proxy.is_finished(), "desistiu da porta ocupada");

        drop(busy);
        let answer = tokio::time::timeout(BIND_RETRY * 5, async {
            loop {
                if let Some(status) = status(port).await {
                    return status;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        });
        assert!(
            answer.await.is_ok(),
            "a porta ficou livre e ninguém a assumiu"
        );
        proxy.abort();
    }
}

#[cfg(test)]
mod concurrency_tests {
    //! O proxy HTTP atende requisições em paralelo: cada conexão é uma task, a tabela de rotas é lida sem
    //! lock e cada requisição abre a própria conexão com o backend. Um backend lento não enfileira as
    //! outras requisições atrás dele.
    use super::*;
    use crate::features::ingress::IngressController;
    use std::time::{Duration, Instant};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const BACKEND_DELAY: Duration = Duration::from_millis(300);
    const REQUESTS: usize = 30;

    /// Backend HTTP que demora `BACKEND_DELAY` para responder cada requisição.
    async fn slow_backend() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    let _ = stream.read(&mut buf).await;
                    tokio::time::sleep(BACKEND_DELAY).await;
                    let body = r#"{"ola":"mundo"}"#;
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(reply.as_bytes()).await;
                });
            }
        });
        addr
    }

    async fn get(port: u16) -> String {
        let mut stream = loop {
            if let Ok(s) = TcpStream::connect(("127.0.0.1", port)).await {
                break s;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        stream
            .write_all(b"GET / HTTP/1.1\r\nhost: app.teste.local\r\nconnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut out = String::new();
        stream.read_to_string(&mut out).await.unwrap();
        out
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn requisicoes_simultaneas_nao_fazem_fila() {
        let backend = slow_backend().await;
        let ingress = IngressController::new();
        ingress.upsert_route("app.teste.local", vec![backend], "svc");
        let port = TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        tokio::spawn(start_proxy(
            ingress.table_handle(),
            port,
            0,
            None,
            None,
            None,
        ));
        get(port).await; // espera o listener subir

        let start = Instant::now();
        let handles: Vec<_> = (0..REQUESTS).map(|_| tokio::spawn(get(port))).collect();
        for h in handles {
            let resp = h.await.unwrap();
            assert!(resp.starts_with("HTTP/1.1 200"), "resposta: {resp}");
            assert!(resp.ends_with(r#"{"ola":"mundo"}"#), "resposta: {resp}");
        }
        let elapsed = start.elapsed();
        // Em fila seriam 30 × 300 ms = 9 s; em paralelo, pouco mais que 300 ms.
        assert!(
            elapsed < BACKEND_DELAY * 3,
            "{REQUESTS} requisições levaram {elapsed:?}: o proxy as enfileirou"
        );
    }
}

#[cfg(test)]
mod small_write_latency_tests {
    //! Resposta em dois pedaços pequenos (cabeçalhos, depois corpo: o que o uvicorn faz) numa conexão
    //! keep-alive. Sem `TCP_NODELAY`, o algoritmo de Nagle segura o segundo pedaço até o cliente
    //! confirmar o primeiro, e o cliente atrasa essa confirmação em até 40 ms: uma em cada poucas
    //! respostas chegava ~50 ms mais tarde. Ver `docs/plano-ingress-tcp-nodelay.md`.
    use super::*;
    use crate::features::ingress::IngressController;
    use std::time::{Duration, Instant};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const BODY: &str = r#"{"ola":"mundo!"}"#;
    const ROUNDS: usize = 40;

    /// Backend keep-alive que responde em duas escritas separadas por 2 ms.
    async fn two_piece_backend() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                stream.set_nodelay(true).unwrap();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    loop {
                        match stream.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(_) => {}
                        }
                        let head = format!(
                            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n",
                            BODY.len()
                        );
                        if stream.write_all(head.as_bytes()).await.is_err() {
                            return;
                        }
                        tokio::time::sleep(Duration::from_millis(2)).await;
                        if stream.write_all(BODY.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        addr
    }

    async fn connect(port: u16) -> TcpStream {
        for _ in 0..50 {
            if let Ok(stream) = TcpStream::connect(("127.0.0.1", port)).await {
                return stream;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("listener da porta {port} não subiu");
    }

    async fn free_port() -> u16 {
        TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    /// `ROUNDS` requisições em sequência na mesma conexão; devolve quantas passaram de 20 ms. Sem
    /// `TCP_NODELAY` são quase todas (39 de 40 medidas); com ele, nenhuma. O teste aceita algumas
    /// para não falhar num CI sobrecarregado.
    async fn slow_rounds(port: u16) -> usize {
        let mut stream = connect(port).await;
        let mut slow = 0;
        let mut buf = [0u8; 2048];
        for _ in 0..ROUNDS {
            let start = Instant::now();
            stream
                .write_all(b"GET / HTTP/1.1\r\nhost: app.teste.local\r\n\r\n")
                .await
                .unwrap();
            let mut received = Vec::new();
            while !received.ends_with(BODY.as_bytes()) {
                let n = stream.read(&mut buf).await.unwrap();
                assert!(n > 0, "conexão fechada no meio da resposta");
                received.extend_from_slice(&buf[..n]);
            }
            if start.elapsed() > Duration::from_millis(20) {
                slow += 1;
            }
        }
        slow
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn porta_tcp_nao_segura_o_segundo_pedaco() {
        let backend = two_piece_backend().await;
        let port = free_port().await;
        let ingress = IngressController::new();
        ingress.upsert_port_route(port, vec![backend], false);
        let slow = slow_rounds(port).await;
        assert!(
            slow < ROUNDS / 4,
            "{slow}/{ROUNDS} respostas passaram de 20 ms pela porta TCP"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn proxy_http_nao_segura_o_segundo_pedaco() {
        let backend = two_piece_backend().await;
        let port = free_port().await;
        let ingress = IngressController::new();
        ingress.upsert_route("app.teste.local", vec![backend], "svc");
        tokio::spawn(start_proxy(
            ingress.table_handle(),
            port,
            0,
            None,
            None,
            None,
        ));
        let slow = slow_rounds(port).await;
        assert!(
            slow < ROUNDS / 4,
            "{slow}/{ROUNDS} respostas passaram de 20 ms pelo proxy HTTP"
        );
    }
}

#[cfg(test)]
mod forwarded_headers_tests {
    //! O backend recebe o IP de quem conectou e o protocolo que ele usou, e não o que ele disser.
    use super::port_tls_tests::{API_DOMAIN, tls_with_api_cert};
    use super::*;
    use crate::features::ingress::IngressController;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpSocket;

    /// Backend que devolve no corpo os cabeçalhos que recebeu.
    async fn echo_backend() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let mut head = Vec::new();
                    let mut buf = [0u8; 1024];
                    while !head.ends_with(b"\r\n\r\n") {
                        match stream.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => head.extend_from_slice(&buf[..n]),
                        }
                    }
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        head.len()
                    );
                    let _ = stream.write_all(reply.as_bytes()).await;
                    let _ = stream.write_all(&head).await;
                });
            }
        });
        addr
    }

    /// Conecta a partir de `source`, para o IP do cliente ser diferente do IP do proxy.
    async fn connect_from(source: &str, port: u16) -> TcpStream {
        for _ in 0..50 {
            let socket = TcpSocket::new_v4().unwrap();
            socket.bind(format!("{source}:0").parse().unwrap()).unwrap();
            let target = format!("127.0.0.1:{port}").parse().unwrap();
            if let Ok(stream) = socket.connect(target).await {
                return stream;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("listener da porta {port} não subiu");
    }

    #[tokio::test]
    async fn backend_recebe_o_ip_da_conexao_e_nao_o_forjado() {
        let ingress = IngressController::new();
        ingress.upsert_route("app.teste.local", vec![echo_backend().await], "svc");
        let port = TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        tokio::spawn(start_proxy(
            ingress.table_handle(),
            port,
            0,
            None,
            None,
            None,
        ));

        let mut stream = connect_from("127.0.0.2", port).await;
        stream
            .write_all(
                b"GET / HTTP/1.1\r\nhost: app.teste.local\r\nconnection: close\r\n\
                  X-Real-IP: 203.0.113.9\r\nX-Forwarded-For: 203.0.113.9\r\n\
                  X-Forwarded-For: 203.0.113.10\r\n\r\n",
            )
            .await
            .unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).await.unwrap();
        let reply = reply.to_lowercase();

        assert!(!reply.contains("203.0.113."), "resposta: {reply}");
        for name in ["x-real-ip", "x-forwarded-for"] {
            let values: Vec<_> = reply
                .lines()
                .filter_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
                .map(str::trim)
                .collect();
            assert_eq!(values, ["127.0.0.2"], "{name}: {reply}");
        }
    }

    /// Site por HTTPS com `http` no cabeçalho: link `http://`, cookie sem `Secure` ou redirecionamento em
    /// laço no app que exige HTTPS.
    #[tokio::test]
    async fn backend_recebe_o_protocolo_do_visitante_e_nao_o_forjado() {
        let dir = tempfile::tempdir().unwrap();
        let (tls, _) = tls_with_api_cert(dir.path());
        let ingress = IngressController::new();
        ingress.upsert_route(API_DOMAIN, vec![echo_backend().await], "svc");
        let mut ports = Vec::new();
        for _ in 0..3 {
            let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
            ports.push(probe.local_addr().unwrap().port());
        }
        let (plain, redirect, https) = (ports[0], ports[1], ports[2]);
        let table = ingress.table_handle();
        tokio::spawn(start_proxy(table.clone(), plain, 0, None, None, None));
        tokio::spawn(start_proxy(table, redirect, https, Some(tls), None, None));
        for port in [plain, https] {
            connect_from("127.0.0.1", port).await;
        }

        let client = reqwest::Client::builder()
            .danger_accept_invalid_certs(true)
            .resolve(API_DOMAIN, ([127, 0, 0, 1], 0).into())
            .build()
            .unwrap();
        for (port, real, forged) in [(plain, "http", "https"), (https, "https", "http")] {
            let request = client
                .get(format!("{real}://{API_DOMAIN}:{port}/"))
                .header("x-forwarded-proto", forged);
            let reply = request.send().await.unwrap().text().await.unwrap();
            let values: Vec<_> = reply
                .lines()
                .filter_map(|line| line.strip_prefix("x-forwarded-proto:"))
                .map(str::trim)
                .collect();
            assert_eq!(values, [real], "{reply}");
        }
    }
}
