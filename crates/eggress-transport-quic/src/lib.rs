//! Optional QUIC stream transport used by the pproxy compatibility path.
//!
//! The transport deliberately exposes streams and connection lifecycle
//! operations, rather than Quinn types, to the rest of Eggress. HTTP/3 uses
//! the opaque [`QuicConnection`] adapter when it needs to drive a session.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use eggress_core::BoxStream;
use quinn::crypto::rustls::{
    QuicClientConfig as QuinnTlsClientConfig, QuicServerConfig as QuinnTlsServerConfig,
};
use quinn::{ClientConfig, Connection, Endpoint, ServerConfig};
use rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
use tokio::sync::{Mutex, Semaphore};
use tokio_util::sync::CancellationToken;

const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const DEFAULT_MAX_STREAMS: u32 = 1024;

/// Upper bound on concurrently live per-connection tasks spawned by
/// [`QuicListener::run`]. Each accepted connection holds one permit for its
/// whole lifetime, so a flood of connections cannot multiply tasks without
/// limit.
const MAX_CONCURRENT_CONNECTION_TASKS: usize = 1024;

/// Upper bound on concurrent per-stream handler tasks inside a QUIC connection.
/// QUIC transport already limits `max_concurrent_bidi_streams`, but this caps
/// tokio task spawning for back-pressure.
const MAX_CONCURRENT_STREAM_TASKS: usize = 4096;

/// Transport errors with stable, redacted messages.
#[derive(Debug, thiserror::Error)]
pub enum QuicError {
    #[error("QUIC endpoint error: {0}")]
    Endpoint(String),
    #[error("QUIC connection error: {0}")]
    Connection(String),
    #[error("QUIC stream error: {0}")]
    Stream(String),
    #[error("QUIC TLS configuration error: {0}")]
    Tls(String),
    #[error("QUIC address resolution failed: {0}")]
    Resolve(String),
    #[error("QUIC server certificate and key are required")]
    MissingCertificate,
}

/// Client-side QUIC policy.
#[derive(Debug, Clone)]
pub struct QuicClientConfig {
    /// Server name used for TLS SNI and certificate verification.
    pub server_name: String,
    /// Compatibility-only certificate bypass. Native callers should leave this false.
    pub insecure: bool,
    /// QUIC idle timeout.
    pub idle_timeout: Duration,
    /// Maximum number of concurrent bidirectional streams advertised to the peer.
    pub max_concurrent_streams: u32,
    /// TLS ALPN values. HTTP/3 callers set this to `h3`; raw QUIC leaves it empty.
    pub alpn_protocols: Vec<Vec<u8>>,
    /// Caller-supplied TLS policy. When present, ALPN is adapted by cloning
    /// this config (never rebuilt from platform roots). Cannot combine with
    /// `insecure=true`.
    pub tls_override: Option<std::sync::Arc<rustls::ClientConfig>>,
}

impl Default for QuicClientConfig {
    fn default() -> Self {
        Self {
            server_name: String::new(),
            insecure: false,
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
            max_concurrent_streams: DEFAULT_MAX_STREAMS,
            alpn_protocols: Vec::new(),
            tls_override: None,
        }
    }
}

#[cfg(feature = "pqc")]
impl QuicClientConfig {
    /// Configure a verified, strict hybrid TLS 1.3 client with explicit roots.
    ///
    /// Does not change platform trust defaults for other clients. The existing
    /// ALPN, endpoint name, timeout and stream settings remain on this config.
    /// A pre-existing caller override or insecure mode is rejected.
    pub fn with_required_hybrid_roots(
        mut self,
        roots: rustls::RootCertStore,
    ) -> Result<Self, QuicError> {
        if self.insecure || self.tls_override.is_some() {
            return Err(QuicError::Tls(
                "hybrid QUIC requires verified roots and no existing TLS override".into(),
            ));
        }
        if roots.is_empty() {
            return Err(QuicError::Tls(
                "required hybrid QUIC needs at least one trust anchor".into(),
            ));
        }
        let tls = eggnet_tls::pqc::require_hybrid_client_config(roots, None)
            .map_err(|e| QuicError::Tls(e.to_string()))?;
        self.tls_override = Some(Arc::new(tls));
        Ok(self)
    }
}

/// Server-side QUIC policy and certificate material.
#[derive(Debug, Clone)]
pub struct QuicServerConfig {
    pub certificate_pem: Vec<u8>,
    pub private_key_pem: Vec<u8>,
    pub idle_timeout: Duration,
    pub max_concurrent_streams: u32,
    /// TLS ALPN values. HTTP/3 listeners set this to `h3`; raw QUIC leaves it empty.
    pub alpn_protocols: Vec<Vec<u8>>,
}

