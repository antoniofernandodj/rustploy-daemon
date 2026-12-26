//! Cadastro dos lembretes: criar, editar, apagar, "Já renovei" e a prévia.

use super::{NotificationsContext, template};
use crate::domain::{NotificationTemplate, Reminder, ReminderInput, ReminderPreview, ReminderView};
use crate::store::infra::model::NotificationsInfra;
use crate::store::notifications as store;
use anyhow::{Result, anyhow, bail};
use chrono::{DateTime, FixedOffset, Utc};

pub fn list(ctx: &NotificationsContext, now: DateTime<Utc>) -> Vec<ReminderView> {
    let infra = ctx.db.infra().snapshot();
    let mut views: Vec<ReminderView> = infra
        .notifications
        .reminders
        .iter()
        .map(|reminder| reminder.view(now))
        .collect();
    // O que vence primeiro em cima; sem data em aberto, no fim.
    views.sort_by_key(|view| {
        let next = view.overdue_at.or(view.next_due_at);
        (next.is_none(), next, view.reminder.id.clone())
    });
    views
}

fn normalize(mut input: ReminderInput) -> ReminderInput {
    input.title = input.title.trim().to_string();
    input.description = input.description.trim().to_string();
    input.link = input.link.trim().to_string();
    input.recipient_ids.dedup();
    input.template_id = input.template_id.filter(|id| !id.is_empty());
    input
}

fn find_template(
    infra: &NotificationsInfra,
    id: Option<&str>,
    language: crate::domain::NotificationLanguage,
) -> Option<NotificationTemplate> {
    match id {
        None => Some(template::default_template(language)),
        Some(id) => infra.templates.iter().find(|t| t.id == id).cloned(),
    }
}

/// O modelo do lembrete; um que sumiu por um commit externo cai no padrão, e o aviso sai mesmo assim.
pub(super) fn template_of(
    infra: &NotificationsInfra,
    input: &ReminderInput,
    language: crate::domain::NotificationLanguage,
) -> NotificationTemplate {
    find_template(infra, input.template_id.as_deref(), language)
        .unwrap_or_else(|| template::default_template(language))
}

/// Confere o cadastro inteiro, inclusive o que ele aponta. O erro aparece hoje, e não daqui a 11 meses.
fn check(ctx: &NotificationsContext, input: &ReminderInput) -> Result<()> {
    input.validate().map_err(|message| anyhow!(message))?;
    let infra = ctx.db.infra().snapshot();
    let notifications = &infra.notifications;
    for id in &input.recipient_ids {
        if !notifications.recipients.iter().any(|r| r.id == *id) {
            bail!("o destinatário {id} não existe");
        }
    }
    let template = find_template(notifications, input.template_id.as_deref(), ctx.language())
        .ok_or_else(|| anyhow!("o modelo de e-mail escolhido não existe"))?;
    let missing = template::missing_variables(&template, input);
    if !missing.is_empty() {
        bail!(
            "o modelo '{}' usa variáveis sem valor: {}",
            template.name,
            missing.join(", ")
        );
    }
    Ok(())
}

/// Um cadastro cujos avisos já passaram todos nunca avisaria: melhor dizer agora.
fn check_future(reminder: &Reminder, now: DateTime<Utc>) -> Result<()> {
    if !reminder.input.enabled || reminder.input.every_months.is_some() {
        return Ok(());
    }
    if reminder.input.due_at <= now {
        bail!("a data do vencimento já passou");
    }
    if reminder.upcoming_alerts(now).is_empty() {
        bail!("todos os avisos escolhidos já passaram: inclua uma antecedência menor");
    }
    Ok(())
}

pub fn create(
    ctx: &NotificationsContext,
    input: ReminderInput,
    now: DateTime<Utc>,
) -> Result<ReminderView> {
    let input = normalize(input);
    check(ctx, &input)?;
    let reminder = Reminder {
        id: format!("rem_{}", ulid::Ulid::new().to_string().to_lowercase()),
        input,
        since: now,
        handled_through: None,
    };
    check_future(&reminder, now)?;
    ctx.db.infra().update(|st| {
        st.notifications.reminders.push(reminder.clone());
        Ok(())
    })?;
    Ok(reminder.view(now))
}

