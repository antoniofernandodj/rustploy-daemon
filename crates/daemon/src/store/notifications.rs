//! As notificações geradas e a fila de e-mails de cada uma (runtime, no SQLite). O **cadastro** (lembretes,
//! e-mail, destinatários, modelos) mora em `notifications.yml` (`store::infra`).
//!
//! Os instantes são gravados com o mesmo formato (UTC, milissegundos), então comparam como texto.

use super::Db;
use crate::domain::{
    DeliveryStatus, Notification, NotificationDelivery, NotificationInbox, NotificationSeverity,
    NotificationSource,
};
use anyhow::{Context, Result};
use chrono::{DateTime, FixedOffset, SecondsFormat, Utc};
use serde::{Serialize, de::DeserializeOwned};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

/// Quantas não lidas vão no snapshot.
const INBOX_LIMIT: u32 = 50;

pub struct NewNotification {
    /// Única: o mesmo aviso não entra duas vezes.
    pub dedupe_key: String,
    pub source: NotificationSource,
    pub source_id: Option<String>,
    pub severity: NotificationSeverity,
    pub title: String,
    pub body: String,
    pub link: Option<String>,
    pub due_at: Option<DateTime<FixedOffset>>,
}

/// Um e-mail já montado: toda tentativa envia o mesmo texto.
#[derive(Debug, Clone)]
pub struct NewDelivery {
    pub recipient: String,
    pub subject: String,
    pub text: String,
    pub html: String,
}

/// Um e-mail da fila, pronto para enviar.
#[derive(Debug, Clone)]
pub struct QueuedDelivery {
    pub id: String,
    pub title: String,
    pub attempts: u32,
    pub email: NewDelivery,
}

fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn new_id(prefix: &str) -> String {
    format!("{prefix}_{}", ulid::Ulid::new().to_string().to_lowercase())
}

/// O nome que o serde dá a um enum de unidades (`reminder`, `sent`…).
fn enum_text<T: Serialize>(value: T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(text)) => text,
        _ => String::new(),
    }
}

fn enum_from<T: DeserializeOwned>(text: String) -> Result<T> {
    serde_json::from_value(serde_json::Value::String(text)).context("valor desconhecido no banco")
}

fn time_from<T: From<DateTime<FixedOffset>>>(text: Option<String>) -> Result<Option<T>> {
    text.map(|t| Ok(DateTime::parse_from_rfc3339(&t)?.into()))
        .transpose()
}

pub async fn exists(db: &Db, dedupe_key: &str) -> Result<bool> {
    let found =
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM notification WHERE dedupe_key = ?")
            .bind(dedupe_key)
            .fetch_one(db.pool())
            .await?;
    Ok(found > 0)
}

