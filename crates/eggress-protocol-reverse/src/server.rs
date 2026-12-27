use crate::metrics::ReverseMetrics;
use crate::{
    redact_auth, resolve_auth, server_auth_handshake_with_timeout, ControlState, ProtocolError,
};
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, warn};

const AUTH_FAILURE_DELAY: Duration = Duration::from_millis(100);

/// Configuration for a reverse proxy server (acceptor side).
///
/// The server accepts control connections from remote clients and dispatches
/// externally-accepted connections back through the control channel.
#[derive(Clone)]
pub struct ReverseServerConfig {
    /// Address to bind the control listener on.
    pub control_bind: SocketAddr,
    /// Address to bind the external listener on (for clients to connect to).
    pub external_bind: Option<SocketAddr>,
    /// Optional username for authentication.
    pub auth_username: Option<String>,
    /// Optional password for authentication.
    pub auth_password: Option<String>,
    /// Maximum concurrent control connections.
    pub max_control_connections: u32,
    /// Read timeout in milliseconds, applied to the auth handshake and to
    /// idle control connections. Zero disables both deadlines.
    pub read_timeout_ms: u64,
    /// Optional list of allowed external bind addresses. When `Some` and
    /// non-empty, the server rejects bind addresses not in the list.
    /// When `None` or empty, no allowlist enforcement is applied.
    pub allow_bind: Option<Vec<SocketAddr>>,
    /// Maximum number of external listeners per control client. Currently
    /// pproxy supports one external listener per control connection, so
    /// defaults to 1.
    pub max_listeners_per_client: u32,
    /// Maximum concurrent streams per external listener.
    pub max_streams_per_listener: u32,
    /// Maximum number of concurrent external clients queued while waiting
    /// for a control connection. Excess clients are dropped.
    pub max_pending_external: u32,
    /// Optional TLS for the control channel. When present, the TCP control
    /// stream is wrapped with Rustls before reverse framing/authentication.
    /// External listener traffic remains plaintext TCP.
    pub tls: Option<crate::tls::ReverseServerTlsConfig>,
}

impl Default for ReverseServerConfig {
    fn default() -> Self {
        Self {
            control_bind: std::net::SocketAddr::new(
                std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
                0,
            ),
            external_bind: None,
            auth_username: None,
            auth_password: None,
            max_control_connections: 256,
            read_timeout_ms: 300_000,
            allow_bind: None,
            max_listeners_per_client: 1,
            max_streams_per_listener: 1024,
            max_pending_external: 1024,
            tls: None,
        }
    }
}

impl std::fmt::Debug for ReverseServerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // auth_password and TLS key material are never printed.
        f.debug_struct("ReverseServerConfig")
            .field("control_bind", &self.control_bind)
            .field("external_bind", &self.external_bind)
            .field("auth_username", &self.auth_username)
            .field(
                "auth_password",
                &self.auth_password.as_deref().map(|_| "****"),
            )
            .field("max_control_connections", &self.max_control_connections)
            .field("read_timeout_ms", &self.read_timeout_ms)
            .field("allow_bind", &self.allow_bind)
            .field("max_listeners_per_client", &self.max_listeners_per_client)
            .field("max_streams_per_listener", &self.max_streams_per_listener)
            .field("max_pending_external", &self.max_pending_external)
            .field("tls", &self.tls)
            .finish()
    }
}

impl ReverseServerConfig {
    /// Returns true if the supplied external bind address is allowed by the
    /// configured `allow_bind` policy. When `allow_bind` is `None` or empty,
    /// all addresses are allowed.
    pub fn is_bind_allowed(&self, addr: SocketAddr) -> bool {
        match &self.allow_bind {
            None => true,
            Some(list) if list.is_empty() => true,
            Some(list) => list.iter().any(|allowed| same_bind(allowed, &addr)),
        }
    }

    /// Returns true if the address is loopback (127.0.0.0/8 or ::1).
    pub fn is_loopback(addr: SocketAddr) -> bool {
        match addr.ip() {
            IpAddr::V4(v4) => v4.is_loopback(),
            IpAddr::V6(v6) => v6.is_loopback(),
        }
    }

