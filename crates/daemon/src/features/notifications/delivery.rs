//! O carteiro: envia os e-mails da fila, um por destinatário, para um endereço errado não derrubar os
//! outros. Falha passageira tenta de novo por três dias; a definitiva para na hora e vira aviso no app.

use super::NotificationsContext;
use crate::domain::{NotificationLanguage, NotificationSeverity, NotificationSource};
use crate::platform::smtp::Email;
use crate::store::notifications::{self as store, NewNotification, QueuedDelivery};
use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use tracing::{info, warn};

/// Quanto esperar depois da tentativa de número `attempts` (a primeira é 1). `None`: desistir.
fn retry_delay(attempts: u32) -> Option<Duration> {
    match attempts {
        0 | 1 => Some(Duration::minutes(1)),
        2 => Some(Duration::minutes(5)),
        3 => Some(Duration::minutes(15)),
        4 => Some(Duration::hours(1)),
        5 => Some(Duration::hours(6)),
        // de 12 em 12 horas até fechar três dias desde a primeira
        6..=10 => Some(Duration::hours(12)),
        _ => None,
    }
}

/// Envia o que está na hora. Com o e-mail desligado a fila espera.
pub async fn tick(ctx: &NotificationsContext, now: DateTime<Utc>) -> Result<()> {
    let queue = store::due_deliveries(&ctx.db, now).await?;
    if queue.is_empty() {
        return Ok(());
    }
    let infra = ctx.db.infra().snapshot();
    let Some(email) = infra.notifications.email.as_ref().filter(|e| e.enabled) else {
        return Ok(());
    };
    let server = ctx.smtp_server(email)?;
    for delivery in queue {
        if !store::is_pending(&ctx.db, &delivery.id).await? {
            continue;
        }
        let message = Email {
            message_id: format!("<{}@rustploy>", delivery.id),
            to: delivery.email.recipient.clone(),
            subject: delivery.email.subject.clone(),
            text: delivery.email.text.clone(),
            html: delivery.email.html.clone(),
        };
        let Err(error) = server.send(&message).await else {
            info!(delivery_id = %delivery.id, "e-mail de aviso enviado");
            store::delivery_sent(&ctx.db, &delivery.id, now).await?;
            continue;
        };
        let retry_at = match error.is_definitive() {
            true => None,
            false => retry_delay(delivery.attempts + 1).map(|delay| now + delay),
        };
        warn!(delivery_id = %delivery.id, error = %error, retry_at = ?retry_at, "e-mail de aviso não saiu");
        let reason = error.to_string();
        store::delivery_failed(&ctx.db, &delivery.id, &reason, retry_at).await?;
        if retry_at.is_none() {
            gave_up(ctx, &delivery, &reason, email.language, now).await?;
        }
    }
    Ok(())
}

async fn gave_up(
    ctx: &NotificationsContext,
    delivery: &QueuedDelivery,
    reason: &str,
    language: NotificationLanguage,
    now: DateTime<Utc>,
) -> Result<()> {
    let title = match language {
        NotificationLanguage::Portuguese => {
            format!("Não consegui enviar o e-mail de \"{}\"", delivery.title)
        }
        NotificationLanguage::English => {
            format!("Could not send the email for \"{}\"", delivery.title)
        }
    };
    let new = NewNotification {
        dedupe_key: format!("email:delivery:{}:{}", delivery.id, now.timestamp()),
        source: NotificationSource::Email,
        source_id: Some(delivery.id.clone()),
        severity: NotificationSeverity::Warning,
        title,
        body: format!("{}: {reason}", delivery.email.recipient),
        link: None,
        due_at: None,
    };
    store::insert(&ctx.db, new, vec![], now).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tentativas_cabem_em_tres_dias() {
        let total: Duration = (1..=20).map_while(retry_delay).sum();
        assert!(
            total > Duration::days(2) && total <= Duration::days(3),
            "{total}"
        );
        assert_eq!(retry_delay(11), None);
    }
}
