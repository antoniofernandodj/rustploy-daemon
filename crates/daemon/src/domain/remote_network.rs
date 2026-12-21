//! **Rede de servidores**: outros daemons rustploy que este conhece e controla, e o **remote link**
//! — o vínculo de um serviço daqui com um serviço de lá. Desenho e decisões:
//! `docs/plano-rede-entre-servidores.md` (no agregador).
//!
//! Nada aqui carrega credencial: o token da API do remoto fica só no estado de infra
//! (`store::infra::model::RemoteServerInfra::api_token_enc`, cifrado) e nunca volta a um cliente.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Como falar com o remoto. O esquema gravado manda: não há queda silenciosa de `https` para `http`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum RemoteServerScheme {
    #[default]
    Https,
    Http,
}

impl RemoteServerScheme {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Https => "https",
            Self::Http => "http",
        }
    }
}

/// O resultado da última verificação (`RemoteServerTest`, ou a do cadastro).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum RemoteServerStatus {
    /// Cadastrado, nunca verificado.
    #[default]
    Unknown,
    /// Respondeu, aceitou o token e entende a rede de servidores.
    Reachable,
    /// Não respondeu (DNS, conexão, TLS, timeout).
    Unreachable,
    /// Respondeu, mas recusou o token.
    Unauthorized,
    /// Respondeu e aceitou o token, mas é uma versão sem a rede de servidores
    /// (`SecretsPublicKey` desconhecido): dá para ler, não para copiar secret.
    Unsupported,
}

/// Um servidor remoto como os clientes o veem: **sem** o token.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteServer {
    /// `rserver_<ulid>`. Renomear não troca o id.
    pub id: String,
    pub name: String,
    /// `host:porta`, sem esquema.
    pub address: String,
    #[serde(default)]
    pub scheme: RemoteServerScheme,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daemon_version: Option<String>,
    /// A chave pública `age` do remoto (`age1…`): para onde um secret é selado antes de viajar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secrets_public_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_checked_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_status: RemoteServerStatus,
    /// Erro curto da última verificação (nunca o corpo da resposta).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default)]
    pub supports_remote_network: bool,
    pub created_at: DateTime<Utc>,
}

impl RemoteServer {
    /// A raiz HTTP do remoto: `https://host:porta`.
    pub fn base_url(&self) -> String {
        format!("{}://{}", self.scheme.as_str(), self.address)
    }
}

/// Que tipo de endereço o serviço remoto oferece ao consumidor daqui.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum RemoteEndpointKind {
    /// Um domínio do serviço remoto, por HTTPS (o ingress de lá termina o TLS). O preferido.
    #[default]
    HttpsDomain,
    /// Uma porta TCP publicada no host remoto, falando TLS.
    HttpsHostPort,
    /// `http://host:porta` em claro: só numa rede privada entre os servidores, com confirmação.
    PlainHostPort,
}

/// O endereço alcançável do serviço remoto, decidido e **gravado** no link: o deploy não
/// precisa falar com o remoto para montar as variáveis.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteEndpoint {
    pub kind: RemoteEndpointKind,
    pub host: String,
    pub port: u16,
}

impl RemoteEndpoint {
    /// A URL entregue em `<PREFIXO>_URL`. A porta padrão do esquema não entra na URL.
    pub fn url(&self) -> String {
        let scheme = match self.kind {
            RemoteEndpointKind::HttpsDomain | RemoteEndpointKind::HttpsHostPort => "https",
            RemoteEndpointKind::PlainHostPort => "http",
        };
        let default_port = if scheme == "https" { 443 } else { 80 };
        if self.port == default_port || self.port == 0 {
            format!("{scheme}://{}", self.host)
        } else {
            format!("{scheme}://{}:{}", self.host, self.port)
        }
    }

    /// A porta efetiva (0 = a padrão do esquema).
    pub fn effective_port(&self) -> u16 {
        match (self.port, self.kind) {
            (0, RemoteEndpointKind::PlainHostPort) => 80,
            (0, _) => 443,
            (port, _) => port,
        }
    }
}

/// Os sufixos das variáveis que um remote link entrega, na ordem da tela.
pub const REMOTE_LINK_ENV_SUFFIXES: [&str; 4] = ["URL", "HOST", "PORT", "API_KEY"];

