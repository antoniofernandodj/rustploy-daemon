//! Ingress: proxy reverso HTTP/HTTPS embutido, tabela de rotas e TLS/ACME.

pub mod api_route;
pub mod external_ports;
pub mod firewall;
pub mod honeypot;
pub mod port_suggestions;
pub mod proxy;
pub mod router;
pub mod routes;
pub mod tls;

pub use router::IngressController;
pub use tls::TlsManager;