impl QuicServerConfig {
    fn server_config(&self) -> Result<ServerConfig, QuicError> {
        self.server_config_with(|certificates, key| {
            rustls::ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(certificates, key)
                .map_err(|e| QuicError::Tls(e.to_string()))
        })
    }

    fn server_config_with(
        &self,
        build: impl FnOnce(
            Vec<CertificateDer<'static>>,
            PrivateKeyDer<'static>,
        ) -> Result<rustls::ServerConfig, QuicError>,
    ) -> Result<ServerConfig, QuicError> {
        if self.certificate_pem.is_empty() || self.private_key_pem.is_empty() {
            return Err(QuicError::MissingCertificate);
        }
        let certificates: Vec<CertificateDer<'static>> =
            CertificateDer::pem_slice_iter(&self.certificate_pem)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| QuicError::Tls(e.to_string()))?;
        let key = PrivateKeyDer::from_pem_slice(&self.private_key_pem)
            .map_err(|e| QuicError::Tls(e.to_string()))?;
        let mut tls = build(certificates, key)?;
        tls.alpn_protocols = self.alpn_protocols.clone();
        let crypto = QuinnTlsServerConfig::try_from(Arc::new(tls))
            .map_err(|e| QuicError::Tls(e.to_string()))?;
        let mut config = ServerConfig::with_crypto(Arc::new(crypto));
        let transport = Arc::get_mut(&mut config.transport)
            .ok_or_else(|| QuicError::Tls("failed to configure QUIC transport".to_string()))?;
        transport.max_concurrent_bidi_streams(self.max_concurrent_streams.into());
        transport.max_idle_timeout(Some(
            self.idle_timeout
                .try_into()
                .map_err(|_| QuicError::Tls("idle timeout is too large".to_string()))?,
        ));
        Ok(config)
    }
}

/// A bidirectional QUIC stream adapted to Eggress's boxed stream boundary.
pub struct QuicStream {
    inner: tokio::io::Join<quinn::RecvStream, quinn::SendStream>,
}

impl QuicStream {
    fn new(recv: quinn::RecvStream, send: quinn::SendStream) -> Self {
        Self {
            inner: tokio::io::join(recv, send),
        }
    }
}

impl tokio::io::AsyncRead for QuicStream {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl tokio::io::AsyncWrite for QuicStream {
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

/// Opaque established connection handle for HTTP/3 integration.
#[derive(Clone)]
pub struct QuicConnection {
    inner: Connection,
}

impl QuicConnection {
    /// Return the remote peer address.
    pub fn remote_address(&self) -> SocketAddr {
        self.inner.remote_address()
    }

    /// Close the connection and cancel all outstanding streams.
    pub fn close(&self, reason: &str) {
        self.inner.close(0u32.into(), reason.as_bytes());
    }

    /// Open a raw bidirectional stream.
    pub async fn open_stream(&self) -> Result<BoxStream, QuicError> {
        let (send, recv) = self
            .inner
            .open_bi()
            .await
            .map_err(|e| QuicError::Stream(e.to_string()))?;
        Ok(Box::new(QuicStream::new(recv, send)))
    }

    /// Accept the next raw bidirectional stream.
    pub async fn accept_stream(&self) -> Result<BoxStream, QuicError> {
        let (send, recv) = self
            .inner
            .accept_bi()
            .await
            .map_err(|e| QuicError::Stream(e.to_string()))?;
        Ok(Box::new(QuicStream::new(recv, send)))
    }

