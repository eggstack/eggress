use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use base64::Engine;
use bytes::Bytes;
#[cfg(test)]
use h2::server::Connection;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
#[cfg(test)]
use tokio::net::TcpStream;
use tokio::sync::{Notify, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::error::HttpError;
use eggress_core::connector::{ConnectOptions, DirectConnector};
use eggress_core::{BoxStream, ConnectError, TargetAddr, TargetHost};

const H2_RELAY_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

/// Format the CONNECT `:authority` for an outbound H2 CONNECT request.
///
/// IPv6 literals must be bracketed in authority-form; `TargetAddr` already
/// knows the bracket form, while a default port on a domain/IPv4 target keeps
/// the historical port-less authority.
fn connect_authority(target: &TargetAddr) -> String {
    match &target.host {
        TargetHost::Ip(std::net::IpAddr::V6(_)) => target.to_string(),
        _ if target.port == 443 => target.host.to_string(),
        _ => format!("{}:{}", target.host, target.port),
    }
}

// ===== H2 Protocol Metrics (atomic counters for bridging into MetricsRegistry) =====

/// Atomic counters for H2 protocol-level metrics. The `MetricsRegistry`
/// bridges these into Prometheus via `set_h2_metrics()` / `render_prometheus()`.
pub struct H2ProtocolMetrics {
    pub connections_opened: AtomicU64,
    pub connections_closed: AtomicU64,
    pub streams_opened: AtomicU64,
    pub streams_closed: AtomicU64,
    pub goaway_received: AtomicU64,
    pub handshake_failures: AtomicU64,
    pub auth_failures: AtomicU64,
    pub flow_control_stalls: AtomicU64,
    pub pool_exhausted: AtomicU64,
    pub bytes_relayed: AtomicU64,
}

impl H2ProtocolMetrics {
    pub const fn new() -> Self {
        Self {
            connections_opened: AtomicU64::new(0),
            connections_closed: AtomicU64::new(0),
            streams_opened: AtomicU64::new(0),
            streams_closed: AtomicU64::new(0),
            goaway_received: AtomicU64::new(0),
            handshake_failures: AtomicU64::new(0),
            auth_failures: AtomicU64::new(0),
            flow_control_stalls: AtomicU64::new(0),
            pool_exhausted: AtomicU64::new(0),
            bytes_relayed: AtomicU64::new(0),
        }
    }
}

impl Default for H2ProtocolMetrics {
    fn default() -> Self {
        Self::new()
    }
}

/// Global H2 protocol metrics instance.
pub static H2_PROTOCOL_METRICS: LazyLock<Arc<H2ProtocolMetrics>> =
    LazyLock::new(|| Arc::new(H2ProtocolMetrics::new()));

#[derive(Debug, thiserror::Error)]
pub enum H2ConnectError {
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("H2 protocol error: {0}")]
    H2(String),
    #[error("HTTP error: {0}")]
    Http(#[from] HttpError),
    #[error("pool exhausted: no connections available and pool at capacity")]
    PoolExhausted,
    #[error("DNS rebinding detected: target resolved to reserved/private address {0}")]
    DnsRebinding(std::net::IpAddr),
}

impl From<h2::Error> for H2ConnectError {
    fn from(e: h2::Error) -> Self {
        H2ConnectError::H2(e.to_string())
    }
}

pub struct H2StreamWrite {
    send_stream: h2::SendStream<Bytes>,
    capacity: usize,
}

impl H2StreamWrite {
    pub fn new(send_stream: h2::SendStream<Bytes>) -> Self {
        Self {
            send_stream,
            capacity: 0,
        }
    }
}

impl tokio::io::AsyncWrite for H2StreamWrite {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<Result<usize, std::io::Error>> {
        if self.capacity == 0 {
            self.send_stream.reserve_capacity(buf.len());
            match self.send_stream.poll_capacity(cx) {
                Poll::Ready(Some(Ok(capacity))) => {
                    if capacity == 0 {
                        // h2 advertises zero capacity; `reserve_capacity`
                        // has registered us for a wake-up. Returning
                        // `Pending` prevents the AsyncWrite caller from
                        // busy-looping on `Ok(0)`.
                        H2_PROTOCOL_METRICS
                            .flow_control_stalls
                            .fetch_add(1, Ordering::Relaxed);
                        return Poll::Pending;
                    }
                    self.capacity = capacity;
                }
                Poll::Ready(Some(Err(e))) => {
                    return Poll::Ready(Err(std::io::Error::other(e)));
                }
                Poll::Ready(None) => {
                    return Poll::Ready(Err(std::io::Error::other("h2 stream closed")));
                }
                Poll::Pending => {
                    H2_PROTOCOL_METRICS
                        .flow_control_stalls
                        .fetch_add(1, Ordering::Relaxed);
                    return Poll::Pending;
                }
            }
        }

        let len = buf.len().min(self.capacity);
        self.send_stream
            .send_data(Bytes::copy_from_slice(&buf[..len]), false)
            .map_err(std::io::Error::other)?;
        debug_assert!(len <= self.capacity);
        self.capacity = self.capacity.saturating_sub(len);
        Poll::Ready(Ok(len))
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Result<(), std::io::Error>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
    ) -> Poll<Result<(), std::io::Error>> {
        self.send_stream
            .send_data(Bytes::new(), true)
            .map_err(std::io::Error::other)?;
        Poll::Ready(Ok(()))
    }
}

/// Relay one established H2 CONNECT stream to `target`.
///
/// This low-level helper applies the reserved/private target policy to both
/// DNS results and literal IP targets. Authentication and connection
/// admission remain the caller's responsibility.
pub async fn h2_connect_relay(
    recv_stream: h2::RecvStream,
    send_stream: h2::SendStream<Bytes>,
    target: TargetAddr,
) -> Result<(), H2ConnectError> {
    let tcp: BoxStream = DirectConnector
        .connect_with_options(
            &target,
            &ConnectOptions {
                enforce_dns_rebinding_check: true,
                enforce_literal_ip_check: true,
                ..ConnectOptions::default()
            },
        )
        .await
        .map_err(|error| match error {
            ConnectError::ReservedTarget(ip) => H2ConnectError::DnsRebinding(ip),
            ConnectError::Io(error) => H2ConnectError::Io(error),
            error => H2ConnectError::H2(error.to_string()),
        })?;
    relay_connected_h2_stream(recv_stream, send_stream, tcp).await
}

/// Relay an established target stream over an accepted H2 CONNECT stream.
async fn relay_connected_h2_stream(
    mut recv_stream: h2::RecvStream,
    send_stream: h2::SendStream<Bytes>,
    tcp: BoxStream,
) -> Result<(), H2ConnectError> {
    let (mut tcp_read, mut tcp_write) = tokio::io::split(tcp);
    let mut h2_write = H2StreamWrite::new(send_stream);

    let h2_to_tcp = async move {
        loop {
            match recv_stream.data().await {
                Some(Ok(data)) => {
                    let len = data.len();
                    tcp_write.write_all(&data).await?;
                    H2_PROTOCOL_METRICS
                        .bytes_relayed
                        .fetch_add(len as u64, Ordering::Relaxed);
                }
                Some(Err(e)) => {
                    return Err(std::io::Error::other(e));
                }
                None => {
                    // Propagate the client's half-close as a TCP FIN so targets
                    // that wait for EOF before replying can finish while the
                    // response direction keeps draining.
                    tcp_write.shutdown().await?;
                    break;
                }
            }
        }
        Ok::<(), std::io::Error>(())
    };

    let tcp_to_h2 = async {
        let mut buf = Box::new([0u8; 65536]);
        loop {
            let n = tcp_read.read(&mut buf[..]).await?;
            if n == 0 {
                h2_write.shutdown().await?;
                break;
            }
            h2_write.write_all(&buf[..n]).await?;
            H2_PROTOCOL_METRICS
                .bytes_relayed
                .fetch_add(n as u64, Ordering::Relaxed);
        }
        Ok::<(), std::io::Error>(())
    };

    let h2_task = tokio::spawn(h2_to_tcp);
    let tcp_result = tcp_to_h2.await;
    let mut h2_task = h2_task;
    let h2_result = match tokio::time::timeout(H2_RELAY_DRAIN_TIMEOUT, &mut h2_task).await {
        Ok(result) => {
            result.map_err(|error| H2ConnectError::H2(format!("H2 relay task failed: {error}")))?
        }
        Err(_) => {
            tracing::warn!(
                "H2 relay drain timed out after target close; aborting h2->tcp direction"
            );
            h2_task.abort();
            let _ = h2_task.await;
            // Treat drain timeout as graceful close with partial bytes already accounted
            // in H2_PROTOCOL_METRICS; do not return a hard error so callers can
            // still observe bytes relayed.
            tcp_result?;
            return Ok(());
        }
    };

    h2_result?;
    tcp_result?;
    Ok(())
}

/// Test-only accept loop for a plain H2 CONNECT proxy.
///
/// Deliberately not part of the public API: it performs no authentication and
/// applies no outbound screening, so exposing it would hand embedders an
/// unauthenticated open-proxy relay. Production listeners must use
/// `eggress-server`'s `serve_h2_connection`, which authenticates and routes
/// through the policy-enforcing executor.
#[cfg(test)]
pub(crate) async fn handle_h2_connect(
    mut connection: Connection<TcpStream, Bytes>,
) -> Result<(), H2ConnectError> {
    loop {
        match connection.accept().await {
            Some(Ok((request, mut send_response))) => {
                if *request.method() == http::Method::CONNECT {
                    let authority = request
                        .uri()
                        .authority()
                        .ok_or_else(|| H2ConnectError::H2("missing authority".into()))?;

                    let target_str = match authority.port_u16() {
                        Some(port) => format!("{}:{}", authority.host(), port),
                        None => format!("{}:443", authority.host()),
                    };

                    let target: TargetAddr = target_str
                        .parse()
                        .map_err(|e: String| H2ConnectError::H2(e))?;

                    let response = http::Response::builder()
                        .status(200)
                        .body(())
                        .expect("static response builds");

                    let send_stream = send_response.send_response(response, false)?;
                    let recv_stream = request.into_body();

                    tokio::spawn(async move {
                        if let Err(e) = h2_connect_relay(recv_stream, send_stream, target).await {
                            tracing::warn!("h2 connect relay error: {}", e);
                        }
                    });
                } else {
                    send_response.send_reset(h2::Reason::PROTOCOL_ERROR);
                }
            }
            Some(Err(e)) => {
                return Err(H2ConnectError::H2(e.to_string()));
            }
            None => break,
        }
    }
    Ok(())
}

pub struct H2StreamRead {
    recv: h2::RecvStream,
    buffer: Bytes,
}

impl H2StreamRead {
    pub fn new(recv: h2::RecvStream) -> Self {
        Self {
            recv,
            buffer: Bytes::new(),
        }
    }
}

impl tokio::io::AsyncRead for H2StreamRead {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();

        if !this.buffer.is_empty() {
            let len = this.buffer.len().min(buf.remaining());
            buf.put_slice(&this.buffer.split_to(len));
            this.recv
                .flow_control()
                .release_capacity(len)
                .map_err(std::io::Error::other)?;
            return Poll::Ready(Ok(()));
        }

        let poll = {
            let mut data_fut = Box::pin(this.recv.data());
            data_fut.as_mut().poll(cx)
        };
        match poll {
            Poll::Ready(Some(Ok(data))) => {
                let len = data.len().min(buf.remaining());
                buf.put_slice(&data[..len]);
                if len < data.len() {
                    this.buffer = data.slice(len..);
                }
                this.recv
                    .flow_control()
                    .release_capacity(len)
                    .map_err(std::io::Error::other)?;
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Some(Err(e))) => Poll::Ready(Err(std::io::Error::other(e))),
            Poll::Ready(None) => Poll::Ready(Ok(())),
            Poll::Pending => Poll::Pending,
        }
    }
}

