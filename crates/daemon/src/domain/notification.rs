//! Notificações, lembretes com data e o e-mail que os leva. Plano: `docs/plano-notificacoes-e-lembretes.md`.
//!
//! As datas são **funções puras** que recebem o "agora": o mesmo cálculo mostra "você será avisado em"
//! na tela e decide o que o agendador dispara.

use chrono::{DateTime, Datelike, Duration, FixedOffset, Months, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Quantas antecedências um lembrete pode ter.
pub const MAX_ADVANCES: usize = 20;
/// Um vencimento (ou um aviso) mais velho que isto não dispara mais: um servidor recuperado do git não
/// traz o histórico do SQLite e mandaria avisos do passado.
pub const STALE_AFTER_DAYS: i64 = 30;
/// Teto de `every_months` e de uma antecedência em meses (10 anos).
const MAX_MONTHS: u32 = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AdvanceUnit {
    Hours,
    Days,
    Weeks,
    /// Meses do calendário: um mês antes de 26/12 é 26/11, e não 30 dias antes.
    Months,
}

/// Quanto antes do vencimento avisar. `amount: 0` = na hora.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ReminderAdvance {
    pub amount: u32,
    pub unit: AdvanceUnit,
}

impl ReminderAdvance {
    fn before(self, due: DateTime<FixedOffset>) -> Option<DateTime<FixedOffset>> {
        let amount = i64::from(self.amount);
        match self.unit {
            AdvanceUnit::Hours => due.checked_sub_signed(Duration::try_hours(amount)?),
            AdvanceUnit::Days => due.checked_sub_signed(Duration::try_days(amount)?),
            AdvanceUnit::Weeks => due.checked_sub_signed(Duration::try_weeks(amount)?),
            AdvanceUnit::Months => due.checked_sub_months(Months::new(self.amount)),
        }
    }

    /// Cabe dentro de um intervalo de repetição de `every` meses? O mês mais curto tem 28 dias.
    fn fits_in(self, every: u32) -> bool {
        let days = u64::from(every) * 28;
        let amount = u64::from(self.amount);
        match self.unit {
            AdvanceUnit::Hours => amount < days * 24,
            AdvanceUnit::Days => amount < days,
            AdvanceUnit::Weeks => amount * 7 < days,
            AdvanceUnit::Months => self.amount < every,
        }
    }

    fn is_reasonable(self) -> bool {
        let max = match self.unit {
            AdvanceUnit::Hours => MAX_MONTHS * 31 * 24,
            AdvanceUnit::Days => MAX_MONTHS * 31,
            AdvanceUnit::Weeks => MAX_MONTHS * 5,
            AdvanceUnit::Months => MAX_MONTHS,
        };
        self.amount <= max
    }
}

/// O que a pessoa preenche num lembrete.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ReminderInput {
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Quando vence, **com o fuso de quem cadastrou** (`2027-12-26T09:00:00-03:00`).
    pub due_at: DateTime<FixedOffset>,
    /// Repete a cada tantos meses; ausente = uma vez só.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every_months: Option<u32>,
    /// De 1 a 20 antecedências; cada uma é um aviso.
    pub advances: Vec<ReminderAdvance>,
    /// Destinatários de e-mail cadastrados (`EmailSettingsGet`); vazio = só no app.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recipient_ids: Vec<String>,
    /// Ausente = o modelo padrão.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_id: Option<String>,
    /// `http(s)://…`, vira o botão do e-mail.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub link: String,
    /// Valores das variáveis do modelo (`{{provedor}}`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub variables: BTreeMap<String, String>,
    #[serde(default = "enabled_default")]
    pub enabled: bool,
}

fn enabled_default() -> bool {
    true
}

/// Um lembrete gravado em `notifications.yml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Reminder {
    pub id: String,
    #[serde(flatten)]
    pub input: ReminderInput,
    /// Avisos anteriores a este instante não disparam (o cadastro ou a última mudança de data).
    pub since: DateTime<Utc>,
    /// "Já renovei" até este vencimento, inclusive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handled_through: Option<DateTime<Utc>>,
}

/// Um aviso que já deveria ter saído.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DueAlert {
    pub due_at: DateTime<FixedOffset>,
    pub alert_at: DateTime<FixedOffset>,
}

