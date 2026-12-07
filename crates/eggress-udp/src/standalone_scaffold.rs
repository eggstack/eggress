//! Shared scaffold for the standalone UDP listeners.
//!
//! The SOCKS5-framed standalone listener and the Shadowsocks one run the same
//! listener skeleton: one accept loop, one response channel, one per-client
//! flow table, one reaper tick and one response pump. Only the datagram wire
//! format differs, so the skeleton lives here and each listener supplies a
//! StandaloneWire implementation plus its own reply encoder.
//!
//! Behaviour is deliberately identical to the two listeners this replaced: the
//! flow kinds, their receive loops, the reaper cadence, the response channel
//! capacity and every metric and log line are unchanged.

use std::borrow::Cow;
use std::collections::HashMap;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::net::UdpSocket;
use tokio::sync::mpsc::{self, Receiver, Sender};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::composed::open_composed_udp_upstream;
use crate::direct::UdpTargetFlow;
use crate::error::UdpError;
#[cfg(feature = "shadowsocks")]
use crate::flow::resolve_endpoint;
#[cfg(feature = "shadowsocks")]
use crate::flow::socks_addr_equivalent;
use crate::flow::{
    can_use_flow, close_all_flows, local_udp_bind_addr, max_standalone_flows, reap_idle_flows,
    socks_to_target_addr, target_to_socks_addr, ClientFlowState, TargetFlowEntry, UdpFlowKey,
    UdpFlowKind,
};
use crate::hop::UdpHopStack;
use crate::limits::UdpLimits;
use crate::metrics::UdpMetrics;
use crate::security::validate_standalone_target;
use crate::udp_capability::{udp_capability, UdpRelayCapability};
use crate::upstream_socks5::{open_socks5_udp_upstream, Socks5UdpUpstreamConfig};
use eggress_core::{ClientIdentity, ProtocolId};
use eggress_protocol_socks::socks5::server::SocksAddr;
use eggress_routing::{
    RouteError, RouteRequest, RouteService, SelectedRoute, SelectionReason, TransportKind,
};

/// One response datagram queued for delivery back to the client that asked for
/// it.
pub(crate) struct ResponseMsg {
    pub(crate) client: SocketAddr,
    pub(crate) target: SocksAddr,
    pub(crate) payload: Vec<u8>,
}

const RESPONSE_CHANNEL_CAPACITY: usize = 256;

/// Create the response channel shared by the accept loop, the response pump and
/// every flow receive task.
pub(crate) fn response_channel() -> (Sender<ResponseMsg>, Receiver<ResponseMsg>) {
    mpsc::channel(RESPONSE_CHANNEL_CAPACITY)
}

/// Queue one response, accounting for a saturated or closed channel.
pub(crate) fn forward_response(
    responses: &Sender<ResponseMsg>,
    msg: ResponseMsg,
    metrics: &UdpMetrics,
) {
    match responses.try_send(msg) {
        Ok(()) => {}
        Err(mpsc::error::TrySendError::Full(_)) => {
            metrics.record_dropped_response_channel_full();
            tracing::debug!("UDP response channel full; response datagram dropped");
        }
        Err(mpsc::error::TrySendError::Closed(_)) => {
            tracing::debug!("udp relay: response channel closed, dropping datagram");
        }
    }
}

/// Queue one direct-flow response.
///
/// The direct flow reply path has always counted only a saturated channel; a
/// closed one is dropped silently, so it keeps that narrower accounting.
pub(crate) fn forward_direct_response(
    responses: &Sender<ResponseMsg>,
    msg: ResponseMsg,
    metrics: &UdpMetrics,
) {
    if let Err(mpsc::error::TrySendError::Full(_)) = responses.try_send(msg) {
        metrics.record_dropped_response_channel_full();
        tracing::debug!("UDP response channel full; response datagram dropped");
    }
}

/// How a listener's spawned tasks observe listener shutdown.
#[derive(Clone)]
pub(crate) enum TaskShutdown {
    /// Race every spawned loop against the listener's cancellation token.
    Raced(CancellationToken),
    /// No token: loops end only when the response channel closes, a flow times
    /// out, or the owning flow entry drops and aborts them.
    ///
    /// Only the Shadowsocks listener detaches, so the variant disappears with
    /// that feature.
    #[cfg(feature = "shadowsocks")]
    Detached,
}

