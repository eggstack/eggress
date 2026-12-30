//! HTTP/3 CONNECT protocol adapters over the optional QUIC transport.

use std::sync::Arc;

use base64::Engine;
use bytes::{Buf, Bytes};
use eggress_core::BoxStream;
use eggress_transport_quic::{QuicClient, QuicConnection, QuicError};
use http::{Request, Response, StatusCode};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Mutex, Semaphore};
use tokio_util::sync::CancellationToken;

/// Upper bound on concurrently active CONNECT requests per server connection.
/// Each request holds one permit covering its handler plus its two relay
/// helper tasks, so a client cannot multiply spawned tasks without limit.
const MAX_ACTIVE_REQUESTS_PER_CONNECTION: usize = 256;

/// Maximum bytes accepted for a single H3 DATA payload.
///
/// Matches the WebSocket tunnel's 8 MiB `max_message_size` default.
/// Oversized DATA payloads are skipped (not forwarded) so one large message
/// cannot force an unbounded `copy_to_bytes` allocation; the stream stays
/// open for subsequent messages. The 64 KiB duplex buffer size is unchanged.
const MAX_H3_DATA_MESSAGE: usize = 8 * 1024 * 1024;

/// HTTP/3 CONNECT errors.
#[derive(Debug, thiserror::Error)]
pub enum H3Error {
    #[error("QUIC transport error: {0}")]
    Quic(#[from] QuicError),
    #[error("HTTP/3 connection error: {0}")]
    Connection(String),
    #[error("HTTP/3 stream error: {0}")]
    Stream(String),
    #[error("HTTP/3 CONNECT rejected with status {0}")]
    Rejected(StatusCode),
    #[error("HTTP/3 request authority is missing or invalid")]
    InvalidAuthority,
    #[error("HTTP/3 request is not CONNECT")]
    InvalidMethod,
}

/// Details of an accepted H3 proxy request.
#[derive(Debug, Clone)]
pub struct H3Request {
    pub authority: String,
    pub headers: http::HeaderMap,
}

impl H3Request {
    /// Parse the CONNECT authority into an Eggress target.
    pub fn target(&self) -> Result<eggress_core::TargetAddr, H3Error> {
        self.authority
            .parse()
            .map_err(|_| H3Error::InvalidAuthority)
    }
}

/// An H3 client session sharing one QUIC connection across concurrent requests.
pub struct H3Client {
    quic: Arc<QuicClient>,
    session: Mutex<Option<Arc<H3Session>>>,
    authorization: Option<(String, String)>,
}

struct H3Session {
    sender: h3::client::SendRequest<h3_quinn::OpenStreams, Bytes>,
}

impl H3Client {
    pub fn new(quic: Arc<QuicClient>, authorization: Option<(String, String)>) -> Self {
        Self {
            quic,
            session: Mutex::new(None),
            authorization,
        }
    }

    async fn session(&self) -> Result<Arc<H3Session>, H3Error> {
        // Fast path under the lock; drop the guard before the QUIC dial +
        // H3 handshake so slow handshakes do not serialize all request
        // tasks (companion to transport-quic B-02).
        if let Some(session) = self.session.lock().await.clone() {
            return Ok(session);
        }
        let connection = self.quic.get_connection().await?;
        let (mut driver, sender) = h3::client::new(connection.into_h3())
            .await
            .map_err(|e| H3Error::Connection(e.to_string()))?;
        tokio::spawn(async move {
            // `wait_idle` resolves to the terminal `ConnectionError` (including
            // clean shutdown); log it so broken connections leave a trace.
            let err = driver.wait_idle().await;
            tracing::debug!(%err, "H3 connection driver terminated");
        });
        let session = Arc::new(H3Session { sender });
        let mut guard = self.session.lock().await;
        if let Some(existing) = &*guard {
            return Ok(existing.clone());
        }
        *guard = Some(session.clone());
        Ok(session)
    }

