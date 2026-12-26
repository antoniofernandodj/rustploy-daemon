//! Um diretório por assunto de produto; a camada `api` só adapta pedidos para estas funcionalidades.

pub mod backup;
pub mod data_backup;
pub mod databases;
pub mod dependency_graph;
pub mod deploy;
pub mod environments;
pub mod git_providers;
pub mod iac;
pub mod infra;
pub mod infra_resources;
pub mod ingress;
pub mod jobs;
pub mod maintenance;
pub mod notifications;
pub mod observability;
pub mod registry;
pub mod remote_network;
pub mod service_data;
pub mod services;
pub mod state_git;
pub mod templates;
pub mod update;
pub mod wizard;