/// Perform an H2 CONNECT handshake as a client.
///
/// Establishes an HTTP/2 connection over the given stream, sends a CONNECT
/// request for the specified target authority, and returns the bidirectional
/// stream pair plus a connection task handle.
///
/// The caller must keep the `JoinHandle` alive (or `.abort()` it) for the
/// duration of the relay — dropping it will close the H2 connection.
pub async fn h2_connect_client<S>(
    stream: S,
    target: &TargetAddr,
    auth: Option<(&str, &str)>,
) -> Result<
    (
        h2::SendStream<Bytes>,
        h2::RecvStream,
        tokio::task::JoinHandle<Result<(), h2::Error>>,
    ),
    H2ConnectError,
>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (mut send_request, conn) = h2::client::handshake(stream).await?;

    let conn_handle = tokio::spawn(async move {
        if let Err(e) = conn.await {
            tracing::debug!(%e, "H2 connection driver terminated with error");
            return Err(e);
        }
        Ok(())
    });

    let authority = connect_authority(target);

    let mut builder = http::Request::builder()
        .method(http::Method::CONNECT)
        .uri(&authority)
        .header(http::header::HOST, &authority);

    if let Some((user, pass)) = auth {
        let credentials = format!("{user}:{pass}");
        let encoded = base64::engine::general_purpose::STANDARD.encode(credentials);
        builder = builder.header(
            http::header::PROXY_AUTHORIZATION,
            format!("Basic {encoded}"),
        );
    }

    let request = builder
        .body(())
        .map_err(|e| H2ConnectError::H2(e.to_string()))?;

    let (response_future, send_stream) = send_request.send_request(request, false)?;

    let response = response_future.await?;
    if response.status() != http::StatusCode::OK {
        return Err(H2ConnectError::H2(format!(
            "CONNECT rejected with status {}",
            response.status()
        )));
    }

    let recv_stream = response.into_body();
    Ok((send_stream, recv_stream, conn_handle))
}