impl ReminderInput {
    /// O vencimento de número `index` (0 = o cadastrado), **sempre contado do original**: "todo dia 31"
    /// cai em 28/02 e volta para 31/03.
    pub fn occurrence(&self, index: u32) -> Option<DateTime<FixedOffset>> {
        match (index, self.every_months) {
            (0, _) => Some(self.due_at),
            (_, None | Some(0)) => None,
            (index, Some(every)) => self
                .due_at
                .checked_add_months(Months::new(every.checked_mul(index)?)),
        }
    }

    /// Os instantes de aviso de um vencimento, em ordem e sem repetir.
    pub fn alerts_for(&self, due: DateTime<FixedOffset>) -> Vec<DateTime<FixedOffset>> {
        let mut alerts: Vec<_> = self
            .advances
            .iter()
            .filter_map(|advance| advance.before(due))
            .collect();
        alerts.sort();
        alerts.dedup();
        alerts
    }

    /// Os vencimentos em volta de `now`: do que já ficou velho demais até um inteiro no futuro.
    fn occurrences_around(
        &self,
        now: DateTime<Utc>,
    ) -> impl Iterator<Item = DateTime<FixedOffset>> + '_ {
        let start = match self.every_months {
            Some(every) if every > 0 => {
                let months = |d: chrono::NaiveDate| i64::from(d.year()) * 12 + i64::from(d.month());
                let elapsed = months(now.date_naive()) - months(self.due_at.date_naive());
                u32::try_from(elapsed / i64::from(every) - 2).unwrap_or(0)
            }
            _ => 0,
        };
        (start..start.saturating_add(6)).map_while(|index| self.occurrence(index))
    }

    /// Confere o que não depende do resto do cadastro.
    pub fn validate(&self) -> Result<(), String> {
        if self.title.trim().is_empty() {
            return Err("informe o título".into());
        }
        if self.title.chars().count() > 200 || self.title.contains(['\n', '\r']) {
            return Err("o título vai numa linha só, com até 200 caracteres".into());
        }
        if self.description.chars().count() > 4000 {
            return Err("a descrição passa de 4000 caracteres".into());
        }
        if !self.link.is_empty()
            && !(self.link.starts_with("https://") || self.link.starts_with("http://"))
        {
            return Err("o link precisa começar com https:// ou http://".into());
        }
        if self.link.contains(char::is_whitespace) {
            return Err("o link não pode ter espaço".into());
        }
        if self.advances.is_empty() || self.advances.len() > MAX_ADVANCES {
            return Err(format!("escolha de 1 a {MAX_ADVANCES} antecedências"));
        }
        if !self.advances.iter().all(|a| a.is_reasonable()) {
            return Err("a antecedência máxima é de 10 anos".into());
        }
        if let Some(every) = self.every_months {
            if every == 0 || every > MAX_MONTHS {
                return Err(format!("a repetição vai de 1 a {MAX_MONTHS} meses"));
            }
            if !self.advances.iter().all(|a| a.fits_in(every)) {
                return Err("a antecedência tem de ser menor que o intervalo da repetição".into());
            }
        }
        for (name, value) in &self.variables {
            if !is_variable_name(name) {
                return Err(format!(
                    "'{name}' não serve de nome de variável: use letras, números e _"
                ));
            }
            if RESERVED_VARIABLES.contains(&name.as_str()) {
                return Err(format!("'{name}' é uma variável do sistema"));
            }
            if value.chars().count() > 1000 {
                return Err(format!("o valor de '{name}' passa de 1000 caracteres"));
            }
        }
        Ok(())
    }
}

/// As variáveis que o próprio Rustploy preenche num modelo.
pub const RESERVED_VARIABLES: &[&str] = &[
    "title",
    "description",
    "link",
    "due_date",
    "due_time",
    "days_left",
    "days_left_text",
    "server_name",
];

pub fn is_variable_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= 60
        && name.chars().all(|c| c.is_alphanumeric() || c == '_')
}

impl Reminder {
    fn is_handled(&self, due: DateTime<FixedOffset>) -> bool {
        self.handled_through.is_some_and(|through| due <= through)
    }

    /// O aviso **mais recente** que já deveria ter saído. Com o servidor desligado durante três avisos,
    /// só o último interessa. Quem chama confere no banco se ele já saiu.
    pub fn due_alert(&self, now: DateTime<Utc>) -> Option<DueAlert> {
        if !self.input.enabled {
            return None;
        }
        let oldest = now - Duration::days(STALE_AFTER_DAYS);
        self.input
            .occurrences_around(now)
            .filter(|due| *due >= oldest && !self.is_handled(*due))
            .flat_map(|due_at| {
                self.input
                    .alerts_for(due_at)
                    .into_iter()
                    .map(move |alert_at| DueAlert { due_at, alert_at })
            })
            .filter(|alert| {
                alert.alert_at <= now && alert.alert_at >= self.since && alert.alert_at >= oldest
            })
            .max_by_key(|alert| alert.alert_at)
    }