    /// Validate this configuration. Returns an error if the configuration is
    /// unsafe (e.g. external bind on a non-loopback address without
    /// authentication and without an explicit `allow_bind` allowlist).
    ///
    /// This is a defense-in-depth check: it catches misconfigurations that
    /// would otherwise expose the reverse proxy to unauthenticated network
    /// clients. TLS material is validated here as well so impossible
    /// combinations fail before any socket is bound.
    pub fn validate(&self) -> Result<(), ProtocolError> {
        let has_auth =
            resolve_auth(self.auth_username.as_deref(), self.auth_password.as_deref())?.is_some();
        if let Some(external) = self.external_bind {
            // Non-loopback external bind requires BOTH authentication
            // credentials AND a non-empty `allow_bind` allowlist. This
            // prevents accidentally exposing the reverse proxy to the
            // local network without operator intent.
            if !Self::is_loopback(external) {
                let has_allowlist = matches!(&self.allow_bind, Some(list) if !list.is_empty());
                if !has_auth {
                    return Err(ProtocolError::ConfigInvalid(format!(
                        "reverse server external_bind={external} is non-loopback but no \
                         authentication is configured; set auth_username/auth_password or \
                         bind to loopback"
                    )));
                }
                if !has_allowlist {
                    return Err(ProtocolError::ConfigInvalid(format!(
                        "reverse server external_bind={external} is non-loopback but \
                         allow_bind is empty; configure an explicit allowlist"
                    )));
                }
            }
        }
        if let Some(ref tls) = self.tls {
            tls.validate()?;
        }
        Ok(())
    }
}

fn same_bind(a: &SocketAddr, b: &SocketAddr) -> bool {
    a.port() == b.port()
        && match (a.ip(), b.ip()) {
            (IpAddr::V4(a4), IpAddr::V4(b4)) => a4 == b4,
            (IpAddr::V6(a6), IpAddr::V6(b6)) => a6 == b6,
            _ => false,
        }
}

/// Active state of the reverse server, exposed for tests and admin hooks.
#[derive(Debug, Default)]
pub struct ReverseServerState {
    /// Number of currently-active (accepted, awaiting use) control connections.
    pub active_control: AtomicU32,
    /// Number of currently-active external streams being relayed.
    pub active_streams: AtomicU32,
    /// Number of external clients waiting for a control connection.
    pub pending_external: AtomicU32,
    /// Number of listeners denied because of allow_bind.
    pub denied_bind: AtomicU32,
    /// Number of streams dropped because max_streams_per_listener was reached.
    pub dropped_stream_limit: AtomicU32,
    /// Number of external clients dropped because max_pending_external was reached.
    pub dropped_pending_limit: AtomicU32,
}

impl ReverseServerState {
    /// Snapshot of the counters for admin/log display.
    pub fn snapshot(&self) -> ReverseServerStateSnapshot {
        ReverseServerStateSnapshot {
            active_control: self.active_control.load(Ordering::Relaxed),
            active_streams: self.active_streams.load(Ordering::Relaxed),
            pending_external: self.pending_external.load(Ordering::Relaxed),
            denied_bind: self.denied_bind.load(Ordering::Relaxed),
            dropped_stream_limit: self.dropped_stream_limit.load(Ordering::Relaxed),
            dropped_pending_limit: self.dropped_pending_limit.load(Ordering::Relaxed),
        }
    }
}

/// Plain-data snapshot of [`ReverseServerState`].
#[derive(Debug, Clone, serde::Serialize)]
pub struct ReverseServerStateSnapshot {
    pub active_control: u32,
    pub active_streams: u32,
    pub pending_external: u32,
    pub denied_bind: u32,
    pub dropped_stream_limit: u32,
    pub dropped_pending_limit: u32,
}