// ===== H2 Connection Pool =====

/// Protocol-visible part of an H2 upstream pool identity.
///
/// This key deliberately keeps its public shape and does not include TLS
/// trust/client policy or local socket binding. Callers must scope the owning
/// `H2PoolRegistry` to those connection policies. Hop index is not a route
/// prefix identity, so nested chain handlers must not pool through this key.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct H2PoolKey {
    pub endpoint_host: String,
    pub endpoint_port: u16,
    pub use_tls: bool,
    pub server_name: Option<String>,
    /// SHA-256 digest of the credentials. Pool isolation must not rest on a
    /// 64-bit non-keyed hash: attacker-chosen `(user, password)` pairs could
    /// otherwise collide and cross-reuse a pooled connection authenticated
    /// as another identity.
    pub auth_hash: Option<[u8; 32]>,
    pub hop_index: usize,
}

impl H2PoolKey {
    pub fn new(
        host: &str,
        port: u16,
        use_tls: bool,
        server_name: Option<&str>,
        auth: Option<(&str, &str)>,
    ) -> Self {
        Self::with_hop_index(host, port, use_tls, server_name, auth, 0)
    }

    /// Create a pool key with an explicit hop index.
    pub fn with_hop_index(
        host: &str,
        port: u16,
        use_tls: bool,
        server_name: Option<&str>,
        auth: Option<(&str, &str)>,
        hop_index: usize,
    ) -> Self {
        let auth_hash = auth.map(|(u, p)| {
            use sha2::{Digest, Sha256};
            let mut hasher = Sha256::new();
            hasher.update(u.as_bytes());
            hasher.update([0]);
            hasher.update(p.as_bytes());
            hasher.finalize().into()
        });
        Self {
            endpoint_host: host.to_string(),
            endpoint_port: port,
            use_tls,
            server_name: server_name.map(std::string::ToString::to_string),
            auth_hash,
            hop_index,
        }
    }
}

/// Metadata for a pooled H2 connection.
pub struct H2ConnectionEntry {
    // `send_request` is synchronous and the guard is dropped before awaiting
    // the response, so this lock never blocks a Tokio worker on I/O.
    sender: Arc<Mutex<h2::client::SendRequest<Bytes>>>,
    conn_handle: tokio::task::JoinHandle<Result<(), h2::Error>>,
    last_used: AtomicU64,
    active_streams: AtomicU64,
    retired: AtomicBool,
    notify: Notify,
}

impl H2ConnectionEntry {
    fn try_acquire(&self, max_concurrent_streams: u32) -> bool {
        if self.retired.load(Ordering::Acquire) {
            return false;
        }
        let mut active = self.active_streams.load(Ordering::Acquire);
        loop {
            if active >= max_concurrent_streams as u64 {
                return false;
            }
            match self.active_streams.compare_exchange_weak(
                active,
                active + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    if self.retired.load(Ordering::Acquire) {
                        self.active_streams.fetch_sub(1, Ordering::Release);
                        return false;
                    }
                    return true;
                }
                Err(next) => active = next,
            }
        }
    }

    fn mark_retired(&self) {
        self.retired.store(true, Ordering::Release);
    }
}