pub fn update(
    ctx: &NotificationsContext,
    id: &str,
    input: ReminderInput,
    now: DateTime<Utc>,
) -> Result<ReminderView> {
    let input = normalize(input);
    check(ctx, &input)?;
    ctx.db.infra().update(|st| {
        let reminder = find_mut(&mut st.notifications, id)?;
        let old = std::mem::replace(&mut reminder.input, input);
        let new = &reminder.input;
        let moved = (old.due_at, old.every_months) != (new.due_at, new.every_months);
        let turned_on = new.enabled && !old.enabled;
        if moved {
            // Outra data é outro vencimento: o "Já renovei" era do anterior.
            reminder.handled_through = None;
        }
        if moved || turned_on || old.advances != new.advances {
            // Um aviso que passa a existir no passado não dispara.
            reminder.since = now;
            check_future(reminder, now)?;
        }
        Ok(reminder.view(now))
    })
}

/// O lembrete como `.ics`: o nome do arquivo e o conteúdo.
pub fn calendar(
    ctx: &NotificationsContext,
    id: &str,
    now: DateTime<Utc>,
) -> Result<(String, String)> {
    let infra = ctx.db.infra().snapshot();
    let reminder = infra
        .notifications
        .reminders
        .iter()
        .find(|reminder| reminder.id == id)
        .ok_or_else(|| anyhow!("lembrete não encontrado"))?;
    let name: String = reminder
        .input
        .title
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .take(60)
        .collect();
    Ok((
        format!("{}.ics", name.trim_matches('-').to_lowercase()),
        super::calendar::to_ics(reminder, now),
    ))
}

fn find_mut<'a>(infra: &'a mut NotificationsInfra, id: &str) -> Result<&'a mut Reminder> {
    infra
        .reminders
        .iter_mut()
        .find(|reminder| reminder.id == id)
        .ok_or_else(|| anyhow!("lembrete não encontrado"))
}

pub async fn delete(ctx: &NotificationsContext, id: &str, now: DateTime<Utc>) -> Result<()> {
    ctx.db.infra().update(|st| {
        find_mut(&mut st.notifications, id)?;
        st.notifications.reminders.retain(|r| r.id != id);
        Ok(())
    })?;
    store::resolve_reminder(&ctx.db, id, None, now).await
}

/// "Já renovei": encerra o vencimento `due_at`. Cancela os avisos que faltavam; repetindo, passa a valer o
/// seguinte.
pub async fn mark_handled(
    ctx: &NotificationsContext,
    id: &str,
    due_at: DateTime<FixedOffset>,
    now: DateTime<Utc>,
) -> Result<ReminderView> {
    let view = ctx.db.infra().update(|st| {
        let reminder = find_mut(&mut st.notifications, id)?;
        // Só o vencimento em aberto (ou um anterior): resolver um futuro calaria os do meio.
        if reminder.next_due(now).is_none_or(|next| due_at > next)
            && reminder.overdue(now).is_none_or(|overdue| due_at > overdue)
        {
            bail!("este vencimento não está em aberto");
        }
        let through = due_at.with_timezone(&Utc);
        reminder.handled_through = reminder.handled_through.max(Some(through));
        Ok(reminder.view(now))
    })?;
    store::resolve_reminder(&ctx.db, id, Some(due_at), now).await?;
    Ok(view)
}

/// As datas e o e-mail do **próximo aviso**, sem gravar. `draft`: um modelo ainda em edição.
pub fn preview(
    ctx: &NotificationsContext,
    input: ReminderInput,
    draft: Option<NotificationTemplate>,
    now: DateTime<Utc>,
) -> Result<ReminderPreview> {
    let input = normalize(input);
    input.validate().map_err(|message| anyhow!(message))?;
    let language = ctx.language();
    let template = match draft {
        Some(draft) => {
            template::validate(&draft).map_err(|message| anyhow!(message))?;
            draft
        }
        None => template_of(&ctx.db.infra().snapshot().notifications, &input, language),
    };
    let missing_variables = template::missing_variables(&template, &input);
    let reminder = Reminder {
        id: String::new(),
        input,
        since: now,
        handled_through: None,
    };
    let upcoming_alerts = reminder.upcoming_alerts(now);
    let due = reminder.next_due(now).unwrap_or(reminder.input.due_at);
    let sent_at = upcoming_alerts
        .first()
        .map_or(now, |at| at.with_timezone(&Utc));
    let email = template::render(
        &template,
        &reminder.input,
        due,
        sent_at,
        &ctx.server_name,
        language,
    );
    Ok(ReminderPreview {
        upcoming_alerts,
        subject: email.subject,
        text: email.text,
        html: email.html,
        missing_variables,
    })
}