    /// Adapt this connection for the HTTP/3 crate without exposing Quinn to
    /// callers that only need the protocol transport boundary.
    pub fn into_h3(self) -> h3_quinn::Connection {
        h3_quinn::Connection::new(self.inner)
    }
}

/// A pending QUIC connection whose TLS handshake has not completed yet.
///
/// Awaiting [`QuicIncoming::accept`] drives the handshake, so callers can spawn
/// it as its own task and keep accepting new connections concurrently.
pub struct QuicIncoming {
    incoming: quinn::Incoming,
}

impl QuicIncoming {
    /// Complete the QUIC handshake and return the established connection.
    pub async fn accept(self) -> Result<QuicConnection, QuicError> {
        let connection = self
            .incoming
            .await
            .map_err(|e| QuicError::Connection(e.to_string()))?;
        Ok(QuicConnection { inner: connection })
    }
}

/// Reusable client connection cache keyed by one configured remote endpoint.
///
/// A dual-stack host name keeps one UDP endpoint per resolved address family
/// because a bound IPv4 socket cannot reach an IPv6 peer (and vice versa).
/// Resolved candidates are tried in resolver order.
pub struct QuicClient {
    endpoint_v4: Option<Endpoint>,
    endpoint_v6: Option<Endpoint>,
    bind_error_v4: Option<String>,
    bind_error_v6: Option<String>,
    remotes: Vec<SocketAddr>,
    config: ClientConfig,
    server_name: String,
    connection: Mutex<Option<QuicConnection>>,
}

impl QuicClient {
    /// Resolve and construct a client. Endpoints are bound to ephemeral UDP
    /// ports matching the address families of the resolved candidates.
    pub async fn connect(
        host: &str,
        port: u16,
        config: QuicClientConfig,
    ) -> Result<Arc<Self>, QuicError> {
        let remotes: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
            .await
            .map_err(|e| QuicError::Resolve(e.to_string()))?
            .collect();
        if remotes.is_empty() {
            return Err(QuicError::Resolve("no addresses found".to_string()));
        }
        if config.insecure && config.tls_override.is_some() {
            return Err(QuicError::Tls(
                "tls_override cannot be combined with insecure=true".to_string(),
            ));
        }
        let client_config = if let Some(ovr) = config.tls_override.clone() {
            let mut tls = (*ovr).clone();
            tls.alpn_protocols = config.alpn_protocols.clone();
            let crypto = QuinnTlsClientConfig::try_from(Arc::new(tls))
                .map_err(|e| QuicError::Tls(e.to_string()))?;
            ClientConfig::new(Arc::new(crypto))
        } else if config.insecure {
            #[cfg(feature = "insecure-quic")]
            {
                let mut tls = rustls::ClientConfig::builder()
                    .dangerous()
                    .with_custom_certificate_verifier(Arc::new(InsecureVerifier))
                    .with_no_client_auth();
                tls.alpn_protocols = config.alpn_protocols.clone();
                let crypto = QuinnTlsClientConfig::try_from(Arc::new(tls))
                    .map_err(|e| QuicError::Tls(e.to_string()))?;
                ClientConfig::new(Arc::new(crypto))
            }
            #[cfg(not(feature = "insecure-quic"))]
            {
                return Err(QuicError::Tls(
                    "insecure QUIC requires the insecure-quic feature".to_string(),
                ));
            }
        } else {
            use rustls_platform_verifier::ConfigVerifierExt;
            let mut tls = rustls::ClientConfig::with_platform_verifier()
                .map_err(|e| QuicError::Tls(e.to_string()))?;
            tls.alpn_protocols = config.alpn_protocols.clone();
            let crypto = QuinnTlsClientConfig::try_from(Arc::new(tls))
                .map_err(|e| QuicError::Tls(e.to_string()))?;
            ClientConfig::new(Arc::new(crypto))
        };
        let mut endpoint_v4 = None;
        let mut endpoint_v6 = None;
        let mut bind_error_v4 = None;
        let mut bind_error_v6 = None;
        if remotes.iter().any(SocketAddr::is_ipv4) {
            match Endpoint::client("0.0.0.0:0".parse().expect("valid ephemeral address")) {
                Ok(mut endpoint) => {
                    endpoint.set_default_client_config(client_config.clone());
                    endpoint_v4 = Some(endpoint);
                }
                Err(error) => bind_error_v4 = Some(format!("bind 0.0.0.0:0 failed: {error}")),
            }
        }
        if remotes.iter().any(SocketAddr::is_ipv6) {
            match Endpoint::client("[::]:0".parse().expect("valid ephemeral address")) {
                Ok(mut endpoint) => {
                    endpoint.set_default_client_config(client_config.clone());
                    endpoint_v6 = Some(endpoint);
                }
                Err(error) => bind_error_v6 = Some(format!("bind [::]:0 failed: {error}")),
            }
        }
        if endpoint_v4.is_none() && endpoint_v6.is_none() {
            let details = [bind_error_v4.as_deref(), bind_error_v6.as_deref()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("; ");
            return Err(QuicError::Endpoint(if details.is_empty() {
                "failed to bind a QUIC client endpoint".to_string()
            } else {
                details
            }));
        }
        Ok(Arc::new(Self {
            endpoint_v4,
            endpoint_v6,
            bind_error_v4,
            bind_error_v6,
            remotes,
            config: client_config,
            server_name: if config.server_name.is_empty() {
                host.to_string()
            } else {
                config.server_name
            },
            connection: Mutex::new(None),
        }))
    }

    fn endpoint_for(&self, remote: SocketAddr) -> Result<Endpoint, String> {
        let (endpoint, bind_error) = match remote {
            SocketAddr::V4(_) => (&self.endpoint_v4, &self.bind_error_v4),
            SocketAddr::V6(_) => (&self.endpoint_v6, &self.bind_error_v6),
        };
        if let Some(endpoint) = endpoint {
            return Ok(endpoint.clone());
        }
        Err(bind_error
            .clone()
            .unwrap_or_else(|| format!("no QUIC client endpoint for address family of {remote}")))
    }

    async fn connection(&self) -> Result<QuicConnection, QuicError> {
        self.connection_with_timeout(Duration::from_secs(10)).await
    }

    async fn connection_with_timeout(
        &self,
        timeout: Duration,
    ) -> Result<QuicConnection, QuicError> {
        // Fast path under the lock; the guard is dropped before dialing so a
        // slow handshake does not serialize all concurrent open_stream()
        // callers.
        if let Some(connection) = self.connection.lock().await.clone() {
            return Ok(connection);
        }
        let mut failures = Vec::with_capacity(self.remotes.len());
        for remote in self.remotes.iter().copied() {
            let endpoint = match self.endpoint_for(remote) {
                Ok(endpoint) => endpoint,
                Err(error) => {
                    failures.push(format!("{remote}: {error}"));
                    continue;
                }
            };
            let connecting =
                match endpoint.connect_with(self.config.clone(), remote, &self.server_name) {
                    Ok(connecting) => connecting,
                    Err(error) => {
                        failures.push(format!("{remote}: {error}"));
                        continue;
                    }
                };
            match tokio::time::timeout(timeout, connecting).await {
                Ok(Ok(inner)) => {
                    let connection = QuicConnection { inner };
                    // Another task may have populated the cache while we
                    // dialed; prefer the existing entry to avoid discarding a
                    // usable connection.
                    let mut guard = self.connection.lock().await;
                    if let Some(existing) = &*guard {
                        return Ok(existing.clone());
                    }
                    *guard = Some(connection.clone());
                    return Ok(connection);
                }
                Ok(Err(error)) => failures.push(format!("{remote}: {error}")),
                Err(_) => failures.push(format!("{remote}: handshake timed out")),
            }
        }
        Err(QuicError::Connection(format!(
            "failed to connect to {} resolved address(es): {}",
            self.remotes.len(),
            failures.join("; ")
        )))
    }

    /// Open a raw stream, reconnecting once after a terminated cached connection.
    pub async fn open_stream(&self) -> Result<BoxStream, QuicError> {
        let connection = self.connection().await?;
        match connection.open_stream().await {
            Ok(stream) => Ok(stream),
            Err(err) => {
                tracing::debug!(first_error = %err, "quic stream open failed, reconnecting");
                self.connection.lock().await.take();
                self.connection().await?.open_stream().await
            }
        }
    }

    /// Obtain the cached connection for a protocol session.
    pub async fn get_connection(&self) -> Result<QuicConnection, QuicError> {
        self.connection().await
    }

    /// Drop the cached connection so the next use reconnects.
    ///
    /// Protocol sessions call this when they detect a dead connection, mirroring
    /// the recovery path of [`QuicClient::open_stream`].
    pub async fn reset_connection(&self) {
        self.connection.lock().await.take();
    }

    /// Stop all client endpoints and cached connections.
    pub fn close(&self) {
        for endpoint in [self.endpoint_v4.as_ref(), self.endpoint_v6.as_ref()]
            .into_iter()
            .flatten()
        {
            endpoint.close(0u32.into(), b"shutdown");
        }
    }
}

/// A QUIC listener accepting independent bidirectional streams.
pub struct QuicListener {
    endpoint: Endpoint,
}

impl QuicListener {
    /// Bind a UDP QUIC listener. Certificate material is mandatory.
    pub async fn bind(bind: SocketAddr, config: QuicServerConfig) -> Result<Arc<Self>, QuicError> {
        Self::bind_config(bind, config.server_config()?)
    }

