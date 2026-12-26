//! Aviso de certificado TLS que não se renovou. Chamado ao fim da verificação de 12 em 12 horas.

use super::{NotificationsContext, template};
use crate::domain::{NotificationLanguage, NotificationSeverity, NotificationSource};
use crate::store::notifications::{self as store, NewNotification};
use anyhow::Result;
use chrono::{DateTime, Utc};
use std::collections::{HashMap, HashSet};

const DAY: i64 = 24 * 3600;

/// `None`: está tudo bem, ou ainda há folga para as próximas tentativas.
fn severity(
    not_before: i64,
    not_after: i64,
    renewal_failed: bool,
    now: i64,
) -> Option<NotificationSeverity> {
    let left = not_after - now;
    // Um certificado curto (6 dias) nasce com menos de 7: só preocupa se não se renovou.
    let lifetime = not_after - not_before;
    if left <= (7 * DAY).min(lifetime / 4) || (renewal_failed && left <= 7 * DAY) {
        return Some(NotificationSeverity::Critical);
    }
    (renewal_failed && left < lifetime / 4).then_some(NotificationSeverity::Warning)
}

/// Os nomes que podem ter certificado. Uma rota própria com caminho aparece como `app.com/api`.
pub fn hosts<'a>(routes: impl Iterator<Item = &'a str>) -> HashSet<String> {
    routes
        .filter_map(|route| route.split('/').next())
        .map(str::to_string)
        .collect()
}

/// `certificates`: `(domínio, início, fim)` dos que estão em uso. `failures`: o motivo das renovações que
/// falharam agora.
pub async fn report(
    ctx: &NotificationsContext,
    certificates: &[(String, i64, i64)],
    failures: &HashMap<String, String>,
    now: DateTime<Utc>,
) -> Result<()> {
    let language = ctx.language();
    for (domain, not_before, not_after) in certificates {
        let failure = failures.get(domain);
        let level = severity(*not_before, *not_after, failure.is_some(), now.timestamp());
        let Some(level) = level else {
            if failure.is_none() {
                store::resolve(&ctx.db, NotificationSource::Certificate, domain, now).await?;
            }
            continue;
        };
        // Um aviso por certificado e por gravidade: a verificação roda duas vezes por dia.
        let dedupe_key = format!("certificate:{domain}:{not_after}:{level:?}");
        if store::exists(&ctx.db, &dedupe_key).await? {
            continue;
        }
        let expires = DateTime::<Utc>::from_timestamp(*not_after, 0).unwrap_or(now);
        let date = template::date_text(expires.fixed_offset(), language);
        let expired = expires <= now;
        let title = match (language, expired) {
            (NotificationLanguage::Portuguese, false) => {
                format!("O certificado de {domain} vence em {date}")
            }
            (NotificationLanguage::Portuguese, true) => {
                format!("O certificado de {domain} venceu em {date}")
            }
            (NotificationLanguage::English, false) => {
                format!("The certificate for {domain} expires on {date}")
            }
            (NotificationLanguage::English, true) => {
                format!("The certificate for {domain} expired on {date}")
            }
        };
        let body = match (language, failure) {
            (NotificationLanguage::Portuguese, Some(reason)) => {
                format!("A renovação automática falhou: {reason}")
            }
            (NotificationLanguage::Portuguese, None) => "Ele ainda não foi renovado.".into(),
            (NotificationLanguage::English, Some(reason)) => {
                format!("The automatic renewal failed: {reason}")
            }
            (NotificationLanguage::English, None) => "It has not been renewed yet.".into(),
        };
        // O aviso crítico toma o lugar do anterior do mesmo domínio.
        store::resolve(&ctx.db, NotificationSource::Certificate, domain, now).await?;
        let new = NewNotification {
            dedupe_key,
            source: NotificationSource::Certificate,
            source_id: Some(domain.clone()),
            severity: level,
            title,
            body,
            link: None,
            due_at: Some(expires.fixed_offset()),
        };
        store::insert(&ctx.db, new, vec![], now).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use NotificationSeverity::{Critical, Warning};

    #[test]
    fn rota_so_com_caminho_conta_o_dominio() {
        let hosts = hosts(["app.com/api", "outro.com"].into_iter());
        assert!(hosts.contains("app.com") && hosts.contains("outro.com"));
        assert_eq!(hosts.len(), 2);
    }

    #[test]
    fn gravidade_pela_validade_que_resta() {
        let level = |lifetime: i64, left: i64, failed| {
            severity(0, lifetime * DAY, failed, (lifetime - left) * DAY)
        };
        assert_eq!(level(90, 29, true), None, "ainda há tentativas de sobra");
        assert_eq!(level(90, 22, true), Some(Warning));
        assert_eq!(level(90, 22, false), None);
        assert_eq!(level(90, 7, false), Some(Critical));
        assert_eq!(level(90, -1, true), Some(Critical));
        assert_eq!(level(6, 5, false), None, "certificado curto recém-emitido");
        assert_eq!(level(6, 1, true), Some(Critical));
    }
}
