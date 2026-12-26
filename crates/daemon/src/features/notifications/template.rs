//! Monta o e-mail a partir de um modelo com `{{variavel}}`. É substituição, não uma linguagem: sem
//! condição nem laço. O texto puro e o HTML saem do mesmo conteúdo, e todo valor é escapado no HTML.

use crate::domain::{
    NotificationLanguage, NotificationTemplate, RESERVED_VARIABLES, ReminderInput, is_variable_name,
};
use crate::store::notifications::NewDelivery;
use chrono::{DateTime, FixedOffset, Utc};
use std::collections::BTreeMap;

use NotificationLanguage::{English, Portuguese};

/// O modelo que vem no binário. O título, o prazo e o botão do link já são da moldura do e-mail.
pub fn default_template(language: NotificationLanguage) -> NotificationTemplate {
    NotificationTemplate {
        id: String::new(),
        name: match language {
            Portuguese => "Padrão".into(),
            English => "Default".into(),
        },
        subject: "{{title}}: {{days_left_text}}".into(),
        body: "{{description}}".into(),
    }
}

/// Percorre o texto e entrega cada pedaço: `Ok(literal)` ou `Err(nome da variável)`.
fn pieces(text: &str) -> Vec<Result<&str, &str>> {
    let mut out = vec![];
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let Some(length) = rest[start + 2..].find("}}") else {
            break;
        };
        out.push(Ok(&rest[..start]));
        out.push(Err(rest[start + 2..start + 2 + length].trim()));
        rest = &rest[start + 2 + length + 2..];
    }
    out.push(Ok(rest));
    out
}

/// As variáveis usadas no assunto e no corpo.
fn used_variables(template: &NotificationTemplate) -> Vec<&str> {
    [&template.subject, &template.body]
        .into_iter()
        .flat_map(|text| pieces(text))
        .filter_map(Result::err)
        .collect()
}

/// Confere o modelo antes de gravar.
pub fn validate(template: &NotificationTemplate) -> Result<(), String> {
    if template.name.trim().is_empty() || template.name.chars().count() > 100 {
        return Err("dê um nome ao modelo, com até 100 caracteres".into());
    }
    if template.subject.trim().is_empty() || template.subject.contains(['\n', '\r']) {
        return Err("o assunto vai numa linha só e não pode ficar vazio".into());
    }
    if template.subject.chars().count() > 300 || template.body.chars().count() > 20_000 {
        return Err("o modelo está grande demais".into());
    }
    match used_variables(template)
        .into_iter()
        .find(|name| !is_variable_name(name))
    {
        Some(bad) => Err(format!(
            "'{{{{{bad}}}}}' não é uma variável: use letras, números e _"
        )),
        None => Ok(()),
    }
}

/// As variáveis do modelo que o lembrete não preenche.
pub fn missing_variables(template: &NotificationTemplate, reminder: &ReminderInput) -> Vec<String> {
    let mut missing: Vec<String> = used_variables(template)
        .into_iter()
        .filter(|name| !RESERVED_VARIABLES.contains(name))
        .filter(|name| {
            reminder
                .variables
                .get(*name)
                .is_none_or(|value| value.trim().is_empty())
        })
        .map(str::to_string)
        .collect();
    missing.sort();
    missing.dedup();
    missing
}

fn fill(text: &str, values: &BTreeMap<&str, String>) -> String {
    pieces(text)
        .into_iter()
        .map(|piece| match piece {
            Ok(literal) => literal,
            Err(name) => values.get(name).map_or("", String::as_str),
        })
        .collect()
}

/// "faltam 30 dias", "faltam 2 horas", "vence hoje", "venceu há 2 dias". Dias são os do calendário de
/// quem cadastrou; abaixo de um dia, horas ou minutos.
pub fn days_left_text(
    due: DateTime<FixedOffset>,
    now: DateTime<Utc>,
    language: NotificationLanguage,
) -> String {
    let days = days_left(due, now);
    let minutes = (due.with_timezone(&Utc) - now).num_seconds().div_euclid(60) + 1;
    let plural = |n: i64, one: &str, many: &str| match (language, n) {
        (Portuguese, 1) => format!("falta 1 {one}"),
        (Portuguese, n) => format!("faltam {n} {many}"),
        (English, 1) => format!("1 {one} left"),
        (English, n) => format!("{n} {many} left"),
    };
    let word = |pt: &'static str, en: &'static str| match language {
        Portuguese => pt,
        English => en,
    };
    if minutes <= 1 {
        return match (-days, language) {
            (0, Portuguese) => "vence hoje".into(),
            (0, English) => "due today".into(),
            (1, Portuguese) => "venceu ontem".into(),
            (1, English) => "due yesterday".into(),
            (n, Portuguese) => format!("venceu há {n} dias"),
            (n, English) => format!("due {n} days ago"),
        };
    }
    if minutes < 60 {
        return plural(
            minutes,
            word("minuto", "minute"),
            word("minutos", "minutes"),
        );
    }
    let hours = (minutes + 30) / 60;
    if hours < 24 {
        return plural(hours, word("hora", "hour"), word("horas", "hours"));
    }
    plural(days.max(1), word("dia", "day"), word("dias", "days"))
}

