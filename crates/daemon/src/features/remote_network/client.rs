//! O cliente daemon → daemon: `POST /api/rpc` de outro rustploy, com o token dele.
//!
//! Nada de log do header `Authorization` nem do corpo (pode carregar um envelope ou um spec com
//! variáveis). Timeout e limite de corpo por chamada. O esquema é o gravado: não há queda de
//! `https` para `http` aqui (quem escolhe é o cadastro).

use crate::protocol::{Command, Response};
use std::time::Duration;

/// Maior corpo de resposta aceito do remoto (um `ProjectList` grande cabe com folga).
pub const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const CALL_TIMEOUT: Duration = Duration::from_secs(60);

/// Por que uma chamada ao remoto falhou — cada caso tem uma correção diferente na tela.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteCallError {
    /// Não houve resposta HTTP (DNS, conexão, TLS, timeout).
    Unreachable(String),
    /// O remoto respondeu 401: o token não vale lá.
    Unauthorized,
    /// O remoto respondeu 400 ao comando: versão que não o conhece (ou corpo recusado).
    Rejected(String),
    /// Resposta que não se entende (status inesperado, JSON de outra versão, corpo grande demais).
    Protocol(String),
}

impl RemoteCallError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unreachable(_) => "RemoteUnreachable",
            Self::Unauthorized => "RemoteUnauthorized",
            Self::Rejected(_) => "RemoteRejected",
            Self::Protocol(_) => "RemoteProtocolError",
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::Unreachable(e) => format!("o servidor remoto não respondeu: {e}"),
            Self::Unauthorized => {
                "o servidor remoto recusou o token: gere um token de conexão novo lá e atualize o cadastro".into()
            }
            Self::Rejected(e) => format!("o servidor remoto recusou o comando: {e}"),
            Self::Protocol(e) => format!("resposta inesperada do servidor remoto: {e}"),
        }
    }
}

/// Um remoto pronto para chamar.
#[derive(Clone)]
pub struct RemoteClient {
    base_url: String,
    token: String,
    http: reqwest::Client,
}

impl std::fmt::Debug for RemoteClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // O token nunca entra num `{:?}`.
        f.debug_struct("RemoteClient")
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

impl RemoteClient {
    /// `base_url` = `https://host:porta` (sem barra final).
    pub fn new(base_url: impl Into<String>, token: impl Into<String>) -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(CALL_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!(
                "rustployd/",
                env!("CARGO_PKG_VERSION"),
                " remote-network"
            ))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            token: token.into(),
            http,
        })
    }

    /// Manda um `Command` e lê a `Response`. Um `Response::Err` do remoto **não** é erro aqui:
    /// volta como resposta, para quem chamou decidir.
    pub async fn rpc(&self, command: &Command) -> Result<Response, RemoteCallError> {
        let url = format!("{}/api/rpc", self.base_url);
        let mut response = self
            .http
            .post(&url)
            .bearer_auth(&self.token)
            .json(command)
            .send()
            .await
            .map_err(|e| RemoteCallError::Unreachable(short_error(&e)))?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(RemoteCallError::Unauthorized);
        }
        if let Some(length) = response.content_length()
            && length as usize > MAX_RESPONSE_BYTES
        {
            return Err(RemoteCallError::Protocol(format!(
                "resposta de {length} bytes passa do limite"
            )));
        }
        let mut body: Vec<u8> = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| RemoteCallError::Unreachable(short_error(&e)))?
        {
            if body.len() + chunk.len() > MAX_RESPONSE_BYTES {
                return Err(RemoteCallError::Protocol(
                    "resposta passa do limite de tamanho".into(),
                ));
            }
            body.extend_from_slice(&chunk);
        }
        if status == reqwest::StatusCode::BAD_REQUEST {
            let text = String::from_utf8_lossy(&body);
            return Err(RemoteCallError::Rejected(first_line(&text, 200)));
        }
        if !status.is_success() {
            return Err(RemoteCallError::Protocol(format!("HTTP {status}")));
        }
        serde_json::from_slice::<Response>(&body).map_err(|e| {
            RemoteCallError::Protocol(format!("a resposta não é uma Response desta versão ({e})"))
        })
    }
}

/// A primeira linha de um texto, cortada em `max` caracteres.
pub fn first_line(text: &str, max: usize) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    let mut out: String = line.chars().take(max).collect();
    if line.chars().count() > max {
        out.push('…');
    }
    out
}

/// O erro do reqwest sem a URL inteira (que não tem segredo, mas polui) e curto.
fn short_error(e: &reqwest::Error) -> String {
    let kind = if e.is_timeout() {
        "tempo esgotado"
    } else if e.is_connect() {
        "falha de conexão"
    } else {
        "falha na requisição"
    };
    let mut source = String::new();
    let mut cur: Option<&dyn std::error::Error> = std::error::Error::source(e);
    while let Some(inner) = cur {
        source = inner.to_string();
        cur = inner.source();
    }
    if source.is_empty() {
        kind.to_string()
    } else {
        first_line(&format!("{kind}: {source}"), 200)
    }
}