/// The reverse proxy server (acceptor side).
///
/// Accepts control connections from reverse clients and external clients,
/// relaying traffic between them. Each control connection carries exactly
/// one proxy session (matching pproxy's backward model).
pub struct ReverseServer {
    config: ReverseServerConfig,
    cancel: CancellationToken,
    metrics: Option<Arc<ReverseMetrics>>,
    state: Arc<ReverseServerState>,
}

impl ReverseServer {
    pub fn new(config: ReverseServerConfig) -> Self {
        Self {
            config,
            cancel: CancellationToken::new(),
            metrics: None,
            state: Arc::new(ReverseServerState::default()),
        }
    }

    /// Attach metrics to this server instance.
    pub fn set_metrics(&mut self, metrics: Arc<ReverseMetrics>) {
        self.metrics = Some(metrics);
    }

    /// Get a handle to the active server state.
    pub fn state_handle(&self) -> Arc<ReverseServerState> {
        self.state.clone()
    }

    /// Get a cancel token for external shutdown.
    pub fn cancel_token(&self) -> CancellationToken {
        self.cancel.clone()
    }

    /// Validate the configured bind address against `allow_bind` before
    /// binding. Returns the resolved listener or an error.
    async fn bind_external_listener(
        config: &ReverseServerConfig,
        state: &ReverseServerState,
    ) -> Result<Option<TcpListener>, ProtocolError> {
        let Some(external_bind) = config.external_bind else {
            return Ok(None);
        };
        if !config.is_bind_allowed(external_bind) {
            state.denied_bind.fetch_add(1, Ordering::Relaxed);
            return Err(ProtocolError::BindDenied(external_bind));
        }
        let listener = TcpListener::bind(external_bind).await?;
        let addr = listener.local_addr()?;
        info!(addr = %addr, "reverse server listening for external clients");
        Ok(Some(listener))
    }