    /// O próximo vencimento ainda não resolvido.
    pub fn next_due(&self, now: DateTime<Utc>) -> Option<DateTime<FixedOffset>> {
        // "Já renovei" pode ter sido dado antes da hora: a procura parte de depois dele.
        let from = self.handled_through.map_or(now, |through| through.max(now));
        self.input
            .occurrences_around(from)
            .find(|due| *due >= now && !self.is_handled(*due))
    }

    /// Um vencimento que passou há pouco e ninguém marcou como resolvido.
    pub fn overdue(&self, now: DateTime<Utc>) -> Option<DateTime<FixedOffset>> {
        let oldest = now - Duration::days(STALE_AFTER_DAYS);
        self.input
            .occurrences_around(now)
            .filter(|due| {
                *due < now && *due >= oldest && *due >= self.since && !self.is_handled(*due)
            })
            .last()
    }

    /// Os avisos que ainda vão sair para o próximo vencimento.
    pub fn upcoming_alerts(&self, now: DateTime<Utc>) -> Vec<DateTime<FixedOffset>> {
        let Some(due) = self.next_due(now) else {
            return vec![];
        };
        let mut alerts = self.input.alerts_for(due);
        alerts.retain(|alert| *alert > now);
        alerts
    }

    pub fn view(&self, now: DateTime<Utc>) -> ReminderView {
        ReminderView {
            upcoming_alerts: if self.input.enabled {
                self.upcoming_alerts(now)
            } else {
                vec![]
            },
            next_due_at: self.next_due(now),
            overdue_at: self.overdue(now),
            reminder: self.clone(),
        }
    }
}

/// Um lembrete com as datas já calculadas pelo daemon.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ReminderView {
    pub reminder: Reminder,
    /// O próximo vencimento em aberto; ausente = nada mais a vencer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_due_at: Option<DateTime<FixedOffset>>,
    /// Venceu nos últimos 30 dias e ninguém clicou em "Já renovei".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overdue_at: Option<DateTime<FixedOffset>>,
    /// Quando saem os próximos avisos.
    pub upcoming_alerts: Vec<DateTime<FixedOffset>>,
}

/// Resposta de `ReminderPreview`: as datas e o e-mail exatamente como seria enviado.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ReminderPreview {
    pub upcoming_alerts: Vec<DateTime<FixedOffset>>,
    pub subject: String,
    pub text: String,
    pub html: String,
    /// Variáveis que o modelo usa e o lembrete não preenche (impedem salvar).
    pub missing_variables: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum NotificationSeverity {
    Info,
    Warning,
    Critical,
}

/// Quem gerou a notificação.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum NotificationSource {
    Reminder,
    Certificate,
    Email,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum DeliveryStatus {
    Pending,
    Sent,
    Failed,
    /// "Já renovei" antes de o e-mail sair.
    Canceled,
}

/// A situação de um e-mail da notificação.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct NotificationDelivery {
    pub recipient: String,
    pub status: DeliveryStatus,
    pub attempts: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_attempt_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Notification {
    pub id: String,
    pub source: NotificationSource,
    /// O lembrete, o domínio do certificado ou `check` (o teste do e-mail).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    pub severity: NotificationSeverity,
    pub title: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_at: Option<DateTime<FixedOffset>>,
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deliveries: Vec<NotificationDelivery>,
}

/// A seção `notifications` do snapshot: o que o sininho dos clientes mostra.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct NotificationInbox {
    /// As não lidas mais recentes (até 50), da mais nova para a mais antiga.
    pub unread: Vec<Notification>,
    pub unread_count: u32,
}

/// Quem recebe os e-mails. O endereço só é cadastrado por uma pessoa.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct EmailRecipient {
    pub id: String,
    pub name: String,
    pub address: String,
}