impl TaskShutdown {
    /// Await a future, or return None when the listener cancels first.
    async fn scope<F: Future>(&self, future: F) -> Option<F::Output> {
        match self {
            Self::Raced(token) => tokio::select! {
                _ = token.cancelled() => None,
                output = future => Some(output),
            },
            #[cfg(feature = "shadowsocks")]
            Self::Detached => Some(future.await),
        }
    }

    /// Await the next queued response, or None once the listener is cancelled
    /// or every sender has gone away.
    pub(crate) async fn next_message(
        &self,
        responses: &mut Receiver<ResponseMsg>,
    ) -> Option<ResponseMsg> {
        self.scope(responses.recv()).await.flatten()
    }
}

/// One decoded client datagram from a standalone listener.
pub(crate) struct DecodedRequest<'a> {
    pub(crate) target: SocksAddr,
    pub(crate) payload: Cow<'a, [u8]>,
}

/// The wire layer of one standalone UDP listener.
pub(crate) trait StandaloneWire: Send + Sync + 'static {
    /// Protocol recorded on routing requests for this listener.
    fn inbound_protocol(&self) -> ProtocolId;

    /// Decode one client datagram. Err marks a datagram that must be counted as
    /// undecodable and dropped.
    fn decode_request<'a>(
        &self,
        packet: &'a [u8],
        limits: &UdpLimits,
    ) -> Result<DecodedRequest<'a>, ()>;

    /// Decode one reply arriving from a SOCKS5 upstream relay, or None when it
    /// does not belong to the expected target.
    fn decode_socks5_reply(
        &self,
        packet: &[u8],
        expected: &SocksAddr,
    ) -> Option<(SocksAddr, Vec<u8>)>;

    /// Count one datagram accepted for routing.
    fn record_accepted(&self, bytes: usize);

    /// Count one datagram that failed to decode.
    fn record_undecodable(&self);
}

/// Listener parameters the scaffold needs; the wire layer holds everything
/// specific to one datagram format.
pub(crate) struct SessionParams {
    pub(crate) routing: Arc<dyn RouteService>,
    pub(crate) metrics: Arc<UdpMetrics>,
    pub(crate) limits: UdpLimits,
    pub(crate) listener: String,
    pub(crate) allow_private_egress: bool,
    pub(crate) direct_fallback_message: &'static str,
    pub(crate) shutdown: TaskShutdown,
}

/// Where one flow's replies go.
#[derive(Clone)]
struct ReplySink {
    client: SocketAddr,
    responses: Sender<ResponseMsg>,
    metrics: Arc<UdpMetrics>,
}

fn reply_sink(
    client: SocketAddr,
    responses: &Sender<ResponseMsg>,
    metrics: &Arc<UdpMetrics>,
) -> ReplySink {
    ReplySink {
        client,
        responses: responses.clone(),
        metrics: metrics.clone(),
    }
}

/// Run one standalone UDP listener until the cancellation token fires.
pub(crate) async fn run_standalone_session<W: StandaloneWire>(
    socket: Arc<UdpSocket>,
    wire: Arc<W>,
    responses: Sender<ResponseMsg>,
    params: SessionParams,
    cancel: CancellationToken,
) -> Result<(), UdpError> {
    let mut session = Session {
        socket,
        wire,
        responses,
        params,
        clients: HashMap::new(),
        total_target_flows: 0,
    };
    session.drive(cancel).await
}

struct Session<W: StandaloneWire> {
    socket: Arc<UdpSocket>,
    wire: Arc<W>,
    responses: Sender<ResponseMsg>,
    params: SessionParams,
    clients: HashMap<SocketAddr, ClientFlowState>,
    total_target_flows: usize,
}

/// Why the accept loop woke up.
enum Wake {
    Datagram(usize, SocketAddr),
    Reap,
}

fn reaper_tick(limits: &UdpLimits) -> tokio::time::Interval {
    // One reaper tick suffices: reap_idle_flows enforces both the per-target
    // and per-client idle timeouts, so it must run at the shorter period.
    let reap_period = limits.idle_timeout.min(limits.target_idle_timeout);
    let mut idle_tick = tokio::time::interval(reap_period);
    idle_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    idle_tick
}