    /// Open a multiplexed HTTP/3 CONNECT stream.
    ///
    /// On transport-level failure the cached session and QUIC connection are
    /// dropped and the request is retried once, mirroring the QUIC client's
    /// reconnect-on-error recovery path. Without this, a session cached over
    /// a connection killed by an idle timeout or GOAWAY would fail forever.
    pub async fn connect(&self, target: &eggress_core::TargetAddr) -> Result<BoxStream, H3Error> {
        match self.connect_once(target).await {
            Err(error @ (H3Error::Quic(_) | H3Error::Connection(_) | H3Error::Stream(_))) => {
                tracing::debug!(%error, "H3 connect failed; resetting cached session");
                self.session.lock().await.take();
                self.quic.reset_connection().await;
                self.connect_once(target).await
            }
            result => result,
        }
    }

    async fn connect_once(&self, target: &eggress_core::TargetAddr) -> Result<BoxStream, H3Error> {
        let session = self.session().await?;
        let authority = target.to_string();
        let mut request = Request::builder()
            .method(http::Method::CONNECT)
            .uri(format!("https://{authority}/"));
        if let Some((username, password)) = &self.authorization {
            let encoded =
                base64::engine::general_purpose::STANDARD.encode(format!("{username}:{password}"));
            request = request.header(
                http::header::PROXY_AUTHORIZATION,
                format!("Basic {encoded}"),
            );
        }
        let request = request
            .body(())
            .map_err(|e| H3Error::Connection(e.to_string()))?;
        let mut stream = session
            .sender
            .clone()
            .send_request(request)
            .await
            .map_err(|e| H3Error::Stream(e.to_string()))?;
        stream
            .finish()
            .await
            .map_err(|e| H3Error::Stream(e.to_string()))?;
        let response = stream
            .recv_response()
            .await
            .map_err(|e| H3Error::Stream(e.to_string()))?;
        if response.status() != StatusCode::OK {
            return Err(H3Error::Rejected(response.status()));
        }
        let (send, recv) = stream.split();
        Ok(bridge_client_stream(send, recv))
    }

    pub async fn close(&self) {
        self.session.lock().await.take();
        self.quic.close();
    }
}

fn h3_response(status: StatusCode) -> Response<()> {
    let mut response = Response::new(());
    *response.status_mut() = status;
    response
}

fn h3_auth_required_response() -> Response<()> {
    let mut response = h3_response(StatusCode::PROXY_AUTHENTICATION_REQUIRED);
    response.headers_mut().insert(
        http::header::PROXY_AUTHENTICATE,
        http::HeaderValue::from_static("Basic realm=\"eggress\""),
    );
    response
}

/// Serve all H3 CONNECT requests on one established QUIC connection.
pub async fn serve_connection<F, Fut>(
    connection: QuicConnection,
    cancel: CancellationToken,
    authorization: Option<(String, String)>,
    handler: F,
) -> Result<(), H3Error>
where
    F: Fn(H3Request, BoxStream, std::net::SocketAddr) -> Fut + Send + Sync + Clone + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let peer = connection.remote_address();
    let request_permits = Arc::new(Semaphore::new(MAX_ACTIVE_REQUESTS_PER_CONNECTION));
    let mut h3_connection = h3::server::builder()
        .build(connection.into_h3())
        .await
        .map_err(|e| H3Error::Connection(e.to_string()))?;
    loop {
        let resolver = tokio::select! {
            resolver = h3_connection.accept() => resolver,
            _ = cancel.cancelled() => break,
        }
        .map_err(|e| H3Error::Connection(e.to_string()))?;
        let Some(resolver) = resolver else { break };
        let (request, mut stream) = resolver
            .resolve_request()
            .await
            .map_err(|e| H3Error::Stream(e.to_string()))?;
        if request.method() != http::Method::CONNECT {
            let _ = stream
                .send_response(h3_response(StatusCode::METHOD_NOT_ALLOWED))
                .await;
            let _ = stream.finish().await;
            continue;
        }
        let authority = request
            .uri()
            .authority()
            .map(|authority| authority.as_str().to_string())
            .ok_or(H3Error::InvalidAuthority)?;
        let request = H3Request {
            authority,
            headers: request.headers().clone(),
        };
        if let Some((username, password)) = &authorization {
            let valid = request
                .headers
                .get(http::header::PROXY_AUTHORIZATION)
                .and_then(|value| value.to_str().ok())
                .and_then(parse_basic_authorization)
                .is_some_and(|(user, pass)| {
                    (user.as_bytes().ct_eq(username.as_bytes())
                        & pass.as_bytes().ct_eq(password.as_bytes()))
                    .unwrap_u8()
                        == 1
                });
            if !valid {
                let _ = stream.send_response(h3_auth_required_response()).await;
                let _ = stream.finish().await;
                continue;
            }
        }
        // Bound active requests: acquire before responding so the handler
        // task and its two relay helper tasks all live under one permit.
        let permit = tokio::select! {
            permit = request_permits.clone().acquire_owned() => permit,
            _ = cancel.cancelled() => break,
        };
        stream
            .send_response(h3_response(StatusCode::OK))
            .await
            .map_err(|e| H3Error::Stream(e.to_string()))?;
        let (send, recv) = stream.split();
        let local = bridge_server_stream(send, recv);
        let handler = handler.clone();
        tokio::spawn(async move {
            let _permit = permit;
            handler(request, local, peer).await;
        });
    }
    Ok(())
}