fn days_left(due: DateTime<FixedOffset>, now: DateTime<Utc>) -> i64 {
    let today = now.with_timezone(due.offset()).date_naive();
    (due.date_naive() - today).num_days()
}

pub fn date_text(due: DateTime<FixedOffset>, language: NotificationLanguage) -> String {
    match language {
        Portuguese => due.format("%d/%m/%Y").to_string(),
        English => due.format("%b %-d, %Y").to_string(),
    }
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// O e-mail de um aviso, exatamente como será enviado (`recipient` fica para quem chama).
pub fn render(
    template: &NotificationTemplate,
    reminder: &ReminderInput,
    due: DateTime<FixedOffset>,
    now: DateTime<Utc>,
    server_name: &str,
    language: NotificationLanguage,
) -> NewDelivery {
    let left = days_left_text(due, now, language);
    let date = date_text(due, language);
    let mut values: BTreeMap<&str, String> = reminder
        .variables
        .iter()
        .map(|(name, value)| (name.as_str(), value.clone()))
        .collect();
    values.extend([
        ("title", reminder.title.clone()),
        ("description", reminder.description.clone()),
        ("link", reminder.link.clone()),
        ("due_date", date.clone()),
        ("due_time", due.format("%H:%M").to_string()),
        ("days_left", days_left(due, now).to_string()),
        ("days_left_text", left.clone()),
        ("server_name", server_name.to_string()),
    ]);
    let deadline = match language {
        Portuguese => format!("{} · vencimento: {date}", capitalized(&left)),
        English => format!("{} · due {date}", capitalized(&left)),
    };
    let (open_link, footer) = match language {
        Portuguese => (
            "Abrir link",
            format!("Enviado pelo Rustploy em {server_name}"),
        ),
        English => ("Open link", format!("Sent by Rustploy on {server_name}")),
    };
    let message = Message {
        title: &reminder.title,
        deadline: &deadline,
        body: fill(&template.body, &values).trim().to_string(),
        link: &reminder.link,
        open_link,
        footer: &footer,
    };
    NewDelivery {
        recipient: String::new(),
        subject: fill(&template.subject, &values).trim().to_string(),
        text: message.text(),
        html: message.html(),
    }
}

/// O e-mail de teste de Settings → E-mail.
pub fn test_message(server_name: &str, language: NotificationLanguage) -> NewDelivery {
    let (title, body, footer) = match language {
        Portuguese => (
            "Teste de e-mail do Rustploy",
            "Se você está lendo isto, os avisos do Rustploy chegam até aqui.",
            format!("Enviado pelo Rustploy em {server_name}"),
        ),
        English => (
            "Rustploy email test",
            "If you are reading this, Rustploy notifications can reach you.",
            format!("Sent by Rustploy on {server_name}"),
        ),
    };
    let message = Message {
        title,
        deadline: "",
        body: body.into(),
        link: "",
        open_link: "",
        footer: &footer,
    };
    NewDelivery {
        recipient: String::new(),
        subject: title.into(),
        text: message.text(),
        html: message.html(),
    }
}

/// A moldura comum às duas versões.
struct Message<'a> {
    title: &'a str,
    deadline: &'a str,
    body: String,
    link: &'a str,
    open_link: &'a str,
    footer: &'a str,
}