    /// Start the reverse server.
    pub async fn run(self) -> Result<(), ProtocolError> {
        // Defense-in-depth validation: catch unsafe configurations (e.g.
        // non-loopback external_bind without auth or allow_bind allowlist)
        // before binding any sockets.
        self.config.validate()?;

        if resolve_auth(
            self.config.auth_username.as_deref(),
            self.config.auth_password.as_deref(),
        )?
        .is_none()
        {
            warn!(
                control_bind = %self.config.control_bind,
                "reverse server control channel has no authentication configured"
            );
        }

        // Enforce the allow_bind policy up-front so misconfiguration is loud.
        if let Some(external_bind) = self.config.external_bind {
            if !self.config.is_bind_allowed(external_bind) {
                self.state.denied_bind.fetch_add(1, Ordering::Relaxed);
                return Err(ProtocolError::BindDenied(external_bind));
            }
        }

        let control_listener = TcpListener::bind(&self.config.control_bind).await?;
        let control_addr = control_listener.local_addr()?;
        info!(addr = %control_addr, "reverse server listening for control connections");

        let external_listener = Self::bind_external_listener(&self.config, &self.state).await?;

        let config = Arc::new(self.config);
        let cancel = self.cancel.clone();
        let state = self.state.clone();
        let metrics = self.metrics.clone();

        // Build TLS server config once when configured; reconnects and
        // per-connection handshakes reuse the immutable Arc.
        let tls_server_config: Option<Arc<rustls::ServerConfig>> = match config.tls.as_ref() {
            Some(tls) => Some(tls.build_server_config().map_err(|e| {
                // Validation already ran in `validate`, but build can still
                // fail on malformed PEM that validation deferred.
                crate::ProtocolError::Tls(format!("reverse server TLS build failed: {e}"))
            })?),
            None => None,
        };

        // Channel for available control connections
        let (control_tx, control_rx) = mpsc::channel::<ControlStream>(256);

        // Spawn control connection acceptor
        let config_clone = config.clone();
        let cancel_clone = cancel.clone();
        let control_tx_clone = control_tx.clone();
        let metrics_clone = metrics.clone();
        let state_clone = state.clone();
        let tls_clone = tls_server_config.clone();
        let control_task = tokio::spawn(async move {
            Self::accept_control_connections(
                control_listener,
                config_clone,
                cancel_clone,
                control_tx_clone,
                metrics_clone,
                state_clone,
                tls_clone,
            )
            .await;
        });

        // Spawn external client acceptor
        let external_task = if let Some(external_listener) = external_listener {
            let config_clone = config.clone();
            let cancel_clone = cancel.clone();
            let metrics_clone = metrics.clone();
            let state_clone = state.clone();
            Some(tokio::spawn(async move {
                Self::accept_external_clients(
                    external_listener,
                    config_clone,
                    cancel_clone,
                    control_rx,
                    metrics_clone,
                    state_clone,
                )
                .await;
            }))
        } else {
            // No external listener: drain the control channel so the
            // counter accurately reflects connections that have not yet
            // been paired with an external client. Each received stream
            // is closed and the active_control counter is decremented.
            let state_clone = state.clone();
            let metrics_clone = metrics.clone();
            let cancel_clone = cancel.clone();
            Some(tokio::spawn(async move {
                let mut control_rx = control_rx;
                loop {
                    tokio::select! {
                        Some(ctrl) = control_rx.recv() => {
                            debug!(
                                control_peer = %ctrl.peer_addr,
                                "dropping control connection: no external listener"
                            );
                            drop(ctrl.stream);
                            state_clone.active_control.fetch_sub(1, Ordering::Relaxed);
                            if let Some(m) = metrics_clone.as_deref() {
                                m.record_control_closed();
                            }
                        }
                        _ = cancel_clone.cancelled() => break,
                    }
                }
            }))
        };

        // Wait for shutdown
        cancel.cancelled().await;
        let drain_start = Instant::now();
        info!("reverse server shutting down, draining active streams");

        // Stop the accept loops before returning. The external accept loop
        // also aborts and joins every in-flight relay task it owns.
        let _ = control_task.await;
        if let Some(task) = external_task {
            let _ = task.await;
        }
        let drain_ms = drain_start.elapsed().as_millis() as u64;
        if let Some(ref m) = metrics {
            m.record_drain(drain_ms);
        }
        info!(drain_ms, "reverse server drain complete");
        Ok(())
    }

    /// Accept control connections, authenticate, and add to available pool.
    async fn accept_control_connections(
        listener: TcpListener,
        config: Arc<ReverseServerConfig>,
        cancel: CancellationToken,
        control_tx: mpsc::Sender<ControlStream>,
        metrics: Option<Arc<ReverseMetrics>>,
        state: Arc<ReverseServerState>,
        tls_config: Option<Arc<rustls::ServerConfig>>,
    ) {
        loop {
            tokio::select! {
                result = listener.accept() => {
                    match result {
                        Ok((stream, peer_addr)) => {
                            // Enforce the per-server control connection cap.
                            // Atomically increment then check to avoid TOCTOU race.
                            let prev = state.active_control.fetch_add(1, Ordering::AcqRel);
                            if prev >= config.max_control_connections {
                                state.active_control.fetch_sub(1, Ordering::Relaxed);
                                warn!(
                                    peer = %peer_addr,
                                    max = config.max_control_connections,
                                    "rejecting control connection: max reached"
                                );
                                if let Some(ref m) = metrics {
                                    m.record_control_rejected(peer_addr, "max_control_connections");
                                }
                                drop(stream);
                                continue;
                            }

                            let config = config.clone();
                            let control_tx = control_tx.clone();
                            let metrics = metrics.clone();
                            let state = state.clone();
                            let tls_config = tls_config.clone();
                            let cancel = cancel.clone();
                            tokio::spawn(async move {
                                if let Err(e) = Self::handle_control_connection(
                                    stream,
                                    peer_addr,
                                    config,
                                    control_tx,
                                    metrics.as_deref(),
                                    state.clone(),
                                    tls_config,
                                    cancel,
                                ).await {
                                    state.active_control.fetch_sub(1, Ordering::Relaxed);
                                    debug!(peer = %peer_addr, error = %e, "control connection handler error");
                                }
                            });
                        }
                        Err(e) => {
                            error!(error = %e, "failed to accept control connection");
                            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                        }
                    }
                }
                _ = cancel.cancelled() => {
                    break;
                }
            }
        }
    }