    /// Bind a QUIC endpoint requiring hybrid key exchange, without changing
    /// the configured ALPN or adding client-certificate authentication.
    #[cfg(feature = "pqc")]
    pub async fn bind_with_required_hybrid(
        bind: SocketAddr,
        config: QuicServerConfig,
    ) -> Result<Arc<Self>, QuicError> {
        let server = config.server_config_with(|certificates, key| {
            eggnet_tls::pqc::require_hybrid_server_config(
                certificates,
                key,
                eggnet_tls::ClientAuthMode::Disabled,
                &[],
                Vec::new(),
            )
            .map_err(|e| QuicError::Tls(e.to_string()))
        })?;
        Self::bind_config(bind, server)
    }

    fn bind_config(bind: SocketAddr, server_config: ServerConfig) -> Result<Arc<Self>, QuicError> {
        let endpoint = Endpoint::server(server_config, bind)
            .map_err(|e| QuicError::Endpoint(e.to_string()))?;
        Ok(Arc::new(Self { endpoint }))
    }

    /// Return the actual UDP address, including an OS-assigned port.
    pub fn local_addr(&self) -> Result<SocketAddr, QuicError> {
        self.endpoint
            .local_addr()
            .map_err(|e| QuicError::Endpoint(e.to_string()))
    }

