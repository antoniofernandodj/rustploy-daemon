//! Handlers das notificações, dos lembretes e do e-mail: traduzem o `Command` para `features::notifications`.
//! Plano: `docs/plano-notificacoes-e-lembretes.md`.

mod email;
mod inbox;
mod reminders;
mod templates;

use crate::bootstrap::state::AppState;
use crate::protocol::{Command, Response as RpResponse};

pub async fn dispatch(state: AppState, cmd: Command) -> RpResponse {
    let ctx = state.notifications_ctx();
    match cmd {
        Command::NotificationList {
            unread_only,
            before,
            limit,
        } => inbox::list(ctx, unread_only, before, limit).await,
        Command::NotificationMarkRead { ids } => inbox::mark_read(ctx, ids).await,
        Command::NotificationMarkAllRead => inbox::mark_all_read(ctx).await,
        Command::NotificationEmailRetry { id } => inbox::retry_email(ctx, id).await,
        Command::ReminderList => reminders::list(ctx),
        Command::ReminderPreview { reminder, template } => {
            reminders::preview(ctx, reminder, template)
        }
        Command::ReminderCalendar { id } => reminders::calendar(ctx, id),
        Command::ReminderCreate { reminder } => reminders::create(ctx, reminder),
        Command::ReminderUpdate { id, reminder } => reminders::update(ctx, id, reminder),
        Command::ReminderDelete { id } => reminders::delete(ctx, id).await,
        Command::ReminderMarkHandled { id, due_at } => {
            reminders::mark_handled(ctx, id, due_at).await
        }
        Command::NotificationTemplateList => templates::list(ctx),
        Command::NotificationTemplateSave { template } => templates::save(ctx, template),
        Command::NotificationTemplateDelete { id } => templates::delete(ctx, id),
        Command::EmailSettingsGet => email::get(ctx).await,
        Command::EmailSettingsSet { settings } => email::set(ctx, settings).await,
        Command::EmailSettingsTest {
            settings,
            recipient_id,
        } => email::test(ctx, settings, recipient_id).await,
        Command::EmailSettingsClear => email::clear(ctx).await,
        Command::EmailRecipientSave { recipient } => email::save_recipient(ctx, recipient),
        Command::EmailRecipientDelete { id } => email::delete_recipient(ctx, id),
        _ => RpResponse::err("NotImplemented", "command not yet implemented"),
    }
}

/// O sucesso como resposta, ou o erro com a causa inteira.
fn reply<T>(
    code: &str,
    result: anyhow::Result<T>,
    respond: impl FnOnce(T) -> RpResponse,
) -> RpResponse {
    match result {
        Ok(value) => respond(value),
        Err(e) => RpResponse::err(code, format!("{e:#}")),
    }
}
