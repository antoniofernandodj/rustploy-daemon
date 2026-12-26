//! O caminho inteiro sem rede de verdade e sem esperar 11 meses: o "agora" é passado a cada passo e o
//! servidor SMTP é o de mentira (`platform::smtp::fake`).

use super::*;
use crate::domain::*;
use crate::platform::secrets::SecretsManager;
use crate::platform::smtp::fake::{Behavior, FakeSmtp};
use crate::store::infra::model::EmailInfra;
use crate::store::{Db, notifications as store};
use chrono::{DateTime, Duration, Utc};
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;

async fn context() -> NotificationsContext {
    let db = Arc::new(Db::memory_for_test().await);
    NotificationsContext {
        secrets: Arc::new(SecretsManager::new(db.clone()).unwrap()),
        db,
        server_name: "servidor-de-teste".into(),
    }
}

fn utc(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text).unwrap().into()
}

fn vps(recipients: &[&str]) -> ReminderInput {
    serde_json::from_value(json!({
        "title": "Renovar a VPS",
        "description": "Pagar pelo painel",
        "due_at": "2027-12-26T09:00:00-03:00",
        "every_months": 12,
        "advances": [
            {"amount": 1, "unit": "months"},
            {"amount": 7, "unit": "days"},
            {"amount": 0, "unit": "hours"},
        ],
        "recipient_ids": recipients,
    }))
    .unwrap()
}

/// Grava direto na infra: o cadastro recusa usuário e senha sem TLS, e o servidor de mentira não tem TLS.
fn configure_email(ctx: &NotificationsContext, port: u16) {
    let email: EmailInfra = serde_json::from_value(json!({
        "enabled": true, "host": "127.0.0.1", "port": port, "security": "none",
        "username": "u", "password_enc": ctx.secrets.encrypt("senha").unwrap(),
        "from_address": "avisos@exemplo.com",
        "check": {"enabled": true, "every_days": 1, "at": "08:00-03:00"},
    }))
    .unwrap();
    ctx.db
        .infra()
        .update(|st| {
            st.notifications.email = Some(email);
            Ok(())
        })
        .unwrap();
}

fn recipient(ctx: &NotificationsContext, address: &str) -> String {
    let new = EmailRecipient {
        id: String::new(),
        name: String::new(),
        address: address.into(),
    };
    email_settings::save_recipient(ctx, new).unwrap().id
}

async fn all(ctx: &NotificationsContext) -> Vec<Notification> {
    store::list(&ctx.db, false, None, 100).await.unwrap()
}

#[tokio::test]
async fn servidor_sem_cadastro_nao_ganha_nada() {
    let ctx = context().await;
    let now = Utc::now();
    scheduler::tick(&ctx, now).await.unwrap();
    delivery::tick(&ctx, now).await.unwrap();
    email_check::tick(&ctx, now).await.unwrap();
    assert!(all(&ctx).await.is_empty());
    assert!(ctx.db.infra().snapshot().notifications.is_empty());
}

#[tokio::test]
async fn aviso_sai_uma_vez_e_some_quando_lido() {
    let ctx = context().await;
    let created = utc("2026-12-26T12:00:00Z");
    let view = reminders::create(&ctx, vps(&[]), created).unwrap();
    assert_eq!(view.upcoming_alerts.len(), 3);
    scheduler::tick(&ctx, created).await.unwrap();
    assert!(all(&ctx).await.is_empty());

    let now = utc("2027-11-26T12:00:10Z");
    scheduler::tick(&ctx, now).await.unwrap();
    scheduler::tick(&ctx, now + Duration::hours(5))
        .await
        .unwrap();
    let inbox = store::inbox(&ctx.db).await.unwrap();
    assert_eq!(inbox.unread_count, 1);
    assert_eq!(inbox.unread[0].source, NotificationSource::Reminder);
    assert_eq!(inbox.unread[0].severity, NotificationSeverity::Info);

    store::mark_read(&ctx.db, &[inbox.unread[0].id.clone()], now)
        .await
        .unwrap();
    assert_eq!(
        store::inbox(&ctx.db).await.unwrap(),
        NotificationInbox::default()
    );
    // lido continua no histórico e não volta a disparar
    scheduler::tick(&ctx, now + Duration::days(1))
        .await
        .unwrap();
    assert_eq!(all(&ctx).await.len(), 1);
}