    /// Accept connections and dispatch each bidirectional stream independently.
    pub async fn run<F, Fut>(
        self: Arc<Self>,
        cancel: CancellationToken,
        handler: F,
    ) -> Result<(), QuicError>
    where
        F: Fn(BoxStream, SocketAddr) -> Fut + Send + Sync + Clone + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_CONNECTION_TASKS));
        let stream_permits = Arc::new(Semaphore::new(MAX_CONCURRENT_STREAM_TASKS));
        loop {
            let incoming = tokio::select! {
                incoming = self.endpoint.accept() => incoming,
                _ = cancel.cancelled() => break,
            };
            let Some(incoming) = incoming else { break };
            // Bound the number of concurrently live connection tasks. Waiting
            // here applies backpressure to accepts; select on cancellation so
            // shutdown is never delayed by a saturated permit pool.
            let permit = tokio::select! {
                permit = permits.clone().acquire_owned() => permit,
                _ = cancel.cancelled() => break,
            };
            let incoming = QuicIncoming { incoming };
            let handler = handler.clone();
            let stream_permits = stream_permits.clone();
            let cancel = cancel.clone();
            tokio::spawn(async move {
                let _permit = permit;
                // Drive the handshake in this task so one slow or stalled
                // handshake cannot block the accept loop for other peers.
                let connection = tokio::select! {
                    result = incoming.accept() => match result {
                        Ok(connection) => connection,
                        Err(error) => {
                            tracing::debug!(%error, "QUIC connection handshake failed");
                            return;
                        }
                    },
                    _ = cancel.cancelled() => return,
                };
                let peer = connection.remote_address();
                loop {
                    match connection.inner.accept_bi().await {
                        Ok((send, recv)) => {
                            let handler = handler.clone();
                            let stream_permits = stream_permits.clone();
                            // Bound per-stream tasks so a malicious peer
                            // cannot exhaust the executor with unbounded spawns.
                            let Ok(stream_permit) = stream_permits.clone().try_acquire_owned()
                            else {
                                tracing::warn!(%peer, "QUIC stream task limit reached; dropping stream");
                                continue;
                            };
                            tokio::spawn(async move {
                                let _stream_permit = stream_permit;
                                handler(Box::new(QuicStream::new(recv, send)), peer).await;
                            });
                        }
                        Err(error) => {
                            tracing::debug!(%error, %peer, "QUIC connection stream loop ended");
                            break;
                        }
                    }
                }
            });
        }
        self.endpoint.close(0u32.into(), b"shutdown");
        Ok(())
    }

    /// Accept a pending connection without completing its TLS handshake.
    ///
    /// Returns `None` when the listener is closed or `cancel` fires. Callers
    /// that need to keep accepting concurrently can spawn
    /// [`QuicIncoming::accept`] in a separate task.
    pub async fn accept_incoming(
        &self,
        cancel: &CancellationToken,
    ) -> Result<Option<QuicIncoming>, QuicError> {
        let incoming = tokio::select! {
            incoming = self.endpoint.accept() => incoming,
            _ = cancel.cancelled() => return Ok(None),
        };
        Ok(incoming.map(|incoming| QuicIncoming { incoming }))
    }

    /// Accept a connection for HTTP/3, leaving stream dispatch to the protocol layer.
    pub async fn accept_connection(
        &self,
        cancel: &CancellationToken,
    ) -> Result<Option<QuicConnection>, QuicError> {
        let Some(incoming) = self.accept_incoming(cancel).await? else {
            return Ok(None);
        };
        Ok(Some(incoming.accept().await?))
    }

    /// Stop accepting new connections.
    pub fn close(&self) {
        self.endpoint.close(0u32.into(), b"shutdown");
    }
}

/// A certificate verifier that accepts any server certificate.
/// Only for testing — never use in production.
///
/// Mirrors the verifier in `eggress-transport-tls` (`insecure-tls`, also
/// test-only). Neither crate depends on the other, so the two cannot share
/// an implementation; change them together.
#[cfg(feature = "insecure-quic")]
#[derive(Debug)]
struct InsecureVerifier;

#[cfg(feature = "insecure-quic")]
impl rustls::client::danger::ServerCertVerifier for InsecureVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        vec![
            rustls::SignatureScheme::ECDSA_NISTP256_SHA256,
            rustls::SignatureScheme::ED25519,
            rustls::SignatureScheme::RSA_PSS_SHA256,
        ]
    }
}

#[cfg(test)]
mod config_tests {
    use super::*;

    #[test]
    fn server_config_rejects_missing_certificate() {
        let config = QuicServerConfig {
            certificate_pem: Vec::new(),
            private_key_pem: Vec::new(),
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
            max_concurrent_streams: DEFAULT_MAX_STREAMS,
            alpn_protocols: Vec::new(),
        };
        assert!(matches!(
            config.server_config(),
            Err(QuicError::MissingCertificate)
        ));
    }

