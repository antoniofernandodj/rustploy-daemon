//! Seção **Infra**: bancos, brokers e armazenamentos que o servidor oferece aos projetos.

use serde::{Deserialize, Serialize};

/// A categoria de um item de infra, deduzida do `product`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum InfraCategory {
    Database,
    Broker,
    Storage,
}

/// Que recurso se cria dentro da instância.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum InfraResourceKind {
    Database,
    Vhost,
    Bucket,
    /// Sem recursos: o acesso é à instância inteira (Redis).
    Instance,
}

/// `(categoria, recurso)` de um produto que pode ser item de infra.
pub fn infra_kind(product: Option<&str>) -> Option<(InfraCategory, InfraResourceKind)> {
    use InfraCategory::*;
    use InfraResourceKind as R;
    Some(match product?.to_ascii_lowercase().as_str() {
        "postgres" | "postgresql" | "mysql" | "mariadb" | "mongodb" | "mongo" => {
            (Database, R::Database)
        }
        "rabbitmq" => (Broker, R::Vhost),
        "redis" => (Broker, R::Instance),
        "rustfs" | "minio" => (Storage, R::Bucket),
        _ => return None,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InfraItem {
    pub service_id: String,
    /// Projeto que hospeda a instância.
    pub project_id: String,
    pub name: String,
    pub product: String,
    pub category: InfraCategory,
    pub resource_kind: InfraResourceKind,
    pub status: String,
    pub resources: Vec<InfraResource>,
    /// Projetos que alcançam a instância (rede).
    pub project_ids: Vec<String>,
    /// Por projeto com acesso, os serviços **no ar** que usam este item. Enquanto houver algum, o
    /// recurso e o acesso desse projeto não podem ser excluídos.
    #[serde(default)]
    pub running_by_project: std::collections::BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InfraResource {
    pub id: String,
    pub name: String,
    pub project_id: String,
    pub env_var: String,
    pub deliver: bool,
}

/// O que adotar um servidor compartilhado mudaria (nada é gravado para montá-la).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InfraAdoptPlan {
    pub service_id: String,
    pub changes: Vec<String>,
    pub unchanged: Vec<String>,
    /// Motivos que impedem a adoção; vazio = pode.
    pub blockers: Vec<String>,
}

/// Uma variável que a Infra entrega a um projeto (sem o valor).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InfraDeliveredEnv {
    pub key: String,
    /// "pg-central › gestao".
    pub source: String,
}
