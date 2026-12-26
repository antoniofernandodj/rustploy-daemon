//! Infraestrutura transversal (barramento de eventos, segredos, health checks), sem regra de negócio.

pub mod age_format;
pub mod config;
pub mod connection;
pub mod env_validation;
pub mod errors;
pub mod event_bus;
pub mod health;
pub mod https_client;
pub mod log_sink;
pub mod log_store;
pub mod s3;
pub mod secrets;
pub mod shutdown;
pub mod smtp;
pub mod ttl_cache;