    #[test]
    fn server_config_rejects_invalid_pem() {
        let config = QuicServerConfig {
            certificate_pem: b"not-a-cert".to_vec(),
            private_key_pem: b"not-a-key".to_vec(),
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
            max_concurrent_streams: DEFAULT_MAX_STREAMS,
            alpn_protocols: Vec::new(),
        };
        assert!(matches!(config.server_config(), Err(QuicError::Tls(_))));
    }
}

#[cfg(all(test, feature = "insecure-quic"))]
mod tests {
    use super::*;
    use rcgen::{CertificateParams, KeyPair};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn cert() -> (String, String) {
        let params = CertificateParams::new(vec!["localhost".to_string()]).unwrap();
        let key = KeyPair::generate().unwrap();
        let certificate = params.self_signed(&key).unwrap();
        (certificate.pem(), key.serialize_pem())
    }

    #[cfg(feature = "pqc")]
    #[tokio::test]
    async fn strict_quic_accepts_only_hybrid_for_h3_alpn() {
        let (cert, key) = cert();
        let identity = CertificateDer::from_pem_slice(cert.as_bytes()).unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(identity).unwrap();
        let listener = QuicListener::bind_with_required_hybrid(
            "127.0.0.1:0".parse().unwrap(),
            QuicServerConfig {
                certificate_pem: cert.into_bytes(),
                private_key_pem: key.into_bytes(),
                idle_timeout: DEFAULT_IDLE_TIMEOUT,
                max_concurrent_streams: DEFAULT_MAX_STREAMS,
                alpn_protocols: vec![b"h3".to_vec()],
            },
        )
        .await
        .unwrap();
        let addr = listener.local_addr().unwrap();
        let listen = listener.clone();
        let server = tokio::spawn(async move {
            let incoming = listen.endpoint.accept().await.unwrap();
            let connection = incoming.await.unwrap();
            let hs = connection.handshake_data().unwrap();
            let hs = hs
                .downcast::<quinn::crypto::rustls::HandshakeData>()
                .unwrap();
            assert_eq!(hs.protocol.as_deref(), Some(b"h3".as_slice()));
            let classical = listen.endpoint.accept().await.unwrap();
            let rejected = classical
                .await
                .err()
                .expect("classical handshake must be rejected");
            match rejected {
                quinn::ConnectionError::TransportError(error) => {
                    let reason = error.reason.to_ascii_lowercase();
                    assert!(
                        reason.contains("nokxgroupsincommon")
                            || reason.contains("no key exchange groups")
                            || reason.contains("no kx groups"),
                        "server must refuse the unsupported key exchange: {error:?}"
                    );
                }
                other => panic!("expected TLS transport rejection, got {other:?}"),
            }
        });
        let client = QuicClient::connect(
            "127.0.0.1",
            addr.port(),
            QuicClientConfig {
                server_name: "localhost".into(),
                alpn_protocols: vec![b"h3".to_vec()],
                ..Default::default()
            }
            .with_required_hybrid_roots(roots.clone())
            .unwrap(),
        )
        .await
        .unwrap();
        let connection = tokio::time::timeout(Duration::from_secs(5), client.get_connection())
            .await
            .unwrap()
            .unwrap();
        let mut endpoint = Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();

        #[allow(deprecated)]
        let ring = rustls::crypto::ring::default_provider();
        let mut classical = rustls::ClientConfig::builder_with_provider(Arc::new(ring))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        classical.alpn_protocols = vec![b"h3".to_vec()];
        let cfg = QuinnTlsClientConfig::try_from(classical).unwrap();
        endpoint.set_default_client_config(ClientConfig::new(Arc::new(cfg)));
        let error = tokio::time::timeout(
            Duration::from_secs(5),
            endpoint.connect(addr, "localhost").unwrap(),
        )
        .await
        .expect("classical refusal must not time out");
        // The client may receive a peer CONNECTION_CLOSE carrying the TLS
        // alert or report a local transport failure. The server task above
        // independently proves the actual key-exchange negotiation reason.
        assert!(
            matches!(
                error,
                Err(quinn::ConnectionError::TransportError(_)
                    | quinn::ConnectionError::ConnectionClosed(_))
            ),
            "classical-only client must be refused promptly: {error:?}"
        );
        server.await.unwrap();
        connection.close("done");
        client.close();
    }

