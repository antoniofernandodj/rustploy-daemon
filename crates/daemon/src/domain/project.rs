use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::domain::*;

/// As pastas do sistema na área de trabalho: "Infra" (a seção e o projeto que a hospeda) e
/// "Projects", que com a interface em português se chama "Projetos".
const RESERVED_PROJECT_NAMES: [&str; 3] = ["Infra", "Projects", "Projetos"];

/// O nome de pasta do sistema que `name` repete, se for o caso: nenhum projeto da pessoa pode
/// usá-lo, nem trocando maiúsculas ou com espaços.
pub fn reserved_project_name(name: &str) -> Option<&'static str> {
    let name = name.trim();
    RESERVED_PROJECT_NAMES
        .into_iter()
        .find(|reserved| name.eq_ignore_ascii_case(reserved))
}

pub fn reserved_project_name_error(reserved: &str) -> String {
    format!("\"{reserved}\" é um nome reservado do sistema: escolha outro nome para o projeto")
}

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