impl<W: StandaloneWire> Session<W> {
    async fn drive(&mut self, cancel: CancellationToken) -> Result<(), UdpError> {
        let mut buf = vec![0u8; self.params.limits.max_datagram_size];
        let mut idle_tick = reaper_tick(&self.params.limits);

        loop {
            let wake = tokio::select! {
                result = self.socket.recv_from(&mut buf) => {
                    let (n, client_addr) = result?;
                    Wake::Datagram(n, client_addr)
                }
                _ = idle_tick.tick() => Wake::Reap,
                _ = cancel.cancelled() => {
                    break;
                }
            };

            match wake {
                Wake::Datagram(n, client_addr) => {
                    self.handle_datagram(&buf[..n], client_addr).await;
                }
                Wake::Reap => {
                    self.total_target_flows =
                        self.total_target_flows.saturating_sub(reap_idle_flows(
                            &mut self.clients,
                            &self.params.limits,
                            &self.params.metrics,
                        ));
                }
            }
        }

        self.total_target_flows = self
            .total_target_flows
            .saturating_sub(close_all_flows(&mut self.clients, &self.params.metrics));
        debug_assert_eq!(self.total_target_flows, 0);

        Ok(())
    }

    async fn handle_datagram(&mut self, packet: &[u8], client_addr: SocketAddr) {
        let decoded = match self.wire.decode_request(packet, &self.params.limits) {
            Ok(decoded) => decoded,
            Err(()) => {
                self.wire.record_undecodable();
                return;
            }
        };

        if validate_standalone_target(&decoded.target, self.params.allow_private_egress).is_err() {
            self.params.metrics.record_standalone_rejected();
            return;
        }

        self.wire.record_accepted(packet.len());

        let target = decoded.target;
        let payload = &decoded.payload;
        let route_target = socks_to_target_addr(&target);
        let route_request = RouteRequest {
            target: &route_target,
            source: Some(client_addr),
            listener: &self.params.listener,
            inbound_protocol: self.wire.inbound_protocol(),
            identity: &ClientIdentity::Anonymous,
            transport: TransportKind::Udp,
        };

        let selected = match self.params.routing.route(&route_request) {
            Ok(s) => s,
            Err(RouteError::Rejected { .. }) | Err(_) => {
                self.params.metrics.record_standalone_rejected();
                return;
            }
        };

        // Bound client bookkeeping as well as target flows. A client
        // that sends only rejected/unsupported packets must not be
        // able to grow this map without limit.
        if !self.clients.contains_key(&client_addr)
            && self.clients.len() >= max_standalone_flows(&self.params.limits)
        {
            self.params.metrics.record_standalone_rejected();
            return;
        }

        let state = self.clients.entry(client_addr).or_default();
        state.touch();

        match selected {
            SelectedRoute::Direct {
                selection_reason, ..
            } => {
                if selection_reason == SelectionReason::DirectFallback {
                    tracing::debug!(
                        target = %target.host_str(),
                        message = self.params.direct_fallback_message
                    );
                }

                let key = UdpFlowKey::Direct {
                    target: target.clone(),
                };
                if !can_use_flow(state, &key, self.total_target_flows, &self.params.limits) {
                    self.params.metrics.record_standalone_rejected();
                    return;
                }

                let was_existing = state.target_flows.contains_key(&key);
                let entry = match state.target_flows.entry(key) {
                    std::collections::hash_map::Entry::Occupied(mut e) => {
                        e.get_mut().touch();
                        e.into_mut()
                    }
                    std::collections::hash_map::Entry::Vacant(e) => {
                        match build_direct_flow(
                            self.params.allow_private_egress,
                            self.params.limits.target_idle_timeout,
                            reply_sink(client_addr, &self.responses, &self.params.metrics),
                            e.key().target().clone(),
                            self.params.shutdown.clone(),
                        )
                        .await
                        {
                            Ok(entry) => e.insert(entry),
                            Err(e) => {
                                tracing::trace!(
                                    client = %client_addr,
                                    "failed to create direct target flow: {e}"
                                );
                                self.params.metrics.record_standalone_rejected();
                                return;
                            }
                        }
                    }
                };
                if !was_existing {
                    self.total_target_flows += 1;
                }

                if let UdpFlowKind::Direct(ref f) = entry.flow {
                    if f.send(payload).await.is_err() {
                        self.params.metrics.record_standalone_rejected();
                    }
                } else {
                    tracing::error!("unexpected flow kind for Direct key");
                    self.params.metrics.record_standalone_rejected();
                }
            }
            SelectedRoute::Upstream {
                upstream,
                chain,
                pending_lease,
                ..
            } => match udp_capability(&chain) {
                UdpRelayCapability::SupportedSocks5 => {
                    let key = UdpFlowKey::Socks5Upstream {
                        target: target.clone(),
                        upstream_id: upstream.clone(),
                    };
                    if !can_use_flow(state, &key, self.total_target_flows, &self.params.limits) {
                        self.params.metrics.record_standalone_rejected();
                        drop(pending_lease);
                        return;
                    }

                    let was_existing = state.target_flows.contains_key(&key);
                    let entry = match state.target_flows.entry(key) {
                        std::collections::hash_map::Entry::Occupied(mut e) => {
                            e.get_mut().touch();
                            e.into_mut()
                        }
                        std::collections::hash_map::Entry::Vacant(e) => {
                            let hop = &chain.hops[0];
                            let upstream_config = Socks5UdpUpstreamConfig {
                                upstream_id: upstream.clone(),
                                hop: hop.clone(),
                                connect_timeout: std::time::Duration::from_secs(10),
                                udp_bind: local_udp_bind_addr(),
                                control_timeout: Some(self.params.limits.target_idle_timeout),
                            };

                            match open_socks5_udp_upstream(upstream_config, None).await {
                                Ok(upstream_assoc) => {
                                    let active_lease = pending_lease.established();
                                    let udp_socket = upstream_assoc.udp_socket.clone();
                                    let relay_addr = upstream_assoc.relay_addr;
                                    let upstream_id = upstream_assoc.upstream_id.clone();
                                    let control_cancel = upstream_assoc.control_cancel.clone();
                                    let control_task = upstream_assoc.control_task;

                                    let recv_task = spawn_socks5_upstream_recv(
                                        self.wire.clone(),
                                        udp_socket.clone(),
                                        relay_addr,
                                        reply_sink(
                                            client_addr,
                                            &self.responses,
                                            &self.params.metrics,
                                        ),
                                        target.clone(),
                                        self.params.limits.target_idle_timeout,
                                        self.params.shutdown.clone(),
                                    );

                                    self.params.metrics.record_standalone_flow_created();

                                    let flow = crate::flow::Socks5UdpTargetFlow {
                                        target: target.clone(),
                                        upstream_id,
                                        upstream_relay_addr: relay_addr,
                                        udp_socket,
                                        control_cancel,
                                        control_task,
                                        lease: active_lease,
                                        last_activity: Instant::now(),
                                    };

                                    e.insert(TargetFlowEntry {
                                        flow: UdpFlowKind::Socks5Upstream(flow),
                                        recv_task,
                                    })
                                }
                                Err(_e) => {
                                    self.params.metrics.record_standalone_rejected();
                                    drop(pending_lease);
                                    return;
                                }
                            }
                        }
                    };
                    if !was_existing {
                        self.total_target_flows += 1;
                    }

                    match &entry.flow {
                        UdpFlowKind::Socks5Upstream(f) => {
                            if let Err(_e) = f.send(&target, payload).await {
                                self.params.metrics.record_standalone_rejected();
                            }
                        }
                        other => {
                            tracing::error!(
                                "unexpected flow kind for Socks5Upstream key: {:?}",
                                std::mem::discriminant(other)
                            );
                            self.params.metrics.record_standalone_rejected();
                        }
                    }
                }
                #[cfg(feature = "shadowsocks")]
                UdpRelayCapability::SupportedShadowsocks { method, password } => {
                    let key = UdpFlowKey::ShadowsocksUpstream {
                        target: target.clone(),
                        upstream_id: upstream.clone(),
                    };
                    if !can_use_flow(state, &key, self.total_target_flows, &self.params.limits) {
                        self.params.metrics.record_standalone_rejected();
                        drop(pending_lease);
                        return;
                    }

                    let was_existing = state.target_flows.contains_key(&key);
                    let entry = match state.target_flows.entry(key) {
                        std::collections::hash_map::Entry::Occupied(mut e) => {
                            e.get_mut().touch();
                            e.into_mut()
                        }
                        std::collections::hash_map::Entry::Vacant(e) => {
                            let hop = &chain.hops[0];
                            let upstream_addr = match resolve_endpoint(&hop.endpoint).await {
                                Ok(addr) => addr,
                                Err(_) => {
                                    self.params.metrics.record_standalone_rejected();
                                    drop(pending_lease);
                                    return;
                                }
                            };

                            let udp_socket =
                                Arc::new(match UdpSocket::bind(local_udp_bind_addr()).await {
                                    Ok(socket) => socket,
                                    Err(_) => {
                                        self.params.metrics.record_standalone_rejected();
                                        drop(pending_lease);
                                        return;
                                    }
                                });

                            let flow_method = method;
                            let flow_password: Arc<[u8]> = Arc::from(password.as_bytes());
                            let flow_password_ikm: Arc<[u8]> = Arc::from(
                                eggress_protocol_shadowsocks::CipherMethod::password_key_material(
                                    &flow_password,
                                ),
                            );

                            let recv_task = spawn_shadowsocks_upstream_recv(
                                udp_socket.clone(),
                                reply_sink(client_addr, &self.responses, &self.params.metrics),
                                target.clone(),
                                flow_method,
                                flow_password_ikm.clone(),
                                self.params.limits.target_idle_timeout,
                                self.params.shutdown.clone(),
                            );

                            let active_lease = pending_lease.established();

                            self.params.metrics.record_standalone_flow_created();

                            let flow = crate::flow::ShadowsocksUdpTargetFlow {
                                target: target.clone(),
                                upstream_id: upstream.clone(),
                                upstream_addr,
                                udp_socket,
                                method,
                                password: flow_password,
                                password_ikm: flow_password_ikm,
                                lease: active_lease,
                                last_activity: Instant::now(),
                            };

                            e.insert(TargetFlowEntry {
                                flow: UdpFlowKind::ShadowsocksUpstream(flow),
                                recv_task,
                            })
                        }
                    };
                    if !was_existing {
                        self.total_target_flows += 1;
                    }

                    match &entry.flow {
                        UdpFlowKind::ShadowsocksUpstream(f) => {
                            if let Err(_e) = f.send(&target, payload).await {
                                self.params.metrics.record_standalone_rejected();
                            }
                        }
                        other => {
                            tracing::error!(
                                "unexpected flow kind for ShadowsocksUpstream key: {:?}",
                                std::mem::discriminant(other)
                            );
                            self.params.metrics.record_standalone_rejected();
                        }
                    }
                }
                UdpRelayCapability::SupportedComposed => {
                    let key = UdpFlowKey::Composed {
                        target: target.clone(),
                        upstream_id: upstream.clone(),
                    };
                    if !can_use_flow(state, &key, self.total_target_flows, &self.params.limits) {
                        self.params.metrics.record_standalone_rejected();
                        drop(pending_lease);
                        return;
                    }

                    let active_lease = pending_lease.established();
                    let was_existing = state.target_flows.contains_key(&key);
                    let entry = match state.target_flows.entry(key) {
                        std::collections::hash_map::Entry::Occupied(mut e) => {
                            e.get_mut().touch();
                            e.into_mut()
                        }
                        std::collections::hash_map::Entry::Vacant(e) => {
                            let flow = match open_composed_udp_upstream(
                                upstream.clone(),
                                (*chain).clone(),
                                local_udp_bind_addr(),
                                active_lease,
                            )
                            .await
                            {
                                Ok(flow) => flow,
                                Err(_) => {
                                    self.params.metrics.record_standalone_rejected();
                                    return;
                                }
                            };
                            let recv_task = spawn_composed_recv(
                                flow.socket.clone(),
                                flow.stack.clone(),
                                reply_sink(client_addr, &self.responses, &self.params.metrics),
                                self.params.limits.target_idle_timeout,
                                self.params.shutdown.clone(),
                            );
                            self.params.metrics.record_standalone_flow_created();
                            e.insert(TargetFlowEntry {
                                flow: UdpFlowKind::Composed(flow),
                                recv_task,
                            })
                        }
                    };
                    if !was_existing {
                        self.total_target_flows += 1;
                    }

                    if let UdpFlowKind::Composed(flow) = &mut entry.flow {
                        if flow.send(&target, payload).await.is_err() {
                            self.params.metrics.record_standalone_rejected();
                        }
                    } else {
                        self.params.metrics.record_standalone_rejected();
                    }
                }
                UdpRelayCapability::UnsupportedProtocol { .. } => {
                    self.params.metrics.record_standalone_rejected();
                    drop(pending_lease);
                }
                UdpRelayCapability::UnsupportedMultiHop => {
                    self.params.metrics.record_standalone_rejected();
                    drop(pending_lease);
                }
            },
        }
    }
}

