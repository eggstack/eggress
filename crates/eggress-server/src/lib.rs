pub mod accept;
#[cfg(feature = "extended")]
pub mod advanced;
mod auth;
/// Shared typed outbound classifier (single authority in
/// `eggress-outbound`; re-exported here for source compatibility).
pub use eggress_outbound::classify;
#[doc(hidden)]
pub use eggress_outbound::clear_h2_pool_registries;
pub mod error;
pub mod execute;
pub mod listener;
pub mod reply;

use std::sync::Arc;
use std::time::Duration;

pub use accept::AcceptedSession;
pub use accept::AuthReuseCache;
pub use error::SessionOpenError;
pub use execute::{build_chain_executor, FailureCategory, SessionReport};

use eggress_routing::RouteService;

/// Trait for recording session metrics. Implemented by external crates.
///
/// Narrowed to session, route, upstream, and auth events actually required by
/// the server data plane. Runtime-only concerns (reload, generation,
/// platform/transparent/unix events, UDP association lifecycle, exposition)
/// belong to `eggress_metrics::RuntimeMetrics`, which the runtime and embed
/// layers use directly; the server never sees that interface.
pub trait SessionMetrics: Send + Sync {
    fn record_session_start(&self);
    fn record_session(&self, report: &SessionReport);
    fn record_route_decision(&self, rule: &str, action: &str, outcome: &str);
    fn record_upstream_open(&self, protocol: &str, outcome: &str);
    fn record_upstream_failure(&self, protocol: &str, reason: &str);
    fn record_auth_failure(&self);
}

/// RAII guard ensuring every started session records exactly one terminal
/// report, including when the serving future is cancelled or dropped.
pub(crate) struct SessionMetricsGuard {
    metrics: Option<Arc<dyn SessionMetrics>>,
}

impl SessionMetricsGuard {
    pub(crate) fn start(metrics: Option<Arc<dyn SessionMetrics>>) -> Self {
        if let Some(metrics) = &metrics {
            metrics.record_session_start();
        }
        Self { metrics }
    }

    pub(crate) fn finish(mut self, report: &SessionReport) {
        if let Some(metrics) = self.metrics.take() {
            metrics.record_session(report);
        }
    }
}

impl Drop for SessionMetricsGuard {
    fn drop(&mut self) {
        if let Some(metrics) = self.metrics.take() {
            metrics.record_session(&SessionReport::cancelled(None, None, String::new()));
        }
    }
}

/// No-op implementation of SessionMetrics for builds without operations support.
pub struct NoopMetrics;

impl SessionMetrics for NoopMetrics {
    fn record_session_start(&self) {}
    fn record_session(&self, _report: &SessionReport) {}
    fn record_route_decision(&self, _rule: &str, _action: &str, _outcome: &str) {}
    fn record_upstream_open(&self, _protocol: &str, _outcome: &str) {}
    fn record_upstream_failure(&self, _protocol: &str, _reason: &str) {}
    fn record_auth_failure(&self) {}
}

/// Handle returned by UdpService::create_association.
pub struct UdpAssociationHandle {
    pub id: eggress_udp::assoc::UdpAssociationId,
    pub relay_addr: std::net::SocketAddr,
    pub cancel: tokio_util::sync::CancellationToken,
}

