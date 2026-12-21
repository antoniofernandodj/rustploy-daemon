//! **Rede de servidores**: este daemon conhece outros rustploy (cadastro cifrado em `remotes.yml`),
//! executa neles uma lista fechada de comandos (`RemoteRpc`), copia secrets entre eles sem revelar
//! o valor (envelope `age`) e entrega a um serviço daqui o endereço e a chave de um serviço de lá
//! (remote link). Plano: `docs/plano-rede-entre-servidores.md` (no agregador).

pub mod allowlist;
pub mod client;
pub mod env_import;
pub mod links;
pub mod registry;
pub mod secret_transfer;
pub mod service_secrets;

use crate::platform::secrets::SecretsManager;
use crate::protocol::Response;
use crate::store::Db;
use std::sync::Arc;

/// O que a rede de servidores precisa do resto do daemon.
#[derive(Clone)]
pub struct RemoteNetworkContext {
    pub db: Arc<Db>,
    pub secrets: Arc<SecretsManager>,
    /// O endereço público deste daemon (`host:porta`), para recusar cadastrar a si mesmo.
    pub own_address: String,
}

/// Um erro com o código da API (`Response::Err`) e a mensagem para a tela.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteError {
    pub code: String,
    pub message: String,
}

impl RemoteError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            message: message.into(),
        }
    }

    pub fn new_owned(code: String, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn into_response(self) -> Response {
        Response::err(self.code, self.message)
    }
}