#[tokio::test]
async fn ja_renovei_cancela_o_email_que_esperava_e_vale_o_proximo_ano() {
    let ctx = context().await;
    configure_email(&ctx, 1);
    let rcp = recipient(&ctx, "eu@exemplo.com");
    let created = utc("2026-12-26T12:00:00Z");
    let id = reminders::create(&ctx, vps(&[&rcp]), created)
        .unwrap()
        .reminder
        .id;
    let now = utc("2027-11-26T12:00:10Z");
    scheduler::tick(&ctx, now).await.unwrap();
    assert_eq!(
        all(&ctx).await[0].deliveries[0].status,
        DeliveryStatus::Pending
    );

    let due = DateTime::parse_from_rfc3339("2027-12-26T09:00:00-03:00").unwrap();
    let far = DateTime::parse_from_rfc3339("2029-12-26T09:00:00-03:00").unwrap();
    assert!(reminders::mark_handled(&ctx, &id, far, now).await.is_err());
    let view = reminders::mark_handled(&ctx, &id, due, now).await.unwrap();
    assert_eq!(
        view.next_due_at.unwrap().to_rfc3339(),
        "2028-12-26T09:00:00-03:00"
    );
    let notification = &all(&ctx).await[0];
    assert!(notification.read_at.is_some());
    assert_eq!(notification.deliveries[0].status, DeliveryStatus::Canceled);
    scheduler::tick(&ctx, utc("2027-12-26T13:00:00Z"))
        .await
        .unwrap();
    assert_eq!(all(&ctx).await.len(), 1);
}

#[tokio::test]
async fn servidor_de_email_fora_do_ar_chega_um_e_so_um() {
    let ctx = context().await;
    let smtp = FakeSmtp::start(Behavior::Busy).await;
    configure_email(&ctx, smtp.port);
    let rcp = recipient(&ctx, "eu@exemplo.com");
    let preview =
        reminders::preview(&ctx, vps(&[&rcp]), None, utc("2026-12-26T12:00:00Z")).unwrap();
    reminders::create(&ctx, vps(&[&rcp]), utc("2026-12-26T12:00:00Z")).unwrap();

    let mut now = utc("2027-11-26T12:00:00Z");
    scheduler::tick(&ctx, now).await.unwrap();
    delivery::tick(&ctx, now).await.unwrap();
    let delivery = all(&ctx).await[0].deliveries[0].clone();
    assert_eq!(
        (delivery.status, delivery.attempts),
        (DeliveryStatus::Pending, 1)
    );
    assert!(delivery.last_error.unwrap().contains("Try again later"));

    // antes da hora não tenta de novo
    delivery::tick(&ctx, now + Duration::seconds(30))
        .await
        .unwrap();
    assert_eq!(all(&ctx).await[0].deliveries[0].attempts, 1);
    smtp.set(Behavior::Accept);
    for _ in 0..10 {
        now += Duration::minutes(10);
        scheduler::tick(&ctx, now).await.unwrap();
        delivery::tick(&ctx, now).await.unwrap();
    }
    assert_eq!(smtp.received().len(), 1);
    assert_eq!(
        all(&ctx).await[0].deliveries[0].status,
        DeliveryStatus::Sent
    );
    // o que a prévia mostrou é o que saiu
    let queued = sqlx::query_as::<_, (String, String, String)>(
        "SELECT subject, body_text, body_html FROM notification_delivery",
    )
    .fetch_one(ctx.db.pool())
    .await
    .unwrap();
    assert_eq!(queued, (preview.subject, preview.text, preview.html));
}

#[tokio::test]
async fn recusa_definitiva_para_na_hora_avisa_no_app_e_da_para_reenviar() {
    let ctx = context().await;
    let smtp = FakeSmtp::start(Behavior::RefuseRecipient).await;
    configure_email(&ctx, smtp.port);
    let rcp = recipient(&ctx, "errado@exemplo.com");
    reminders::create(&ctx, vps(&[&rcp]), utc("2026-12-26T12:00:00Z")).unwrap();
    let now = utc("2027-11-26T12:00:00Z");
    scheduler::tick(&ctx, now).await.unwrap();
    for hour in 0..3 {
        delivery::tick(&ctx, now + Duration::hours(hour))
            .await
            .unwrap();
    }
    let list = all(&ctx).await;
    assert_eq!(list.len(), 2, "o aviso e a falha do e-mail, uma vez só");
    let (failure, alert) = match list[0].source {
        NotificationSource::Email => (&list[0], &list[1]),
        _ => (&list[1], &list[0]),
    };
    assert!(failure.title.contains("Renovar a VPS"));
    assert_eq!(alert.deliveries[0].status, DeliveryStatus::Failed);

    smtp.set(Behavior::Accept);
    assert_eq!(
        store::retry_deliveries(&ctx.db, &alert.id, now)
            .await
            .unwrap(),
        1
    );
    delivery::tick(&ctx, now + Duration::hours(3))
        .await
        .unwrap();
    assert_eq!(smtp.received().len(), 1);
}

