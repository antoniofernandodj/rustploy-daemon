use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::domain::*;

/// "Infra" é o nome da seção do sistema (e do projeto que a hospeda): nenhum
/// projeto da pessoa pode usá-lo, nem trocando maiúsculas ou com espaços.
pub fn is_reserved_project_name(name: &str) -> bool {
    name.trim().eq_ignore_ascii_case("infra")
}

pub const RESERVED_PROJECT_NAME: &str =
    "\"Infra\" é um nome reservado do sistema: escolha outro nome para o projeto";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Project {
    pub id: String,
    /// Só hospeda itens da seção Infra (as telas não o listam como projeto).
    #[serde(default)]
    pub infra_host: bool,
    pub name: String,
    pub description: Option<String>,
    /// Variáveis de ambiente herdadas por todos os serviços deste projeto no deploy.
    #[serde(default)]
    pub env_vars: Vec<EnvVar>,
    /// Comentários (`# ...`) do editor `.env` do projeto, ancorados por `key`
    /// (mesmo esquema do `ServiceSpec.env_comments`). Não participam da
    /// construção do ambiente — só a lista/edição via UI olha pra isso.
    #[serde(default)]
    pub env_comments: Vec<EnvComment>,
    /// Este projeto é um **ambiente** (homologação, preview…) de outro: ver [`EnvironmentOf`].
    /// `None` = projeto comum (ou de origem).
    #[serde(default)]
    pub environment: Option<EnvironmentOf>,
    pub created_at: DateTime<Utc>,
}