/// Open a direct target flow and start its receive loop.
async fn build_direct_flow(
    allow_private_egress: bool,
    idle_timeout: Duration,
    sink: ReplySink,
    target: SocksAddr,
    shutdown: TaskShutdown,
) -> Result<TargetFlowEntry, UdpError> {
    let flow =
        UdpTargetFlow::new(target.clone(), local_udp_bind_addr(), allow_private_egress).await?;
    let recv_task = spawn_direct_recv(
        flow.socket.clone(),
        sink.clone(),
        target,
        idle_timeout,
        shutdown,
    );

    sink.metrics.record_standalone_flow_created();

    Ok(TargetFlowEntry {
        flow: UdpFlowKind::Direct(flow),
        recv_task,
    })
}

fn spawn_direct_recv(
    socket: Arc<UdpSocket>,
    sink: ReplySink,
    target: SocksAddr,
    idle_timeout: Duration,
    shutdown: TaskShutdown,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut recv_buf = vec![0u8; 65535];
        loop {
            let Some(result) = shutdown
                .scope(tokio::time::timeout(
                    idle_timeout,
                    socket.recv(&mut recv_buf),
                ))
                .await
            else {
                break;
            };
            let Ok(Ok(n)) = result else { break };
            let payload = recv_buf[..n].to_vec();
            forward_direct_response(
                &sink.responses,
                ResponseMsg {
                    client: sink.client,
                    target: target.clone(),
                    payload,
                },
                &sink.metrics,
            );
        }
    })
}