impl Message<'_> {
    fn text(&self) -> String {
        let heading = [self.title, self.deadline]
            .into_iter()
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        [heading.as_str(), &self.body, self.link, self.footer]
            .into_iter()
            .filter(|block| !block.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n")
            + "\n"
    }

    /// Estilo embutido em cada elemento: programas de e-mail descartam `<style>`.
    fn html(&self) -> String {
        let mut inside = format!(
            "<h1 style=\"margin:0 0 8px;font-size:22px;line-height:1.3;color:#111827\">{}</h1>",
            escape(self.title)
        );
        if !self.deadline.is_empty() {
            inside += &format!(
                "<p style=\"margin:0 0 20px;font-size:15px;font-weight:600;color:#b45309\">{}</p>",
                escape(self.deadline)
            );
        }
        if !self.body.is_empty() {
            inside += &format!(
                "<p style=\"margin:0 0 20px;font-size:15px;line-height:1.6;color:#374151\">{}</p>",
                escape(&self.body)
                    .replace("\r\n", "\n")
                    .replace('\n', "<br>")
            );
        }
        if !self.link.is_empty() {
            inside += &format!(
                "<p style=\"margin:0 0 20px\"><a href=\"{}\" style=\"display:inline-block;\
                 padding:10px 18px;border-radius:6px;background:#2563eb;color:#ffffff;\
                 font-size:15px;text-decoration:none\">{}</a></p>",
                escape(self.link),
                escape(self.open_link)
            );
        }
        format!(
            "<!DOCTYPE html><html><head><meta charset=\"utf-8\">\
             <meta name=\"viewport\" content=\"width=device-width\"></head>\
             <body style=\"margin:0;padding:24px;background:#f3f4f6;\
             font-family:-apple-system,'Segoe UI',Roboto,Helvetica,Arial,sans-serif\">\
             <div style=\"max-width:560px;margin:0 auto;padding:28px;background:#ffffff;\
             border-radius:10px\">{inside}\
             <p style=\"margin:0;padding-top:16px;border-top:1px solid #e5e7eb;font-size:12px;\
             color:#6b7280\">{}</p></div></body></html>",
            escape(self.footer)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339(text).unwrap()
    }

    fn reminder() -> ReminderInput {
        serde_json::from_value(serde_json::json!({
            "title": "Renovar <a> VPS",
            "description": "Plano & cia\nsegunda linha",
            "due_at": "2027-12-26T09:00:00-03:00",
            "advances": [{"amount": 0, "unit": "hours"}],
            "link": "https://painel.exemplo/?a=1&b=\"x\"",
            "variables": {"provedor": "<b>Exemplo</b>"},
        }))
        .unwrap()
    }

    #[test]
    fn prazo_por_extenso() {
        let due = at("2027-12-26T09:00:00-03:00");
        let text = |now: &str| days_left_text(due, at(now).with_timezone(&Utc), Portuguese);
        assert_eq!(text("2027-11-26T09:00:12-03:00"), "faltam 30 dias");
        assert_eq!(text("2027-12-19T09:00:12-03:00"), "faltam 7 dias");
        assert_eq!(text("2027-12-25T08:59:00-03:00"), "falta 1 dia");
        assert_eq!(text("2027-12-26T07:00:29-03:00"), "faltam 2 horas");
        assert_eq!(text("2027-12-26T08:00:29-03:00"), "falta 1 hora");
        assert_eq!(text("2027-12-26T08:45:10-03:00"), "faltam 15 minutos");
        assert_eq!(text("2027-12-26T09:00:12-03:00"), "vence hoje");
        assert_eq!(text("2027-12-27T01:00:00-03:00"), "venceu ontem");
        assert_eq!(text("2027-12-28T09:00:00-03:00"), "venceu há 2 dias");
        let english = days_left_text(due, at("2027-12-25T09:00:00-03:00").into(), English);
        assert_eq!(english, "1 day left");
    }

    #[test]
    fn modelo_preenchido_e_escapado_no_html() {
        let template = NotificationTemplate {
            id: String::new(),
            name: "Cobrança".into(),
            subject: "{{title}}: {{ days_left_text }}".into(),
            body: "{{description}}\nProvedor: {{provedor}} {{sumida}}{{".into(),
        };
        let input = reminder();
        let now = at("2027-11-26T09:00:00-03:00").with_timezone(&Utc);
        let email = render(&template, &input, input.due_at, now, "srv", Portuguese);
        assert_eq!(email.subject, "Renovar <a> VPS: faltam 30 dias");
        assert!(
            email.text.contains("Provedor: <b>Exemplo</b> {{"),
            "{}",
            email.text
        );
        assert!(
            email
                .text
                .contains("Faltam 30 dias · vencimento: 26/12/2027")
        );
        assert!(!email.html.contains("<b>"), "{}", email.html);
        assert!(email.html.contains("Plano &amp; cia<br>segunda linha"));
        assert!(
            email
                .html
                .contains("href=\"https://painel.exemplo/?a=1&amp;b=&quot;x&quot;\"")
        );
        assert_eq!(missing_variables(&template, &input), ["sumida"]);
    }

    #[test]
    fn valor_com_chaves_nao_vira_variavel() {
        let mut input = reminder();
        input.description = "{{server_name}}".into();
        let email = render(
            &default_template(Portuguese),
            &input,
            input.due_at,
            input.due_at.into(),
            "srv",
            Portuguese,
        );
        assert!(email.text.contains("{{server_name}}"), "{}", email.text);
    }

    #[test]
    fn confere_o_modelo() {
        let ok = default_template(English);
        assert!(validate(&ok).is_ok());
        assert!(
            validate(&NotificationTemplate {
                subject: "a\nb".into(),
                ..ok.clone()
            })
            .is_err()
        );
        assert!(
            validate(&NotificationTemplate {
                body: "{{a b}}".into(),
                ..ok.clone()
            })
            .is_err()
        );
        assert!(
            validate(&NotificationTemplate {
                name: " ".into(),
                ..ok
            })
            .is_err()
        );
    }
}
