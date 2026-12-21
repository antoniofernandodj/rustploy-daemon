//! Encerramento gracioso: no SIGTERM os listeners param de aceitar, as conexões HTTP terminam o
//! pedido em andamento e o processo sai quando a última acabar (ou no fim do prazo).
//!
//! Quem precisa ser esperado segura um `Receiver` do canal; `drain` acaba quando todos caem.
//! Túneis longos (portas TCP, WebSocket) não são esperados: eles não terminam sozinhos.

use std::sync::OnceLock;
use std::time::Duration;

use hyper_util::server::graceful::GracefulConnection;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::watch;

/// Prazo para os pedidos em andamento. Curto de propósito: durante ele as portas já estão
/// fechadas para conexões novas. Precisa ficar abaixo do `TimeoutStopSec` do unit.
pub const DRAIN_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Shutdown {
    requested: watch::Sender<bool>,
}

/// O do processo. Só o `bootstrap` o dispara.
pub fn global() -> &'static Shutdown {
    static GLOBAL: OnceLock<Shutdown> = OnceLock::new();
    GLOBAL.get_or_init(Shutdown::new)
}

impl Shutdown {
    pub fn new() -> Self {
        Self {
            requested: watch::channel(false).0,
        }
    }

    pub fn trigger(&self) {
        self.requested.send_replace(true);
    }

    /// Resolve quando o encerramento é pedido (na hora, se já foi).
    pub async fn requested(&self) {
        let mut rx = self.requested.subscribe();
        // O `Err` só ocorreria com o `Sender` destruído, e ele é `self`.
        let _ = rx.wait_for(|requested| *requested).await;
    }

    /// Toca uma conexão HTTP até o fim; no encerramento, ela termina o pedido atual e fecha.
    pub async fn drive<C: GracefulConnection>(&self, connection: C) -> Result<(), C::Error> {
        // Vive até a conexão acabar: é o que o `drain` espera.
        let _in_flight = self.requested.subscribe();
        let mut connection = std::pin::pin!(connection);
        tokio::select! {
            result = connection.as_mut() => return result,
            () = self.requested() => {}
        }
        connection.as_mut().graceful_shutdown();
        connection.await
    }

    /// Espera as conexões em andamento. `false` = o prazo acabou com alguma ainda aberta.
    pub async fn drain(&self, timeout: Duration) -> bool {
        tokio::time::timeout(timeout, self.requested.closed())
            .await
            .is_ok()
    }
}

/// Os sinais de parada: `SIGTERM` (systemd) e `SIGINT` (Ctrl-C).
pub struct StopSignals {
    terminate: tokio::signal::unix::Signal,
    interrupt: tokio::signal::unix::Signal,
}

impl StopSignals {
    pub fn listen() -> std::io::Result<Self> {
        Ok(Self {
            terminate: signal(SignalKind::terminate())?,
            interrupt: signal(SignalKind::interrupt())?,
        })
    }

    pub async fn recv(&mut self) -> &'static str {
        tokio::select! {
            _ = self.terminate.recv() => "SIGTERM",
            _ = self.interrupt.recv() => "SIGINT",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::Full;
    use hyper::body::Bytes;
    use hyper_util::rt::TokioIo;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn pedido_em_andamento_termina_antes_do_drain() {
        let shutdown = Arc::new(Shutdown::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = shutdown.clone();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let service = hyper::service::service_fn(|_| async {
                tokio::time::sleep(Duration::from_millis(200)).await;
                Ok::<_, std::convert::Infallible>(hyper::Response::new(Full::new(
                    Bytes::from_static(b"pronto"),
                )))
            });
            let connection = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service);
            server.drive(connection).await.unwrap();
        });
        let mut client = tokio::net::TcpStream::connect(address).await.unwrap();
        client
            .write_all(b"GET / HTTP/1.1\r\nhost: x\r\n\r\n")
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;

        shutdown.trigger();
        assert!(shutdown.drain(Duration::from_secs(5)).await);

        // A resposta saiu inteira e a conexão fechou (keep-alive não a segura).
        let mut reply = String::new();
        client.read_to_string(&mut reply).await.unwrap();
        assert!(reply.ends_with("pronto"), "{reply}");
    }

    #[tokio::test]
    async fn drain_desiste_no_prazo() {
        let shutdown = Shutdown::new();
        let _stuck = shutdown.requested.subscribe();
        shutdown.trigger();
        assert!(!shutdown.drain(Duration::from_millis(50)).await);
    }
}