/// Um modelo de e-mail: texto simples com `{{variavel}}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct NotificationTemplate {
    /// Vazio no modelo padrão, que vem no binário.
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub subject: String,
    pub body: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum EmailSecurity {
    /// Conexão comum que vira TLS antes do login (587, 2525).
    #[default]
    Starttls,
    /// TLS desde o começo (465).
    Tls,
    /// Sem cifra: só aceito sem usuário e senha.
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum NotificationLanguage {
    #[default]
    #[serde(rename = "pt-BR")]
    Portuguese,
    #[serde(rename = "en")]
    English,
}

/// O teste automático do e-mail.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct EmailCheck {
    pub enabled: bool,
    /// De 1 a 30 dias.
    pub every_days: u32,
    /// Hora com o fuso de quem configurou: `08:00-03:00`.
    pub at: String,
    /// `false` = só conecta e faz login; `true` = manda um e-mail de teste.
    #[serde(default)]
    pub send_message: bool,
    /// Para quem vai o e-mail de teste; ausente = o primeiro destinatário.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipient_id: Option<String>,
}

impl Default for EmailCheck {
    fn default() -> Self {
        Self {
            enabled: true,
            every_days: 1,
            at: "08:00+00:00".into(),
            send_message: false,
            recipient_id: None,
        }
    }
}

impl EmailCheck {
    /// `08:00-03:00` → a hora e o fuso.
    fn time_of_day(&self) -> Option<(chrono::NaiveTime, FixedOffset)> {
        let probe =
            DateTime::parse_from_str(&format!("2000-01-01T{}", self.at), "%Y-%m-%dT%H:%M%:z")
                .ok()?;
        Some((probe.time(), *probe.offset()))
    }

    pub fn validate(&self) -> Result<(), String> {
        if !(1..=30).contains(&self.every_days) {
            return Err("o teste automático roda a cada 1 a 30 dias".into());
        }
        if self.time_of_day().is_none() {
            return Err("a hora do teste automático é HH:MM com fuso (08:00-03:00)".into());
        }
        Ok(())
    }

    /// O próximo teste depois de `last`: `every_days` dias adiante, na hora marcada.
    pub fn next_after(&self, last: DateTime<Utc>) -> Option<DateTime<Utc>> {
        let (time, offset) = self.time_of_day()?;
        let day = last
            .with_timezone(&offset)
            .date_naive()
            .checked_add_days(chrono::Days::new(u64::from(self.every_days)))?;
        day.and_time(time)
            .and_local_timezone(offset)
            .single()
            .map(|at| at.with_timezone(&Utc))
    }
}

/// O servidor de e-mail como a tela o **envia**. `password: None` mantém a senha gravada.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct EmailSettings {
    #[serde(default = "enabled_default")]
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub security: EmailSecurity,
    /// Vazio = sem login.
    #[serde(default)]
    pub username: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(default)]
    pub from_name: String,
    pub from_address: String,
    /// Idioma dos avisos gerados pelo daemon e do modelo padrão.
    #[serde(default)]
    pub language: NotificationLanguage,
    #[serde(default)]
    pub check: EmailCheck,
}

impl std::fmt::Debug for EmailSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EmailSettings")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "***"))
            .finish_non_exhaustive()
    }
}

/// O resultado do último teste do e-mail.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct EmailCheckResult {
    pub at: DateTime<Utc>,
    pub succeeded: bool,
    /// Por que falhou (vazio se deu certo).
    #[serde(default)]
    pub message: String,
}