/// Trait for UDP association services. Implemented by the runtime crate.
pub trait UdpService: Send + Sync {
    fn create_association(
        &self,
        listener: &str,
        client_tcp_peer: Option<std::net::SocketAddr>,
        identity: eggress_core::ClientIdentity,
        generation: u64,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<UdpAssociationHandle, eggress_udp::error::UdpError>,
                > + Send
                + 'static,
        >,
    >;
    fn is_enabled(&self) -> bool;
    fn active_count(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = usize> + Send + 'static>>;
}

/// Context propagated from the listener into routing decisions.
#[derive(Clone, Default)]
pub struct ConnectionContext {
    pub source: Option<std::net::SocketAddr>,
    pub listener: String,
    pub generation: u64,
}

/// Configuration for a single connection.
#[derive(Clone)]
pub struct ConnectionConfig {
    pub routing: Arc<dyn RouteService>,
    pub context: ConnectionContext,
    pub handshake_timeout: Duration,
    pub connect_timeout: Duration,
    pub protocols: Arc<[eggress_core::ProtocolId]>,
    pub authentication: accept::InboundAuthentication,
    pub metrics: Option<Arc<dyn SessionMetrics>>,
    pub udp: Option<Arc<dyn UdpService>>,
    /// Optional TLS client config override for upstream connections (e.g., Trojan).
    /// When `None`, the chain executor builds a config with system root CAs.
    /// Intended for test-only use (e.g., insecure TLS for self-signed certs).
    pub tls_client_config: Option<Arc<rustls::ClientConfig>>,
    pub shadowsocks: Option<accept::InboundShadowsocksConfig>,
    /// Optional Trojan inbound configuration for password verification on Trojan listeners.
    pub trojan: Option<accept::InboundTrojanConfig>,
    pub fixed_target: Option<eggress_core::TargetAddr>,
    pub local_bind: Option<String>,
    /// Shared optional SSH session cache for compatibility upstreams.
    #[cfg(feature = "ssh")]
    pub ssh_sessions: Option<Arc<eggress_transport_ssh::SshSessionCache>>,
    /// Optional Shadowsocks-specific metrics for observability.
    #[cfg(feature = "extended")]
    pub shadowsocks_metrics: Option<Arc<eggress_protocol_shadowsocks::ShadowsocksMetrics>>,
    #[cfg(not(feature = "extended"))]
    pub shadowsocks_metrics: Option<()>,
}

/// Handle a single inbound connection.
///
/// Every non-panicking return from this function goes through exactly one
/// terminal metrics finalization: after `record_session_start()`, exactly
/// one `record_session()` call is made before returning.
pub async fn serve_connection(
    client: eggress_core::BoxStream,
    config: ConnectionConfig,
) -> SessionReport {
    // Buffer reads so protocol handshakes that consume the head
    // incrementally do not issue one syscall per byte. Unconsumed
    // prefetch stays available to later reads on the same stream.
    let client: eggress_core::BoxStream = Box::new(tokio::io::BufReader::new(client));

    let metrics = SessionMetricsGuard::start(config.metrics.clone());

    let accepted = tokio::time::timeout(
        config.handshake_timeout,
        accept::accept_with_fixed_target_for_peer(
            client,
            &config.protocols,
            &config.authentication,
            config.shadowsocks.as_ref(),
            config.shadowsocks_metrics.as_ref(),
            config.trojan.as_ref(),
            config.fixed_target.as_ref(),
            config.context.source.map(|peer| peer.ip()),
        ),
    )
    .await;

    let report = match accepted {
        Ok(Ok(session)) => execute::execute(session, &config).await,
        Ok(Err(accept::AcceptError::AuthenticationFailed)) => {
            if let Some(metrics) = &config.metrics {
                metrics.record_auth_failure();
            }
            SessionReport {
                protocol: None,
                target: None,
                route: "unknown".to_string(),
                bytes_upstream: 0,
                bytes_downstream: 0,
                outcome: execute::SessionOutcome::AuthenticationFailed,
                failure: Some(execute::FailureCategory::Authentication),
                rule_id: None,
                upstream_group: None,
                upstream_id: None,
                selection_reason: None,
            }
        }
        Ok(Err(_)) => SessionReport {
            protocol: None,
            target: None,
            route: "unknown".to_string(),
            bytes_upstream: 0,
            bytes_downstream: 0,
            outcome: execute::SessionOutcome::ClientProtocolError,
            failure: Some(execute::FailureCategory::Protocol),
            rule_id: None,
            upstream_group: None,
            upstream_id: None,
            selection_reason: None,
        },
        Err(_) => SessionReport {
            protocol: None,
            target: None,
            route: "unknown".to_string(),
            bytes_upstream: 0,
            bytes_downstream: 0,
            outcome: execute::SessionOutcome::HandshakeTimedOut,
            failure: Some(execute::FailureCategory::HandshakeTimeout),
            rule_id: None,
            upstream_group: None,
            upstream_id: None,
            selection_reason: None,
        },
    };

    metrics.finish(&report);

    #[cfg(feature = "extended")]
    if let Some(ss_metrics) = &config.shadowsocks_metrics {
        if report.protocol.as_deref() == Some("shadowsocks") {
            ss_metrics.record_tcp_session_closed();
            ss_metrics.record_tcp_flow_close();
        }
    }

    tracing::info!(
        outcome = ?report.outcome,
        failure = ?report.failure,
        protocol = ?report.protocol,
        target = ?report.target,
        route = %report.route,
        rule = ?report.rule_id,
        upstream_group = ?report.upstream_group,
        upstream = ?report.upstream_id,
        selection_reason = ?report.selection_reason,
        bytes_upstream = report.bytes_upstream,
        bytes_downstream = report.bytes_downstream,
        "connection completed",
    );

    report
}

#[cfg(test)]
mod tests;

/// Tests proving that session metrics are structurally balanced: one
/// `record_session_start()` followed by exactly one `record_session()` for
/// every path through `serve_connection()`.
#[cfg(test)]
mod metrics_lifecycle_tests;

/// Negative tests for lean (common-only) build.
///
/// These tests verify that excluded protocol capabilities fail clearly
/// at the accept boundary, never silently degrading. They run only when
/// the `extended` feature is disabled (lean build).
#[cfg(all(test, not(feature = "extended")))]
mod lean_negative_tests;
