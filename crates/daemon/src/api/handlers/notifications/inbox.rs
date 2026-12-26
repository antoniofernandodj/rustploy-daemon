//! `Notification*`: a caixa de entrada.

use super::reply;
use crate::features::notifications::NotificationsContext;
use crate::protocol::Response;
use crate::store::notifications as store;
use chrono::Utc;

pub async fn list(
    ctx: NotificationsContext,
    unread_only: bool,
    before: Option<String>,
    limit: u32,
) -> Response {
    let found = store::list(&ctx.db, unread_only, before.as_deref(), limit).await;
    reply("DatabaseError", found, Response::Notifications)
}

pub async fn mark_read(ctx: NotificationsContext, ids: Vec<String>) -> Response {
    let done = store::mark_read(&ctx.db, &ids, Utc::now()).await;
    reply("DatabaseError", done, |()| Response::Ok)
}

pub async fn mark_all_read(ctx: NotificationsContext) -> Response {
    let done = store::mark_all_read(&ctx.db, Utc::now()).await;
    reply("DatabaseError", done, |()| Response::Ok)
}

pub async fn retry_email(ctx: NotificationsContext, id: String) -> Response {
    match store::retry_deliveries(&ctx.db, &id, Utc::now()).await {
        Ok(0) => Response::err("NotFound", "nenhum e-mail desta notificação falhou"),
        Ok(_) => Response::Ok,
        Err(e) => Response::err("DatabaseError", e.to_string()),
    }
}