/// O servidor de e-mail como o daemon o **devolve**: sem a senha, só se ela existe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct EmailSettingsView {
    /// Ausente = nenhum servidor configurado.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<EmailSettings>,
    pub password_set: bool,
    pub recipients: Vec<EmailRecipient>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_check: Option<EmailCheckResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_check_at: Option<DateTime<Utc>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339(text).unwrap()
    }

    fn utc(text: &str) -> DateTime<Utc> {
        at(text).with_timezone(&Utc)
    }

    fn advance(amount: u32, unit: AdvanceUnit) -> ReminderAdvance {
        ReminderAdvance { amount, unit }
    }

    fn reminder(due: &str, every: Option<u32>, advances: Vec<ReminderAdvance>) -> Reminder {
        Reminder {
            id: "rem_1".into(),
            input: ReminderInput {
                title: "Renovar a VPS".into(),
                description: String::new(),
                due_at: at(due),
                every_months: every,
                advances,
                recipient_ids: vec![],
                template_id: None,
                link: String::new(),
                variables: BTreeMap::new(),
                enabled: true,
            },
            since: utc("2020-01-01T00:00:00Z"),
            handled_through: None,
        }
    }

    use AdvanceUnit::{Days, Hours, Months as M, Weeks};

    fn vps() -> Reminder {
        reminder(
            "2027-12-26T09:00:00-03:00",
            Some(12),
            vec![
                advance(1, M),
                advance(7, Days),
                advance(2, Hours),
                advance(0, Hours),
            ],
        )
    }

    /// Anda no tempo de hora em hora como o agendador e devolve o que teria saído, sem repetir.
    fn walk(r: &Reminder, from: &str, to: &str) -> Vec<String> {
        let (mut now, end) = (utc(from), utc(to));
        let mut fired: Vec<DueAlert> = vec![];
        while now <= end {
            if let Some(alert) = r.due_alert(now)
                && !fired.contains(&alert)
            {
                fired.push(alert);
            }
            now += Duration::hours(1);
        }
        fired.iter().map(|a| a.alert_at.to_rfc3339()).collect()
    }

    #[test]
    fn vps_anual_avisa_um_mes_sete_dias_duas_horas_e_na_hora_todo_ano() {
        let mut r = vps();
        r.since = utc("2026-12-26T12:00:00Z");
        assert_eq!(
            walk(&r, "2026-12-26T12:00:00Z", "2028-12-31T00:00:00Z"),
            [
                "2027-11-26T09:00:00-03:00",
                "2027-12-19T09:00:00-03:00",
                "2027-12-26T07:00:00-03:00",
                "2027-12-26T09:00:00-03:00",
                "2028-11-26T09:00:00-03:00",
                "2028-12-19T09:00:00-03:00",
                "2028-12-26T07:00:00-03:00",
                "2028-12-26T09:00:00-03:00",
            ]
        );
    }

    #[test]
    fn dia_31_encolhe_em_fevereiro_e_volta() {
        let r = reminder(
            "2027-01-31T10:00:00-03:00",
            Some(1),
            vec![advance(0, Hours)],
        );
        assert_eq!(
            walk(&r, "2027-01-31T00:00:00Z", "2027-04-30T23:00:00Z"),
            [
                "2027-01-31T10:00:00-03:00",
                "2027-02-28T10:00:00-03:00",
                "2027-03-31T10:00:00-03:00",
                "2027-04-30T10:00:00-03:00",
            ]
        );
    }

    #[test]
    fn vinte_e_nove_de_fevereiro_e_um_mes_antes_de_31_de_marco() {
        let r = reminder("2028-02-29T10:00:00Z", Some(12), vec![advance(0, Hours)]);
        assert_eq!(r.input.occurrence(1), Some(at("2029-02-28T10:00:00Z")));
        assert_eq!(r.input.occurrence(4), Some(at("2032-02-29T10:00:00Z")));
        let r = reminder("2027-03-31T10:00:00Z", None, vec![advance(1, M)]);
        assert_eq!(
            r.input.alerts_for(r.input.due_at),
            [at("2027-02-28T10:00:00Z")]
        );
    }

    #[test]
    fn desligado_durante_tres_avisos_so_sai_o_mais_recente() {
        let alert = vps().due_alert(utc("2027-12-26T11:00:00Z")).unwrap();
        assert_eq!(alert.alert_at, at("2027-12-26T07:00:00-03:00"));
        // e desligado na hora: sai ao voltar
        let alert = vps().due_alert(utc("2027-12-26T17:00:00Z")).unwrap();
        assert_eq!(alert.alert_at, at("2027-12-26T09:00:00-03:00"));
    }

    #[test]
    fn unidades_diferentes_no_mesmo_instante_sao_um_aviso() {
        let r = reminder(
            "2027-12-26T09:00:00Z",
            None,
            vec![advance(7, Days), advance(1, Weeks), advance(168, Hours)],
        );
        assert_eq!(r.input.alerts_for(r.input.due_at).len(), 1);
    }

    #[test]
    fn antecedencia_que_ja_passou_no_cadastro_nao_dispara() {
        let mut r = vps();
        r.since = utc("2027-12-01T00:00:00Z");
        assert_eq!(r.due_alert(utc("2027-12-01T00:01:00Z")), None);
        assert_eq!(r.upcoming_alerts(utc("2027-12-01T00:01:00Z")).len(), 3);
    }

    #[test]
    fn vencimento_de_mais_de_30_dias_nao_dispara() {
        let r = reminder("2027-01-01T09:00:00Z", None, vec![advance(0, Hours)]);
        assert!(r.due_alert(utc("2027-01-31T08:00:00Z")).is_some());
        assert!(r.due_alert(utc("2027-02-01T10:00:00Z")).is_none());
    }

    #[test]
    fn ja_renovei_cala_este_vencimento_e_passa_ao_do_ano_seguinte() {
        let mut r = vps();
        let now = utc("2027-11-27T12:00:00Z");
        assert_eq!(r.next_due(now), Some(at("2027-12-26T09:00:00-03:00")));
        r.handled_through = Some(utc("2027-12-26T12:00:00Z"));
        assert_eq!(r.due_alert(now), None);
        assert_eq!(r.due_alert(utc("2027-12-27T00:00:00Z")), None);
        assert_eq!(r.next_due(now), Some(at("2028-12-26T09:00:00-03:00")));
        assert_eq!(r.upcoming_alerts(now)[0], at("2028-11-26T09:00:00-03:00"));
    }

    #[test]
    fn vencido_aparece_ate_alguem_resolver() {
        let mut r = vps();
        let now = utc("2027-12-28T12:00:00Z");
        assert_eq!(r.overdue(now), Some(at("2027-12-26T09:00:00-03:00")));
        r.handled_through = Some(utc("2027-12-26T12:00:00Z"));
        assert_eq!(r.overdue(now), None);
    }

    #[test]
    fn desligado_nao_dispara() {
        let mut r = vps();
        r.input.enabled = false;
        assert_eq!(r.due_alert(utc("2027-12-26T17:00:00Z")), None);
        assert!(
            r.view(utc("2027-12-01T00:00:00Z"))
                .upcoming_alerts
                .is_empty()
        );
    }

    #[test]
    fn valida_o_que_a_pessoa_digita() {
        assert!(vps().input.validate().is_ok());
        let refuses = |change: fn(&mut ReminderInput)| {
            let mut input = vps().input;
            change(&mut input);
            input.validate().is_err()
        };
        assert!(refuses(|i| i.title = "  ".into()));
        assert!(refuses(|i| i.title = "a\nb".into()));
        assert!(refuses(|i| i.link = "javascript:alert(1)".into()));
        assert!(refuses(|i| i.advances.clear()));
        assert!(refuses(|i| i.advances = vec![advance(1, Days); 21]));
        assert!(refuses(|i| i.advances = vec![advance(12, M)]));
        assert!(refuses(|i| i.advances = vec![advance(400, Days)]));
        assert!(refuses(|i| i.advances = vec![advance(u32::MAX, Weeks)]));
        assert!(refuses(|i| i.every_months = Some(0)));
        assert!(refuses(|i| {
            i.variables.insert("title".into(), "x".into());
        }));
        assert!(refuses(|i| {
            i.variables.insert("a b".into(), "x".into());
        }));
    }

    #[test]
    fn grava_o_fuso_e_volta_igual() {
        let r = vps();
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("2027-12-26T09:00:00-03:00"), "{json}");
        assert_eq!(serde_json::from_str::<Reminder>(&json).unwrap(), r);
    }

    #[test]
    fn teste_automatico_conta_os_dias_na_hora_local() {
        let check = EmailCheck {
            every_days: 2,
            at: "08:00-03:00".into(),
            ..Default::default()
        };
        // 23:30 do dia 1 em -03:00 já é dia 2 em UTC: conta o dia de quem configurou.
        assert_eq!(
            check.next_after(utc("2027-01-01T23:30:00-03:00")),
            Some(utc("2027-01-03T08:00:00-03:00"))
        );
        let bad = |at: &str, every_days| {
            EmailCheck {
                at: at.into(),
                every_days,
                ..Default::default()
            }
            .validate()
            .is_err()
        };
        assert!(bad("8h", 1) && bad("08:00", 1) && bad("08:00-03:00", 0));
        assert!(bad("08:00-03:00", 31));
    }

    #[test]
    fn a_senha_nao_aparece_no_debug() {
        let settings = EmailSettings {
            enabled: true,
            host: "h".into(),
            port: 587,
            security: EmailSecurity::Starttls,
            username: "u".into(),
            password: Some("segredo".into()),
            from_name: String::new(),
            from_address: "a@b.c".into(),
            language: NotificationLanguage::Portuguese,
            check: EmailCheck::default(),
        };
        assert!(!format!("{settings:?}").contains("segredo"));
    }
}