impl Drop for H2ConnectionEntry {
    fn drop(&mut self) {
        H2_PROTOCOL_METRICS
            .connections_closed
            .fetch_add(1, Ordering::Relaxed);
        self.conn_handle.abort();
    }
}

/// Bounded H2 connection pool with idle timeout and GOAWAY-aware retirement.
pub struct H2ConnectionPool {
    // Pool bookkeeping is synchronous and each guard is released before any
    // async operation; do not hold these locks across an await.
    entries: Mutex<Vec<Arc<H2ConnectionEntry>>>,
    semaphore: Semaphore,
    pool_size: u32,
    idle_timeout: Duration,
    max_concurrent_streams: u32,
    created_at: Instant,
    reaper_running: AtomicBool,
    reaper_cancel: CancellationToken,
}

impl H2ConnectionPool {
    pub fn new(pool_size: u32, idle_timeout: Duration, max_concurrent_streams: u32) -> Arc<Self> {
        Arc::new(Self {
            entries: Mutex::new(Vec::new()),
            semaphore: Semaphore::new(pool_size as usize),
            pool_size,
            idle_timeout,
            max_concurrent_streams,
            created_at: Instant::now(),
            reaper_running: AtomicBool::new(false),
            reaper_cancel: CancellationToken::new(),
        })
    }

    fn now_ticks(&self) -> u64 {
        Instant::now()
            .duration_since(self.created_at)
            .as_nanos()
            .min(u64::MAX as u128) as u64
    }

    /// Try to acquire an existing idle connection from the pool.
    fn try_acquire_entry(&self) -> Option<Arc<H2ConnectionEntry>> {
        let now = self.now_ticks();
        let idle_timeout = self.idle_timeout.as_nanos().min(u64::MAX as u128) as u64;
        // Snapshot Arcs out of the pool first: try_acquire is atomic,
        // so there is no need to hold the pool mutex while probing entries.
        let entries: Vec<Arc<H2ConnectionEntry>> = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .cloned()
            .collect();
        for entry in &entries {
            if now.saturating_sub(entry.last_used.load(Ordering::Acquire)) < idle_timeout
                && entry.try_acquire(self.max_concurrent_streams)
            {
                entry.last_used.store(now, Ordering::Release);
                return Some(Arc::clone(entry));
            }
        }
        None
    }

    /// Create a new H2 connection and add it to the pool.
    async fn create_entry<S>(
        self: &Arc<Self>,
        stream: S,
    ) -> Result<Arc<H2ConnectionEntry>, H2ConnectError>
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let (send_request, conn) = h2::client::handshake(stream).await?;

        let conn_handle = tokio::spawn(async move {
            if let Err(e) = conn.await {
                tracing::debug!(%e, "H2 pooled connection driver terminated with error");
                return Err(e);
            }
            Ok(())
        });

        let sender = Arc::new(Mutex::new(send_request));
        let entry = Arc::new(H2ConnectionEntry {
            sender: Arc::clone(&sender),
            conn_handle,
            last_used: AtomicU64::new(self.now_ticks()),
            active_streams: AtomicU64::new(1),
            retired: AtomicBool::new(false),
            notify: Notify::new(),
        });

        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(Arc::clone(&entry));
        H2_PROTOCOL_METRICS
            .connections_opened
            .fetch_add(1, Ordering::Relaxed);
        self.maybe_start_reaper();
        Ok(entry)
    }

    fn maybe_start_reaper(self: &Arc<Self>) {
        if self
            .reaper_running
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
            .is_err()
        {
            return;
        }
        let pool = Arc::downgrade(self);
        let cancel = self.reaper_cancel.clone();
        let interval = std::cmp::max(self.idle_timeout / 2, Duration::from_millis(1));
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = tokio::time::sleep(interval) => {
                        let Some(pool) = pool.upgrade() else { break };
                        pool.reap_idle_entries();
                    }
                }
            }
        });
    }

    fn reap_idle_entries(&self) {
        let now = self.now_ticks();
        let idle_timeout = self.idle_timeout.as_nanos().min(u64::MAX as u128) as u64;
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|entry| {
                if entry.retired.load(Ordering::Acquire) {
                    return false;
                }
                if now.saturating_sub(entry.last_used.load(Ordering::Acquire)) >= idle_timeout
                    && entry.active_streams.load(Ordering::Acquire) == 0
                {
                    entry.mark_retired();
                    return false;
                }
                true
            });
    }

    fn is_empty(&self) -> bool {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    }

    /// Release a connection back to the pool after a stream completes.
    pub fn release(&self, entry: &Arc<H2ConnectionEntry>) {
        entry.active_streams.fetch_sub(1, Ordering::AcqRel);
        entry.last_used.store(self.now_ticks(), Ordering::Release);
        entry.notify.notify_waiters();
    }

    /// Mark a connection as retired (e.g., on GOAWAY).
    pub fn retire(&self, entry: &Arc<H2ConnectionEntry>) {
        entry.mark_retired();
    }

    /// Get pool statistics.
    pub fn stats(&self) -> H2PoolStats {
        let entries = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let active = entries
            .iter()
            .filter(|e| !e.retired.load(Ordering::Acquire))
            .count();
        let total_streams: u64 = entries
            .iter()
            .map(|e| e.active_streams.load(Ordering::Acquire))
            .sum();
        H2PoolStats {
            pool_size: self.pool_size,
            active_connections: active as u32,
            total_streams,
            idle_timeout_secs: self.idle_timeout.as_secs(),
        }
    }
}

impl Drop for H2ConnectionPool {
    fn drop(&mut self) {
        self.reaper_cancel.cancel();
    }
}

/// Pool statistics snapshot.
#[derive(Debug, Clone)]
pub struct H2PoolStats {
    pub pool_size: u32,
    pub active_connections: u32,
    pub total_streams: u64,
    pub idle_timeout_secs: u64,
}