    /// Handle a single control connection: TLS (if configured), authenticate,
    /// and add to pool. TLS wraps the TCP stream before reverse framing so
    /// credentials never cross in plaintext when configured.
    #[allow(clippy::too_many_arguments)]
    async fn handle_control_connection(
        stream: TcpStream,
        peer_addr: SocketAddr,
        config: Arc<ReverseServerConfig>,
        control_tx: mpsc::Sender<ControlStream>,
        metrics: Option<&ReverseMetrics>,
        state: Arc<ReverseServerState>,
        tls_config: Option<Arc<rustls::ServerConfig>>,
        cancel: CancellationToken,
    ) -> Result<(), ProtocolError> {
        info!(peer = %peer_addr, state = ?ControlState::Connecting, "new control connection");

        // Resolve auth up front: invalid partial/empty credentials must fail
        // closed before any reverse bytes (including an accept) are written.
        let auth = resolve_auth(
            config.auth_username.as_deref(),
            config.auth_password.as_deref(),
        )?;

        // Wrap with TLS before any reverse bytes when configured. The
        // handshake is cancel-aware so shutdown interrupts pending
        // handshakes cleanly.
        let mut boxed: eggress_core::BoxStream = if let Some(tls_cfg) = tls_config {
            let tcp_boxed: eggress_core::BoxStream = Box::new(stream);
            let handshake = eggress_transport_tls::tls_accept(tcp_boxed, tls_cfg);
            tokio::select! {
                result = handshake => {
                    result.map_err(|e| {
                        let msg = format!("reverse control TLS handshake failed: {e}");
                        if let Some(m) = metrics {
                            m.record_error(&msg);
                        }
                        ProtocolError::Tls(msg)
                    })?
                }
                _ = cancel.cancelled() => {
                    return Err(ProtocolError::ConnectionClosed);
                }
            }
        } else {
            Box::new(stream)
        };

        // Authenticate if configured
        let redacted = if let Some((username, password)) = auth {
            let authenticating_start = Instant::now();
            let auth_timeout = (config.read_timeout_ms > 0)
                .then(|| std::time::Duration::from_millis(config.read_timeout_ms));
            let result = server_auth_handshake_with_timeout(
                &mut boxed,
                Some(username),
                Some(password),
                auth_timeout,
            )
            .await;
            let elapsed = authenticating_start.elapsed().as_millis() as u64;

            match result {
                Ok(redacted) => {
                    info!(
                        peer = %peer_addr,
                        auth = %redacted,
                        duration_ms = elapsed,
                        state = ?ControlState::Authenticating,
                        "control connection authenticated"
                    );
                    if let Some(m) = metrics {
                        m.record_control_accepted(peer_addr);
                        m.record_state_duration(ControlState::Authenticating, elapsed);
                    }
                    Some(redacted)
                }
                Err(e) => {
                    warn!(
                        peer = %peer_addr,
                        error = %e,
                        duration_ms = elapsed,
                        state = ?ControlState::Authenticating,
                        "control connection auth failed"
                    );
                    if let Some(m) = metrics {
                        m.record_auth_failure(peer_addr, &e.to_string());
                    }
                    tokio::time::sleep(AUTH_FAILURE_DELAY).await;
                    return Err(e);
                }
            }
        } else {
            // No auth configured: send accept handshake
            crate::write_handshake_accept(&mut boxed).await?;
            info!(
                peer = %peer_addr,
                state = ?ControlState::Authenticating,
                "control connection accepted (no auth)"
            );
            if let Some(m) = metrics {
                m.record_control_accepted(peer_addr);
            }
            None
        };

        let ctrl = ControlStream {
            stream: boxed,
            peer_addr,
            redacted_auth: redacted,
        };
        if control_tx.try_send(ctrl).is_err() {
            state.active_control.fetch_sub(1, Ordering::Relaxed);
            if let Some(m) = metrics {
                m.record_control_closed();
            }
            warn!(peer = %peer_addr, "control channel closed, cannot add to pool");
        }

        Ok(())
    }

