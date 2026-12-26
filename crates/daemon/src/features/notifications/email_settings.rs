//! O servidor de e-mail e os destinatários. A senha é gravada cifrada e nunca volta à tela.

use super::{NotificationsContext, email_check, template};
use crate::domain::{EmailRecipient, EmailSecurity, EmailSettings, EmailSettingsView};
use crate::platform::smtp::{self, Email};
use crate::store::infra::model::EmailInfra;
use anyhow::{Result, anyhow, bail};
use chrono::{DateTime, Utc};

pub async fn view(ctx: &NotificationsContext) -> Result<EmailSettingsView> {
    let infra = ctx.db.infra().snapshot();
    let state = email_check::state(&ctx.db).await?;
    let email = infra.notifications.email.as_ref();
    Ok(EmailSettingsView {
        password_set: email.is_some_and(|e| e.password_enc.is_some()),
        next_check_at: email.and_then(|e| state.next_at(e)),
        settings: email.map(|e| EmailSettings {
            enabled: e.enabled,
            host: e.host.clone(),
            port: e.port,
            security: e.security,
            username: e.username.clone(),
            password: None,
            from_name: e.from_name.clone(),
            from_address: e.from_address.clone(),
            language: e.language,
            check: e.check.clone(),
        }),
        recipients: infra.notifications.recipients.clone(),
        last_check: state.last,
    })
}

/// Une o que veio da tela ao gravado: senha ausente ou vazia mantém a gravada; sem usuário, sem senha.
fn to_infra(ctx: &NotificationsContext, settings: EmailSettings) -> Result<EmailInfra> {
    let host = settings.host.trim().to_string();
    let username = settings.username.trim().to_string();
    let from_address = settings.from_address.trim().to_string();
    if host.is_empty() || host.contains(char::is_whitespace) || host.contains('/') {
        bail!("informe o servidor de e-mail, sem https:// (smtp.exemplo.com)");
    }
    if settings.port == 0 {
        bail!("informe a porta do servidor de e-mail");
    }
    if !smtp::is_address(&from_address) {
        bail!("o remetente precisa ser um endereço de e-mail");
    }
    if settings.from_name.contains(['\n', '\r']) {
        bail!("o nome do remetente vai numa linha só");
    }
    settings
        .check
        .validate()
        .map_err(|message| anyhow!(message))?;
    let infra = ctx.db.infra().snapshot();
    let saved = infra.notifications.email.as_ref();
    let password_enc = match settings.password.filter(|p| !p.is_empty()) {
        _ if username.is_empty() => None,
        Some(password) => Some(ctx.secrets.encrypt(&password)?),
        None => saved.and_then(|e| e.password_enc.clone()),
    };
    if settings.security == EmailSecurity::None && !username.is_empty() {
        bail!("sem criptografia o usuário e a senha ficariam expostos: escolha STARTTLS ou TLS");
    }
    if !username.is_empty() && password_enc.is_none() {
        bail!("informe a senha do servidor de e-mail");
    }
    Ok(EmailInfra {
        enabled: settings.enabled,
        host,
        port: settings.port,
        security: settings.security,
        username,
        password_enc,
        from_name: settings.from_name.trim().to_string(),
        from_address,
        language: settings.language,
        check: settings.check,
    })
}

pub async fn save(
    ctx: &NotificationsContext,
    settings: EmailSettings,
    now: DateTime<Utc>,
) -> Result<EmailSettingsView> {
    let mut email = to_infra(ctx, settings)?;
    ctx.db.infra().update(|st| {
        let recipients = &st.notifications.recipients;
        if let Some(id) = &email.check.recipient_id
            && !recipients.iter().any(|r| r.id == *id)
        {
            email.check.recipient_id = None;
        }
        st.notifications.email = Some(email);
        Ok(())
    })?;
    // Outra configuração, outra história: o erro anterior não diz nada sobre ela.
    email_check::restart(ctx, now).await?;
    view(ctx).await
}

pub async fn clear(ctx: &NotificationsContext, now: DateTime<Utc>) -> Result<EmailSettingsView> {
    ctx.db.infra().update(|st| {
        st.notifications.email = None;
        Ok(())
    })?;
    email_check::restart(ctx, now).await?;
    view(ctx).await
}

