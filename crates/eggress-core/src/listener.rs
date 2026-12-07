use std::net::SocketAddr;
use std::sync::Arc;

use tokio::net::{TcpListener as TokioTcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::{BoxStream, ProtocolId};

/// Configuration for a TCP listener.
#[derive(Debug, Clone)]
pub struct TcpListenerConfig {
    pub bind_addr: SocketAddr,
    pub protocols: Vec<ProtocolId>,
    pub auth_required: bool,
    pub handshake_timeout: std::time::Duration,
    pub connection_limit: usize,
}

/// Typed payload of the error returned by [`TcpListener::accept`] when the
/// listener's cancellation token fires.
///
/// Accept loops should detect cancellation through [`is_listener_cancelled`]
/// instead of matching on the error text.
#[derive(Debug)]
pub struct ListenerCancelled;

impl std::fmt::Display for ListenerCancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("listener cancelled")
    }
}

impl std::error::Error for ListenerCancelled {}

/// Returns true when the accept error reports listener cancellation.
pub fn is_listener_cancelled(error: &std::io::Error) -> bool {
    error.get_ref().is_some_and(
        <(dyn std::error::Error + std::marker::Send + std::marker::Sync + 'static)>::is::<
            ListenerCancelled,
        >,
    )
}

/// An accepted TCP connection.
pub struct AcceptedConnection {
    pub stream: BoxStream,
    pub peer_addr: SocketAddr,
    pub local_addr: SocketAddr,
}

/// A stream that keeps its listener concurrency permit alive until the
/// connection itself is dropped.
///
/// Acquiring a permit only while accepting a socket limits the accept call,
/// not the lifetime of the connection.  Keeping the permit on the stream
/// makes the configured connection limit apply to the whole session.
///
/// This is the **exclusive** accounting mechanism for TCP listeners.
/// Transparent/Unix/QUIC paths use `ActiveConnectionGuard` in
/// `eggress-runtime` instead; a single connection must use one or the other,
/// never both, to avoid double-counting `active_connections`.
struct PermitStream {
    inner: TcpStream,
    _permit: OwnedSemaphorePermit,
}

impl tokio::io::AsyncRead for PermitStream {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl tokio::io::AsyncWrite for PermitStream {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// TCP listener that accepts connections with concurrency limiting.
pub struct TcpListener {
    listener: TokioTcpListener,
    semaphore: Arc<Semaphore>,
    cancel_token: CancellationToken,
}

impl TcpListener {
    pub async fn new(
        config: &TcpListenerConfig,
        cancel_token: CancellationToken,
    ) -> std::io::Result<Self> {
        Self::new_with_reuse_port(config, cancel_token, false).await
    }

    /// Bind a listener, optionally enabling SO_REUSEPORT before bind.
    pub async fn new_with_reuse_port(
        config: &TcpListenerConfig,
        cancel_token: CancellationToken,
        reuse_port: bool,
    ) -> std::io::Result<Self> {
        let domain = if config.bind_addr.is_ipv4() {
            socket2::Domain::IPV4
        } else {
            socket2::Domain::IPV6
        };
        let socket =
            socket2::Socket::new(domain, socket2::Type::STREAM, Some(socket2::Protocol::TCP))?;
        socket.set_reuse_address(true)?;
        if !config.bind_addr.is_ipv4() {
            // Allow `[::]:port` dual-stack where the platform supports it;
            // failure to clear the flag is non-fatal (single-stack V6).
            let _ = socket.set_only_v6(false);
        }
        if reuse_port {
            #[cfg(unix)]
            socket.set_reuse_port(true)?;
            #[cfg(not(unix))]
            return Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "SO_REUSEPORT is not supported on this platform",
            ));
        }
        socket.set_nonblocking(true)?;
        socket.bind(&socket2::SockAddr::from(config.bind_addr))?;
        socket.listen(1024)?;
        let listener = TokioTcpListener::from_std(socket.into())?;
        Ok(Self {
            listener,
            semaphore: Arc::new(Semaphore::new(config.connection_limit)),
            cancel_token,
        })
    }

    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    pub async fn accept(&self) -> std::io::Result<AcceptedConnection> {
        // Acquire a connection slot or observe shutdown while waiting at the
        // connection limit, so shutdown cannot hang when all slots are held.
        let permit = tokio::select! {
            permit = self.semaphore.clone().acquire_owned() => permit
                .map_err(|_| std::io::Error::other("semaphore closed"))?,
            _ = self.cancel_token.cancelled() => {
                return Err(std::io::Error::other(ListenerCancelled));
            }
        };

        let (stream, peer_addr) = tokio::select! {
            result = self.listener.accept() => result?,
            _ = self.cancel_token.cancelled() => {
                return Err(std::io::Error::other(ListenerCancelled));
            }
        };

        let local_addr = stream.local_addr()?;
        let stream: BoxStream = Box::new(PermitStream {
            inner: stream,
            _permit: permit,
        });

        Ok(AcceptedConnection {
            stream,
            peer_addr,
            local_addr,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn test_listener_accept() {
        let config = TcpListenerConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            protocols: vec![],
            auth_required: false,
            handshake_timeout: std::time::Duration::from_secs(10),
            connection_limit: 10,
        };

        let cancel_token = CancellationToken::new();
        let listener = TcpListener::new(&config, cancel_token.clone())
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();

        let jh = tokio::spawn(async move {
            let conn = listener.accept().await.unwrap();
            let mut stream = conn.stream;
            let mut buf = [0u8; 1024];
            let n = stream.read(&mut buf).await.unwrap();
            stream.write_all(&buf[..n]).await.unwrap();
        });

        let mut client = tokio::net::TcpStream::connect(addr).await.unwrap();
        client.write_all(b"hello").await.unwrap();

        let mut buf = [0u8; 5];
        client.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"hello");

        jh.await.unwrap();
        cancel_token.cancel();
    }

    #[tokio::test]
    async fn test_listener_cancellation() {
        let config = TcpListenerConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            protocols: vec![],
            auth_required: false,
            handshake_timeout: std::time::Duration::from_secs(10),
            connection_limit: 10,
        };

        let cancel_token = CancellationToken::new();
        let listener = TcpListener::new(&config, cancel_token.clone())
            .await
            .unwrap();

        cancel_token.cancel();

        let result = listener.accept().await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn connection_limit_is_held_until_stream_drop() {
        let config = TcpListenerConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            protocols: vec![],
            auth_required: false,
            handshake_timeout: std::time::Duration::from_secs(10),
            connection_limit: 1,
        };

        let cancel_token = CancellationToken::new();
        let listener = TcpListener::new(&config, cancel_token.clone())
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();

        let first_client = tokio::net::TcpStream::connect(addr).await.unwrap();
        let first = listener.accept().await.unwrap();
        let second_client = tokio::net::TcpStream::connect(addr).await.unwrap();

        let mut pending_accept = Box::pin(listener.accept());
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), &mut pending_accept,)
                .await
                .is_err()
        );

        drop(first);
        drop(first_client);

        let second = tokio::time::timeout(std::time::Duration::from_secs(1), pending_accept)
            .await
            .expect("second connection should be admitted after the first closes")
            .unwrap();
        drop(second);
        drop(second_client);
        cancel_token.cancel();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reuse_port_is_applied_before_bind() {
        let config = TcpListenerConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            protocols: vec![],
            auth_required: false,
            handshake_timeout: std::time::Duration::from_secs(10),
            connection_limit: 10,
        };
        let cancel = CancellationToken::new();
        let first = TcpListener::new_with_reuse_port(&config, cancel.clone(), true)
            .await
            .unwrap();
        let mut second_config = config.clone();
        second_config.bind_addr = first.local_addr().unwrap();
        let second = TcpListener::new_with_reuse_port(&second_config, cancel.clone(), true)
            .await
            .expect("SO_REUSEPORT should permit a second listener on Unix");
        drop(first);
        drop(second);
        cancel.cancel();
    }
}