/// H2 pool registry. The registry's owner defines the TLS/trust policy scope;
/// `H2PoolKey` identifies only the protocol-visible pool dimensions.
pub struct H2PoolRegistry {
    // Registry access only creates or looks up pools synchronously; no guard
    // may be held across an async operation.
    pools: std::sync::RwLock<HashMap<H2PoolKey, Arc<H2ConnectionPool>>>,
    default_pool_size: u32,
    default_idle_timeout: Duration,
    default_max_concurrent_streams: u32,
}

impl H2PoolRegistry {
    pub fn new() -> Self {
        Self {
            pools: std::sync::RwLock::new(HashMap::new()),
            default_pool_size: 4,
            default_idle_timeout: Duration::from_secs(60),
            default_max_concurrent_streams: 100,
        }
    }

    /// Get or create a pool for the given key.
    pub fn get_or_create(&self, key: &H2PoolKey) -> Arc<H2ConnectionPool> {
        let mut pools = self
            .pools
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if pools.len() >= 64 {
            pools.retain(|_, pool| Arc::strong_count(pool) > 1 || !pool.is_empty());
        }
        pools
            .entry(key.clone())
            .or_insert_with(|| {
                H2ConnectionPool::new(
                    self.default_pool_size,
                    self.default_idle_timeout,
                    self.default_max_concurrent_streams,
                )
            })
            .clone()
    }

    /// Remove idle pools that are no longer referenced by an active stream.
    ///
    /// Pruning acquires a write lock, so we skip the work when the registry
    /// is small. The threshold keeps contention bounded under H2 load.
    pub fn prune_idle_pools(&self) {
        let mut pools = self
            .pools
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if pools.len() < 64 {
            return;
        }
        pools.retain(|_, pool| Arc::strong_count(pool) > 1 || !pool.is_empty());
    }

    /// Drop all registry-owned pools, for example after a configuration reload.
    pub fn clear(&self) {
        self.pools
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }

    /// Configure default pool settings.
    pub fn with_defaults(
        pool_size: u32,
        idle_timeout: Duration,
        max_concurrent_streams: u32,
    ) -> Self {
        Self {
            pools: std::sync::RwLock::new(HashMap::new()),
            default_pool_size: pool_size,
            default_idle_timeout: idle_timeout,
            default_max_concurrent_streams: max_concurrent_streams,
        }
    }
}

impl Default for H2PoolRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// Global pool registry instance.
pub static H2_POOL_REGISTRY: LazyLock<H2PoolRegistry> = LazyLock::new(H2PoolRegistry::new);

/// A guard that releases an H2 connection back to the pool when dropped.
pub struct H2PoolGuard {
    entry: Arc<H2ConnectionEntry>,
    pool: Arc<H2ConnectionPool>,
}

impl Drop for H2PoolGuard {
    fn drop(&mut self) {
        H2_PROTOCOL_METRICS
            .streams_closed
            .fetch_add(1, Ordering::Relaxed);
        self.pool.release(&self.entry);
    }
}

impl H2PoolGuard {
    /// Mark this connection as retired (e.g., on GOAWAY).
    pub fn retire(&self) {
        H2_PROTOCOL_METRICS
            .goaway_received
            .fetch_add(1, Ordering::Relaxed);
        H2_PROTOCOL_METRICS
            .connections_closed
            .fetch_add(1, Ordering::Relaxed);
        self.pool.retire(&self.entry);
    }

    /// Get the sender for creating new streams on this connection.
    pub fn sender(&self) -> &Arc<Mutex<h2::client::SendRequest<Bytes>>> {
        &self.entry.sender
    }
}

/// Perform an H2 CONNECT handshake using a pooled connection.
///
/// Acquires a connection from the pool (or creates a new one), sends a CONNECT
/// request, and returns the bidirectional streams with a pool guard. When the
/// guard is dropped, the connection is released back to the pool.
pub async fn h2_connect_client_pooled<S>(
    stream: S,
    target: &TargetAddr,
    auth: Option<(&str, &str)>,
    pool_key: &H2PoolKey,
) -> Result<(h2::SendStream<Bytes>, h2::RecvStream, H2PoolGuard), H2ConnectError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    h2_connect_client_pooled_in_registry(&H2_POOL_REGISTRY, stream, target, auth, pool_key).await
}

/// Perform an H2 CONNECT handshake using a caller-owned pool registry.
///
/// The registry owner must have a lifetime and scope that represent the TLS
/// and trust policy used to establish its physical connections.
pub async fn h2_connect_client_pooled_in_registry<S>(
    registry: &H2PoolRegistry,
    stream: S,
    target: &TargetAddr,
    auth: Option<(&str, &str)>,
    pool_key: &H2PoolKey,
) -> Result<(h2::SendStream<Bytes>, h2::RecvStream, H2PoolGuard), H2ConnectError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    registry.prune_idle_pools();
    let pool = registry.get_or_create(pool_key);

    // Try to acquire an existing connection from the pool
    if let Some(result) = try_pooled_connection(&pool, target, auth).await {
        return result;
    }

    // Existing entries reserve stream capacity with `active_streams`; the
    // semaphore only limits newly created physical H2 connections.
    // No available connection — create a new one.
    let _permit = pool.semaphore.acquire().await.map_err(|_| {
        H2_PROTOCOL_METRICS
            .pool_exhausted
            .fetch_add(1, Ordering::Relaxed);
        H2ConnectError::PoolExhausted
    })?;

    let entry = pool.create_entry(stream).await?;

    let authority = connect_authority(target);

    let mut builder = http::Request::builder()
        .method(http::Method::CONNECT)
        .uri(&authority)
        .header(http::header::HOST, &authority);

    if let Some((user, pass)) = auth {
        let credentials = format!("{user}:{pass}");
        let encoded = base64::engine::general_purpose::STANDARD.encode(credentials);
        builder = builder.header(
            http::header::PROXY_AUTHORIZATION,
            format!("Basic {encoded}"),
        );
    }

    let request = builder
        .body(())
        .map_err(|e| H2ConnectError::H2(e.to_string()))?;

    let (response_future, send_stream) = {
        let mut sender = entry
            .sender
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        sender.send_request(request, false)?
    };

    let response = response_future.await?;
    if response.status() != http::StatusCode::OK {
        pool.retire(&entry);
        if response.status() == http::StatusCode::PROXY_AUTHENTICATION_REQUIRED {
            H2_PROTOCOL_METRICS
                .auth_failures
                .fetch_add(1, Ordering::Relaxed);
        }
        return Err(H2ConnectError::H2(format!(
            "CONNECT rejected with status {}",
            response.status()
        )));
    }

    let recv_stream = response.into_body();
    H2_PROTOCOL_METRICS
        .streams_opened
        .fetch_add(1, Ordering::Relaxed);
    let guard = H2PoolGuard {
        entry: Arc::clone(&entry),
        pool: Arc::clone(&pool),
    };
    Ok((send_stream, recv_stream, guard))
}

