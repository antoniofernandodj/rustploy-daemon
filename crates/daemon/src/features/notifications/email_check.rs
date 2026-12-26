//! O teste automático do e-mail: descobre hoje que a senha mudou, e não em novembro, quando o aviso
//! não chegaria. Avisa quando o problema começa ou muda de motivo, nunca a cada teste.

use super::{NotificationsContext, email_settings};
use crate::domain::{
    EmailCheckResult, NotificationLanguage, NotificationSeverity, NotificationSource,
};
use crate::platform::smtp::{SmtpError, SmtpFailure};
use crate::store::infra::model::EmailInfra;
use crate::store::notifications::{self as store, NewNotification};
use crate::store::{Db, daemon_settings};
use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

/// Chave de runtime (SQLite) em `daemon_settings`.
const STATE_KEY: &str = "email_check_state";
const SOURCE_ID: &str = "check";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CheckState {
    pub last: Option<EmailCheckResult>,
    /// De onde se conta o próximo teste: o último, ou quando o e-mail foi configurado.
    #[serde(default)]
    counted_from: Option<DateTime<Utc>>,
    /// Sem resposta não avisa na primeira: tenta de novo daqui a uma hora.
    #[serde(default)]
    retry_at: Option<DateTime<Utc>>,
    /// O motivo já avisado.
    #[serde(default)]
    alerted: Option<String>,
}

impl CheckState {
    /// `None`: teste desligado ou ainda sem ponto de partida.
    pub fn next_at(&self, email: &EmailInfra) -> Option<DateTime<Utc>> {
        if !email.enabled || !email.check.enabled {
            return None;
        }
        self.retry_at
            .or_else(|| email.check.next_after(self.counted_from?))
    }
}

pub async fn state(db: &Db) -> Result<CheckState> {
    let saved = daemon_settings::get(db, STATE_KEY).await?;
    Ok(saved
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default())
}

async fn save_state(db: &Db, state: &CheckState) -> Result<()> {
    daemon_settings::set(db, STATE_KEY, &serde_json::to_string(state)?).await
}

/// A configuração mudou: esquece o resultado anterior e conta a partir de agora.
pub async fn restart(ctx: &NotificationsContext, now: DateTime<Utc>) -> Result<()> {
    store::resolve(&ctx.db, NotificationSource::Email, SOURCE_ID, now).await?;
    let state = CheckState {
        counted_from: Some(now),
        ..Default::default()
    };
    save_state(&ctx.db, &state).await
}

/// "Testar agora" na configuração gravada: vira o último resultado. A pessoa já está vendo a falha, então
/// só o conserto mexe no aviso.
pub async fn record_manual(
    ctx: &NotificationsContext,
    result: &Result<(), SmtpError>,
    now: DateTime<Utc>,
) -> Result<()> {
    let mut state = state(&ctx.db).await?;
    state.last = Some(outcome(result, now));
    if result.is_ok() {
        state.retry_at = None;
        state.alerted = None;
        store::resolve(&ctx.db, NotificationSource::Email, SOURCE_ID, now).await?;
    }
    save_state(&ctx.db, &state).await
}

fn outcome(result: &Result<(), SmtpError>, now: DateTime<Utc>) -> EmailCheckResult {
    EmailCheckResult {
        at: now,
        succeeded: result.is_ok(),
        message: match result {
            Ok(()) => String::new(),
            Err(e) => e.to_string(),
        },
    }
}

/// Roda o teste se chegou a hora.
pub async fn tick(ctx: &NotificationsContext, now: DateTime<Utc>) -> Result<()> {
    let infra = ctx.db.infra().snapshot();
    let Some(email) = infra.notifications.email.as_ref() else {
        return Ok(());
    };
    if !email.enabled || !email.check.enabled {
        return Ok(());
    }
    let mut state = state(&ctx.db).await?;
    if state.counted_from.is_none() {
        // Veio do git (servidor recuperado): começa a contar agora.
        state.counted_from = Some(now);
        return save_state(&ctx.db, &state).await;
    }
    if state.next_at(email).is_none_or(|next| now < next) {
        return Ok(());
    }
    let recipient = match email.check.send_message {
        true => email.check.recipient_id.clone().or_else(|| {
            let first = infra.notifications.recipients.first();
            first.map(|recipient| recipient.id.clone())
        }),
        false => None,
    };
    let result = email_settings::probe(ctx, email, recipient.as_deref()).await;
    // Salvaram outra configuração durante o teste: este resultado é da anterior.
    if ctx.db.infra().snapshot().notifications.email.as_ref() != Some(email) {
        return Ok(());
    }
    state.last = Some(outcome(&result, now));
    let was_retry = state.retry_at.take().is_some();
    match result {
        Ok(()) => {
            state.alerted = None;
            store::resolve(&ctx.db, NotificationSource::Email, SOURCE_ID, now).await?;
        }
        Err(error) => {
            let reason = format!("{:?}", error.failure);
            if state.alerted.as_ref() == Some(&reason) {
                // já avisado
            } else if error.is_definitive() || was_retry {
                store::resolve(&ctx.db, NotificationSource::Email, SOURCE_ID, now).await?;
                alert(ctx, &error, email.language, now).await?;
                state.alerted = Some(reason);
            } else {
                state.retry_at = Some(now + Duration::hours(1));
            }
        }
    }
    if state.retry_at.is_none() {
        state.counted_from = Some(now);
    }
    save_state(&ctx.db, &state).await
}

async fn alert(
    ctx: &NotificationsContext,
    error: &SmtpError,
    language: NotificationLanguage,
    now: DateTime<Utc>,
) -> Result<()> {
    let title = match (language, error.failure) {
        (NotificationLanguage::Portuguese, SmtpFailure::Login) => {
            "O servidor de e-mail recusou a senha"
        }
        (NotificationLanguage::Portuguese, _) => "O teste do e-mail falhou",
        (NotificationLanguage::English, SmtpFailure::Login) => {
            "The email server refused the password"
        }
        (NotificationLanguage::English, _) => "The email test failed",
    };
    let new = NewNotification {
        dedupe_key: format!("email:check:{}", now.timestamp()),
        source: NotificationSource::Email,
        source_id: Some(SOURCE_ID.into()),
        severity: NotificationSeverity::Warning,
        title: title.into(),
        body: error.to_string(),
        link: None,
        due_at: None,
    };
    store::insert(&ctx.db, new, vec![], now).await?;
    Ok(())
}
