use std::future::Future;
use std::pin::Pin;

use eggress_uri::{EndpointSpec, ProtocolSpec, ProxyHopSpec};

use crate::connector::{ConnectOptions, ConnectionMetadata, DirectConnector};
use crate::{BoxStream, ConnectError, TargetAddr, TargetHost};

/// A boxed future that resolves to a handshake result.
type HandshakeFuture<'a> = Pin<
    Box<
        dyn Future<Output = Result<BoxStream, Box<dyn std::error::Error + Send + Sync>>>
            + Send
            + 'a,
    >,
>;

/// A boxed future that resolves to an optional reused connection.
type ReuseFuture<'a> = Pin<
    Box<
        dyn Future<Output = Result<Option<BoxStream>, Box<dyn std::error::Error + Send + Sync>>>
            + Send
            + 'a,
    >,
>;

/// Errors that can occur during chain execution.
#[derive(Debug, thiserror::Error)]
pub enum ChainError {
    #[error("hop {hop_index}: connection to {endpoint} failed: {source}")]
    ConnectFailed {
        hop_index: usize,
        endpoint: String,
        source: ConnectError,
    },

    #[error("hop {hop_index}: {protocol} handshake failed: {source}")]
    HandshakeFailed {
        hop_index: usize,
        protocol: String,
        source: Box<dyn std::error::Error + Send + Sync>,
    },

    #[error("chain is empty, at least one hop is required")]
    EmptyChain,

    #[error("invalid chain: {reason}")]
    InvalidChain { reason: String },
}

/// Error type for protocol handshake operations.
#[derive(Debug, thiserror::Error)]
pub enum HandshakeError {
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("protocol error: {0}")]
    Protocol(String),

    #[error("connection refused")]
    ConnectionRefused,

    #[error("authentication failed")]
    AuthFailed,

    #[error("{0}")]
    Other(String),
}

/// Trait for performing protocol-specific handshakes through proxy hops.
///
/// Each protocol (HTTP CONNECT, SOCKS4, SOCKS5) provides an implementation
/// of this trait to handle its specific handshake logic.
///
/// # Dyn Compatibility
///
/// This trait is dyn-compatible and can be used with `Box<dyn HopHandler>`.
pub trait HopHandler: Send + Sync {
    /// Returns the protocol this handler supports.
    fn protocol(&self) -> ProtocolSpec;

    /// Establish the transport for a hop whose protocol is not carried over
    /// a TCP socket (for example QUIC). TCP-backed handlers use the default.
    fn open<'a>(
        &'a self,
        _endpoint: &'a EndpointSpec,
        _hop: &'a ProxyHopSpec,
        _target: &'a TargetAddr,
    ) -> Option<HandshakeFuture<'a>> {
        None
    }

    /// Perform the protocol handshake over the given stream.
    ///
    /// The handler should:
    /// 1. Perform the protocol-specific handshake (e.g., HTTP CONNECT, SOCKS5 greeting)
    /// 2. Request connection to the specified target
    /// 3. Return the upgraded stream on success
    ///
    /// `hop_index` is the 0-based position of this hop in the chain. Position
    /// alone does not identify a preceding route prefix; reusable physical
    /// transports must be restricted to hop zero unless pool identity includes
    /// that prefix.
    fn handshake<'a>(
        &'a self,
        stream: BoxStream,
        target: &'a TargetAddr,
        hop: &'a ProxyHopSpec,
        hop_index: usize,
    ) -> HandshakeFuture<'a>;

    /// Attempt to reuse an already-established pooled connection for this
    /// hop instead of dialing a fresh transport.
    ///
    /// Returning `Ok(None)` means no reusable connection is available and
    /// chain execution will dial and handshake normally. Implementations must
    /// only return a stream that is already equivalent to the completed
    /// handshake for `target` within this hop's pool scope; the chain engine
    /// then skips hop-zero connect, TLS wrapping and `handshake`.
    fn try_reuse<'a>(
        &'a self,
        _target: &'a TargetAddr,
        _hop: &'a ProxyHopSpec,
        _hop_index: usize,
    ) -> ReuseFuture<'a> {
        Box::pin(async { Ok(None) })
    }
}

/// Resolved TLS ownership for a single proxy hop.
///
/// Produced by [`ChainExecutor::hop_tls_ownership`] and used by chain
/// execution so strict TLS-policy validation and actual wrapping cannot
/// diverge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HopTlsOwnership {
    /// No TLS is applied by the chain engine for this hop.
    None,
    /// The generic `+tls` wrapper performs TLS for this hop.
    GenericWrapper,
    /// The hop's QUIC/H3 transport performs its own TLS handshake.
    TransportOwned,
    /// The resolved protocol handler performs its own TLS handshake (Trojan).
    HandlerOwned(ProtocolSpec),
}