#[tokio::test]
async fn teste_automatico_avisa_da_senha_uma_vez_e_some_quando_volta() {
    let ctx = context().await;
    let smtp = FakeSmtp::start(Behavior::Accept).await;
    configure_email(&ctx, smtp.port);
    let start = utc("2027-01-01T12:00:00Z");
    email_check::restart(&ctx, start).await.unwrap();
    let at = |day: i64| utc("2027-01-01T11:00:30Z") + Duration::days(day);

    email_check::tick(&ctx, at(1) - Duration::hours(1))
        .await
        .unwrap();
    assert!(
        email_check::state(&ctx.db).await.unwrap().last.is_none(),
        "antes da hora"
    );
    email_check::tick(&ctx, at(1)).await.unwrap();
    assert!(
        email_check::state(&ctx.db)
            .await
            .unwrap()
            .last
            .unwrap()
            .succeeded
    );
    assert!(all(&ctx).await.is_empty() && smtp.received().is_empty());

    smtp.set(Behavior::RefuseLogin);
    for day in 2..5 {
        email_check::tick(&ctx, at(day)).await.unwrap();
    }
    assert_eq!(store::inbox(&ctx.db).await.unwrap().unread_count, 1);
    smtp.set(Behavior::Accept);
    email_check::tick(&ctx, at(5)).await.unwrap();
    assert_eq!(store::inbox(&ctx.db).await.unwrap().unread_count, 0);
}

#[tokio::test]
async fn teste_automatico_sem_resposta_tenta_de_novo_antes_de_avisar() {
    let ctx = context().await;
    configure_email(&ctx, 1); // porta fechada
    email_check::restart(&ctx, utc("2027-01-01T12:00:00Z"))
        .await
        .unwrap();
    let first = utc("2027-01-02T11:00:30Z");
    email_check::tick(&ctx, first).await.unwrap();
    email_check::tick(&ctx, first + Duration::minutes(30))
        .await
        .unwrap();
    assert!(all(&ctx).await.is_empty());
    email_check::tick(&ctx, first + Duration::hours(1))
        .await
        .unwrap();
    assert_eq!(all(&ctx).await.len(), 1);
    email_check::tick(&ctx, first + Duration::days(1))
        .await
        .unwrap();
    assert_eq!(all(&ctx).await.len(), 1, "o mesmo motivo não avisa de novo");
}

#[tokio::test]
async fn certificado_avisa_uma_vez_e_some_ao_renovar() {
    let ctx = context().await;
    let now = Utc::now();
    let day = 24 * 3600;
    let expiring = |left: i64| {
        let end = now.timestamp() + left * day;
        vec![("exemplo.com".to_string(), end - 90 * day, end)]
    };
    let failed = HashMap::from([("exemplo.com".to_string(), "porta 80 fechada".to_string())]);
    let certificate = expiring(20);
    for _ in 0..3 {
        certificates::report(&ctx, &certificate, &failed, now)
            .await
            .unwrap();
    }
    let inbox = store::inbox(&ctx.db).await.unwrap();
    assert_eq!(inbox.unread_count, 1);
    assert!(inbox.unread[0].body.contains("porta 80 fechada"));
    certificates::report(&ctx, &certificate, &failed, now + Duration::days(15))
        .await
        .unwrap();
    let inbox = store::inbox(&ctx.db).await.unwrap();
    assert_eq!(inbox.unread_count, 1);
    assert_eq!(inbox.unread[0].severity, NotificationSeverity::Critical);
    certificates::report(&ctx, &expiring(90), &HashMap::new(), now)
        .await
        .unwrap();
    assert_eq!(store::inbox(&ctx.db).await.unwrap().unread_count, 0);
}