/// Grava a notificação e os e-mails dela **na mesma transação**. `None` se a chave já existia.
pub async fn insert(
    db: &Db,
    new: NewNotification,
    deliveries: Vec<NewDelivery>,
    now: DateTime<Utc>,
) -> Result<Option<String>> {
    let id = new_id("ntf");
    let mut tx = db.begin().await?;
    let inserted = sqlx::query(
        "INSERT INTO notification
            (id, dedupe_key, source, source_id, severity, title, body, link, due_at, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(dedupe_key) DO NOTHING",
    )
    .bind(&id)
    .bind(new.dedupe_key)
    .bind(enum_text(new.source))
    .bind(new.source_id)
    .bind(enum_text(new.severity))
    .bind(new.title)
    .bind(new.body)
    .bind(new.link)
    .bind(new.due_at.map(|due| due.to_rfc3339()))
    .bind(stamp(now))
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if inserted == 0 {
        return Ok(None);
    }
    for delivery in deliveries {
        sqlx::query(
            "INSERT INTO notification_delivery
                (id, notification_id, recipient, subject, body_text, body_html, status, next_attempt_at)
             VALUES (?, ?, ?, ?, ?, ?, 'pending', ?)
             ON CONFLICT(notification_id, recipient) DO NOTHING",
        )
        .bind(new_id("dlv"))
        .bind(&id)
        .bind(delivery.recipient)
        .bind(delivery.subject)
        .bind(delivery.text)
        .bind(delivery.html)
        .bind(stamp(now))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(Some(id))
}

fn notification_from(row: &SqliteRow) -> Result<Notification> {
    Ok(Notification {
        id: row.try_get("id")?,
        source: enum_from(row.try_get("source")?)?,
        source_id: row.try_get("source_id")?,
        severity: enum_from(row.try_get("severity")?)?,
        title: row.try_get("title")?,
        body: row.try_get("body")?,
        link: row.try_get("link")?,
        due_at: time_from(row.try_get("due_at")?)?,
        created_at: time_from(Some(row.try_get("created_at")?))?.context("sem data")?,
        read_at: time_from(row.try_get("read_at")?)?,
        deliveries: vec![],
    })
}

/// Da mais nova para a mais antiga. `before`: o id da última já recebida (paginação).
pub async fn list(
    db: &Db,
    unread_only: bool,
    before: Option<&str>,
    limit: u32,
) -> Result<Vec<Notification>> {
    // O id leva o instante de criação (ulid), então serve de ordem e de cursor.
    let rows = sqlx::query(
        "SELECT * FROM notification
         WHERE (?1 = 0 OR read_at IS NULL) AND (?2 IS NULL OR id < ?2)
         ORDER BY id DESC LIMIT ?3",
    )
    .bind(unread_only)
    .bind(before)
    .bind(limit.clamp(1, 200))
    .fetch_all(db.pool())
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        let mut notification = notification_from(row)?;
        notification.deliveries = deliveries_of(db, &notification.id).await?;
        out.push(notification);
    }
    Ok(out)
}

async fn deliveries_of(db: &Db, notification_id: &str) -> Result<Vec<NotificationDelivery>> {
    sqlx::query("SELECT * FROM notification_delivery WHERE notification_id = ? ORDER BY id")
        .bind(notification_id)
        .fetch_all(db.pool())
        .await?
        .iter()
        .map(|row| {
            let status: DeliveryStatus = enum_from(row.try_get("status")?)?;
            Ok(NotificationDelivery {
                recipient: row.try_get("recipient")?,
                status,
                attempts: row.try_get("attempts")?,
                next_attempt_at: match status {
                    DeliveryStatus::Pending => time_from(row.try_get("next_attempt_at")?)?,
                    _ => None,
                },
                last_error: row.try_get("last_error")?,
                sent_at: time_from(row.try_get("sent_at")?)?,
            })
        })
        .collect()
}

pub async fn inbox(db: &Db) -> Result<NotificationInbox> {
    let unread_count =
        sqlx::query_scalar::<_, u32>("SELECT COUNT(*) FROM notification WHERE read_at IS NULL")
            .fetch_one(db.pool())
            .await?;
    let unread = match unread_count {
        0 => vec![],
        _ => list(db, true, None, INBOX_LIMIT).await?,
    };
    Ok(NotificationInbox {
        unread,
        unread_count,
    })
}

pub async fn mark_read(db: &Db, ids: &[String], now: DateTime<Utc>) -> Result<()> {
    let ids = serde_json::to_string(ids)?;
    sqlx::query(
        "UPDATE notification SET read_at = ?
         WHERE read_at IS NULL AND id IN (SELECT value FROM json_each(?))",
    )
    .bind(stamp(now))
    .bind(ids)
    .execute(db.pool())
    .await?;
    Ok(())
}

/// Só as criadas até `now`: a que chegou enquanto a pessoa clicava continua não lida.
pub async fn mark_all_read(db: &Db, now: DateTime<Utc>) -> Result<()> {
    let now = stamp(now);
    sqlx::query("UPDATE notification SET read_at = ?1 WHERE read_at IS NULL AND created_at <= ?1")
        .bind(now)
        .execute(db.pool())
        .await?;
    Ok(())
}

/// O assunto se resolveu: marca lido o que veio de `source`/`source_id`.
pub async fn resolve(
    db: &Db,
    source: NotificationSource,
    source_id: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    sqlx::query(
        "UPDATE notification SET read_at = ?
         WHERE read_at IS NULL AND source = ? AND source_id = ?",
    )
    .bind(stamp(now))
    .bind(enum_text(source))
    .bind(source_id)
    .execute(db.pool())
    .await?;
    Ok(())
}

/// "Já renovei" (ou lembrete apagado, com `through: None`): marca lidas as notificações do lembrete até
/// aquele vencimento e cancela os e-mails que ainda esperavam.
pub async fn resolve_reminder(
    db: &Db,
    reminder_id: &str,
    through: Option<DateTime<FixedOffset>>,
    now: DateTime<Utc>,
) -> Result<()> {
    let through = through.map(|t| t.to_rfc3339());
    let mut tx = db.begin().await?;
    // `datetime()` leva os dois para UTC: o fuso do lembrete pode ter mudado.
    sqlx::query(
        "UPDATE notification_delivery SET status = 'canceled'
         WHERE status = 'pending' AND notification_id IN (
            SELECT id FROM notification WHERE source = 'reminder' AND source_id = ?1
              AND (?2 IS NULL OR datetime(due_at) <= datetime(?2)))",
    )
    .bind(reminder_id)
    .bind(&through)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE notification SET read_at = ?3
         WHERE read_at IS NULL AND source = 'reminder' AND source_id = ?1
           AND (?2 IS NULL OR datetime(due_at) <= datetime(?2))",
    )
    .bind(reminder_id)
    .bind(&through)
    .bind(stamp(now))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Os e-mails cuja vez chegou.
pub async fn due_deliveries(db: &Db, now: DateTime<Utc>) -> Result<Vec<QueuedDelivery>> {
    sqlx::query(
        "SELECT d.*, n.title FROM notification_delivery d
         JOIN notification n ON n.id = d.notification_id
         WHERE d.status = 'pending' AND d.next_attempt_at <= ? ORDER BY d.id LIMIT 50",
    )
    .bind(stamp(now))
    .fetch_all(db.pool())
    .await?
    .iter()
    .map(|row| {
        Ok(QueuedDelivery {
            id: row.try_get("id")?,
            title: row.try_get("title")?,
            attempts: row.try_get("attempts")?,
            email: NewDelivery {
                recipient: row.try_get("recipient")?,
                subject: row.try_get("subject")?,
                text: row.try_get("body_text")?,
                html: row.try_get("body_html")?,
            },
        })
    })
    .collect()
}

/// Ainda está na fila? Alguém pode ter clicado em "Já renovei" enquanto os anteriores saíam.
pub async fn is_pending(db: &Db, delivery_id: &str) -> Result<bool> {
    let status =
        sqlx::query_scalar::<_, String>("SELECT status FROM notification_delivery WHERE id = ?")
            .bind(delivery_id)
            .fetch_optional(db.pool())
            .await?;
    Ok(status.as_deref() == Some("pending"))
}

pub async fn delivery_sent(db: &Db, delivery_id: &str, now: DateTime<Utc>) -> Result<()> {
    sqlx::query(
        "UPDATE notification_delivery
         SET status = 'sent', attempts = attempts + 1, sent_at = ?, last_error = NULL WHERE id = ?",
    )
    .bind(stamp(now))
    .bind(delivery_id)
    .execute(db.pool())
    .await?;
    Ok(())
}

/// Registra a falha: com `retry_at` volta para a fila; sem, desistiu.
pub async fn delivery_failed(
    db: &Db,
    delivery_id: &str,
    error: &str,
    retry_at: Option<DateTime<Utc>>,
) -> Result<()> {
    // Só mexe no que ainda está na fila: um cancelamento no meio do envio vale.
    sqlx::query(
        "UPDATE notification_delivery
         SET status = ?, attempts = attempts + 1, last_error = ?, next_attempt_at = ?
         WHERE id = ? AND status = 'pending'",
    )
    .bind(if retry_at.is_some() {
        "pending"
    } else {
        "failed"
    })
    .bind(error)
    .bind(retry_at.map(stamp))
    .bind(delivery_id)
    .execute(db.pool())
    .await?;
    Ok(())
}

/// "Reenviar": devolve à fila os e-mails que falharam. Devolve quantos.
pub async fn retry_deliveries(db: &Db, notification_id: &str, now: DateTime<Utc>) -> Result<u64> {
    let done = sqlx::query(
        "UPDATE notification_delivery
         SET status = 'pending', attempts = 0, next_attempt_at = ?
         WHERE notification_id = ? AND status = 'failed'",
    )
    .bind(stamp(now))
    .bind(notification_id)
    .execute(db.pool())
    .await?;
    Ok(done.rows_affected())
}

/// Apaga o histórico **lido** anterior a `history` e tira da fila o e-mail que ficou velho demais.
pub async fn prune(db: &Db, history: DateTime<Utc>, stale: DateTime<Utc>) -> Result<()> {
    sqlx::query(
        "UPDATE notification_delivery SET status = 'canceled'
         WHERE status = 'pending'
           AND notification_id IN (SELECT id FROM notification WHERE created_at < ?)",
    )
    .bind(stamp(stale))
    .execute(db.pool())
    .await?;
    for sql in [
        "DELETE FROM notification_delivery WHERE notification_id IN
            (SELECT id FROM notification WHERE read_at IS NOT NULL AND created_at < ?)",
        "DELETE FROM notification WHERE read_at IS NOT NULL AND created_at < ?",
    ] {
        sqlx::query(sql)
            .bind(stamp(history))
            .execute(db.pool())
            .await?;
    }
    Ok(())
}
