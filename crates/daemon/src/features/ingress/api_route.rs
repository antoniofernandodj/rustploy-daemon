//! O `/mcp` da API na porta HTTPS do ingress.
//!
//! Os conectores do claude.ai (web e celular) só se conectam pela 443, e a API atende na porta dela
//! (9797). Aqui o ingress entrega a requisição à API **dentro do processo**: sem outra porta, sem
//! outra conexão e com o IP real do cliente. O ingress não conhece a `api` (a dependência só desce):
//! quem liga os dois é `bootstrap::listeners`. Ver `docs/plano-mcp-na-443-e-firewall-automatico.md`.
//!
//! Só o caminho [`MCP_PATH`] sai por aqui. A webui e o resto da API continuam só na porta da API:
//! quem a restringe no firewall não pode vê-los aparecer na 443.

use bytes::Bytes;
use http_body_util::combinators::BoxBody;
use hyper::{Request, Response, body::Incoming};
use std::{convert::Infallible, future::Future, net::SocketAddr, pin::Pin, sync::Arc};

/// O único caminho da API publicado no ingress.
pub const MCP_PATH: &str = "/mcp";

pub type ApiResponse = Response<BoxBody<Bytes, Infallible>>;
type ApiFuture = Pin<Box<dyn Future<Output = ApiResponse> + Send>>;
type ApiHandler = dyn Fn(Request<Incoming>, SocketAddr) -> ApiFuture + Send + Sync;

/// O domínio da API e quem responde por ele.
#[derive(Clone)]
pub struct ApiRoute {
    domain: String,
    handler: Arc<ApiHandler>,
}

impl ApiRoute {
    pub fn new<F, Fut>(domain: &str, handler: F) -> Self
    where
        F: Fn(Request<Incoming>, SocketAddr) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ApiResponse> + Send + 'static,
    {
        Self {
            domain: domain.trim().to_owned(),
            handler: Arc::new(move |req, peer| Box::pin(handler(req, peer))),
        }
    }

    /// `host` já sem a porta.
    pub fn matches(&self, host: &str, path: &str) -> bool {
        path == MCP_PATH && host.eq_ignore_ascii_case(&self.domain)
    }

    pub async fn respond(&self, req: Request<Incoming>, peer: SocketAddr) -> ApiResponse {
        (self.handler)(req, peer).await
    }
}
