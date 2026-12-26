//! `EmailSettings*` e `EmailRecipient*`: o servidor de e-mail e quem recebe. As gravações são proibidas ao
//! agente MCP (ver `api::agent::tools::proibido_ao_agente`).

use super::reply;
use crate::domain::{EmailRecipient, EmailSettings, EmailSettingsView};
use crate::features::notifications::{NotificationsContext, email_settings};
use crate::protocol::Response;
use chrono::Utc;
use tracing::info;

const INVALID: &str = "InvalidEmailSettings";

fn settings_reply(result: anyhow::Result<EmailSettingsView>) -> Response {
    reply(INVALID, result, |view| {
        Response::EmailSettings(Box::new(view))
    })
}

pub async fn get(ctx: NotificationsContext) -> Response {
    settings_reply(email_settings::view(&ctx).await)
}

pub async fn set(ctx: NotificationsContext, settings: EmailSettings) -> Response {
    let saved = email_settings::save(&ctx, settings, Utc::now()).await;
    if saved.is_ok() {
        info!(target: "audit", action = "email_settings_set", "servidor de e-mail gravado");
    }
    settings_reply(saved)
}

pub async fn test(
    ctx: NotificationsContext,
    settings: Option<EmailSettings>,
    recipient_id: Option<String>,
) -> Response {
    let tested = email_settings::test(&ctx, settings, recipient_id, Utc::now()).await;
    reply("EmailTestFailed", tested, |()| Response::Ok)
}

pub async fn clear(ctx: NotificationsContext) -> Response {
    let cleared = email_settings::clear(&ctx, Utc::now()).await;
    if cleared.is_ok() {
        info!(target: "audit", action = "email_settings_clear", "servidor de e-mail apagado");
    }
    settings_reply(cleared)
}

pub fn save_recipient(ctx: NotificationsContext, recipient: EmailRecipient) -> Response {
    let saved = email_settings::save_recipient(&ctx, recipient);
    reply(INVALID, saved, |recipient| {
        info!(target: "audit", action = "email_recipient_save", recipient_id = %recipient.id, "destinatário gravado");
        Response::EmailRecipient(recipient)
    })
}

pub fn delete_recipient(ctx: NotificationsContext, id: String) -> Response {
    let deleted = email_settings::delete_recipient(&ctx, &id);
    reply(INVALID, deleted, |()| {
        info!(target: "audit", action = "email_recipient_delete", recipient_id = %id, "destinatário apagado");
        Response::Ok
    })
}
