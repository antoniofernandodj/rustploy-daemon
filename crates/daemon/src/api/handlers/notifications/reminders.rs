//! `Reminder*`: o cadastro dos lembretes.

use super::reply;
use crate::domain::{NotificationTemplate, ReminderInput};
use crate::features::notifications::{NotificationsContext, reminders};
use crate::protocol::Response;
use chrono::{DateTime, FixedOffset, Utc};
use tracing::info;

const INVALID: &str = "InvalidReminder";

pub fn list(ctx: NotificationsContext) -> Response {
    Response::Reminders(reminders::list(&ctx, Utc::now()))
}

pub fn preview(
    ctx: NotificationsContext,
    reminder: ReminderInput,
    template: Option<NotificationTemplate>,
) -> Response {
    let preview = reminders::preview(&ctx, reminder, template, Utc::now());
    reply(INVALID, preview, |p| Response::ReminderPreview(Box::new(p)))
}

pub fn calendar(ctx: NotificationsContext, id: String) -> Response {
    let calendar = reminders::calendar(&ctx, &id, Utc::now());
    reply(INVALID, calendar, |(filename, content)| {
        Response::ReminderCalendar { filename, content }
    })
}

pub fn create(ctx: NotificationsContext, reminder: ReminderInput) -> Response {
    let created = reminders::create(&ctx, reminder, Utc::now());
    reply(INVALID, created, |view| {
        info!(target: "audit", action = "reminder_create", reminder_id = %view.reminder.id, "lembrete criado");
        Response::Reminder(Box::new(view))
    })
}

pub fn update(ctx: NotificationsContext, id: String, reminder: ReminderInput) -> Response {
    let updated = reminders::update(&ctx, &id, reminder, Utc::now());
    reply(INVALID, updated, |view| {
        info!(target: "audit", action = "reminder_update", reminder_id = %id, "lembrete alterado");
        Response::Reminder(Box::new(view))
    })
}

pub async fn delete(ctx: NotificationsContext, id: String) -> Response {
    let deleted = reminders::delete(&ctx, &id, Utc::now()).await;
    reply(INVALID, deleted, |()| {
        info!(target: "audit", action = "reminder_delete", reminder_id = %id, "lembrete apagado");
        Response::Ok
    })
}

pub async fn mark_handled(
    ctx: NotificationsContext,
    id: String,
    due_at: DateTime<FixedOffset>,
) -> Response {
    let handled = reminders::mark_handled(&ctx, &id, due_at, Utc::now()).await;
    reply(INVALID, handled, |view| {
        info!(target: "audit", action = "reminder_handled", reminder_id = %id, due_at = %due_at, "vencimento resolvido");
        Response::Reminder(Box::new(view))
    })
}