/// "Este serviço usa aquele, que roda em outro servidor rustploy". Não é rede overlay: o link
/// entrega ao container o endereço alcançável do remoto e a credencial, que é um secret
/// **local** (copiado de lá por `RemoteSecretCopy`, sem o valor passar por cliente nenhum).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteLink {
    pub remote_server_id: String,
    pub remote_project_id: String,
    pub remote_service_id: String,
    /// O nome do serviço remoto quando o link foi gravado (para a tela, sem ir ao remoto).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub remote_service_name: String,
    pub endpoint: RemoteEndpoint,
    /// `SERVICE_Z` → `SERVICE_Z_URL`, `SERVICE_Z_API_KEY`…
    pub env_prefix: String,
    /// O nome de cada variável pelo sufixo (`API_KEY` → `Z_TOKEN`); valor vazio = não entregar.
    /// Sufixo fora do mapa = prefixo + `_` + sufixo. Mesma semântica dos vínculos locais.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env_names: BTreeMap<String, String>,
    /// O secret **local** (do serviço, senão do projeto) entregue em `<PREFIXO>_API_KEY`. Vazio =
    /// o link não entrega chave.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub secret_name: String,
    /// A impressão digital do valor copiado (8 hex), para conferir com o remoto sem ver o valor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_fingerprint: Option<String>,
}

impl RemoteLink {
    /// O nome com que a variável `suffix` entra no container, ou `None` se não deve ser entregue.
    pub fn env_name(&self, suffix: &str) -> Option<String> {
        match self.env_names.get(suffix) {
            Some(name) if name.trim().is_empty() => None,
            Some(name) => Some(name.trim().to_string()),
            None => {
                let prefix = self.env_prefix.trim().trim_end_matches('_');
                if prefix.is_empty() {
                    Some(suffix.to_string())
                } else {
                    Some(format!("{prefix}_{suffix}"))
                }
            }
        }
    }
}

/// O prefixo padrão das variáveis de um remote link: o nome do serviço remoto em maiúsculas, com
/// `_` no lugar do que não é letra ou dígito (`service-z` → `SERVICE_Z`).
pub fn remote_link_env_prefix(remote_service_name: &str) -> String {
    let mut out = String::new();
    for c in remote_service_name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_uppercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    out.trim_matches('_').to_string()
}

/// Uma variável que um remote link vai entregar: nome, e o valor **só se não for secret**.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteLinkEnvPreview {
    pub suffix: String,
    pub name: String,
    /// O valor em claro (URL, host, porta); `None` para a chave, que vai como `secret:<nome>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_name: Option<String>,
}

/// Resposta de `RemoteLinkPlan`: o que `RemoteLinkSet` vai gravar, antes de gravar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteLinkPlan {
    pub link: RemoteLink,
    pub remote_server_name: String,
    pub remote_project_name: String,
    pub remote_service_name: String,
    /// Os endereços que o serviço remoto oferece, o escolhido primeiro.
    pub endpoint_options: Vec<RemoteEndpoint>,
    pub env: Vec<RemoteLinkEnvPreview>,
    /// O secret local já existe? (`false` = `RemoteSecretCopy` antes de gravar.)
    pub local_secret_exists: bool,
    /// Avisos para a tela (porta em claro, variável que colide com outra do serviço…).
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// Resultado de `RemoteSecretCopy`, passo a passo. Nenhum campo carrega o valor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteSecretCopyResult {
    pub name: String,
    /// O secret foi sorteado na origem nesta chamada?
    pub generated_at_source: bool,
    /// O destino ganhou um valor novo (`false` = `Keep` e já era igual).
    pub created: bool,
    pub length: u32,
    /// Igual nas duas pontas: é a prova de que o valor chegou inteiro.
    pub fingerprint: String,
    /// Os passos concluídos, na ordem (`generate`, `public_key`, `seal`, `store`, `verify`).
    pub steps: Vec<String>,
}

/// Um secret do "Exportar para cá" (`RemoteServiceSecretsCopy`). Nenhum campo carrega o valor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteServiceSecretCopy {
    pub name: String,
    /// De onde saiu no remoto: `service` (o secret do serviço) ou `project`.
    pub source_scope: String,
    /// O projeto daqui ganhou um valor novo (`false` = já existia igual).
    #[serde(default)]
    pub created: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    /// Por que não copiou (já existe aqui com outro valor, sumiu lá…). `None` = copiou.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Um servidor da rede, ou a origem/destino de uma cópia de secret: `None` = este daemon.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteSecretLocation {
    /// `None`/vazio = este servidor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_server_id: Option<String>,
    pub project_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_id: Option<String>,
}