/// A function that wraps a `BoxStream` in TLS for upstream connections.
///
/// Returns the TLS-wrapped stream, or an error if the handshake fails.
/// The optional `alpn` parameter sets Application-Layer Protocol Negotiation
/// protocols (e.g. `["h2", "http/1.1"]` for H2 connections). The `insecure`
/// flag corresponds to `ProxyHopSpec::insecure` (`?insecure` in chain URIs)
/// and, when true, selects a verifier that accepts any certificate.
pub type TlsWrapper = Box<
    dyn Fn(
            BoxStream,
            String,
            Option<Vec<Vec<u8>>>,
            bool,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<
                        Output = Result<BoxStream, Box<dyn std::error::Error + Send + Sync>>,
                    > + Send,
            >,
        > + Send
        + Sync,
>;

/// Executor for proxy chains.
///
/// Establishes a connection through a series of proxy hops, performing
/// the appropriate protocol handshake at each step.
///
/// # Chain Execution Flow
///
/// ```text
/// Transport to hop 1
/// → TLS wrap (if hop.tls)
/// → protocol handshake requesting hop 2
/// → TLS wrap (if hop.tls)
/// → protocol handshake requesting hop 3
/// → final protocol handshake requesting destination
/// ```
pub struct ChainExecutor {
    direct_connector: DirectConnector,
    handlers: Vec<Box<dyn HopHandler>>,
    tls_wrapper: Option<TlsWrapper>,
    shared_tls_config: Option<std::sync::Arc<rustls::ClientConfig>>,
    insecure_shared_tls_config: Option<std::sync::Arc<rustls::ClientConfig>>,
}

impl ChainExecutor {
    /// Creates a new `ChainExecutor` with the given protocol handlers.
    pub fn new(handlers: Vec<Box<dyn HopHandler>>) -> Self {
        Self {
            direct_connector: DirectConnector,
            handlers,
            tls_wrapper: None,
            shared_tls_config: None,
            insecure_shared_tls_config: None,
        }
    }

    /// Set a TLS wrapper for upstream hops with `tls: true`.
    pub fn with_tls_wrapper(mut self, wrapper: TlsWrapper) -> Self {
        self.tls_wrapper = Some(wrapper);
        self
    }

    /// Set a shared TLS client config for protocols that need their own TLS
    /// handshake (e.g., Trojan).
    pub fn with_shared_tls_config(
        mut self,
        config: Option<std::sync::Arc<rustls::ClientConfig>>,
    ) -> Self {
        self.shared_tls_config = config;
        self
    }

    /// Set an insecure shared TLS client config used when a hop has
    /// `insecure = true` (`?insecure` in the URI).
    pub fn with_insecure_shared_tls_config(
        mut self,
        config: Option<std::sync::Arc<rustls::ClientConfig>>,
    ) -> Self {
        self.insecure_shared_tls_config = config;
        self
    }

    /// Get the shared TLS client config, if set.
    pub fn shared_tls_config(&self) -> Option<&std::sync::Arc<rustls::ClientConfig>> {
        self.shared_tls_config.as_ref()
    }

    /// Get the insecure shared TLS config (if any).
    pub fn insecure_shared_tls_config(&self) -> Option<&std::sync::Arc<rustls::ClientConfig>> {
        self.insecure_shared_tls_config.as_ref()
    }

    /// Resolve how TLS is owned for `hop` using this executor's registered
    /// handlers.
    ///
    /// This mirrors the resolution `execute_with_metadata` uses for the
    /// generic `+tls` wrapper: transport-owned protocols (QUIC/H3) and
    /// handler-owned protocols (Trojan) skip the wrapper, otherwise `+tls`
    /// uses the generic wrapper.
    pub fn hop_tls_ownership(&self, hop: &ProxyHopSpec) -> Result<HopTlsOwnership, ChainError> {
        let application = application_protocols(&hop.protocols);
        let handler = if application.is_empty() {
            None
        } else {
            Some(find_handler(&self.handlers, &application)?)
        };
        Ok(resolve_tls_ownership(hop, handler))
    }

    /// Execute a proxy chain to connect to the target.
    ///
    /// # Arguments
    /// * `chain` - The ordered list of proxy hops
    /// * `target` - The final destination to connect to
    ///
    /// # Returns
    /// A connected stream ready for data transfer, or a `ChainError`.
    pub async fn execute(
        &self,
        chain: &[ProxyHopSpec],
        target: &TargetAddr,
    ) -> Result<BoxStream, ChainError> {
        self.execute_with_metadata(chain, target)
            .await
            .map(|(stream, _)| stream)
    }

    /// Execute a proxy chain and retain metadata from its first-hop TCP socket.
    /// Non-TCP first-hop transports return empty socket metadata.
    pub async fn execute_with_metadata(
        &self,
        chain: &[ProxyHopSpec],
        target: &TargetAddr,
    ) -> Result<(BoxStream, ConnectionMetadata), ChainError> {
        if chain.is_empty() {
            return Err(ChainError::EmptyChain);
        }

        self.validate_chain(chain)?;

        // Pre-flight: verify handlers exist for all application protocols before connecting.
        for (i, hop) in chain.iter().enumerate() {
            let application_protocols = application_protocols(&hop.protocols);
            if !application_protocols.is_empty() {
                find_handler(&self.handlers, &application_protocols).map_err(|_| {
                    ChainError::InvalidChain {
                        reason: format!(
                            "hop {i}: no handler for protocols: [{}]",
                            application_protocols
                                .iter()
                                .map(|p| format!("{p:?}"))
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                    }
                })?;
            }
        }

        let first_hop = &chain[0];
        let first_target = if chain.len() > 1 {
            endpoint_to_target_addr(&chain[1].endpoint)?
        } else {
            target.clone()
        };
        let first_hop_addr = endpoint_to_target_addr(&first_hop.endpoint)?;

        let first_application_protocols = application_protocols(&first_hop.protocols);
        let first_handler = if first_application_protocols.is_empty() {
            None
        } else {
            Some(find_handler(&self.handlers, &first_application_protocols)?)
        };
        let mut hop_zero_reused = false;
        let mut metadata = ConnectionMetadata::default();
        let mut current_stream: BoxStream = if first_hop.protocols.contains(&ProtocolSpec::Http3)
            || first_hop.protocols.contains(&ProtocolSpec::Quic)
        {
            let transport_protocol = if first_hop.protocols.contains(&ProtocolSpec::Http3) {
                ProtocolSpec::Http3
            } else {
                ProtocolSpec::Quic
            };
            let handler = find_handler(&self.handlers, &[transport_protocol])?;
            handler
                .open(&first_hop.endpoint, first_hop, &first_target)
                .ok_or_else(|| ChainError::InvalidChain {
                    reason: format!("hop 0: transport {transport_protocol:?} cannot be opened"),
                })?
                .await
                .map_err(|e| ChainError::HandshakeFailed {
                    hop_index: 0,
                    protocol: format!("{transport_protocol:?}"),
                    source: e,
                })?
        } else if first_hop.protocols.contains(&ProtocolSpec::Unix) {
            #[cfg(unix)]
            {
                Box::new(
                    tokio::net::UnixStream::connect(&first_hop.endpoint.host)
                        .await
                        .map_err(|e| ChainError::ConnectFailed {
                            hop_index: 0,
                            endpoint: first_hop.endpoint.host.clone(),
                            source: crate::ConnectError::Io(e),
                        })?,
                ) as BoxStream
            }
            #[cfg(not(unix))]
            {
                return Err(ChainError::InvalidChain {
                    reason: "unix upstreams are unsupported on this platform".to_string(),
                });
            }
        } else {
            let mut reused = None;
            if let Some(handler) = first_handler {
                let owns_tls = matches!(
                    resolve_tls_ownership(first_hop, Some(handler)),
                    HopTlsOwnership::TransportOwned | HopTlsOwnership::HandlerOwned(_)
                );
                // Mirror the validation the ordinary hop loop performs so a
                // reuse hit can never mask a TLS configuration error.
                let reuse_eligible = if first_hop.tls && !owns_tls {
                    self.tls_wrapper.is_some()
                        && (!first_hop.insecure
                            || self.insecure_shared_tls_config.is_some()
                            || cfg!(feature = "insecure-tls"))
                } else {
                    !first_hop.insecure || owns_tls
                };
                if reuse_eligible {
                    reused = handler
                        .try_reuse(&first_target, first_hop, 0)
                        .await
                        .map_err(|e| ChainError::HandshakeFailed {
                            hop_index: 0,
                            protocol: format_protocols(&first_hop.protocols),
                            source: e,
                        })?;
                }
            }
            if let Some(stream) = reused {
                hop_zero_reused = true;
                stream
            } else {
                let local_bind = first_hop
                    .local_bind
                    .as_deref()
                    .map(|value| {
                        value.parse().map_err(|e| ChainError::InvalidChain {
                            reason: format!("hop 0: invalid local bind '{value}': {e}"),
                        })
                    })
                    .transpose()?;
                let (stream, socket_metadata) = self
                    .direct_connector
                    .connect_with_options_and_metadata(
                        &first_hop_addr,
                        &ConnectOptions {
                            local_bind,
                            ..Default::default()
                        },
                    )
                    .await
                    .map_err(|e| ChainError::ConnectFailed {
                        hop_index: 0,
                        endpoint: first_hop_addr.to_string(),
                        source: e,
                    })?;
                metadata = socket_metadata;
                stream
            }
        };

        for (i, hop) in chain.iter().enumerate() {
            // QUIC/H3 opening already performs the application handshake. For
            // raw QUIC, continue with the ordinary proxy application handler
            // (e.g. quic+http) over the newly opened stream.
            let application_protocols = application_protocols(&hop.protocols);
            let handler = if application_protocols.is_empty() {
                None
            } else {
                Some(find_handler(&self.handlers, &application_protocols)?)
            };
            // Trojan and the QUIC/H3 transports own their TLS handshake. The
            // generic `+tls` wrapper must not wrap them a second time, and
            // `?insecure` selects their own insecure verifier.
            let owns_tls = matches!(
                resolve_tls_ownership(hop, handler),
                HopTlsOwnership::TransportOwned | HopTlsOwnership::HandlerOwned(_)
            );
            // Apply TLS wrapping if configured for this hop
            if hop.tls && !owns_tls {
                let wrapper =
                    self.tls_wrapper
                        .as_ref()
                        .ok_or_else(|| ChainError::InvalidChain {
                            reason: format!("hop {i}: tls=true but no tls_wrapper configured"),
                        })?;
                let server_name = hop
                    .server_name
                    .clone()
                    .unwrap_or_else(|| hop.endpoint.host.clone());
                // Set H2 ALPN if this hop uses the HTTP/2 protocol
                let alpn = if hop.protocols.contains(&ProtocolSpec::Http2) {
                    Some(vec![b"h2".to_vec(), b"http/1.1".to_vec()])
                } else {
                    None
                };
                let insecure = hop.insecure;
                if insecure && self.insecure_shared_tls_config.is_none() {
                    // No insecure verifier available in this build; fail
                    // explicitly rather than silently verifying. When the
                    // `insecure-tls` feature is enabled the wrapper will
                    // build an insecure config lazily, so only hard-fail
                    // on builds without the feature.
                    #[cfg(not(feature = "insecure-tls"))]
                    return Err(ChainError::InvalidChain {
                        reason: format!("hop {i}: insecure=true requires the insecure-tls feature"),
                    });
                }
                if !(i == 0 && hop_zero_reused) {
                    current_stream = wrapper(current_stream, server_name, alpn, insecure)
                        .await
                        .map_err(|e| ChainError::HandshakeFailed {
                            hop_index: i,
                            protocol: "tls".to_string(),
                            source: e,
                        })?;
                }
            } else if hop.insecure && !hop.tls && !owns_tls {
                return Err(ChainError::InvalidChain {
                    reason: format!("hop {i}: insecure=true requires tls=true"),
                });
            }

            // Determine the target for this hop's handshake
            let next_target = if i + 1 < chain.len() {
                // Target is the next hop's endpoint
                endpoint_to_target_addr(&chain[i + 1].endpoint)?
            } else {
                // Last hop targets the actual destination
                target.clone()
            };

            let Some(handler) = handler else {
                continue;
            };

            if !(i == 0 && hop_zero_reused) {
                current_stream = handler
                    .handshake(current_stream, &next_target, hop, i)
                    .await
                    .map_err(|e| ChainError::HandshakeFailed {
                        hop_index: i,
                        protocol: format_protocols(&hop.protocols),
                        source: e,
                    })?;
            }
            // Hop-zero SSH sessions and H2 connections may come from a cache
            // and discard this execution's candidate TCP socket. Never expose
            // that candidate's addresses as the active transport metadata.
            if i == 0
                && (hop.protocols.contains(&ProtocolSpec::Ssh)
                    || hop.protocols.contains(&ProtocolSpec::Http2))
            {
                metadata = ConnectionMetadata::default();
            }
        }

        Ok((current_stream, metadata))
    }

    /// Validate the chain configuration.
    fn validate_chain(&self, chain: &[ProxyHopSpec]) -> Result<(), ChainError> {
        for (i, hop) in chain.iter().enumerate() {
            if hop.protocols.is_empty() {
                return Err(ChainError::InvalidChain {
                    reason: format!("hop {i}: no protocols specified"),
                });
            }
            if hop.endpoint.host.is_empty() {
                return Err(ChainError::InvalidChain {
                    reason: format!("hop {i}: empty endpoint host"),
                });
            }
            if hop.endpoint.port == 0 && !hop.protocols.contains(&ProtocolSpec::Unix) {
                return Err(ChainError::InvalidChain {
                    reason: format!("hop {i}: port cannot be 0"),
                });
            }
            if hop.insecure && !hop.tls {
                let application = application_protocols(&hop.protocols);
                let handler = if application.is_empty() {
                    None
                } else {
                    find_handler(&self.handlers, &application).ok()
                };
                if !matches!(
                    resolve_tls_ownership(hop, handler),
                    HopTlsOwnership::TransportOwned | HopTlsOwnership::HandlerOwned(_)
                ) {
                    return Err(ChainError::InvalidChain {
                        reason: format!("hop {i}: insecure=true requires tls=true"),
                    });
                }
            }
            if i > 0
                && hop
                    .protocols
                    .iter()
                    .any(|protocol| matches!(protocol, ProtocolSpec::Quic | ProtocolSpec::Http3))
            {
                return Err(ChainError::InvalidChain {
                    reason: format!(
                        "hop {i}: QUIC/H3 transport protocols are only supported at hop 0"
                    ),
                });
            }
        }
        Ok(())
    }
}

/// Convert an `EndpointSpec` to a `TargetAddr`.
fn endpoint_to_target_addr(endpoint: &EndpointSpec) -> Result<TargetAddr, ChainError> {
    let host = if let Ok(ip) = endpoint.host.parse::<std::net::IpAddr>() {
        TargetHost::Ip(ip)
    } else {
        TargetHost::Domain(endpoint.host.clone())
    };
    Ok(TargetAddr {
        host,
        port: endpoint.port,
    })
}

/// Find a handler that supports one of the given protocols.
fn find_handler<'a>(
    handlers: &'a [Box<dyn HopHandler>],
    protocols: &[ProtocolSpec],
) -> Result<&'a dyn HopHandler, ChainError> {
    for protocol in protocols {
        for handler in handlers {
            if &handler.protocol() == protocol {
                return Ok(handler.as_ref());
            }
        }
    }
    Err(ChainError::InvalidChain {
        reason: format!(
            "no handler for protocols: [{}]",
            protocols
                .iter()
                .map(|p| format!("{p:?}"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    })
}

fn application_protocols(protocols: &[ProtocolSpec]) -> Vec<ProtocolSpec> {
    protocols
        .iter()
        .copied()
        .filter(|protocol| !matches!(protocol, ProtocolSpec::Http3 | ProtocolSpec::Quic))
        .collect()
}

/// Transport protocols whose open step performs its own TLS handshake.
fn transport_owns_tls(hop: &ProxyHopSpec) -> bool {
    hop.protocols
        .iter()
        .any(|protocol| matches!(protocol, ProtocolSpec::Quic | ProtocolSpec::Http3))
}

/// Protocol handlers that perform their own TLS handshake (Trojan).
fn handler_owns_tls(handler: &dyn HopHandler) -> bool {
    matches!(handler.protocol(), ProtocolSpec::Trojan)
}

/// Resolve TLS ownership from a hop and its already-resolved handler.
fn resolve_tls_ownership(hop: &ProxyHopSpec, handler: Option<&dyn HopHandler>) -> HopTlsOwnership {
    if transport_owns_tls(hop) {
        return HopTlsOwnership::TransportOwned;
    }
    if let Some(protocol) = handler
        .filter(|handler| handler_owns_tls(*handler))
        .map(HopHandler::protocol)
    {
        return HopTlsOwnership::HandlerOwned(protocol);
    }
    if hop.tls {
        HopTlsOwnership::GenericWrapper
    } else {
        HopTlsOwnership::None
    }
}

/// Format a list of protocols as a string.
fn format_protocols(protocols: &[ProtocolSpec]) -> String {
    protocols
        .iter()
        .map(|p| format!("{p:?}"))
        .collect::<Vec<_>>()
        .join("+")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TargetHost;
    use eggress_uri::CredentialSpec;
    use std::sync::Arc;

    /// A mock handler that records the target and returns a successful result.
    struct MockHandler {
        protocol: ProtocolSpec,
        captured_target: std::sync::Arc<std::sync::Mutex<Option<TargetAddr>>>,
    }

    impl MockHandler {
        fn new(
            protocol: ProtocolSpec,
        ) -> (Self, std::sync::Arc<std::sync::Mutex<Option<TargetAddr>>>) {
            let captured_target = std::sync::Arc::new(std::sync::Mutex::new(None));
            let handler = Self {
                protocol,
                captured_target: captured_target.clone(),
            };
            (handler, captured_target)
        }
    }

    impl HopHandler for MockHandler {
        fn protocol(&self) -> ProtocolSpec {
            self.protocol
        }

        fn handshake<'a>(
            &'a self,
            stream: BoxStream,
            target: &'a TargetAddr,
            _hop: &'a ProxyHopSpec,
            _hop_index: usize,
        ) -> HandshakeFuture<'a> {
            Box::pin(async move {
                *self.captured_target.lock().unwrap() = Some(target.clone());
                Ok(stream)
            })
        }
    }

    /// A mock handler that always fails.
    struct FailingHandler {
        protocol: ProtocolSpec,
        error_message: String,
    }

    impl HopHandler for FailingHandler {
        fn protocol(&self) -> ProtocolSpec {
            self.protocol
        }

        fn handshake<'a>(
            &'a self,
            _stream: BoxStream,
            _target: &'a TargetAddr,
            _hop: &'a ProxyHopSpec,
            _hop_index: usize,
        ) -> HandshakeFuture<'a> {
            let msg = self.error_message.clone();
            Box::pin(async move { Err(msg.into()) })
        }
    }

    fn make_hop(protocol: ProtocolSpec, host: &str, port: u16) -> ProxyHopSpec {
        ProxyHopSpec {
            protocols: vec![protocol],
            endpoint: EndpointSpec {
                host: host.to_string(),
                port,
            },
            credentials: None,
            rule: None,
            local_bind: None,
            tls: false,
            server_name: None,
            insecure: false,
            plugins: Vec::new(),
            auth_prefix: None,
        }
    }

    fn make_hop_with_creds(
        protocol: ProtocolSpec,
        host: &str,
        port: u16,
        username: &str,
        password: &str,
    ) -> ProxyHopSpec {
        ProxyHopSpec {
            protocols: vec![protocol],
            endpoint: EndpointSpec {
                host: host.to_string(),
                port,
            },
            credentials: Some(CredentialSpec {
                username: username.to_string(),
                password: password.to_string(),
            }),
            rule: None,
            local_bind: None,
            tls: false,
            server_name: None,
            insecure: false,
            plugins: Vec::new(),
            auth_prefix: None,
        }
    }

    fn make_target(domain: &str, port: u16) -> TargetAddr {
        TargetAddr {
            host: TargetHost::Domain(domain.to_string()),
            port,
        }
    }

    fn make_ip_target(ip: std::net::IpAddr, port: u16) -> TargetAddr {
        TargetAddr {
            host: TargetHost::Ip(ip),
            port,
        }
    }

    // ===== Empty/Invalid Chain Tests =====

    #[tokio::test]
    async fn test_empty_chain() {
        let executor = ChainExecutor::new(vec![]);
        let target = make_target("example.com", 80);
        let result = executor.execute(&[], &target).await;
        match result {
            Err(e) => {
                assert!(matches!(e, ChainError::EmptyChain));
                assert_eq!(
                    e.to_string(),
                    "chain is empty, at least one hop is required"
                );
            }
            Ok(_) => panic!("expected EmptyChain error"),
        }
    }

    #[tokio::test]
    async fn execute_with_metadata_keeps_first_hop_tcp_socket_for_multi_hop_chain() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer_addr = listener.local_addr().unwrap();
        let accept = tokio::spawn(async move { listener.accept().await.unwrap() });
        let (handler, _) = MockHandler::new(ProtocolSpec::Raw);
        let executor = ChainExecutor::new(vec![Box::new(handler)]);
        let mut first_hop = make_hop(
            ProtocolSpec::Raw,
            &peer_addr.ip().to_string(),
            peer_addr.port(),
        );
        first_hop.local_bind = Some("127.0.0.1:0".to_string());
        let second_hop = make_hop(ProtocolSpec::Raw, "192.0.2.10", 8080);
        let target = make_target("example.com", 80);

        let (_stream, metadata) = executor
            .execute_with_metadata(&[first_hop, second_hop], &target)
            .await
            .unwrap();
        let _ = accept.await.unwrap();

        assert_eq!(metadata.peer_addr(), Some(peer_addr));
        let local_addr = metadata.local_addr().expect("first-hop local address");
        assert!(local_addr.ip().is_loopback());
        assert_ne!(local_addr.port(), 0);
    }

    #[tokio::test]
    async fn execute_with_metadata_clears_reusable_hop_zero_candidate_socket() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer_addr = listener.local_addr().unwrap();
        let accept = tokio::spawn(async move { listener.accept().await.unwrap() });
        let (handler, _) = MockHandler::new(ProtocolSpec::Http2);
        let executor = ChainExecutor::new(vec![Box::new(handler)]);
        let hop = make_hop(
            ProtocolSpec::Http2,
            &peer_addr.ip().to_string(),
            peer_addr.port(),
        );
        let (_stream, metadata) = executor
            .execute_with_metadata(&[hop], &make_target("example.com", 80))
            .await
            .unwrap();
        let _ = accept.await.unwrap();
        assert_eq!(metadata.local_addr(), None);
        assert_eq!(metadata.peer_addr(), None);
    }

    #[tokio::test]
    async fn test_hop_no_protocols() {
        let hop = ProxyHopSpec {
            protocols: vec![],
            endpoint: EndpointSpec {
                host: "127.0.0.1".to_string(),
                port: 8080,
            },
            credentials: None,
            rule: None,
            local_bind: None,
            tls: false,
            server_name: None,
            insecure: false,
            plugins: Vec::new(),
            auth_prefix: None,
        };
        let executor = ChainExecutor::new(vec![]);
        let target = make_target("example.com", 80);
        let result = executor.execute(&[hop], &target).await;
        match result {
            Err(ChainError::InvalidChain { reason }) => {
                assert!(reason.contains("no protocols specified"));
            }
            _ => panic!("expected InvalidChain error"),
        }
    }

    #[tokio::test]
    async fn test_hop_empty_host() {
        let hop = make_hop(ProtocolSpec::Http, "", 8080);
        let executor = ChainExecutor::new(vec![]);
        let target = make_target("example.com", 80);
        let result = executor.execute(&[hop], &target).await;
        match result {
            Err(ChainError::InvalidChain { reason }) => {
                assert!(reason.contains("empty endpoint host"));
            }
            _ => panic!("expected InvalidChain error"),
        }
    }

    #[tokio::test]
    async fn test_hop_zero_port() {
        let hop = ProxyHopSpec {
            protocols: vec![ProtocolSpec::Http],
            endpoint: EndpointSpec {
                host: "127.0.0.1".to_string(),
                port: 0,
            },
            credentials: None,
            rule: None,
            local_bind: None,
            tls: false,
            server_name: None,
            insecure: false,
            plugins: Vec::new(),
            auth_prefix: None,
        };
        let executor = ChainExecutor::new(vec![]);
        let target = make_target("example.com", 80);
        let result = executor.execute(&[hop], &target).await;
        match result {
            Err(ChainError::InvalidChain { reason }) => {
                assert!(reason.contains("port cannot be 0"));
            }
            _ => panic!("expected InvalidChain error"),
        }
    }

    // ===== Missing Handler Tests =====

    #[tokio::test]
    async fn test_no_handler_for_protocol() {
        let executor = ChainExecutor::new(vec![]);
        let hop = make_hop(ProtocolSpec::Http, "127.0.0.1", 8080);
        let target = make_target("example.com", 80);
        let result = executor.execute(&[hop], &target).await;
        match result {
            Err(ChainError::InvalidChain { reason }) => {
                assert!(reason.contains("no handler for protocols"));
            }
            _ => panic!("expected InvalidChain error"),
        }
    }

    // ===== Connection Failure Tests =====

    #[tokio::test]
    async fn test_connect_failed() {
        let (handler, _) = MockHandler::new(ProtocolSpec::Http);
        let executor = ChainExecutor::new(vec![Box::new(handler)]);
        let hop = make_hop(ProtocolSpec::Http, "127.0.0.1", 1);
        let target = make_target("example.com", 80);
        let result = executor.execute(&[hop], &target).await;
        match result {
            Err(ChainError::ConnectFailed {
                hop_index, source, ..
            }) => {
                assert_eq!(hop_index, 0);
                assert!(matches!(source, ConnectError::Io(_)));
            }
            Err(e) => panic!("expected ConnectFailed, got: {e}"),
            Ok(_) => panic!("expected error"),
        }
    }

    // ===== Handshake Failure Tests =====

    #[tokio::test]
    async fn test_handshake_failed() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server_jh = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let failing_handler: Box<dyn HopHandler> = Box::new(FailingHandler {
            protocol: ProtocolSpec::Http,
            error_message: "handshake timeout".to_string(),
        });

        let executor = ChainExecutor::new(vec![failing_handler]);
        let hop = make_hop(ProtocolSpec::Http, &addr.ip().to_string(), addr.port());
        let target = make_target("example.com", 80);
        let result = executor.execute(&[hop], &target).await;

        match result {
            Err(ChainError::HandshakeFailed {
                hop_index,
                protocol,
                source,
            }) => {
                assert_eq!(hop_index, 0);
                assert_eq!(protocol, "Http");
                assert_eq!(source.to_string(), "handshake timeout");
            }
            Err(e) => panic!("expected HandshakeFailed, got: {e}"),
            Ok(_) => panic!("expected error"),
        }

        server_jh.abort();
    }

    // ===== Domain Name Preservation Tests =====

    #[tokio::test]
    async fn test_domain_preserved_for_single_hop() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server_jh = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let (handler, captured) = MockHandler::new(ProtocolSpec::Socks5);
        let executor = ChainExecutor::new(vec![Box::new(handler)]);

        let hop = make_hop(ProtocolSpec::Socks5, &addr.ip().to_string(), addr.port());
        let target = make_target("example.com", 443);
        let result = executor.execute(&[hop], &target).await;

        assert!(result.is_ok());

        let captured_target = captured.lock().unwrap().take().unwrap();
        assert_eq!(
            captured_target.host,
            TargetHost::Domain("example.com".to_string())
        );
        assert_eq!(captured_target.port, 443);

        server_jh.abort();
    }

    #[tokio::test]
    async fn test_domain_preserved_through_two_hops() {
        let listener1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr1 = listener1.local_addr().unwrap();

        let listener2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr2 = listener2.local_addr().unwrap();

        let server_jh1 = tokio::spawn(async move {
            let (_stream, _) = listener1.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let server_jh2 = tokio::spawn(async move {
            let (_stream, _) = listener2.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let (handler1, captured1) = MockHandler::new(ProtocolSpec::Socks5);
        let (handler2, captured2) = MockHandler::new(ProtocolSpec::Http);
        let executor = ChainExecutor::new(vec![Box::new(handler1), Box::new(handler2)]);

        let hop1 = make_hop(ProtocolSpec::Socks5, &addr1.ip().to_string(), addr1.port());
        let hop2 = make_hop(ProtocolSpec::Http, &addr2.ip().to_string(), addr2.port());
        let target = make_target("example.com", 443);
        let result = executor.execute(&[hop1, hop2], &target).await;

        assert!(result.is_ok());

        let target1 = captured1.lock().unwrap().take().unwrap();
        assert_eq!(target1, make_ip_target(addr2.ip(), addr2.port()));

        let target2 = captured2.lock().unwrap().take().unwrap();
        assert_eq!(target2.host, TargetHost::Domain("example.com".to_string()));
        assert_eq!(target2.port, 443);

        server_jh1.abort();
        server_jh2.abort();
    }

    // ===== Multi-hop Chain Tests =====

    #[tokio::test]
    async fn test_single_hop_chain() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server_jh = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let (handler, captured) = MockHandler::new(ProtocolSpec::Http);
        let executor = ChainExecutor::new(vec![Box::new(handler)]);

        let hop = make_hop(ProtocolSpec::Http, &addr.ip().to_string(), addr.port());
        let target = make_target("destination.example.com", 443);
        let result = executor.execute(&[hop], &target).await;

        assert!(result.is_ok());

        let captured_target = captured.lock().unwrap().take().unwrap();
        assert_eq!(
            captured_target.host,
            TargetHost::Domain("destination.example.com".to_string())
        );
        assert_eq!(captured_target.port, 443);

        server_jh.abort();
    }

    #[tokio::test]
    async fn test_two_hop_chain() {
        let listener1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr1 = listener1.local_addr().unwrap();

        let listener2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr2 = listener2.local_addr().unwrap();

        let server_jh1 = tokio::spawn(async move {
            let (_stream, _) = listener1.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let server_jh2 = tokio::spawn(async move {
            let (_stream, _) = listener2.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let (handler1, captured1) = MockHandler::new(ProtocolSpec::Socks5);
        let (handler2, captured2) = MockHandler::new(ProtocolSpec::Http);
        let executor = ChainExecutor::new(vec![Box::new(handler1), Box::new(handler2)]);

        let hop1 = make_hop(ProtocolSpec::Socks5, &addr1.ip().to_string(), addr1.port());
        let hop2 = make_hop(ProtocolSpec::Http, &addr2.ip().to_string(), addr2.port());
        let target = make_target("final.example.com", 443);
        let result = executor.execute(&[hop1, hop2], &target).await;

        assert!(result.is_ok());

        let target1 = captured1.lock().unwrap().take().unwrap();
        assert_eq!(target1.host, TargetHost::Ip(addr2.ip()));
        assert_eq!(target1.port, addr2.port());

        let target2 = captured2.lock().unwrap().take().unwrap();
        assert_eq!(
            target2.host,
            TargetHost::Domain("final.example.com".to_string())
        );
        assert_eq!(target2.port, 443);

        server_jh1.abort();
        server_jh2.abort();
    }

    #[tokio::test]
    async fn test_three_hop_chain() {
        let listener1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr1 = listener1.local_addr().unwrap();

        let listener2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr2 = listener2.local_addr().unwrap();

        let listener3 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr3 = listener3.local_addr().unwrap();

        let server_jh1 = tokio::spawn(async move {
            let (_stream, _) = listener1.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let server_jh2 = tokio::spawn(async move {
            let (_stream, _) = listener2.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let server_jh3 = tokio::spawn(async move {
            let (_stream, _) = listener3.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let (handler1, captured1) = MockHandler::new(ProtocolSpec::Socks5);
        let (handler2, captured2) = MockHandler::new(ProtocolSpec::Http);
        let (handler3, captured3) = MockHandler::new(ProtocolSpec::Socks4);
        let executor = ChainExecutor::new(vec![
            Box::new(handler1),
            Box::new(handler2),
            Box::new(handler3),
        ]);

        let hop1 = make_hop(ProtocolSpec::Socks5, &addr1.ip().to_string(), addr1.port());
        let hop2 = make_hop(ProtocolSpec::Http, &addr2.ip().to_string(), addr2.port());
        let hop3 = make_hop(ProtocolSpec::Socks4, &addr3.ip().to_string(), addr3.port());
        let target = make_target("final.example.com", 8080);
        let result = executor.execute(&[hop1, hop2, hop3], &target).await;

        assert!(result.is_ok());

        let target1 = captured1.lock().unwrap().take().unwrap();
        assert_eq!(target1.host, TargetHost::Ip(addr2.ip()));
        assert_eq!(target1.port, addr2.port());

        let target2 = captured2.lock().unwrap().take().unwrap();
        assert_eq!(target2.host, TargetHost::Ip(addr3.ip()));
        assert_eq!(target2.port, addr3.port());

        let target3 = captured3.lock().unwrap().take().unwrap();
        assert_eq!(
            target3.host,
            TargetHost::Domain("final.example.com".to_string())
        );
        assert_eq!(target3.port, 8080);

        server_jh1.abort();
        server_jh2.abort();
        server_jh3.abort();
    }

    // ===== Credential Passing Tests =====

    #[tokio::test]
    async fn test_credentials_passed_to_handler() {
        use std::sync::Arc;

        struct CapturingHandler {
            protocol: ProtocolSpec,
            captured_creds: Arc<std::sync::Mutex<Option<CredentialSpec>>>,
        }

        impl HopHandler for CapturingHandler {
            fn protocol(&self) -> ProtocolSpec {
                self.protocol
            }

            fn handshake<'a>(
                &'a self,
                stream: BoxStream,
                _target: &'a TargetAddr,
                hop: &'a ProxyHopSpec,
                _hop_index: usize,
            ) -> HandshakeFuture<'a> {
                Box::pin(async move {
                    if let Some(creds) = hop.credentials.as_ref() {
                        *self.captured_creds.lock().unwrap() = Some(creds.clone());
                    }
                    Ok(stream)
                })
            }
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server_jh = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let captured_creds = Arc::new(std::sync::Mutex::new(None));
        let handler: Box<dyn HopHandler> = Box::new(CapturingHandler {
            protocol: ProtocolSpec::Http,
            captured_creds: captured_creds.clone(),
        });

        let executor = ChainExecutor::new(vec![handler]);

        let hop = make_hop_with_creds(
            ProtocolSpec::Http,
            &addr.ip().to_string(),
            addr.port(),
            "testuser",
            "testpass",
        );
        let target = make_target("example.com", 80);
        let result = executor.execute(&[hop], &target).await;

        assert!(result.is_ok());

        let creds = captured_creds.lock().unwrap().take().unwrap();
        assert_eq!(creds.username, "testuser");
        assert_eq!(creds.password, "testpass");

        server_jh.abort();
    }

    // ===== Handler Selection Tests =====

    #[tokio::test]
    async fn test_handler_selection_first_matching() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server_jh = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let (handler, _) = MockHandler::new(ProtocolSpec::Http);
        let executor = ChainExecutor::new(vec![Box::new(handler)]);

        let hop = ProxyHopSpec {
            protocols: vec![ProtocolSpec::Http, ProtocolSpec::Socks5],
            endpoint: EndpointSpec {
                host: addr.ip().to_string(),
                port: addr.port(),
            },
            credentials: None,
            rule: None,
            local_bind: None,
            tls: false,
            server_name: None,
            insecure: false,
            plugins: Vec::new(),
            auth_prefix: None,
        };
        let target = make_target("example.com", 80);
        let result = executor.execute(&[hop], &target).await;

        assert!(result.is_ok());

        server_jh.abort();
    }

    // ===== Error Chain Index Tests =====

    #[tokio::test]
    async fn test_error_identifies_failing_hop() {
        let listener1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr1 = listener1.local_addr().unwrap();

        let listener2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr2 = listener2.local_addr().unwrap();

        let server_jh1 = tokio::spawn(async move {
            let (_stream, _) = listener1.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let server_jh2 = tokio::spawn(async move {
            let (_stream, _) = listener2.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let (good_handler, _) = MockHandler::new(ProtocolSpec::Socks5);
        let bad_handler: Box<dyn HopHandler> = Box::new(FailingHandler {
            protocol: ProtocolSpec::Http,
            error_message: "proxy refused connection".to_string(),
        });

        let executor = ChainExecutor::new(vec![Box::new(good_handler), bad_handler]);

        let hop1 = make_hop(ProtocolSpec::Socks5, &addr1.ip().to_string(), addr1.port());
        let hop2 = make_hop(ProtocolSpec::Http, &addr2.ip().to_string(), addr2.port());
        let target = make_target("example.com", 80);
        let result = executor.execute(&[hop1, hop2], &target).await;

        match result {
            Err(ChainError::HandshakeFailed {
                hop_index, source, ..
            }) => {
                assert_eq!(hop_index, 1, "error should identify hop 1 (second hop)");
                assert_eq!(source.to_string(), "proxy refused connection");
            }
            Err(e) => panic!("expected HandshakeFailed, got: {e}"),
            Ok(_) => panic!("expected error"),
        }

        server_jh1.abort();
        server_jh2.abort();
    }

    // ===== IP Address Endpoint Tests =====

    #[tokio::test]
    async fn test_ip_endpoint_resolved() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server_jh = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let (handler, captured) = MockHandler::new(ProtocolSpec::Http);
        let executor = ChainExecutor::new(vec![Box::new(handler)]);

        let hop = make_hop(ProtocolSpec::Http, &addr.ip().to_string(), addr.port());
        let target = make_ip_target("93.184.216.34".parse().unwrap(), 443);
        let result = executor.execute(&[hop], &target).await;

        assert!(result.is_ok());

        let captured_target = captured.lock().unwrap().take().unwrap();
        assert_eq!(
            captured_target.host,
            TargetHost::Ip("93.184.216.34".parse().unwrap())
        );
        assert_eq!(captured_target.port, 443);

        server_jh.abort();
    }

    // ===== Mixed Protocol Chain Tests =====

    #[tokio::test]
    async fn test_socks5_to_http_chain() {
        let listener1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr1 = listener1.local_addr().unwrap();

        let listener2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr2 = listener2.local_addr().unwrap();

        let server_jh1 = tokio::spawn(async move {
            let (_stream, _) = listener1.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let server_jh2 = tokio::spawn(async move {
            let (_stream, _) = listener2.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let (handler1, captured1) = MockHandler::new(ProtocolSpec::Socks5);
        let (handler2, captured2) = MockHandler::new(ProtocolSpec::Http);
        let executor = ChainExecutor::new(vec![Box::new(handler1), Box::new(handler2)]);

        let hop1 = make_hop(ProtocolSpec::Socks5, &addr1.ip().to_string(), addr1.port());
        let hop2 = make_hop(ProtocolSpec::Http, &addr2.ip().to_string(), addr2.port());
        let target = make_target("target.example.com", 8080);
        let result = executor.execute(&[hop1, hop2], &target).await;

        assert!(result.is_ok());

        let target1 = captured1.lock().unwrap().take().unwrap();
        assert_eq!(target1.host, TargetHost::Ip(addr2.ip()));

        let target2 = captured2.lock().unwrap().take().unwrap();
        assert_eq!(
            target2.host,
            TargetHost::Domain("target.example.com".to_string())
        );

        server_jh1.abort();
        server_jh2.abort();
    }

    #[tokio::test]
    async fn test_http_to_socks5_chain() {
        let listener1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr1 = listener1.local_addr().unwrap();

        let listener2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr2 = listener2.local_addr().unwrap();

        let server_jh1 = tokio::spawn(async move {
            let (_stream, _) = listener1.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let server_jh2 = tokio::spawn(async move {
            let (_stream, _) = listener2.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let (handler1, captured1) = MockHandler::new(ProtocolSpec::Http);
        let (handler2, captured2) = MockHandler::new(ProtocolSpec::Socks5);
        let executor = ChainExecutor::new(vec![Box::new(handler1), Box::new(handler2)]);

        let hop1 = make_hop(ProtocolSpec::Http, &addr1.ip().to_string(), addr1.port());
        let hop2 = make_hop(ProtocolSpec::Socks5, &addr2.ip().to_string(), addr2.port());
        let target = make_target("target.example.com", 443);
        let result = executor.execute(&[hop1, hop2], &target).await;

        assert!(result.is_ok());

        let target1 = captured1.lock().unwrap().take().unwrap();
        assert_eq!(target1.host, TargetHost::Ip(addr2.ip()));

        let target2 = captured2.lock().unwrap().take().unwrap();
        assert_eq!(
            target2.host,
            TargetHost::Domain("target.example.com".to_string())
        );

        server_jh1.abort();
        server_jh2.abort();
    }

    #[tokio::test]
    async fn test_socks5_to_socks5_chain() {
        use std::sync::Arc;

        struct MultiTargetRecorder {
            protocol: ProtocolSpec,
            targets: Arc<std::sync::Mutex<Vec<TargetAddr>>>,
        }

        impl HopHandler for MultiTargetRecorder {
            fn protocol(&self) -> ProtocolSpec {
                self.protocol
            }

            fn handshake<'a>(
                &'a self,
                stream: BoxStream,
                target: &'a TargetAddr,
                _hop: &'a ProxyHopSpec,
                _hop_index: usize,
            ) -> HandshakeFuture<'a> {
                let targets = self.targets.clone();
                let target_clone = target.clone();
                Box::pin(async move {
                    targets.lock().unwrap().push(target_clone);
                    Ok(stream)
                })
            }
        }

        let listener1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr1 = listener1.local_addr().unwrap();

        let listener2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr2 = listener2.local_addr().unwrap();

        let server_jh1 = tokio::spawn(async move {
            let (_stream, _) = listener1.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let server_jh2 = tokio::spawn(async move {
            let (_stream, _) = listener2.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let targets = Arc::new(std::sync::Mutex::new(Vec::new()));
        let handler: Box<dyn HopHandler> = Box::new(MultiTargetRecorder {
            protocol: ProtocolSpec::Socks5,
            targets: targets.clone(),
        });
        let executor = ChainExecutor::new(vec![handler]);

        let hop1 = make_hop(ProtocolSpec::Socks5, &addr1.ip().to_string(), addr1.port());
        let hop2 = make_hop(ProtocolSpec::Socks5, &addr2.ip().to_string(), addr2.port());
        let target = make_target("target.example.com", 443);
        let result = executor.execute(&[hop1, hop2], &target).await;

        assert!(result.is_ok());

        let captured_targets = targets.lock().unwrap();
        assert_eq!(captured_targets.len(), 2);

        // First SOCKS5 hop targets second SOCKS5 proxy
        assert_eq!(captured_targets[0].host, TargetHost::Ip(addr2.ip()));
        assert_eq!(captured_targets[0].port, addr2.port());

        // Second SOCKS5 hop targets final destination (domain preserved)
        assert_eq!(
            captured_targets[1].host,
            TargetHost::Domain("target.example.com".to_string())
        );
        assert_eq!(captured_targets[1].port, 443);

        server_jh1.abort();
        server_jh2.abort();
    }

    #[tokio::test]
    async fn test_http_to_http_chain() {
        use std::sync::Arc;

        // Handler that records all targets it receives
        struct MultiTargetRecorder {
            protocol: ProtocolSpec,
            targets: Arc<std::sync::Mutex<Vec<TargetAddr>>>,
        }

        impl HopHandler for MultiTargetRecorder {
            fn protocol(&self) -> ProtocolSpec {
                self.protocol
            }

            fn handshake<'a>(
                &'a self,
                stream: BoxStream,
                target: &'a TargetAddr,
                _hop: &'a ProxyHopSpec,
                _hop_index: usize,
            ) -> HandshakeFuture<'a> {
                let targets = self.targets.clone();
                let target_clone = target.clone();
                Box::pin(async move {
                    targets.lock().unwrap().push(target_clone);
                    Ok(stream)
                })
            }
        }

        let listener1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr1 = listener1.local_addr().unwrap();

        let listener2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr2 = listener2.local_addr().unwrap();

        let server_jh1 = tokio::spawn(async move {
            let (_stream, _) = listener1.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let server_jh2 = tokio::spawn(async move {
            let (_stream, _) = listener2.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let targets = Arc::new(std::sync::Mutex::new(Vec::new()));
        let handler: Box<dyn HopHandler> = Box::new(MultiTargetRecorder {
            protocol: ProtocolSpec::Http,
            targets: targets.clone(),
        });
        let executor = ChainExecutor::new(vec![handler]);

        let hop1 = make_hop(ProtocolSpec::Http, &addr1.ip().to_string(), addr1.port());
        let hop2 = make_hop(ProtocolSpec::Http, &addr2.ip().to_string(), addr2.port());
        let target = make_target("target.example.com", 80);
        let result = executor.execute(&[hop1, hop2], &target).await;

        assert!(result.is_ok());

        let captured_targets = targets.lock().unwrap();
        assert_eq!(captured_targets.len(), 2);

        // First hop should target second proxy
        assert_eq!(captured_targets[0].host, TargetHost::Ip(addr2.ip()));
        assert_eq!(captured_targets[0].port, addr2.port());

        // Second hop should target final destination
        assert_eq!(
            captured_targets[1].host,
            TargetHost::Domain("target.example.com".to_string())
        );
        assert_eq!(captured_targets[1].port, 80);

        server_jh1.abort();
        server_jh2.abort();
    }

    // ===== Chain Validation Tests =====

    #[test]
    fn test_validate_chain_valid() {
        let executor = ChainExecutor::new(vec![]);
        let chain = vec![
            make_hop(ProtocolSpec::Http, "127.0.0.1", 8080),
            make_hop(ProtocolSpec::Socks5, "127.0.0.1", 1080),
        ];
        assert!(executor.validate_chain(&chain).is_ok());
    }

    #[test]
    fn test_validate_chain_empty_protocols() {
        let executor = ChainExecutor::new(vec![]);
        let chain = vec![ProxyHopSpec {
            protocols: vec![],
            endpoint: EndpointSpec {
                host: "127.0.0.1".to_string(),
                port: 8080,
            },
            credentials: None,
            rule: None,
            local_bind: None,
            tls: false,
            server_name: None,
            insecure: false,
            plugins: Vec::new(),
            auth_prefix: None,
        }];
        assert!(executor.validate_chain(&chain).is_err());
    }

    #[test]
    fn test_validate_chain_rejects_non_first_quic_or_h3_hop() {
        let executor = ChainExecutor::new(vec![]);
        for protocol in [ProtocolSpec::Quic, ProtocolSpec::Http3] {
            let chain = vec![
                make_hop(ProtocolSpec::Http, "127.0.0.1", 8080),
                make_hop(protocol, "127.0.0.1", 443),
            ];
            let error = executor.validate_chain(&chain).unwrap_err();
            assert!(
                error.to_string().contains("only supported at hop 0"),
                "unexpected error: {error}"
            );
        }
        // A QUIC/H3 transport at hop 0 remains valid.
        let chain = vec![
            make_hop(ProtocolSpec::Http3, "127.0.0.1", 443),
            make_hop(ProtocolSpec::Socks5, "127.0.0.1", 1080),
        ];
        assert!(executor.validate_chain(&chain).is_ok());
    }

    #[test]
    fn test_validate_chain_empty_host() {
        let executor = ChainExecutor::new(vec![]);
        let chain = vec![make_hop(ProtocolSpec::Http, "", 8080)];
        assert!(executor.validate_chain(&chain).is_err());
    }

    #[test]
    fn test_validate_chain_zero_port() {
        let executor = ChainExecutor::new(vec![]);
        let chain = vec![ProxyHopSpec {
            protocols: vec![ProtocolSpec::Http],
            endpoint: EndpointSpec {
                host: "127.0.0.1".to_string(),
                port: 0,
            },
            credentials: None,
            rule: None,
            local_bind: None,
            tls: false,
            server_name: None,
            insecure: false,
            plugins: Vec::new(),
            auth_prefix: None,
        }];
        assert!(executor.validate_chain(&chain).is_err());
    }

    // ===== Error Display Tests =====

    #[test]
    fn test_chain_error_display() {
        let err = ChainError::EmptyChain;
        assert_eq!(
            err.to_string(),
            "chain is empty, at least one hop is required"
        );

        let err = ChainError::InvalidChain {
            reason: "test reason".to_string(),
        };
        assert_eq!(err.to_string(), "invalid chain: test reason");

        let err = ChainError::ConnectFailed {
            hop_index: 0,
            endpoint: "127.0.0.1:8080".to_string(),
            source: ConnectError::ConnectionRefused,
        };
        assert!(err.to_string().contains("hop 0"));
        assert!(err.to_string().contains("127.0.0.1:8080"));
        assert!(err.to_string().contains("connection refused"));
    }

    // ===== TLS Wrapping Tests =====

    #[tokio::test]
    async fn test_tls_wrapper_called_when_hop_tls_true() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server_jh = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let (_handler, _captured) = MockHandler::new(ProtocolSpec::Http);
        let executor = ChainExecutor::new(vec![Box::new(_handler)]);

        let tls_called = Arc::new(AtomicBool::new(false));
        let tls_called_clone = tls_called.clone();

        let tls_wrapper: TlsWrapper = Box::new(move |stream, _server_name, _alpn, _insecure| {
            let called = tls_called_clone.clone();
            Box::pin(async move {
                called.store(true, Ordering::Relaxed);
                // Just pass through - don't actually do TLS in this test
                Ok(stream)
            })
        });

        let executor = executor.with_tls_wrapper(tls_wrapper);

        let mut hop = make_hop(ProtocolSpec::Http, &addr.ip().to_string(), addr.port());
        hop.tls = true;
        hop.server_name = Some("test.example.com".to_string());

        let target = make_target("example.com", 80);
        let result = executor.execute(&[hop], &target).await;

        assert!(result.is_ok());
        assert!(
            tls_called.load(Ordering::Relaxed),
            "TLS wrapper should have been called"
        );

        server_jh.abort();
    }

    #[tokio::test]
    async fn test_tls_wrapper_not_called_when_hop_tls_false() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server_jh = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let (_handler, _captured) = MockHandler::new(ProtocolSpec::Http);
        let executor = ChainExecutor::new(vec![Box::new(_handler)]);

        let tls_called = Arc::new(AtomicBool::new(false));
        let tls_called_clone = tls_called.clone();

        let tls_wrapper: TlsWrapper = Box::new(move |stream, _server_name, _alpn, _insecure| {
            let called = tls_called_clone.clone();
            Box::pin(async move {
                called.store(true, Ordering::Relaxed);
                Ok(stream)
            })
        });

        let executor = executor.with_tls_wrapper(tls_wrapper);

        let hop = make_hop(ProtocolSpec::Http, &addr.ip().to_string(), addr.port());
        // hop.tls defaults to false

        let target = make_target("example.com", 80);
        let result = executor.execute(&[hop], &target).await;

        assert!(result.is_ok());
        assert!(
            !tls_called.load(Ordering::Relaxed),
            "TLS wrapper should NOT have been called"
        );

        server_jh.abort();
    }

    #[tokio::test]
    async fn test_tls_wrapper_uses_server_name_from_hop() {
        use std::sync::Mutex;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server_jh = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let (handler, _) = MockHandler::new(ProtocolSpec::Http);
        let executor = ChainExecutor::new(vec![Box::new(handler)]);

        let captured_name = Arc::new(Mutex::new(None::<String>));
        let captured_name_clone = captured_name.clone();

        let tls_wrapper: TlsWrapper = Box::new(move |stream, server_name, _alpn, _insecure| {
            let captured = captured_name_clone.clone();
            Box::pin(async move {
                *captured.lock().unwrap() = Some(server_name);
                Ok(stream)
            })
        });

        let executor = executor.with_tls_wrapper(tls_wrapper);

        let mut hop = make_hop(ProtocolSpec::Http, &addr.ip().to_string(), addr.port());
        hop.tls = true;
        hop.server_name = Some("custom-sni.example.com".to_string());

        let target = make_target("example.com", 80);
        let result = executor.execute(&[hop], &target).await;

        assert!(result.is_ok());
        let name = captured_name.lock().unwrap().take().unwrap();
        assert_eq!(name, "custom-sni.example.com");

        server_jh.abort();
    }

    #[tokio::test]
    async fn test_tls_wrapper_falls_back_to_endpoint_host() {
        use std::sync::Mutex;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server_jh = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let (handler, _) = MockHandler::new(ProtocolSpec::Http);
        let executor = ChainExecutor::new(vec![Box::new(handler)]);

        let captured_name = Arc::new(Mutex::new(None::<String>));
        let captured_name_clone = captured_name.clone();

        let tls_wrapper: TlsWrapper = Box::new(move |stream, server_name, _alpn, _insecure| {
            let captured = captured_name_clone.clone();
            Box::pin(async move {
                *captured.lock().unwrap() = Some(server_name);
                Ok(stream)
            })
        });

        let executor = executor.with_tls_wrapper(tls_wrapper);

        // hop with no server_name - should use endpoint host
        let hop = make_hop(ProtocolSpec::Http, &addr.ip().to_string(), addr.port());
        // hop.tls defaults to false, so set it to true
        let mut hop = hop;
        hop.tls = true;
        // No server_name set - should fallback to endpoint.host

        let target = make_target("example.com", 80);
        let result = executor.execute(&[hop], &target).await;

        assert!(result.is_ok());
        let name = captured_name.lock().unwrap().take().unwrap();
        assert_eq!(name, addr.ip().to_string());

        server_jh.abort();
    }

    #[tokio::test]
    async fn test_tls_failure_propagates_as_handshake_error() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server_jh = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let (handler, _) = MockHandler::new(ProtocolSpec::Http);
        let executor = ChainExecutor::new(vec![Box::new(handler)]);

        let tls_wrapper: TlsWrapper = Box::new(|_stream, _server_name, _alpn, _insecure| {
            Box::pin(async move {
                Err(Box::<dyn std::error::Error + Send + Sync>::from(
                    "TLS handshake failed: certificate rejected",
                ))
            })
        });

        let executor = executor.with_tls_wrapper(tls_wrapper);

        let mut hop = make_hop(ProtocolSpec::Http, &addr.ip().to_string(), addr.port());
        hop.tls = true;

        let target = make_target("example.com", 80);
        let result = executor.execute(&[hop], &target).await;

        match result {
            Err(ChainError::HandshakeFailed {
                hop_index,
                protocol,
                source,
            }) => {
                assert_eq!(hop_index, 0);
                assert_eq!(protocol, "tls");
                assert!(source.to_string().contains("TLS handshake failed"));
            }
            Err(e) => panic!("expected HandshakeFailed, got: {e}"),
            Ok(_) => panic!("expected error"),
        }

        server_jh.abort();
    }

    #[tokio::test]
    async fn test_trojan_tls_hop_skips_generic_tls_wrapper() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_jh = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let (handler, _captured) = MockHandler::new(ProtocolSpec::Trojan);
        let tls_called = Arc::new(AtomicBool::new(false));
        let tls_called_clone = tls_called.clone();
        let tls_wrapper: TlsWrapper = Box::new(move |stream, _server_name, _alpn, _insecure| {
            let called = tls_called_clone.clone();
            Box::pin(async move {
                called.store(true, Ordering::Relaxed);
                Ok(stream)
            })
        });
        let executor = ChainExecutor::new(vec![Box::new(handler)]).with_tls_wrapper(tls_wrapper);

        let mut hop = make_hop_with_creds(
            ProtocolSpec::Trojan,
            &addr.ip().to_string(),
            addr.port(),
            "",
            "secret",
        );
        hop.tls = true;

        let target = make_target("example.com", 80);
        executor
            .execute(&[hop], &target)
            .await
            .expect("Trojan-owned TLS hop must execute without outer TLS wrapping");
        assert!(
            !tls_called.load(Ordering::Relaxed),
            "generic TLS wrapper must not run for Trojan-owned TLS"
        );

        server_jh.abort();
    }

    #[tokio::test]
    async fn test_trojan_insecure_without_tls_flag_is_allowed() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_jh = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let (handler, _captured) = MockHandler::new(ProtocolSpec::Trojan);
        let executor = ChainExecutor::new(vec![Box::new(handler)]);
        let mut hop = make_hop_with_creds(
            ProtocolSpec::Trojan,
            &addr.ip().to_string(),
            addr.port(),
            "",
            "secret",
        );
        hop.insecure = true;

        let target = make_target("example.com", 80);
        executor
            .execute(&[hop], &target)
            .await
            .expect("?insecure on a Trojan hop must reach the TLS-owning handler");

        server_jh.abort();
    }

    #[tokio::test]
    async fn test_insecure_without_tls_still_rejected_for_generic_protocol() {
        let (handler, _captured) = MockHandler::new(ProtocolSpec::Http);
        let executor = ChainExecutor::new(vec![Box::new(handler)]);
        let mut hop = make_hop(ProtocolSpec::Http, "127.0.0.1", 8080);
        hop.insecure = true;
        let target = make_target("example.com", 80);
        let Err(error) = executor.execute(&[hop], &target).await else {
            panic!("non-TLS protocol with ?insecure must still be rejected");
        };
        assert!(
            error
                .to_string()
                .contains("insecure=true requires tls=true"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn test_transport_owned_tls_allows_insecure_without_tls_flag() {
        for protocol in [ProtocolSpec::Quic, ProtocolSpec::Http3] {
            let (handler, _captured) = MockHandler::new(protocol);
            let executor = ChainExecutor::new(vec![Box::new(handler)]);
            let mut hop = make_hop(protocol, "127.0.0.1", 443);
            hop.insecure = true;
            executor
                .validate_chain(&[hop])
                .expect("QUIC/H3 transport owns TLS and accepts ?insecure without +tls");
        }
    }

    #[test]
    fn hop_tls_ownership_resolves_wrapper_handler_and_transport() {
        let (http_handler, _) = MockHandler::new(ProtocolSpec::Http);
        let (trojan_handler, _) = MockHandler::new(ProtocolSpec::Trojan);
        let (quic_handler, _) = MockHandler::new(ProtocolSpec::Quic);
        let executor = ChainExecutor::new(vec![
            Box::new(http_handler),
            Box::new(trojan_handler),
            Box::new(quic_handler),
        ]);

        let mut hop = make_hop(ProtocolSpec::Http, "proxy.example", 8080);
        assert_eq!(
            executor.hop_tls_ownership(&hop).unwrap(),
            HopTlsOwnership::None
        );
        hop.tls = true;
        assert_eq!(
            executor.hop_tls_ownership(&hop).unwrap(),
            HopTlsOwnership::GenericWrapper
        );

        let mut trojan = make_hop(ProtocolSpec::Trojan, "proxy.example", 443);
        assert_eq!(
            executor.hop_tls_ownership(&trojan).unwrap(),
            HopTlsOwnership::HandlerOwned(ProtocolSpec::Trojan)
        );
        trojan.tls = true;
        assert_eq!(
            executor.hop_tls_ownership(&trojan).unwrap(),
            HopTlsOwnership::HandlerOwned(ProtocolSpec::Trojan)
        );

        let mut quic = make_hop(ProtocolSpec::Quic, "proxy.example", 443);
        assert_eq!(
            executor.hop_tls_ownership(&quic).unwrap(),
            HopTlsOwnership::TransportOwned
        );
        quic.tls = true;
        assert_eq!(
            executor.hop_tls_ownership(&quic).unwrap(),
            HopTlsOwnership::TransportOwned
        );

        let mut trojan_first = make_hop(ProtocolSpec::Trojan, "proxy.example", 443);
        trojan_first.protocols = vec![ProtocolSpec::Trojan, ProtocolSpec::Http];
        assert_eq!(
            executor.hop_tls_ownership(&trojan_first).unwrap(),
            HopTlsOwnership::HandlerOwned(ProtocolSpec::Trojan)
        );

        let mut http_first = make_hop(ProtocolSpec::Http, "proxy.example", 443);
        http_first.protocols = vec![ProtocolSpec::Http, ProtocolSpec::Trojan];
        http_first.tls = true;
        assert_eq!(
            executor.hop_tls_ownership(&http_first).unwrap(),
            HopTlsOwnership::GenericWrapper
        );

        let unknown = make_hop(ProtocolSpec::Socks5, "proxy.example", 1080);
        assert!(matches!(
            executor.hop_tls_ownership(&unknown),
            Err(ChainError::InvalidChain { .. })
        ));
    }

    struct ReusingHandler {
        stream: std::sync::Mutex<Option<BoxStream>>,
    }

    impl HopHandler for ReusingHandler {
        fn protocol(&self) -> ProtocolSpec {
            ProtocolSpec::Http2
        }

        fn handshake<'a>(
            &'a self,
            _stream: BoxStream,
            _target: &'a TargetAddr,
            _hop: &'a ProxyHopSpec,
            _hop_index: usize,
        ) -> HandshakeFuture<'a> {
            Box::pin(async move { Err("handshake should be skipped on reuse".into()) })
        }

        fn try_reuse<'a>(
            &'a self,
            _target: &'a TargetAddr,
            _hop: &'a ProxyHopSpec,
            _hop_index: usize,
        ) -> ReuseFuture<'a> {
            let stream = self.stream.lock().unwrap().take();
            Box::pin(async move { Ok(stream) })
        }
    }

    #[tokio::test]
    async fn hop_zero_reuse_skips_dial_and_handshake() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let (reused_client, mut reused_peer) = tokio::io::duplex(64);
        let handler = ReusingHandler {
            stream: std::sync::Mutex::new(Some(Box::new(reused_client))),
        };
        // A closed port proves no dial happens on a reuse hit.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let hop = make_hop(ProtocolSpec::Http2, &addr.ip().to_string(), addr.port());
        let executor = ChainExecutor::new(vec![Box::new(handler)]);
        let (mut stream, metadata) = executor
            .execute_with_metadata(&[hop], &make_target("example.com", 80))
            .await
            .expect("reuse must bypass dial and handshake");
        assert_eq!(metadata.peer_addr(), None);
        reused_peer.write_all(b"ok").await.unwrap();
        let mut buf = [0u8; 2];
        stream.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"ok");
    }
}