    /// Accept external clients and relay them through available control connections.
    async fn accept_external_clients(
        listener: TcpListener,
        config: Arc<ReverseServerConfig>,
        cancel: CancellationToken,
        mut control_rx: mpsc::Receiver<ControlStream>,
        metrics: Option<Arc<ReverseMetrics>>,
        state: Arc<ReverseServerState>,
    ) {
        let mut relay_tasks = JoinSet::new();

        loop {
            tokio::select! {
                result = listener.accept() => {
                    match result {
                        Ok((external_stream, peer_addr)) => {
                            match state.active_streams.fetch_update(
                                Ordering::AcqRel,
                                Ordering::Acquire,
                                |current| {
                                    (current < config.max_streams_per_listener)
                                        .then_some(current + 1)
                                },
                            ) {
                                Ok(_) => {}
                                Err(current) => {
                                    warn!(
                                        peer = %peer_addr,
                                        active = current,
                                        max = config.max_streams_per_listener,
                                        "dropping external client: max_streams_per_listener reached"
                                    );
                                    state.dropped_stream_limit.fetch_add(1, Ordering::Relaxed);
                                    drop(external_stream);
                                    continue;
                                }
                            }

                            match state.pending_external.fetch_update(
                                Ordering::AcqRel,
                                Ordering::Acquire,
                                |current| {
                                    (current < config.max_pending_external)
                                        .then_some(current + 1)
                                },
                            ) {
                                Ok(_) => {}
                                Err(current) => {
                                    state.active_streams.fetch_sub(1, Ordering::Release);
                                warn!(
                                    peer = %peer_addr,
                                    pending = current,
                                    max = config.max_pending_external,
                                    "dropping external client: max_pending_external reached"
                                );
                                    state.dropped_pending_limit.fetch_add(1, Ordering::Relaxed);
                                    drop(external_stream);
                                    continue;
                                }
                            }
                            // Get an available control connection
                            let control = tokio::select! {
                                control = control_rx.recv() => control,
                                _ = cancel.cancelled() => {
                                    state.pending_external.fetch_sub(1, Ordering::Release);
                                    state.active_streams.fetch_sub(1, Ordering::Release);
                                    drop(external_stream);
                                    break;
                                }
                            };
                            match control {
                                Some(control) => {
                                    state.pending_external.fetch_sub(1, Ordering::Release);
                                    let metrics = metrics.clone();
                                    let state = state.clone();
                                    let idle_timeout = (config.read_timeout_ms > 0).then(|| {
                                        std::time::Duration::from_millis(config.read_timeout_ms)
                                    });
                                    state.active_control.fetch_sub(1, Ordering::Relaxed);
                                    relay_tasks.spawn(async move {
                                        info!(
                                            peer = %peer_addr,
                                            control_peer = %control.peer_addr,
                                            "relaying external client through control connection"
                                        );
                                        if let Some(m) = metrics.as_deref() {
                                            m.record_stream_opened();
                                            m.record_state_duration(ControlState::Ready, 0);
                                        }
                                        let external_boxed: eggress_core::BoxStream =
                                            Box::new(external_stream);
                                        let relay_result =
                                            crate::relay_bidirectional_boxed(
                                                external_boxed,
                                                control.stream,
                                                idle_timeout,
                                            )
                                            .await;
                                        match relay_result {
                                            Ok(()) => {
                                                debug!(peer = %peer_addr, "relay finished cleanly");
                                            }
                                            Err(e) => {
                                                debug!(peer = %peer_addr, error = %e, "relay ended");
                                            }
                                        }
                                        if let Some(m) = metrics.as_deref() {
                                            m.record_stream_closed(0);
                                            m.record_control_closed();
                                        }
                                        state.active_streams.fetch_sub(1, Ordering::Release);
                                        debug!(peer = %peer_addr, "relay finished");
                                    });
                                }
                                None => {
                                    state.pending_external.fetch_sub(1, Ordering::Release);
                                    state.active_streams.fetch_sub(1, Ordering::Release);
                                    warn!(peer = %peer_addr, "no control connections available, rejecting external client");
                                    drop(external_stream);
                                }
                            }
                        }
                        Err(e) => {
                            error!(error = %e, "failed to accept external client");
                            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                        }
                    }
                }
                _ = cancel.cancelled() => {
                    break;
                }
            }
        }

        relay_tasks.abort_all();
        while relay_tasks.join_next().await.is_some() {}
    }