/// Try to open a CONNECT stream on an already-pooled connection without
/// creating a new pool or physical connection.
///
/// Returns `Ok(None)` when the registry has no pool for `pool_key` or when no
/// existing connection can accept a new stream. Pool and protocol errors from
/// an acquired connection are returned unchanged.
pub async fn h2_connect_client_pooled_reuse_in_registry(
    registry: &H2PoolRegistry,
    target: &TargetAddr,
    auth: Option<(&str, &str)>,
    pool_key: &H2PoolKey,
) -> Result<Option<(h2::SendStream<Bytes>, h2::RecvStream, H2PoolGuard)>, H2ConnectError> {
    let Some(pool) = ({
        let pools = registry
            .pools
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        pools.get(pool_key).cloned()
    }) else {
        return Ok(None);
    };
    match try_pooled_connection(&pool, target, auth).await {
        Some(result) => result.map(Some),
        None => Ok(None),
    }
}

/// Try to send a CONNECT request on an existing pooled connection.
/// Returns `Some(result)` if a connection was found, `None` if no connection available.
async fn try_pooled_connection(
    pool: &Arc<H2ConnectionPool>,
    target: &TargetAddr,
    auth: Option<(&str, &str)>,
) -> Option<Result<(h2::SendStream<Bytes>, h2::RecvStream, H2PoolGuard), H2ConnectError>> {
    let entry = pool.try_acquire_entry()?;

    let authority = connect_authority(target);

    let mut builder = http::Request::builder()
        .method(http::Method::CONNECT)
        .uri(&authority)
        .header(http::header::HOST, &authority);

    if let Some((user, pass)) = auth {
        let credentials = format!("{user}:{pass}");
        let encoded = base64::engine::general_purpose::STANDARD.encode(credentials);
        builder = builder.header(
            http::header::PROXY_AUTHORIZATION,
            format!("Basic {encoded}"),
        );
    }

    let request = match builder.body(()) {
        Ok(r) => r,
        Err(e) => return Some(Err(H2ConnectError::H2(e.to_string()))),
    };

    let result = {
        let mut sender = entry
            .sender
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        sender.send_request(request, false)
    };

    match result {
        Ok((response_future, send_stream)) => {
            let response = match response_future.await {
                Ok(r) => r,
                Err(e) => {
                    // Balance the try_acquire bump before retiring so the entry
                    // can be reaped cleanly and other capacity is freed.
                    entry.active_streams.fetch_sub(1, Ordering::AcqRel);
                    pool.retire(&entry);
                    return Some(Err(e.into()));
                }
            };
            if response.status() != http::StatusCode::OK {
                entry.active_streams.fetch_sub(1, Ordering::AcqRel);
                pool.retire(&entry);
                if response.status() == http::StatusCode::PROXY_AUTHENTICATION_REQUIRED {
                    H2_PROTOCOL_METRICS
                        .auth_failures
                        .fetch_add(1, Ordering::Relaxed);
                }
                return Some(Err(H2ConnectError::H2(format!(
                    "CONNECT rejected with status {}",
                    response.status()
                ))));
            }
            H2_PROTOCOL_METRICS
                .streams_opened
                .fetch_add(1, Ordering::Relaxed);
            let recv_stream = response.into_body();
            let guard = H2PoolGuard {
                entry: Arc::clone(&entry),
                pool: Arc::clone(pool),
            };
            Some(Ok((send_stream, recv_stream, guard)))
        }
        Err(_) => {
            // GOAWAY or connection error — retire this entry, fall through to new connection
            entry.active_streams.fetch_sub(1, Ordering::AcqRel);
            pool.retire(&entry);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_h2_connect_error_display() {
        let err = H2ConnectError::Io(std::io::Error::new(
            std::io::ErrorKind::ConnectionRefused,
            "test",
        ));
        assert!(err.to_string().contains("IO error"));
    }

    #[test]
    fn test_h2_connect_error_from_h2() {
        let err = H2ConnectError::H2("test error".into());
        assert_eq!(err.to_string(), "H2 protocol error: test error");
    }

    #[test]
    fn test_h2_connect_error_display_variants() {
        let err = H2ConnectError::Io(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "broken",
        ));
        assert!(err.to_string().contains("broken"));

        let err = H2ConnectError::H2("stream reset".into());
        assert!(err.to_string().contains("stream reset"));
    }

    #[test]
    fn test_h2_connect_error_from_std_io() {
        let io_err = std::io::Error::other("test io");
        let err: H2ConnectError = io_err.into();
        assert!(matches!(err, H2ConnectError::Io(_)));
    }

    #[test]
    fn test_h2_connect_error_pool_exhausted() {
        let err = H2ConnectError::PoolExhausted;
        assert!(err.to_string().contains("pool exhausted"));
    }

    #[test]
    fn test_pool_key_equality() {
        let k1 = H2PoolKey::new("127.0.0.1", 8080, false, None, None);
        let k2 = H2PoolKey::new("127.0.0.1", 8080, false, None, None);
        assert_eq!(k1, k2);

        let k3 = H2PoolKey::new("127.0.0.1", 8080, true, None, None);
        assert_ne!(k1, k3);

        let k4 = H2PoolKey::new("127.0.0.1", 8080, false, Some("sni.example.com"), None);
        assert_ne!(k1, k4);
    }

    #[test]
    fn test_pool_key_auth_hash() {
        let k1 = H2PoolKey::new("h", 1, false, None, Some(("u", "p")));
        let k2 = H2PoolKey::new("h", 1, false, None, Some(("u", "p")));
        let k3 = H2PoolKey::new("h", 1, false, None, Some(("u", "q")));
        assert_eq!(k1, k2);
        assert_ne!(k1, k3);
    }

    #[test]
    fn test_pool_stats() {
        let pool = H2ConnectionPool::new(4, Duration::from_secs(60), 100);
        let stats = pool.stats();
        assert_eq!(stats.pool_size, 4);
        assert_eq!(stats.active_connections, 0);
        assert_eq!(stats.total_streams, 0);
    }

    #[test]
    fn test_pool_registry_get_or_create() {
        let registry = H2PoolRegistry::new();
        let key = H2PoolKey::new("127.0.0.1", 8080, false, None, None);
        let p1 = registry.get_or_create(&key);
        let p2 = registry.get_or_create(&key);
        assert!(Arc::ptr_eq(&p1, &p2));

        let key2 = H2PoolKey::new("127.0.0.1", 9090, false, None, None);
        let p3 = registry.get_or_create(&key2);
        assert!(!Arc::ptr_eq(&p1, &p3));
    }

    #[test]
    fn test_pool_registry_prunes_idle_and_clears() {
        let registry = H2PoolRegistry::new();
        let key = H2PoolKey::new("127.0.0.1", 8080, false, None, None);
        let pool = registry.get_or_create(&key);
        drop(pool);
        // Below the prune threshold (64) pruning is a no-op; clearing
        // always removes every entry.
        registry.prune_idle_pools();
        assert!(!registry.pools.read().unwrap().is_empty());
        registry.clear();
        assert!(registry.pools.read().unwrap().is_empty());

        let _pool = registry.get_or_create(&key);
        registry.clear();
        assert!(registry.pools.read().unwrap().is_empty());
    }

    #[test]
    fn test_pool_key_isolates_different_auth_credentials() {
        let k_user_a = H2PoolKey::new(
            "proxy.example.com",
            443,
            true,
            None,
            Some(("alice", "secret")),
        );
        let k_user_b = H2PoolKey::new(
            "proxy.example.com",
            443,
            true,
            None,
            Some(("bob", "secret")),
        );
        let k_no_auth = H2PoolKey::new("proxy.example.com", 443, true, None, None);

        assert_ne!(
            k_user_a, k_user_b,
            "different users must produce different pool keys"
        );
        assert_ne!(
            k_user_a, k_no_auth,
            "auth vs no-auth must produce different pool keys"
        );
        assert_ne!(k_user_b, k_no_auth);

        let registry = H2PoolRegistry::new();
        let p1 = registry.get_or_create(&k_user_a);
        let p2 = registry.get_or_create(&k_user_b);
        let p3 = registry.get_or_create(&k_no_auth);
        assert!(!Arc::ptr_eq(&p1, &p2));
        assert!(!Arc::ptr_eq(&p1, &p3));
        assert!(!Arc::ptr_eq(&p2, &p3));
    }

    #[test]
    fn test_pool_key_isolates_tls_vs_plaintext() {
        let k_tls = H2PoolKey::new(
            "proxy.example.com",
            443,
            true,
            Some("proxy.example.com"),
            None,
        );
        let k_plain = H2PoolKey::new(
            "proxy.example.com",
            443,
            false,
            Some("proxy.example.com"),
            None,
        );
        assert_ne!(
            k_tls, k_plain,
            "TLS vs plaintext must produce different pool keys"
        );
    }

    #[test]
    fn test_pool_key_isolates_server_name() {
        let k_sni_a = H2PoolKey::new("1.2.3.4", 443, true, Some("a.example.com"), None);
        let k_sni_b = H2PoolKey::new("1.2.3.4", 443, true, Some("b.example.com"), None);
        assert_ne!(
            k_sni_a, k_sni_b,
            "different SNI must produce different pool keys"
        );
    }

    #[tokio::test]
    async fn test_handle_h2_connect_accepts() {
        let server_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server_listener.local_addr().unwrap();

        let server_handle = tokio::spawn(async move {
            let (stream, _) = server_listener.accept().await.unwrap();
            let conn = h2::server::handshake(stream).await.unwrap();
            handle_h2_connect(conn).await.ok();
        });

        let client_stream = TcpStream::connect(server_addr).await.unwrap();
        let (mut send_request, conn) = h2::client::handshake(client_stream).await.unwrap();

        let conn_handle = tokio::spawn(async move {
            conn.await.ok();
        });

        let request = http::Request::builder()
            .method(http::Method::CONNECT)
            .uri("127.0.0.1:9999")
            .body(())
            .unwrap();

        let (response_future, _send_stream) = send_request.send_request(request, true).unwrap();

        let response = tokio::time::timeout(std::time::Duration::from_secs(3), response_future)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(response.status(), http::StatusCode::OK);

        drop(send_request);
        drop(_send_stream);
        conn_handle.abort();
        server_handle.abort();
    }

    #[tokio::test]
    async fn test_h2_connect_relay_rejects_reserved_literal_target() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();

        let server_handle = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut connection = h2::server::handshake(stream).await.unwrap();
            let (request, mut response) = connection.accept().await.unwrap().unwrap();
            let send_stream = response
                .send_response(
                    http::Response::builder().status(200).body(()).unwrap(),
                    false,
                )
                .unwrap();
            h2_connect_relay(
                request.into_body(),
                send_stream,
                "127.0.0.1:1".parse().unwrap(),
            )
            .await
        });

        let client_stream = TcpStream::connect(address).await.unwrap();
        let (mut send_request, connection) = h2::client::handshake(client_stream).await.unwrap();
        let connection_handle = tokio::spawn(async move { connection.await.ok() });
        let request = http::Request::builder()
            .method(http::Method::CONNECT)
            .uri("127.0.0.1:1")
            .body(())
            .unwrap();
        let (response, _send_stream) = send_request.send_request(request, true).unwrap();
        let _ = response.await;

        assert!(matches!(
            server_handle.await.unwrap(),
            Err(H2ConnectError::DnsRebinding(_))
        ));
        connection_handle.abort();
    }

    // NOTE: Connection reuse is tested at the integration level in
    // upstream_protocols.rs::h2_upstream_connection_reuse which exercises the
    // full stack through the ServiceSupervisor.
    //
    // RST_STREAM and GOAWAY fault injection tests are at the integration level
    // in upstream_protocols.rs::h2_upstream_rst_stream_recovery and
    // h2_upstream_goaway_recovery.

    async fn within<T>(stage: &'static str, future: impl std::future::Future<Output = T>) -> T {
        match tokio::time::timeout(std::time::Duration::from_secs(2), future).await {
            Ok(value) => value,
            Err(_) => panic!("timed out at stage: {stage}"),
        }
    }

    #[tokio::test]
    async fn relay_connected_propagates_h2_eof_to_target_and_drains_response() {
        let (target_stream, target_peer) = tokio::io::duplex(64 * 1024);
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);

        let server = tokio::spawn(async move {
            let mut connection = within("server h2 handshake", h2::server::handshake(server_io))
                .await
                .unwrap();
            let (request, mut response) = within("server accept", connection.accept())
                .await
                .unwrap()
                .unwrap();
            let send_stream = response
                .send_response(
                    http::Response::builder().status(200).body(()).unwrap(),
                    false,
                )
                .unwrap();
            let relay = tokio::spawn(relay_connected_h2_stream(
                request.into_body(),
                send_stream,
                Box::new(target_stream),
            ));
            // Keep polling the server connection so relay frames flush while
            // the client remains connected.
            while connection.accept().await.is_some() {}
            relay.await.unwrap().unwrap();
        });

        let (mut send_request, connection) =
            within("client h2 handshake", h2::client::handshake(client_io))
                .await
                .unwrap();
        let connection_handle = tokio::spawn(async move {
            let _ = connection.await;
        });
        let request = http::Request::builder()
            .method(http::Method::CONNECT)
            .uri("target.example:443")
            .body(())
            .unwrap();
        let (response_future, mut send_stream) = send_request.send_request(request, false).unwrap();
        let response = within("client response", response_future).await.unwrap();
        assert_eq!(response.status(), http::StatusCode::OK);
        let mut recv_stream = response.into_body();

        // Client -> target bytes are forwarded.
        send_stream
            .send_data(Bytes::from_static(b"request-body"), false)
            .unwrap();
        let mut target_peer = target_peer;
        let mut received = vec![0u8; b"request-body".len()];
        within("target request read", target_peer.read_exact(&mut received))
            .await
            .unwrap();
        assert_eq!(&received, b"request-body");

        // Target -> client bytes are forwarded.
        target_peer.write_all(b"partial-response").await.unwrap();
        let data = within("client partial response", recv_stream.data())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&data[..], b"partial-response");

        // Ending the H2 request side must deliver EOF to the target while the
        // relay still drains the response direction.
        send_stream.send_data(Bytes::new(), true).unwrap();
        let mut eof = [0u8; 1];
        let n = within("target EOF", target_peer.read(&mut eof))
            .await
            .unwrap();
        assert_eq!(n, 0);

        // Target can finish its response after observing the half-close.
        target_peer.write_all(b"tail").await.unwrap();
        target_peer.shutdown().await.unwrap();
        let mut tail = Vec::new();
        while let Some(chunk) = within("client tail", recv_stream.data()).await {
            tail.extend_from_slice(&chunk.unwrap());
        }
        assert_eq!(tail, b"tail");

        connection_handle.abort();
        within("server completion", server).await.unwrap();
    }

    #[test]
    fn connect_authority_brackets_ipv6_literals() {
        let v6: TargetAddr = "[::1]:8443".parse().unwrap();
        assert_eq!(connect_authority(&v6), "[::1]:8443");
        let v6_default: TargetAddr = "[::1]:443".parse().unwrap();
        assert_eq!(connect_authority(&v6_default), "[::1]:443");
        let domain: TargetAddr = "example.com:8443".parse().unwrap();
        assert_eq!(connect_authority(&domain), "example.com:8443");
        let domain_default: TargetAddr = "example.com:443".parse().unwrap();
        assert_eq!(connect_authority(&domain_default), "example.com");
        let v4: TargetAddr = "127.0.0.1:8080".parse().unwrap();
        assert_eq!(connect_authority(&v4), "127.0.0.1:8080");
    }
}
