//! Quem depende de quem: a resposta de `Command::DependencyGraph`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DependencyGraph {
    pub projects: Vec<DependencyProject>,
    pub edges: Vec<DependencyEdge>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DependencyProject {
    pub id: String,
    pub name: String,
    /// Só hospeda itens da Infra (as telas o mostram como a pasta Infra).
    pub infra_host: bool,
    pub services: Vec<DependencyService>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DependencyService {
    pub id: String,
    pub name: String,
    pub is_running: bool,
}

/// `from` depende de `to`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DependencyEdge {
    pub from_project: String,
    /// `None` = o projeto inteiro (só em `Access`: ninguém nele usa o servidor ainda).
    pub from_service: Option<String>,
    pub to_project: String,
    pub to_service: String,
    pub kind: DependencyKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum DependencyKind {
    /// Um vínculo (`ServiceSpec.links`).
    Link,
    /// Declarada em `depends_on`.
    DependsOn,
    /// Usa um servidor compartilhado: recebe um recurso dele ou cita o endereço dele numa variável.
    Uses,
    /// O projeto tem acesso ao servidor compartilhado, mas nenhum serviço o usa.
    Access,
}