impl RemoteSecretLocation {
    pub fn remote_id(&self) -> Option<&str> {
        self.remote_server_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixo_padrao_vem_do_nome_do_servico() {
        assert_eq!(remote_link_env_prefix("service-z"), "SERVICE_Z");
        assert_eq!(remote_link_env_prefix("  api.v2 "), "API_V2");
        assert_eq!(remote_link_env_prefix("x__y"), "X_Y");
    }

    #[test]
    fn nomes_das_variaveis_seguem_prefixo_e_trocas() {
        let mut link = RemoteLink {
            env_prefix: "SERVICE_Z".into(),
            ..Default::default()
        };
        assert_eq!(link.env_name("URL").as_deref(), Some("SERVICE_Z_URL"));
        link.env_names.insert("API_KEY".into(), "Z_TOKEN".into());
        link.env_names.insert("PORT".into(), "".into());
        assert_eq!(link.env_name("API_KEY").as_deref(), Some("Z_TOKEN"));
        assert_eq!(link.env_name("PORT"), None);
    }

    #[test]
    fn url_omite_a_porta_padrao() {
        let mut e = RemoteEndpoint {
            kind: RemoteEndpointKind::HttpsDomain,
            host: "z.exemplo.com".into(),
            port: 443,
        };
        assert_eq!(e.url(), "https://z.exemplo.com");
        e.port = 8443;
        assert_eq!(e.url(), "https://z.exemplo.com:8443");
        e.kind = RemoteEndpointKind::PlainHostPort;
        e.port = 0;
        assert_eq!(e.url(), "http://z.exemplo.com");
        assert_eq!(e.effective_port(), 80);
    }

    #[test]
    fn spec_antigo_sem_remote_links_le_vazio() {
        let link: RemoteLink = serde_json::from_str(
            r#"{"remote_server_id":"r","remote_project_id":"p","remote_service_id":"s",
                "endpoint":{"kind":"HttpsDomain","host":"h","port":443},"env_prefix":"Z"}"#,
        )
        .unwrap();
        assert!(link.secret_name.is_empty() && link.env_names.is_empty());
    }
}

// ── Importar variáveis e secrets de outro servidor ───────────────────────────
// `RemoteEnvImportPlan` / `RemoteEnvImport` (docs/plano-importar-env-e-secrets-entre-servidores.md).

/// Como uma variável da origem está no destino.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum RemoteEnvHere {
    /// Não existe no destino.
    #[default]
    Absent,
    /// Existe com o mesmo valor.
    Same,
    /// Existe com outro valor.
    Different,
}

/// Uma variável que a origem tem. O valor é o da origem (`Plain` em texto, ou `Secret(NOME)`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteEnvImportVariable {
    pub key: String,
    pub value: crate::domain::EnvVarValue,
    pub here: RemoteEnvHere,
}

/// Um secret que a origem tem. Só o nome: o valor nunca sai do daemon de origem em claro.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteEnvImportSecret {
    pub name: String,
    /// De onde sai na origem: `service` ou `project` (secret do projeto que a env do serviço usa).
    pub source_scope: String,
    /// Já existe um secret com este nome no escopo de destino (o valor não é comparado).
    pub exists_here: bool,
}

/// A prévia: o que a origem tem e como cada coisa está no destino.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteEnvImportPlan {
    pub variables: Vec<RemoteEnvImportVariable>,
    pub secrets: Vec<RemoteEnvImportSecret>,
}

/// O que aconteceu com uma variável ou um secret pedido.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum RemoteEnvImportOutcome {
    /// Não existia e foi criado.
    Imported,
    /// Existia com outro valor e foi trocado (`on_exists: Replace`).
    Replaced,
    /// Ficou como estava (já igual, ou existia e `on_exists` mandou manter).
    Kept,
    /// Não deu: o motivo está em `error`.
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoteEnvImportItem {
    /// `variable` ou `secret`.
    pub kind: String,
    pub name: String,
    pub outcome: RemoteEnvImportOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
