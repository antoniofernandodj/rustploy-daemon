//! O lembrete como arquivo de calendário (`.ics`). O aviso mora no servidor cujo vencimento ele lembra: se
//! a VPS cair, a cópia no celular ainda avisa.

use crate::domain::Reminder;
use chrono::{DateTime, Datelike, FixedOffset, Utc};
use std::fmt::Write;

/// Um evento com os mesmos avisos e a mesma repetição.
pub fn to_ics(reminder: &Reminder, now: DateTime<Utc>) -> String {
    let input = &reminder.input;
    let open = reminder.overdue(now).or(reminder.next_due(now));
    let due = open.unwrap_or(input.due_at);
    let offset = offset_text(due);
    let local = |at: DateTime<FixedOffset>| at.format("%Y%m%dT%H%M%S").to_string();
    let mut lines = vec![
        "BEGIN:VCALENDAR".to_string(),
        "VERSION:2.0".into(),
        "PRODID:-//Rustploy//Lembretes//PT".into(),
        // Fuso fixo: a repetição conta o dia do mês de quem cadastrou, e não o de UTC.
        "BEGIN:VTIMEZONE".into(),
        "TZID:Rustploy".into(),
        "BEGIN:STANDARD".into(),
        "DTSTART:19700101T000000".into(),
        format!("TZOFFSETFROM:{offset}"),
        format!("TZOFFSETTO:{offset}"),
        "END:STANDARD".into(),
        "END:VTIMEZONE".into(),
        "BEGIN:VEVENT".into(),
        format!("UID:{}@rustploy", reminder.id),
        format!("DTSTAMP:{}", now.format("%Y%m%dT%H%M%SZ")),
        format!("DTSTART;TZID=Rustploy:{}", local(due)),
        "DURATION:PT30M".into(),
        format!("SUMMARY:{}", escape(&input.title)),
    ];
    if !input.description.is_empty() {
        lines.push(format!("DESCRIPTION:{}", escape(&input.description)));
    }
    if !input.link.is_empty() {
        lines.push(format!("URL:{}", input.link));
    }
    if let Some(every) = input.every_months {
        lines.push(format!(
            "RRULE:FREQ=MONTHLY;INTERVAL={every}{}",
            month_day(input.due_at.day())
        ));
    }
    for alert in input.alerts_for(due) {
        lines.extend([
            "BEGIN:VALARM".to_string(),
            "ACTION:DISPLAY".into(),
            format!("DESCRIPTION:{}", escape(&input.title)),
            format!("TRIGGER:-PT{}M", (due - alert).num_minutes()),
            "END:VALARM".into(),
        ]);
    }
    lines.extend(["END:VEVENT".to_string(), "END:VCALENDAR".into()]);
    lines.iter().fold(String::new(), |mut out, line| {
        fold_line(&mut out, line);
        out
    })
}

/// O dia 31 num mês curto: o calendário pularia o mês; o Rustploy usa o último dia.
fn month_day(day: u32) -> String {
    match day {
        29.. => {
            let days: Vec<String> = (28..=day).map(|d| d.to_string()).collect();
            format!(";BYMONTHDAY={};BYSETPOS=-1", days.join(","))
        }
        _ => String::new(),
    }
}

fn offset_text(at: DateTime<FixedOffset>) -> String {
    at.format("%z").to_string()
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace("\r\n", "\\n")
        .replace(['\n', '\r'], "\\n")
}

/// Linhas de até 75 bytes: o resto continua na seguinte, com um espaço na frente (RFC 5545).
fn fold_line(out: &mut String, line: &str) {
    let mut width = 0;
    for c in line.chars() {
        if width + c.len_utf8() > 74 {
            out.push_str("\r\n ");
            width = 1;
        }
        let _ = write!(out, "{c}");
        width += c.len_utf8();
    }
    out.push_str("\r\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evento_com_repeticao_e_avisos() {
        let reminder = Reminder {
            id: "rem_1".into(),
            input: serde_json::from_value(serde_json::json!({
                "title": "Renovar; a VPS, já",
                "description": "linha 1\nlinha 2 bem comprida para passar de setenta e cinco bytes, com acentuação",
                "due_at": "2027-01-31T22:00:00-03:00",
                "every_months": 1,
                "advances": [{"amount": 7, "unit": "days"}, {"amount": 0, "unit": "hours"}],
            }))
            .unwrap(),
            since: DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z").unwrap().into(),
            handled_through: None,
        };
        let now = DateTime::parse_from_rfc3339("2027-02-10T00:00:00Z").unwrap();
        let ics = to_ics(&reminder, now.into());
        assert!(
            ics.contains("DTSTART;TZID=Rustploy:20270131T220000\r\n"),
            "{ics}"
        );
        assert!(ics.contains("TZOFFSETTO:-0300\r\n"));
        assert!(ics.contains("SUMMARY:Renovar\\; a VPS\\, já\r\n"), "{ics}");
        assert!(ics.contains("BYMONTHDAY=28,29,30,31;BYSETPOS=-1"));
        assert!(ics.contains("TRIGGER:-PT10080M") && ics.contains("TRIGGER:-PT0M"));
        assert!(ics.split("\r\n").all(|line| line.len() <= 75), "{ics}");
    }
}