    #[tokio::test]
    async fn raw_streams_share_one_connection() {
        let (certificate, key) = cert();
        let listener = QuicListener::bind(
            "127.0.0.1:0".parse().unwrap(),
            QuicServerConfig {
                certificate_pem: certificate.into_bytes(),
                private_key_pem: key.into_bytes(),
                idle_timeout: DEFAULT_IDLE_TIMEOUT,
                max_concurrent_streams: DEFAULT_MAX_STREAMS,
                alpn_protocols: Vec::new(),
            },
        )
        .await
        .unwrap();
        let addr = listener.local_addr().unwrap();
        let cancel = CancellationToken::new();
        let server = listener.clone();
        let task_cancel = cancel.clone();
        let task = tokio::spawn(async move {
            server
                .run(task_cancel, |mut stream, _peer| async move {
                    let mut data = [0u8; 5];
                    stream.read_exact(&mut data).await.unwrap();
                    stream.write_all(&data).await.unwrap();
                })
                .await
                .unwrap();
        });
        let client = QuicClient::connect(
            "127.0.0.1",
            addr.port(),
            QuicClientConfig {
                insecure: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let mut a = client.open_stream().await.unwrap();
        let mut b = client.open_stream().await.unwrap();
        a.write_all(b"hello").await.unwrap();
        b.write_all(b"world").await.unwrap();
        let mut out = [0u8; 5];
        a.read_exact(&mut out).await.unwrap();
        assert_eq!(&out, b"hello");
        b.read_exact(&mut out).await.unwrap();
        assert_eq!(&out, b"world");
        client
            .get_connection()
            .await
            .unwrap()
            .close("test reconnect");
        let mut c = client.open_stream().await.unwrap();
        c.write_all(b"again").await.unwrap();
        c.read_exact(&mut out).await.unwrap();
        assert_eq!(&out, b"again");
        cancel.cancel();
        task.await.unwrap();
    }

    #[tokio::test]
    async fn quic_client_binds_only_resolved_address_family() {
        let v4 = QuicClient::connect(
            "127.0.0.1",
            443,
            QuicClientConfig {
                insecure: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(v4.endpoint_v4.is_some());
        assert!(v4.endpoint_v6.is_none());
        v4.close();

        if let Ok(v6) = QuicClient::connect(
            "::1",
            443,
            QuicClientConfig {
                insecure: true,
                ..Default::default()
            },
        )
        .await
        {
            assert!(v6.endpoint_v6.is_some());
            assert!(v6.endpoint_v4.is_none());
            v6.close();
        }
    }

    #[tokio::test]
    async fn ipv6_loopback_quic_round_trip() {
        let (certificate, key) = cert();
        let listener = match QuicListener::bind(
            "[::1]:0".parse().unwrap(),
            QuicServerConfig {
                certificate_pem: certificate.into_bytes(),
                private_key_pem: key.into_bytes(),
                idle_timeout: DEFAULT_IDLE_TIMEOUT,
                max_concurrent_streams: DEFAULT_MAX_STREAMS,
                alpn_protocols: Vec::new(),
            },
        )
        .await
        {
            Ok(listener) => listener,
            Err(error) => {
                eprintln!("skipping IPv6 QUIC test: cannot bind [::1]:0: {error}");
                return;
            }
        };
        let addr = listener.local_addr().unwrap();
        let cancel = CancellationToken::new();
        let server = listener.clone();
        let task_cancel = cancel.clone();
        let task = tokio::spawn(async move {
            server
                .run(task_cancel, |mut stream, _peer| async move {
                    let mut data = [0u8; 5];
                    stream.read_exact(&mut data).await.unwrap();
                    stream.write_all(&data).await.unwrap();
                })
                .await
                .unwrap();
        });
        let client = QuicClient::connect(
            "::1",
            addr.port(),
            QuicClientConfig {
                server_name: "localhost".into(),
                insecure: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(client.endpoint_v6.is_some());
        assert!(client.endpoint_v4.is_none());
        let mut stream = tokio::time::timeout(Duration::from_secs(5), client.open_stream())
            .await
            .expect("IPv6 QUIC connection must not hang")
            .unwrap();
        stream.write_all(b"hello").await.unwrap();
        let mut out = [0u8; 5];
        tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut out))
            .await
            .expect("IPv6 QUIC echo must not hang")
            .unwrap();
        assert_eq!(&out, b"hello");
        cancel.cancel();
        task.await.unwrap();
        client.close();
    }

    #[tokio::test]
    async fn quic_connection_failure_reports_all_resolved_candidates() {
        // Keep a plain UDP socket bound so no QUIC server can own this port
        // while the client dials it.
        let _probe = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = _probe.local_addr().unwrap().port();
        let expected: Vec<SocketAddr> = tokio::net::lookup_host(("localhost", port))
            .await
            .unwrap()
            .collect();
        assert!(!expected.is_empty());
        let client = QuicClient::connect(
            "localhost",
            port,
            QuicClientConfig {
                server_name: "localhost".into(),
                insecure: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let error = match client
            .connection_with_timeout(Duration::from_millis(100))
            .await
        {
            Err(error) => error,
            Ok(_) => panic!("no QUIC server is listening on port {port}"),
        };
        let message = error.to_string();
        assert!(
            message.contains("resolved address"),
            "missing aggregate context: {message}"
        );
        for addr in expected {
            assert!(
                message.contains(&addr.to_string()),
                "missing candidate {addr} in error: {message}"
            );
        }
        client.close();
    }

    #[tokio::test]
    async fn stalled_handshake_does_not_block_other_connections() {
        let (certificate, key) = cert();
        let listener = QuicListener::bind(
            "127.0.0.1:0".parse().unwrap(),
            QuicServerConfig {
                certificate_pem: certificate.into_bytes(),
                private_key_pem: key.into_bytes(),
                idle_timeout: DEFAULT_IDLE_TIMEOUT,
                max_concurrent_streams: DEFAULT_MAX_STREAMS,
                alpn_protocols: Vec::new(),
            },
        )
        .await
        .unwrap();
        let addr = listener.local_addr().unwrap();
        let cancel = CancellationToken::new();
        let server = listener.clone();
        let task_cancel = cancel.clone();
        let task = tokio::spawn(async move {
            server
                .run(task_cancel, |mut stream, _peer| async move {
                    let mut data = [0u8; 4];
                    if stream.read_exact(&mut data).await.is_ok() {
                        let _ = stream.write_all(&data).await;
                    }
                })
                .await
                .unwrap();
        });

        // UDP relay that forwards the stalled client's packets to the server
        // but withholds server replies until released, keeping that handshake
        // incomplete while the listener must keep accepting.
        let relay_socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let relay_addr = relay_socket.local_addr().unwrap();
        let release = std::sync::Arc::new(tokio::sync::Notify::new());
        let relay_release = release.clone();
        let relay = tokio::spawn(async move {
            let mut client_addr = None;
            let mut held: Vec<Vec<u8>> = Vec::new();
            let mut released = false;
            let mut buf = [0u8; 2048];
            loop {
                if released {
                    let Ok((len, from)) = relay_socket.recv_from(&mut buf).await else {
                        break;
                    };
                    let target = if from == addr {
                        client_addr
                    } else {
                        client_addr = Some(from);
                        Some(addr)
                    };
                    if let Some(target) = target {
                        let _ = relay_socket.send_to(&buf[..len], target).await;
                    }
                } else {
                    tokio::select! {
                        result = relay_socket.recv_from(&mut buf) => {
                            let Ok((len, from)) = result else { break };
                            if from == addr {
                                held.push(buf[..len].to_vec());
                            } else {
                                client_addr = Some(from);
                                let _ = relay_socket.send_to(&buf[..len], addr).await;
                            }
                        }
                        _ = relay_release.notified() => {
                            released = true;
                            if let Some(client) = client_addr {
                                for packet in held.drain(..) {
                                    let _ = relay_socket.send_to(&packet, client).await;
                                }
                            }
                        }
                    }
                }
            }
        });

        let stalled = tokio::spawn(async move {
            QuicClient::connect(
                "127.0.0.1",
                relay_addr.port(),
                QuicClientConfig {
                    insecure: true,
                    ..Default::default()
                },
            )
            .await
            .unwrap()
        });
        // Let the relay forward the stalled client's Initial so the server's
        // accept loop picks it up and awaits its handshake.
        tokio::time::sleep(Duration::from_millis(200)).await;

        let direct = tokio::time::timeout(Duration::from_secs(2), async {
            let client = QuicClient::connect(
                "127.0.0.1",
                addr.port(),
                QuicClientConfig {
                    insecure: true,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
            let mut stream = client.open_stream().await.unwrap();
            stream.write_all(b"ping").await.unwrap();
            let mut out = [0u8; 4];
            stream.read_exact(&mut out).await.unwrap();
            assert_eq!(&out, b"ping");
            client
        })
        .await
        .expect("direct connection must not wait for the stalled handshake");
        direct.close();

        release.notify_one();
        let stalled = tokio::time::timeout(Duration::from_secs(5), stalled)
            .await
            .expect("stalled client must finish once relay releases")
            .unwrap();
        stalled.close();
        relay.abort();
        cancel.cancel();
        task.await.unwrap();
    }
}

#[cfg(all(test, feature = "pqc"))]
mod pqc_tests {
    use super::*;

    #[test]
    fn required_hybrid_rejects_empty_root_store() {
        let error = QuicClientConfig::default()
            .with_required_hybrid_roots(rustls::RootCertStore::empty())
            .expect_err("empty root store must be rejected for required hybrid QUIC");
        assert!(matches!(error, QuicError::Tls(_)), "{error:?}");
        assert!(error.to_string().contains("trust anchor"), "{error}");
    }

    #[test]
    fn required_hybrid_accepts_non_empty_root_store() {
        let params = rcgen::CertificateParams::new(vec!["localhost".to_string()]).unwrap();
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = params.self_signed(&key).unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(cert.der().clone()).unwrap();
        let config = QuicClientConfig::default()
            .with_required_hybrid_roots(roots)
            .expect("non-empty roots must satisfy required hybrid QUIC");
        assert!(config.tls_override.is_some());
    }
}