fn parse_basic_authorization(value: &str) -> Option<(String, String)> {
    // Shared predicate: keep in lockstep with `parse_basic_auth` in
    // crates/eggress-protocol-http/src/connect/server.rs (same accept/reject rules).
    let encoded = value.trim().strip_prefix("Basic ")?;
    let encoded = encoded.trim();
    if encoded.is_empty() || encoded.len() > 12_288 {
        return None;
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())?;
    let (username, password) = decoded.split_once(':')?;
    if username.contains(['\r', '\n', '\0', '\x7f'])
        || password.contains(['\r', '\n', '\0', '\x7f'])
    {
        return None;
    }
    if username.len() > 4096 || password.len() > 4096 {
        return None;
    }
    Some((username.to_string(), password.to_string()))
}

fn bridge_client_stream<S, R>(
    mut send: h3::client::RequestStream<S, Bytes>,
    mut recv: h3::client::RequestStream<R, Bytes>,
) -> BoxStream
where
    S: h3::quic::SendStream<Bytes> + Send + 'static,
    R: h3::quic::RecvStream + Send + 'static,
{
    let (application, peer) = tokio::io::duplex(64 * 1024);
    let (mut application_reader, application_writer) = tokio::io::split(application);
    let (peer_reader, mut peer_writer) = tokio::io::split(peer);
    tokio::spawn(async move {
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match application_reader.read(&mut buf).await {
                Ok(0) => {
                    let _ = send.finish().await;
                    break;
                }
                Ok(n) => {
                    if send
                        .send_data(Bytes::copy_from_slice(&buf[..n]))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    tokio::spawn(async move {
        while let Ok(Some(mut data)) = recv.recv_data().await {
            if data.remaining() > MAX_H3_DATA_MESSAGE {
                continue;
            }
            let bytes = data.copy_to_bytes(data.remaining());
            if peer_writer.write_all(&bytes).await.is_err() {
                return;
            }
        }
        let _ = peer_writer.shutdown().await;
    });
    Box::new(tokio::io::join(peer_reader, application_writer))
}

fn bridge_server_stream<S, R>(
    mut send: h3::server::RequestStream<S, Bytes>,
    mut recv: h3::server::RequestStream<R, Bytes>,
) -> BoxStream
where
    S: h3::quic::SendStream<Bytes> + Send + 'static,
    R: h3::quic::RecvStream + Send + 'static,
{
    let (application, peer) = tokio::io::duplex(64 * 1024);
    let (mut application_reader, application_writer) = tokio::io::split(application);
    let (peer_reader, mut peer_writer) = tokio::io::split(peer);
    tokio::spawn(async move {
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match application_reader.read(&mut buf).await {
                Ok(0) => {
                    let _ = send.finish().await;
                    break;
                }
                Ok(n) => {
                    if send
                        .send_data(Bytes::copy_from_slice(&buf[..n]))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    tokio::spawn(async move {
        while let Ok(Some(mut data)) = recv.recv_data().await {
            if data.remaining() > MAX_H3_DATA_MESSAGE {
                continue;
            }
            let bytes = data.copy_to_bytes(data.remaining());
            if peer_writer.write_all(&bytes).await.is_err() {
                return;
            }
        }
        let _ = peer_writer.shutdown().await;
    });
    Box::new(tokio::io::join(peer_reader, application_writer))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "insecure-quic")]
    use eggress_transport_quic::{QuicClient, QuicClientConfig, QuicListener, QuicServerConfig};
    #[cfg(feature = "insecure-quic")]
    use rcgen::{CertificateParams, KeyPair};
    #[cfg(feature = "insecure-quic")]
    use std::time::Duration;
    #[cfg(feature = "insecure-quic")]
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    #[cfg(feature = "insecure-quic")]
    use tokio_util::sync::CancellationToken;

    #[test]
    fn basic_authorization_is_deterministic() {
        assert_eq!(
            base64::engine::general_purpose::STANDARD.encode("user:pass"),
            "dXNlcjpwYXNz"
        );
    }

    #[test]
    fn h3_request_target_parses_authority() {
        let request = H3Request {
            authority: "example.com:443".to_string(),
            headers: http::HeaderMap::new(),
        };
        let target = request.target().unwrap();
        assert_eq!(target.port, 443);

        let bad = H3Request {
            authority: "not a target".to_string(),
            headers: http::HeaderMap::new(),
        };
        assert!(matches!(bad.target(), Err(H3Error::InvalidAuthority)));
    }

    #[test]
    fn h3_basic_authorization_parses_and_rejects_controls() {
        let encoded = base64::engine::general_purpose::STANDARD.encode("alice:s3cret");
        let (user, pass) = parse_basic_authorization(&format!("Basic {encoded}")).unwrap();
        assert_eq!(user, "alice");
        assert_eq!(pass, "s3cret");
        assert!(parse_basic_authorization("Bearer token").is_none());
        assert!(parse_basic_authorization("Basic !!!").is_none());
    }

    #[cfg(feature = "insecure-quic")]
    #[tokio::test]
    async fn h3_connect_stream_round_trips_over_quic() {
        let params = CertificateParams::new(vec!["localhost".to_string()]).unwrap();
        let key = KeyPair::generate().unwrap();
        let certificate = params.self_signed(&key).unwrap();
        let listener = QuicListener::bind(
            "127.0.0.1:0".parse().unwrap(),
            QuicServerConfig {
                certificate_pem: certificate.pem().into_bytes(),
                private_key_pem: key.serialize_pem().into_bytes(),
                idle_timeout: Duration::from_secs(60),
                max_concurrent_streams: 16,
                alpn_protocols: vec![b"h3".to_vec()],
            },
        )
        .await
        .unwrap();
        let cancel = CancellationToken::new();
        let server = listener.clone();
        let server_cancel = cancel.clone();
        let server_task = tokio::spawn(async move {
            let connection = server
                .accept_connection(&server_cancel)
                .await
                .unwrap()
                .unwrap();
            serve_connection(
                connection,
                server_cancel,
                None,
                |_, mut stream, _| async move {
                    let mut data = [0u8; 5];
                    stream.read_exact(&mut data).await.unwrap();
                    stream.write_all(&data).await.unwrap();
                },
            )
            .await
            .unwrap();
        });

        let address = listener.local_addr().unwrap();
        let client = QuicClient::connect(
            "127.0.0.1",
            address.port(),
            QuicClientConfig {
                insecure: true,
                alpn_protocols: vec![b"h3".to_vec()],
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let mut stream = H3Client::new(client, None)
            .connect(&"example.com:443".parse().unwrap())
            .await
            .unwrap();
        stream.write_all(b"hello").await.unwrap();
        let mut output = [0u8; 5];
        stream.read_exact(&mut output).await.unwrap();
        assert_eq!(&output, b"hello");

        cancel.cancel();
        server_task.await.unwrap();
    }

    #[cfg(feature = "pqc")]
    #[tokio::test]
    async fn h3_connect_round_trips_over_authenticated_strict_hybrid_quic() {
        use eggress_transport_quic::{QuicClientConfig, QuicListener, QuicServerConfig};
        use std::time::Duration;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        tokio::time::timeout(Duration::from_secs(10), async {
            let params = rcgen::CertificateParams::new(vec!["localhost".into()]).unwrap();
            let key = rcgen::KeyPair::generate().unwrap();
            let certificate = params.self_signed(&key).unwrap();
            let mut roots = rustls::RootCertStore::empty();
            roots.add(certificate.der().clone()).unwrap();
            let mut tls = eggnet_tls::pqc::require_hybrid_client_config(roots, None).unwrap();
            tls.alpn_protocols = vec![b"h3".to_vec()];
            assert_eq!(tls.crypto_provider().kx_groups.len(), 1);
            assert_eq!(
                tls.crypto_provider().kx_groups[0].name(),
                rustls::NamedGroup::X25519MLKEM768
            );
            let listener = QuicListener::bind_with_required_hybrid(
                "127.0.0.1:0".parse().unwrap(),
                QuicServerConfig {
                    certificate_pem: certificate.pem().into_bytes(),
                    private_key_pem: key.serialize_pem().into_bytes(),
                    idle_timeout: Duration::from_secs(10),
                    max_concurrent_streams: 4,
                    alpn_protocols: vec![b"h3".to_vec()],
                },
            )
            .await
            .unwrap();
            let cancel = tokio_util::sync::CancellationToken::new();
            let server_cancel = cancel.clone();
            let server = listener.clone();
            let auth = Some(("fixture-user".to_owned(), "fixture-pass".to_owned()));
            let server_auth = auth.clone();
            let server_task = tokio::spawn(async move {
                let conn = server
                    .accept_connection(&server_cancel)
                    .await
                    .unwrap()
                    .unwrap();
                serve_connection(
                    conn,
                    server_cancel,
                    server_auth,
                    |request, mut stream, _| async move {
                        assert_eq!(request.authority, "127.0.0.1:43123");
                        let mut bytes = [0u8; 6];
                        stream.read_exact(&mut bytes).await.unwrap();
                        assert_eq!(&bytes, b"opaque");
                        stream.write_all(&bytes).await.unwrap();
                    },
                )
                .await
                .unwrap();
            });
            let client = QuicClient::connect(
                "127.0.0.1",
                listener.local_addr().unwrap().port(),
                QuicClientConfig {
                    server_name: "localhost".into(),
                    alpn_protocols: vec![b"h3".to_vec()],
                    tls_override: Some(Arc::new(tls)),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
            let h3 = H3Client::new(client, auth);
            let mut stream = h3
                .connect(&"127.0.0.1:43123".parse().unwrap())
                .await
                .unwrap();
            stream.write_all(b"opaque").await.unwrap();
            let mut answer = [0u8; 6];
            stream.read_exact(&mut answer).await.unwrap();
            assert_eq!(&answer, b"opaque");
            cancel.cancel();
            server_task.await.unwrap();
        })
        .await
        .expect("bounded local H3 CONNECT fixture");
    }
}
