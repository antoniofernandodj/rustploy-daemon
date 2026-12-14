//! Protocolo da API: `Command` (o que o cliente pede), `Response` e `Event` (o que o SSE entrega).

mod command;
mod event;
pub mod legacy;
mod logs;
#[cfg(feature = "schema")]
pub mod luau_types;
mod response;

pub use command::{Command, SecretKind, SecretMoveOp, SecretOnExists, StateGitResolveChoice};
pub use event::Event;
pub use logs::{BuildLogLine, LogEntry, LogExecution, LogHistoryEntry, LogStream};
pub use response::Response;
