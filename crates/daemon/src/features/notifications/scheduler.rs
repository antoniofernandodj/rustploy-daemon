//! O laço das notificações: a cada 30 segundos vê os lembretes, o teste do e-mail e a fila.
//!
//! Não guarda "próximo disparo": recalcula, do cadastro, o aviso mais recente que já deveria ter saído e
//! confere no banco. Reiniciar não duplica, e desligar na hora do aviso não o perde.

use super::{NotificationsContext, delivery, email_check, reminders, template};
use crate::domain::{
    DueAlert, NotificationSeverity, NotificationSource, Reminder, STALE_AFTER_DAYS,
};
use crate::features::data_backup::recover;
use crate::store::infra::model::NotificationsInfra;
use crate::store::notifications::{self as store, NewDelivery, NewNotification};
use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use tokio::time::MissedTickBehavior;
use tracing::{info, warn};

const TICK_SECS: u64 = 30;
/// Quanto tempo uma notificação já lida fica no histórico.
const HISTORY_DAYS: i64 = 365;

pub async fn run(ctx: NotificationsContext) {
    // O e-mail anda sozinho: um servidor que não responde não atrasa o aviso no app.
    tokio::spawn(mail_loop(ctx.clone()));
    let mut ticker = ticker();
    loop {
        ticker.tick().await;
        // Recuperando o servidor: os lembretes podem estar chegando agora do git.
        if recover::in_progress() {
            continue;
        }
        if let Err(e) = tick(&ctx, Utc::now()).await {
            warn!(error = %e, "lembretes: não consegui gerar os avisos");
        }
    }
}

async fn mail_loop(ctx: NotificationsContext) {
    let mut ticker = ticker();
    loop {
        ticker.tick().await;
        if recover::in_progress() {
            continue;
        }
        if let Err(e) = delivery::tick(&ctx, Utc::now()).await {
            warn!(error = %e, "fila de e-mails de aviso com erro");
        }
        if let Err(e) = email_check::tick(&ctx, Utc::now()).await {
            warn!(error = %e, "teste automático do e-mail com erro");
        }
    }
}

fn ticker() -> tokio::time::Interval {
    let mut ticker = tokio::time::interval(std::time::Duration::from_secs(TICK_SECS));
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
    ticker
}

/// Gera os avisos devidos.
pub async fn tick(ctx: &NotificationsContext, now: DateTime<Utc>) -> Result<()> {
    let infra = ctx.db.infra().snapshot();
    let notifications = &infra.notifications;
    for reminder in &notifications.reminders {
        if let Some(alert) = reminder.due_alert(now)
            && let Err(e) = fire(ctx, notifications, reminder, alert, now).await
        {
            warn!(reminder_id = %reminder.id, error = %e, "lembrete: não gravei o aviso");
        }
    }
    store::prune(
        &ctx.db,
        now - Duration::days(HISTORY_DAYS),
        now - Duration::days(STALE_AFTER_DAYS),
    )
    .await
}

async fn fire(
    ctx: &NotificationsContext,
    infra: &NotificationsInfra,
    reminder: &Reminder,
    alert: DueAlert,
    now: DateTime<Utc>,
) -> Result<()> {
    let dedupe_key = format!(
        "reminder:{}:{}:{}",
        reminder.id,
        alert.due_at.timestamp(),
        alert.alert_at.timestamp()
    );
    if store::exists(&ctx.db, &dedupe_key).await? {
        return Ok(());
    }
    let input = &reminder.input;
    let left = alert.due_at.with_timezone(&Utc) - now;
    let new = NewNotification {
        dedupe_key,
        source: NotificationSource::Reminder,
        source_id: Some(reminder.id.clone()),
        severity: if left <= Duration::zero() {
            NotificationSeverity::Critical
        } else if left <= Duration::days(7) {
            NotificationSeverity::Warning
        } else {
            NotificationSeverity::Info
        },
        title: input.title.clone(),
        body: input.description.clone(),
        link: (!input.link.is_empty()).then(|| input.link.clone()),
        due_at: Some(alert.due_at),
    };
    if store::insert(&ctx.db, new, emails(ctx, infra, reminder, alert, now), now)
        .await?
        .is_some()
    {
        info!(reminder_id = %reminder.id, due_at = %alert.due_at, "lembrete: aviso gerado");
    }
    Ok(())
}

/// Um e-mail por destinatário, já montado. Sem servidor de e-mail ligado, o aviso é só no app.
fn emails(
    ctx: &NotificationsContext,
    infra: &NotificationsInfra,
    reminder: &Reminder,
    alert: DueAlert,
    now: DateTime<Utc>,
) -> Vec<NewDelivery> {
    let Some(email) = infra.email.as_ref().filter(|email| email.enabled) else {
        return vec![];
    };
    let input = &reminder.input;
    let template = reminders::template_of(infra, input, email.language);
    let message = template::render(
        &template,
        input,
        alert.due_at,
        now,
        &ctx.server_name,
        email.language,
    );
    infra
        .recipients
        .iter()
        .filter(|recipient| input.recipient_ids.contains(&recipient.id))
        .map(|recipient| NewDelivery {
            recipient: recipient.address.clone(),
            ..message.clone()
        })
        .collect()
}