/// **Enviar teste**: com destinatário, manda um e-mail; sem, só conecta e faz login. `draft` é o que está
/// na tela; ausente, testa o gravado (e o resultado fica como o último teste).
pub async fn test(
    ctx: &NotificationsContext,
    draft: Option<EmailSettings>,
    recipient_id: Option<String>,
    now: DateTime<Utc>,
) -> Result<()> {
    let is_draft = draft.is_some();
    let email = match draft {
        Some(settings) => to_infra(ctx, settings)?,
        None => saved(ctx)?,
    };
    let result = probe(ctx, &email, recipient_id.as_deref()).await;
    if !is_draft {
        email_check::record_manual(ctx, &result, now).await?;
    }
    Ok(result?)
}

fn saved(ctx: &NotificationsContext) -> Result<EmailInfra> {
    let infra = ctx.db.infra().snapshot();
    infra
        .notifications
        .email
        .clone()
        .ok_or_else(|| anyhow!("nenhum servidor de e-mail configurado"))
}

/// O teste em si, usado pelo botão e pelo teste automático.
pub(super) async fn probe(
    ctx: &NotificationsContext,
    email: &EmailInfra,
    recipient_id: Option<&str>,
) -> Result<(), smtp::SmtpError> {
    let invalid = |detail: String| smtp::SmtpError {
        failure: smtp::SmtpFailure::Invalid,
        detail,
    };
    let server = ctx
        .smtp_server(email)
        .map_err(|e| invalid(format!("{e:#}")))?;
    let Some(id) = recipient_id else {
        return server.check().await;
    };
    let infra = ctx.db.infra().snapshot();
    let recipient = infra
        .notifications
        .recipients
        .iter()
        .find(|r| r.id == id)
        .ok_or_else(|| invalid("o destinatário do teste não existe".into()))?;
    let message = template::test_message(&ctx.server_name, email.language);
    server
        .send(&Email {
            message_id: format!("<test-{}@rustploy>", ulid::Ulid::new()),
            to: recipient.address.clone(),
            subject: message.subject,
            text: message.text,
            html: message.html,
        })
        .await
}

/// Cria (id vazio) ou altera um destinatário.
pub fn save_recipient(
    ctx: &NotificationsContext,
    mut recipient: EmailRecipient,
) -> Result<EmailRecipient> {
    recipient.name = recipient.name.trim().to_string();
    recipient.address = recipient.address.trim().to_string();
    if !smtp::is_address(&recipient.address) {
        bail!("'{}' não é um endereço de e-mail", recipient.address);
    }
    if recipient.name.is_empty() {
        recipient.name = recipient.address.clone();
    }
    ctx.db.infra().update(|st| {
        let recipients = &mut st.notifications.recipients;
        if recipients
            .iter()
            .any(|r| r.id != recipient.id && r.address.eq_ignore_ascii_case(&recipient.address))
        {
            bail!("este endereço já está cadastrado");
        }
        if recipient.id.is_empty() {
            recipient.id = format!("rcp_{}", ulid::Ulid::new().to_string().to_lowercase());
            recipients.push(recipient.clone());
        } else {
            let saved = recipients
                .iter_mut()
                .find(|r| r.id == recipient.id)
                .ok_or_else(|| anyhow!("destinatário não encontrado"))?;
            *saved = recipient.clone();
        }
        Ok(recipient)
    })
}

/// Apaga o destinatário. Em uso por um lembrete, recusa: apagar calaria o e-mail dele sem ninguém notar.
pub fn delete_recipient(ctx: &NotificationsContext, id: &str) -> Result<()> {
    ctx.db.infra().update(|st| {
        let notifications = &mut st.notifications;
        let used_by: Vec<&str> = notifications
            .reminders
            .iter()
            .filter(|r| r.input.recipient_ids.iter().any(|used| used == id))
            .map(|r| r.input.title.as_str())
            .collect();
        if !used_by.is_empty() {
            bail!("este destinatário está em uso por: {}", used_by.join(", "));
        }
        let before = notifications.recipients.len();
        notifications.recipients.retain(|r| r.id != id);
        if notifications.recipients.len() == before {
            bail!("destinatário não encontrado");
        }
        if let Some(email) = &mut notifications.email
            && email.check.recipient_id.as_deref() == Some(id)
        {
            email.check.recipient_id = None;
        }
        Ok(())
    })
}