    /// Shut down the reverse server.
    pub fn shutdown(&self) {
        self.cancel.cancel();
    }
}

/// A control stream paired with metadata, used when handing the stream off
/// from the auth phase to the relay phase. The stream is boxed so plaintext
/// TCP and TLS-wrapped control channels share the relay path.
pub struct ControlStream {
    pub stream: eggress_core::BoxStream,
    pub peer_addr: SocketAddr,
    pub redacted_auth: Option<String>,
}

/// Helper that exposes the redacted auth form for tests and admin code.
pub fn format_auth_redacted(auth: &str) -> String {
    redact_auth(auth)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_bind_allowed_with_none() {
        let cfg = ReverseServerConfig {
            allow_bind: None,
            ..Default::default()
        };
        assert!(cfg.is_bind_allowed("127.0.0.1:8080".parse().unwrap()));
    }

    #[test]
    fn is_bind_allowed_with_empty() {
        let cfg = ReverseServerConfig {
            allow_bind: Some(vec![]),
            ..Default::default()
        };
        assert!(cfg.is_bind_allowed("127.0.0.1:8080".parse().unwrap()));
    }

    #[test]
    fn is_bind_allowed_match() {
        let cfg = ReverseServerConfig {
            allow_bind: Some(vec!["127.0.0.1:8080".parse().unwrap()]),
            ..Default::default()
        };
        assert!(cfg.is_bind_allowed("127.0.0.1:8080".parse().unwrap()));
    }

    #[test]
    fn is_bind_allowed_mismatch() {
        let cfg = ReverseServerConfig {
            allow_bind: Some(vec!["127.0.0.1:8080".parse().unwrap()]),
            ..Default::default()
        };
        assert!(!cfg.is_bind_allowed("0.0.0.0:8080".parse().unwrap()));
        assert!(!cfg.is_bind_allowed("127.0.0.1:9090".parse().unwrap()));
    }

    #[test]
    fn state_snapshot_round_trip() {
        let s = ReverseServerState::default();
        s.active_control.fetch_add(3, Ordering::Relaxed);
        s.active_streams.fetch_add(2, Ordering::Relaxed);
        s.pending_external.fetch_add(1, Ordering::Relaxed);
        s.denied_bind.fetch_add(1, Ordering::Relaxed);
        s.dropped_stream_limit.fetch_add(4, Ordering::Relaxed);
        s.dropped_pending_limit.fetch_add(5, Ordering::Relaxed);
        let snap = s.snapshot();
        assert_eq!(snap.active_control, 3);
        assert_eq!(snap.active_streams, 2);
        assert_eq!(snap.pending_external, 1);
        assert_eq!(snap.denied_bind, 1);
        assert_eq!(snap.dropped_stream_limit, 4);
        assert_eq!(snap.dropped_pending_limit, 5);
    }

    #[test]
    fn format_auth_redacted_basic() {
        assert_eq!(format_auth_redacted("user:pass"), "user:****");
    }

    #[test]
    fn same_bind_v4() {
        let a: SocketAddr = "127.0.0.1:8080".parse().unwrap();
        let b: SocketAddr = "127.0.0.1:8080".parse().unwrap();
        assert!(same_bind(&a, &b));
    }

    #[test]
    fn same_bind_different_port() {
        let a: SocketAddr = "127.0.0.1:8080".parse().unwrap();
        let b: SocketAddr = "127.0.0.1:9090".parse().unwrap();
        assert!(!same_bind(&a, &b));
    }

    #[test]
    fn validate_loopback_ok() {
        let cfg = ReverseServerConfig {
            control_bind: "127.0.0.1:0".parse().unwrap(),
            external_bind: Some("127.0.0.1:0".parse().unwrap()),
            ..Default::default()
        };
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn validate_no_external_bind_ok() {
        let cfg = ReverseServerConfig {
            control_bind: "127.0.0.1:0".parse().unwrap(),
            external_bind: None,
            ..Default::default()
        };
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn validate_rejects_partial_or_empty_auth() {
        assert!(ReverseServerConfig::default().validate().is_ok());
        let valid = ReverseServerConfig {
            auth_username: Some("user".to_string()),
            auth_password: Some("pass".to_string()),
            ..Default::default()
        };
        assert!(valid.validate().is_ok());

        for (username, password) in [
            (Some("user"), None),
            (None, Some("pass")),
            (Some(""), Some("pass")),
            (Some("user"), Some("")),
            (Some(""), Some("")),
        ] {
            let cfg = ReverseServerConfig {
                auth_username: username.map(str::to_string),
                auth_password: password.map(str::to_string),
                ..Default::default()
            };
            let err = cfg.validate().unwrap_err();
            assert!(
                matches!(err, ProtocolError::ConfigInvalid(_)),
                "{username:?}/{password:?}: {err:?}"
            );
        }
    }

    #[test]
    fn validate_non_loopback_without_auth_rejected() {
        let cfg = ReverseServerConfig {
            control_bind: "127.0.0.1:0".parse().unwrap(),
            external_bind: Some("0.0.0.0:9000".parse().unwrap()),
            auth_username: None,
            auth_password: None,
            ..Default::default()
        };
        let err = cfg.validate().unwrap_err();
        assert!(
            matches!(err, ProtocolError::ConfigInvalid(_)),
            "got: {err:?}"
        );
    }

    #[test]
    fn validate_non_loopback_with_auth_but_no_allowlist_rejected() {
        let cfg = ReverseServerConfig {
            control_bind: "127.0.0.1:0".parse().unwrap(),
            external_bind: Some("0.0.0.0:9000".parse().unwrap()),
            auth_username: Some("user".to_string()),
            auth_password: Some("pass".to_string()),
            allow_bind: None,
            ..Default::default()
        };
        let err = cfg.validate().unwrap_err();
        assert!(
            matches!(err, ProtocolError::ConfigInvalid(_)),
            "got: {err:?}"
        );
    }

    #[test]
    fn validate_non_loopback_with_auth_and_allowlist_ok() {
        let cfg = ReverseServerConfig {
            control_bind: "127.0.0.1:0".parse().unwrap(),
            external_bind: Some("0.0.0.0:9000".parse().unwrap()),
            auth_username: Some("user".to_string()),
            auth_password: Some("pass".to_string()),
            allow_bind: Some(vec!["0.0.0.0:9000".parse().unwrap()]),
            ..Default::default()
        };
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn validate_ipv6_loopback_ok() {
        let cfg = ReverseServerConfig {
            control_bind: "127.0.0.1:0".parse().unwrap(),
            external_bind: Some("[::1]:9000".parse().unwrap()),
            ..Default::default()
        };
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn validate_ipv6_non_loopback_without_auth_rejected() {
        let cfg = ReverseServerConfig {
            control_bind: "127.0.0.1:0".parse().unwrap(),
            external_bind: Some("[2001:db8::1]:9000".parse().unwrap()),
            ..Default::default()
        };
        let err = cfg.validate().unwrap_err();
        assert!(
            matches!(err, ProtocolError::ConfigInvalid(_)),
            "got: {err:?}"
        );
    }
}
