//! `NotificationTemplate*`: os modelos de e-mail.

use super::reply;
use crate::domain::NotificationTemplate;
use crate::features::notifications::{NotificationsContext, templates};
use crate::protocol::Response;

const INVALID: &str = "InvalidTemplate";

pub fn list(ctx: NotificationsContext) -> Response {
    Response::NotificationTemplates(templates::list(&ctx))
}

pub fn save(ctx: NotificationsContext, template: NotificationTemplate) -> Response {
    reply(
        INVALID,
        templates::save(&ctx, template),
        Response::NotificationTemplate,
    )
}

pub fn delete(ctx: NotificationsContext, id: String) -> Response {
    reply(INVALID, templates::delete(&ctx, &id), |()| Response::Ok)
}
