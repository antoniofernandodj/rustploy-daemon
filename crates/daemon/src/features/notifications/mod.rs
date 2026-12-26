//! Notificações: lembretes com data, avisos do próprio servidor e o e-mail que os leva.
//! Plano: `docs/plano-notificacoes-e-lembretes.md` (no agregador).
//!
//! O cadastro mora em `notifications.yml`; o que aconteceu (avisos gerados, lidos, fila de e-mails), no
//! SQLite (`store::notifications`).

pub mod calendar;
pub mod certificates;
mod context;
pub mod delivery;
pub mod email_check;
pub mod email_settings;
pub mod reminders;
pub mod scheduler;
pub mod template;
pub mod templates;
#[cfg(test)]
mod tests;

pub use context::NotificationsContext;
