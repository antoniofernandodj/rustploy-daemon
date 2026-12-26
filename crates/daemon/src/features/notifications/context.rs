//! O que as notificações precisam do resto do daemon.

use crate::domain::NotificationLanguage;
use crate::platform::secrets::SecretsManager;
use crate::platform::smtp::SmtpServer;
use crate::store::Db;
use crate::store::infra::model::EmailInfra;
use anyhow::{Context, Result};
use std::sync::Arc;

#[derive(Clone)]
pub struct NotificationsContext {
    pub db: Arc<Db>,
    pub secrets: Arc<SecretsManager>,
    /// Como o servidor se identifica nos e-mails.
    pub server_name: String,
}

impl NotificationsContext {
    /// O domínio da API ou, sem ele, o nome da máquina.
    pub fn server_name(api_domain: Option<&str>) -> String {
        api_domain
            .map(str::trim)
            .filter(|domain| !domain.is_empty())
            .map(str::to_string)
            .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "rustploy".into())
    }

    /// O idioma dos textos que o daemon escreve.
    pub fn language(&self) -> NotificationLanguage {
        let infra = self.db.infra().snapshot();
        infra
            .notifications
            .email
            .as_ref()
            .map(|email| email.language)
            .unwrap_or_default()
    }

    /// O servidor de e-mail gravado, com a senha aberta.
    pub(super) fn smtp_server(&self, email: &EmailInfra) -> Result<SmtpServer> {
        let password = match &email.password_enc {
            Some(sealed) => self
                .secrets
                .decrypt(sealed)
                .context("não consegui abrir a senha gravada do e-mail")?,
            None => String::new(),
        };
        Ok(SmtpServer {
            host: email.host.clone(),
            port: email.port,
            security: email.security,
            username: email.username.clone(),
            password,
            from_name: email.from_name.clone(),
            from_address: email.from_address.clone(),
        })
    }
}
