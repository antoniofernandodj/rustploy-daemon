//! Cadastro dos modelos de e-mail. O padrão vem no binário e aparece primeiro na lista, com id vazio.

use super::{NotificationsContext, template};
use crate::domain::NotificationTemplate;
use anyhow::{Result, anyhow, bail};

pub fn list(ctx: &NotificationsContext) -> Vec<NotificationTemplate> {
    let mut templates = vec![template::default_template(ctx.language())];
    templates.extend(ctx.db.infra().snapshot().notifications.templates.clone());
    templates
}

/// Cria (id vazio) ou altera um modelo.
pub fn save(
    ctx: &NotificationsContext,
    mut template: NotificationTemplate,
) -> Result<NotificationTemplate> {
    template.name = template.name.trim().to_string();
    template::validate(&template).map_err(|message| anyhow!(message))?;
    ctx.db.infra().update(|st| {
        let templates = &mut st.notifications.templates;
        if template.id.is_empty() {
            template.id = format!("tpl_{}", ulid::Ulid::new().to_string().to_lowercase());
            templates.push(template.clone());
        } else {
            let saved = templates
                .iter_mut()
                .find(|t| t.id == template.id)
                .ok_or_else(|| anyhow!("modelo não encontrado"))?;
            *saved = template.clone();
        }
        Ok(template)
    })
}

pub fn delete(ctx: &NotificationsContext, id: &str) -> Result<()> {
    ctx.db.infra().update(|st| {
        let used_by: Vec<&str> = st
            .notifications
            .reminders
            .iter()
            .filter(|r| r.input.template_id.as_deref() == Some(id))
            .map(|r| r.input.title.as_str())
            .collect();
        if !used_by.is_empty() {
            bail!("este modelo está em uso por: {}", used_by.join(", "));
        }
        let before = st.notifications.templates.len();
        st.notifications.templates.retain(|t| t.id != id);
        if st.notifications.templates.len() == before {
            bail!("modelo não encontrado");
        }
        Ok(())
    })
}