fn spawn_socks5_upstream_recv<W: StandaloneWire>(
    wire: Arc<W>,
    socket: Arc<UdpSocket>,
    relay_addr: SocketAddr,
    sink: ReplySink,
    target: SocksAddr,
    idle_timeout: Duration,
    shutdown: TaskShutdown,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut recv_buf = vec![0u8; 65535];
        loop {
            let Some(result) = shutdown
                .scope(tokio::time::timeout(
                    idle_timeout,
                    socket.recv_from(&mut recv_buf),
                ))
                .await
            else {
                break;
            };
            let Ok(Ok((n, peer))) = result else { break };
            if peer != relay_addr {
                tracing::trace!(%peer, %relay_addr, "discarding UDP response from unexpected peer");
                continue;
            }
            if let Some((response_target, response_payload)) =
                wire.decode_socks5_reply(&recv_buf[..n], &target)
            {
                forward_response(
                    &sink.responses,
                    ResponseMsg {
                        client: sink.client,
                        target: response_target,
                        payload: response_payload,
                    },
                    &sink.metrics,
                );
            }
        }
    })
}

#[cfg(feature = "shadowsocks")]
fn spawn_shadowsocks_upstream_recv(
    socket: Arc<UdpSocket>,
    sink: ReplySink,
    target: SocksAddr,
    method: eggress_protocol_shadowsocks::CipherMethod,
    password_ikm: Arc<[u8]>,
    idle_timeout: Duration,
    shutdown: TaskShutdown,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut recv_buf = vec![0u8; 65535];
        loop {
            let Some(result) = shutdown
                .scope(tokio::time::timeout(
                    idle_timeout,
                    socket.recv_from(&mut recv_buf),
                ))
                .await
            else {
                break;
            };
            let Ok(Ok((n, _peer))) = result else { break };
            if let Ok((resp_target, resp_payload)) =
                eggress_protocol_shadowsocks::udp::decode_udp_packet_with_ikm(
                    method,
                    &password_ikm,
                    &recv_buf[..n],
                )
            {
                let resp_socks_addr = target_to_socks_addr(&resp_target);
                if socks_addr_equivalent(&resp_socks_addr, &target) {
                    forward_response(
                        &sink.responses,
                        ResponseMsg {
                            client: sink.client,
                            target: resp_socks_addr,
                            payload: resp_payload,
                        },
                        &sink.metrics,
                    );
                } else {
                    tracing::trace!(
                        "shadowsocks upstream response target mismatch: expected {:?}, got {:?}",
                        target,
                        resp_target
                    );
                }
            }
        }
    })
}

fn spawn_composed_recv(
    socket: Arc<UdpSocket>,
    stack: UdpHopStack,
    sink: ReplySink,
    idle_timeout: Duration,
    shutdown: TaskShutdown,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut recv_buf = vec![0u8; 65535];
        loop {
            let Some(result) = shutdown
                .scope(tokio::time::timeout(
                    idle_timeout,
                    socket.recv_from(&mut recv_buf),
                ))
                .await
            else {
                break;
            };
            let Ok(Ok((n, _peer))) = result else { break };
            if let Ok((target, payload)) = stack.decode_response(&recv_buf[..n]) {
                forward_response(
                    &sink.responses,
                    ResponseMsg {
                        client: sink.client,
                        target: target_to_socks_addr(&target),
                        payload,
                    },
                    &sink.metrics,
                );
            }
        }
    })
}