#[tokio::test]
async fn cadastro_recusa_o_que_falharia_no_dia() {
    let ctx = context().await;
    let now = utc("2026-12-26T12:00:00Z");
    assert!(reminders::create(&ctx, vps(&["rcp_x"]), now).is_err());
    let mut past = vps(&[]);
    past.every_months = None;
    assert!(reminders::create(&ctx, past.clone(), utc("2028-01-01T00:00:00Z")).is_err());
    past.advances.truncate(1);
    assert!(reminders::create(&ctx, past, utc("2027-12-20T00:00:00Z")).is_err());

    let template = templates::save(
        &ctx,
        NotificationTemplate {
            id: String::new(),
            name: "Cobrança".into(),
            subject: "{{title}}".into(),
            body: "{{provedor}}".into(),
        },
    )
    .unwrap();
    let mut input = vps(&[]);
    input.template_id = Some(template.id.clone());
    let error = reminders::create(&ctx, input.clone(), now).unwrap_err();
    assert!(error.to_string().contains("provedor"), "{error}");
    input.variables.insert("provedor".into(), "Exemplo".into());
    let id = reminders::create(&ctx, input, now).unwrap().reminder.id;
    assert!(templates::delete(&ctx, &template.id).is_err(), "em uso");
    reminders::delete(&ctx, &id, now).await.unwrap();
    templates::delete(&ctx, &template.id).unwrap();
}

#[tokio::test]
async fn editar_a_data_recomeca_e_editar_o_texto_nao() {
    let ctx = context().await;
    let created = utc("2026-12-26T12:00:00Z");
    let id = reminders::create(&ctx, vps(&[]), created)
        .unwrap()
        .reminder
        .id;
    let later = utc("2027-12-20T12:00:00Z");
    let mut input = vps(&[]);
    input.title = "Renovar a VPS nova".into();
    let view = reminders::update(&ctx, &id, input.clone(), later).unwrap();
    assert_eq!(view.reminder.since, created);
    input.advances[1].amount = 8;
    let view = reminders::update(&ctx, &id, input, later).unwrap();
    assert_eq!(view.reminder.since, later);
    scheduler::tick(&ctx, later).await.unwrap();
    assert!(
        all(&ctx).await.is_empty(),
        "a antecedência nova já tinha passado"
    );
}

#[tokio::test]
async fn senha_cifrada_mantida_e_nunca_devolvida() {
    let ctx = context().await;
    let now = Utc::now();
    let settings = |password: Option<&str>| EmailSettings {
        enabled: true,
        host: " smtp.exemplo.com ".into(),
        port: 587,
        security: EmailSecurity::Starttls,
        username: "u".into(),
        password: password.map(str::to_string),
        from_name: "Rustploy".into(),
        from_address: "avisos@exemplo.com".into(),
        language: NotificationLanguage::Portuguese,
        check: EmailCheck::default(),
    };
    assert!(
        email_settings::save(&ctx, settings(None), now)
            .await
            .is_err()
    );
    let view = email_settings::save(&ctx, settings(Some("segredo-x")), now)
        .await
        .unwrap();
    assert!(view.password_set && view.next_check_at.unwrap() > now);
    assert!(!serde_json::to_string(&view).unwrap().contains("segredo-x"));
    let yml = String::from_utf8(
        ctx.db.infra().snapshot().to_files().unwrap()["notifications.yml"].clone(),
    )
    .unwrap();
    assert!(
        !yml.contains("segredo-x") && yml.contains("ENC[age:"),
        "{yml}"
    );

    email_settings::save(&ctx, settings(None), now)
        .await
        .unwrap();
    let infra = ctx.db.infra().snapshot();
    let server = ctx
        .smtp_server(infra.notifications.email.as_ref().unwrap())
        .unwrap();
    assert_eq!(
        (server.host.as_str(), server.password.as_str()),
        ("smtp.exemplo.com", "segredo-x")
    );

    let mut open = settings(Some("x"));
    open.security = EmailSecurity::None;
    assert!(email_settings::save(&ctx, open, now).await.is_err());
}

#[tokio::test]
async fn historico_lido_e_podado_e_o_nao_lido_fica() {
    let ctx = context().await;
    let old = utc("2026-01-01T00:00:00Z");
    for key in ["a", "b"] {
        let new = store::NewNotification {
            dedupe_key: key.into(),
            source: NotificationSource::Email,
            source_id: Some(key.into()),
            severity: NotificationSeverity::Info,
            title: key.into(),
            body: String::new(),
            link: None,
            due_at: None,
        };
        store::insert(&ctx.db, new, vec![], old).await.unwrap();
    }
    store::resolve(&ctx.db, NotificationSource::Email, "a", old)
        .await
        .unwrap();
    scheduler::tick(&ctx, utc("2027-06-01T00:00:00Z"))
        .await
        .unwrap();
    let left = all(&ctx).await;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].title, "b");
}
