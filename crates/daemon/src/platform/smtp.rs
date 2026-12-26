//! Envio de e-mail por SMTP (crate `lettre`) e a tradução dos erros para algo que uma pessoa resolve.
//! Aqui não há regra de produto: quem decide quando enviar e tentar de novo é `features::notifications`.

use crate::domain::EmailSecurity;
use lettre::message::{Mailbox, MultiPart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{Address, AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(20);

/// Um servidor de e-mail pronto para usar (senha já aberta).
#[derive(Clone)]
pub struct SmtpServer {
    pub host: String,
    pub port: u16,
    pub security: EmailSecurity,
    pub username: String,
    pub password: String,
    pub from_name: String,
    pub from_address: String,
}

/// Uma mensagem já montada, nas duas versões.
#[derive(Debug, Clone)]
pub struct Email {
    /// Fixo por entrega: ajuda a caixa de entrada a reconhecer uma cópia.
    pub message_id: String,
    pub to: String,
    pub subject: String,
    pub text: String,
    pub html: String,
}

/// Onde o envio parou.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmtpFailure {
    HostNotFound,
    Unreachable,
    Tls,
    Login,
    /// O servidor recusou a mensagem (destinatário, remetente ou conteúdo).
    Rejected,
    /// O servidor pediu para tentar depois.
    Temporary,
    /// O endereço ou a mensagem não são válidos: nem chegou a ser enviada.
    Invalid,
}

#[derive(Debug, Clone, thiserror::Error)]
#[error("{}", self.explain())]
pub struct SmtpError {
    pub failure: SmtpFailure,
    /// O que o servidor (ou a biblioteca) disse.
    pub detail: String,
}

impl SmtpError {
    fn new(failure: SmtpFailure, detail: impl ToString) -> Self {
        Self {
            failure,
            detail: detail.to_string(),
        }
    }

    /// Tentar de novo daqui a pouco não adianta: alguém precisa mudar algo.
    pub fn is_definitive(&self) -> bool {
        matches!(
            self.failure,
            SmtpFailure::Login | SmtpFailure::Rejected | SmtpFailure::Invalid
        )
    }

    fn explain(&self) -> String {
        let detail = &self.detail;
        match self.failure {
            SmtpFailure::HostNotFound => {
                format!("endereço do servidor de e-mail não encontrado ({detail})")
            }
            SmtpFailure::Unreachable => format!(
                "o servidor de e-mail não respondeu nesta porta ({detail}). Muitos provedores de VPS \
                 bloqueiam a saída de e-mail: tente a porta 587, a 2525 se o serviço oferecer, ou peça \
                 o desbloqueio ao provedor"
            ),
            SmtpFailure::Tls => format!(
                "a conexão segura (TLS) foi recusada ({detail}). Confira a segurança: a porta 465 usa \
                 TLS e a 587 usa STARTTLS"
            ),
            SmtpFailure::Login => format!(
                "login recusado ({detail}). Gmail e parecidos pedem uma senha de app, e não a senha \
                 normal da conta"
            ),
            SmtpFailure::Rejected => {
                format!(
                    "o servidor recusou a mensagem: confira o remetente e o destinatário ({detail})"
                )
            }
            SmtpFailure::Temporary => {
                format!("o servidor pediu para tentar mais tarde ({detail})")
            }
            SmtpFailure::Invalid => format!("mensagem inválida ({detail})"),
        }
    }
}

/// O endereço tem a forma `nome@dominio`?
pub fn is_address(address: &str) -> bool {
    address.parse::<Address>().is_ok()
}

impl SmtpServer {
    fn transport(&self) -> Result<AsyncSmtpTransport<Tokio1Executor>, SmtpError> {
        let parameters = || {
            TlsParameters::new(self.host.clone()).map_err(|e| SmtpError::new(SmtpFailure::Tls, e))
        };
        let tls = match self.security {
            EmailSecurity::Starttls => Tls::Required(parameters()?),
            EmailSecurity::Tls => Tls::Wrapper(parameters()?),
            EmailSecurity::None => Tls::None,
        };
        let mut builder =
            AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(self.host.as_str())
                .port(self.port)
                .tls(tls)
                .timeout(Some(TIMEOUT));
        if !self.username.is_empty() {
            builder = builder.credentials(Credentials::new(
                self.username.clone(),
                self.password.clone(),
            ));
        }
        Ok(builder.build())
    }

    /// Endereço inexistente e porta fechada dão o mesmo erro na conexão; a consulta antes separa os dois.
    async fn resolve(&self) -> Result<(), SmtpError> {
        let not_found = |detail: String| SmtpError::new(SmtpFailure::HostNotFound, detail);
        let lookup = tokio::net::lookup_host((self.host.as_str(), self.port));
        match tokio::time::timeout(TIMEOUT, lookup).await {
            Ok(Ok(mut found)) => match found.next() {
                Some(_) => Ok(()),
                None => Err(not_found(self.host.clone())),
            },
            Ok(Err(e)) => Err(not_found(format!("{}: {e}", self.host))),
            Err(_) => Err(not_found(format!("{}: sem resposta do DNS", self.host))),
        }
    }

    /// Conecta e faz login, sem enviar nada.
    pub async fn check(&self) -> Result<(), SmtpError> {
        let transport = self.transport()?;
        self.resolve().await?;
        match transport.test_connection().await {
            Ok(true) => Ok(()),
            Ok(false) => Err(SmtpError::new(
                SmtpFailure::Temporary,
                "o servidor aceitou a conexão e não respondeu ao teste",
            )),
            Err(e) => Err(translate(&e)),
        }
    }

    pub async fn send(&self, email: &Email) -> Result<(), SmtpError> {
        let message = self.message(email)?;
        let transport = self.transport()?;
        self.resolve().await?;
        transport
            .send(message)
            .await
            .map(|_| ())
            .map_err(|e| translate(&e))
    }

    fn message(&self, email: &Email) -> Result<Message, SmtpError> {
        let invalid = |e: &dyn std::fmt::Display| SmtpError::new(SmtpFailure::Invalid, e);
        let address = |text: &str| text.parse::<Address>().map_err(|e| invalid(&e));
        let from_name = (!self.from_name.is_empty()).then(|| self.from_name.clone());
        Message::builder()
            .message_id(Some(email.message_id.clone()))
            .from(Mailbox::new(from_name, address(&self.from_address)?))
            .to(Mailbox::new(None, address(&email.to)?))
            .subject(email.subject.clone())
            .multipart(MultiPart::alternative_plain_html(
                email.text.clone(),
                email.html.clone(),
            ))
            .map_err(|e| invalid(&e))
    }
}

fn translate(error: &lettre::transport::smtp::Error) -> SmtpError {
    use std::error::Error;
    let detail = match error.source() {
        Some(source) => source.to_string(),
        None => error.to_string(),
    };
    let code = error.status().map(u16::from);
    let failure = match code {
        Some(530 | 534 | 535 | 538) => SmtpFailure::Login,
        Some(500..) => SmtpFailure::Rejected,
        Some(_) => SmtpFailure::Temporary,
        None if error.is_tls() || detail.contains("STARTTLS") => SmtpFailure::Tls,
        None if detail.contains("authentication mechanism") => SmtpFailure::Login,
        None => SmtpFailure::Unreachable,
    };
    let detail = match code {
        Some(code) => format!("{code} {detail}"),
        None => detail,
    };
    SmtpError::new(failure, detail.trim())
}

/// Um servidor SMTP de mentira para os testes: aceita, recusa o login, recusa o destinatário ou cai no meio.
#[cfg(test)]
pub(crate) mod fake {
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Behavior {
        Accept,
        RefuseLogin,
        RefuseRecipient,
        Busy,
        DropMidway,
    }

    pub struct FakeSmtp {
        pub port: u16,
        pub behavior: Arc<Mutex<Behavior>>,
        /// As mensagens aceitas, como chegaram.
        pub messages: Arc<Mutex<Vec<String>>>,
    }

    impl FakeSmtp {
        pub async fn start(behavior: Behavior) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let behavior = Arc::new(Mutex::new(behavior));
            let messages = Arc::new(Mutex::new(vec![]));
            let (shared_behavior, shared_messages) = (behavior.clone(), messages.clone());
            tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let behavior = *shared_behavior.lock().unwrap();
                    tokio::spawn(talk(stream, behavior, shared_messages.clone()));
                }
            });
            Self {
                port,
                behavior,
                messages,
            }
        }

        pub fn set(&self, behavior: Behavior) {
            *self.behavior.lock().unwrap() = behavior;
        }

        pub fn received(&self) -> Vec<String> {
            self.messages.lock().unwrap().clone()
        }
    }

    async fn talk(
        mut stream: tokio::net::TcpStream,
        behavior: Behavior,
        messages: Arc<Mutex<Vec<String>>>,
    ) {
        let (reader, mut writer) = stream.split();
        let mut lines = BufReader::new(reader).lines();
        let _ = writer.write_all(b"220 fake ESMTP\r\n").await;
        while let Ok(Some(line)) = lines.next_line().await {
            let command = line.to_ascii_uppercase();
            let reply: &str = if command.starts_with("EHLO") {
                "250-fake\r\n250-8BITMIME\r\n250 AUTH PLAIN LOGIN\r\n"
            } else if command.starts_with("AUTH") {
                match behavior {
                    Behavior::RefuseLogin => "535 5.7.8 Bad credentials\r\n",
                    _ => "235 ok\r\n",
                }
            } else if command.starts_with("RCPT") {
                match behavior {
                    Behavior::RefuseRecipient => "550 5.1.1 No such user\r\n",
                    Behavior::Busy => "451 4.7.1 Try again later\r\n",
                    _ => "250 ok\r\n",
                }
            } else if command.starts_with("DATA") {
                if behavior == Behavior::DropMidway {
                    return;
                }
                let _ = writer.write_all(b"354 go\r\n").await;
                let mut message = String::new();
                while let Ok(Some(line)) = lines.next_line().await {
                    if line == "." {
                        break;
                    }
                    message.push_str(&line);
                    message.push('\n');
                }
                messages.lock().unwrap().push(message);
                "250 queued\r\n"
            } else if command.starts_with("QUIT") {
                let _ = writer.write_all(b"221 bye\r\n").await;
                return;
            } else {
                "250 ok\r\n"
            };
            if writer.write_all(reply.as_bytes()).await.is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{Behavior, FakeSmtp};
    use super::*;

    fn server(port: u16) -> SmtpServer {
        SmtpServer {
            host: "127.0.0.1".into(),
            port,
            security: EmailSecurity::None,
            username: "u".into(),
            password: "p".into(),
            from_name: "Rustploy".into(),
            from_address: "avisos@exemplo.com".into(),
        }
    }

    fn email() -> Email {
        Email {
            message_id: "<dlv_1@rustploy>".into(),
            to: "eu@exemplo.com".into(),
            subject: "Renovação\r\nBcc: outro@exemplo.com".into(),
            text: "Olá".into(),
            html: "<p>Olá</p>".into(),
        }
    }

    #[tokio::test]
    async fn envia_e_neutraliza_quebra_de_linha_no_assunto() {
        let fake = FakeSmtp::start(Behavior::Accept).await;
        server(fake.port).check().await.unwrap();
        server(fake.port).send(&email()).await.unwrap();
        let sent = fake.received();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].contains("Message-ID: <dlv_1@rustploy>"), "{sent:?}");
        assert!(!sent[0].lines().any(|l| l.starts_with("Bcc:")), "{sent:?}");
    }

    #[tokio::test]
    async fn cada_falha_diz_onde_parou() {
        let failure = async |behavior| {
            let fake = FakeSmtp::start(behavior).await;
            server(fake.port).send(&email()).await.unwrap_err()
        };
        let login = failure(Behavior::RefuseLogin).await;
        assert_eq!(login.failure, SmtpFailure::Login);
        assert!(login.is_definitive() && login.to_string().contains("senha de app"));
        let recipient = failure(Behavior::RefuseRecipient).await;
        assert_eq!(recipient.failure, SmtpFailure::Rejected);
        assert!(
            recipient.to_string().contains("No such user"),
            "{recipient}"
        );
        let busy = failure(Behavior::Busy).await;
        assert_eq!(busy.failure, SmtpFailure::Temporary);
        assert!(!busy.is_definitive());
        assert!(!failure(Behavior::DropMidway).await.is_definitive());
    }

    #[tokio::test]
    async fn porta_fechada_endereco_errado_e_tls_ausente() {
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let closed = server(port).check().await.unwrap_err();
        assert_eq!(closed.failure, SmtpFailure::Unreachable);
        assert!(closed.to_string().contains("587"));

        let mut unknown = server(port);
        unknown.host = "nao-existe.invalid".into();
        assert_eq!(
            unknown.check().await.unwrap_err().failure,
            SmtpFailure::HostNotFound
        );

        let fake = FakeSmtp::start(Behavior::Accept).await;
        let mut starttls = server(fake.port);
        starttls.security = EmailSecurity::Starttls;
        assert_eq!(
            starttls.check().await.unwrap_err().failure,
            SmtpFailure::Tls
        );
    }

    #[test]
    fn reconhece_endereco() {
        assert!(is_address("eu@exemplo.com"));
        assert!(!is_address("eu"));
        assert!(!is_address("eu@exemplo.com\nBcc: x@y.z"));
    }
}
