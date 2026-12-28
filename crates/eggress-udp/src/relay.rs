use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::assoc::UdpAssociation;
use crate::codec::{decode_packet, encode_socks5_udp_datagram};
use crate::composed::open_composed_udp_upstream;
use crate::direct::UdpTargetFlow;
use crate::error::UdpError;
use crate::flow::{socks_addr_equivalent, TargetFlowEntry, UdpFlowKey, UdpFlowKind};
use crate::limits::UdpLimits;
use crate::metrics::UdpMetrics;
use crate::registry::UdpAssociationRegistry;
use crate::udp_capability::{udp_capability, UdpRelayCapability};
use crate::upstream_socks5::{open_socks5_udp_upstream, Socks5UdpUpstreamConfig};
use eggress_core::{ClientIdentity, ProtocolId, TargetAddr, TargetHost};
use eggress_protocol_socks::socks5::server::SocksAddr;
use eggress_routing::{
    RouteError, RouteRequest, RouteService, SelectedRoute, SelectionReason, TransportKind,
};

pub struct RelayConfig {
    pub routing: Arc<dyn RouteService>,
    pub udp_metrics: Arc<UdpMetrics>,
    pub limits: UdpLimits,
    pub listener: String,
    pub generation: u64,
    pub identity: ClientIdentity,
    pub client_tcp_peer: Option<SocketAddr>,
    pub registry: Arc<UdpAssociationRegistry>,
    /// Allow private targets for callers that explicitly permit private egress.
    pub allow_private_egress: bool,
    pub upstream_connect_timeout: std::time::Duration,
    pub upstream_udp_bind: std::net::SocketAddr,
}

struct ResponseMsg {
    target: SocksAddr,
    payload: Vec<u8>,
}

const RESPONSE_CHANNEL_CAPACITY: usize = 256;

fn reap_idle_flows(
    flows: &mut HashMap<UdpFlowKey, TargetFlowEntry>,
    now: Instant,
    timeout: std::time::Duration,
    metrics: &UdpMetrics,
) {
    flows.retain(|_, entry| {
        let keep = now.duration_since(entry.last_activity()) < timeout;
        if !keep {
            entry.recv_task.abort();
            match &entry.flow {
                UdpFlowKind::Socks5Upstream(ref u) => {
                    u.control_cancel.cancel();
                    u.control_task.abort();
                }
                #[cfg(feature = "shadowsocks")]
                UdpFlowKind::ShadowsocksUpstream(_) => {}
                UdpFlowKind::Direct(_) => {}
                UdpFlowKind::Composed(ref c) => {
                    for cancel in &c.control_cancels {
                        cancel.cancel();
                    }
                    for task in &c.control_tasks {
                        task.abort();
                    }
                }
            }
            metrics.record_target_flow_timeout();
        }
        keep
    });
}

async fn handle_client_datagram(
    packet: &[u8],
    client_addr: SocketAddr,
    flows: &mut HashMap<UdpFlowKey, TargetFlowEntry>,
    config: &RelayConfig,
    response_tx: &mpsc::Sender<ResponseMsg>,
    _association: &UdpAssociation,
    cancel: &CancellationToken,
) -> Result<(), UdpError> {
    let request = match decode_packet(packet, &config.limits) {
        Ok(r) => r,
        Err(_e) => {
            config.udp_metrics.record_decode_error();
            return Ok(());
        }
    };

    if let Err(_e) =
        crate::security::validate_standalone_target(&request.target, config.allow_private_egress)
    {
        config.udp_metrics.record_dropped();
        return Ok(());
    }

    let target_addr = socks_to_target_addr(&request.target);
    let route_request = RouteRequest {
        target: &target_addr,
        source: Some(client_addr),
        listener: &config.listener,
        inbound_protocol: ProtocolId::Socks5,
        identity: &config.identity,
        transport: TransportKind::Udp,
    };

    let selected = match config.routing.route(&route_request) {
        Ok(selected) => selected,
        Err(RouteError::Rejected { .. }) | Err(_) => {
            config.udp_metrics.record_dropped();
            return Ok(());
        }
    };

    match selected {
        SelectedRoute::Direct {
            selection_reason, ..
        } => {
            if selection_reason == SelectionReason::DirectFallback {
                tracing::debug!(
                    target = %request.target.host_str(),
                    "UDP using direct fallback"
                );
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
                    target: request.target.clone(),
                    upstream_id: upstream.clone(),
                };

                if flows.len() >= config.limits.max_targets_per_association
                    && !flows.contains_key(&key)
                {
                    config.udp_metrics.record_dropped();
                    drop(pending_lease);
                    return Ok(());
                }

                let entry = match flows.entry(key) {
                    std::collections::hash_map::Entry::Occupied(mut e) => {
                        e.get_mut().touch();
                        e.into_mut()
                    }
                    std::collections::hash_map::Entry::Vacant(e) => {
                        let hop = &chain.hops[0];
                        let upstream_config = Socks5UdpUpstreamConfig {
                            upstream_id: upstream.clone(),
                            hop: hop.clone(),
                            connect_timeout: config.upstream_connect_timeout,
                            udp_bind: config.upstream_udp_bind,
                            control_timeout: Some(config.limits.target_idle_timeout),
                        };

                        match open_socks5_udp_upstream(upstream_config, None).await {
                            Ok(upstream_assoc) => {
                                let active_lease = pending_lease.established();
                                let target = request.target.clone();
                                let udp_socket = upstream_assoc.udp_socket.clone();
                                let relay_addr = upstream_assoc.relay_addr;
                                let upstream_id = upstream_assoc.upstream_id.clone();
                                let control_cancel = upstream_assoc.control_cancel.clone();
                                let control_task = upstream_assoc.control_task;

                                let flow_response_tx = response_tx.clone();
                                let flow_metrics = config.udp_metrics.clone();
                                let flow_target = target.clone();
                                let flow_socket = udp_socket.clone();
                                let flow_cancel = cancel.clone();

                                let recv_task = tokio::spawn(async move {
                                    let mut recv_buf = [0u8; 65535];
                                    loop {
                                        let result = tokio::select! {
                                            _ = flow_cancel.cancelled() => break,
                                            result = flow_socket.recv_from(&mut recv_buf) => result,
                                        };
                                        let Ok((n, peer)) = result else { break };
                                        if peer != relay_addr {
                                            tracing::trace!(%peer, %relay_addr, "discarding UDP response from unexpected peer");
                                            continue;
                                        }
                                        if let Ok(upstream_resp) = eggress_protocol_socks::socks5::udp_codec::decode_socks5_udp_datagram(&recv_buf[..n]) {
                                            if socks_addr_equivalent(&upstream_resp.target, &flow_target) {
                                                match flow_response_tx.try_send(ResponseMsg {
                                                    target: upstream_resp.target.clone(),
                                                    payload: upstream_resp.payload.to_vec(),
                                                }) {
                                                    Ok(()) => {},
                                                    Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                                                        flow_metrics.record_dropped_response_channel_full();
                                                        tracing::debug!("UDP response channel full; response datagram dropped");
                                                    }
                                                    Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                                                        tracing::debug!("udp relay: response channel closed, dropping datagram");
                                                    }
                                                }
                                            } else {
                                                tracing::trace!(
                                                    "upstream response target mismatch: expected {:?}, got {:?}",
                                                    flow_target,
                                                    upstream_resp.target
                                                );
                                            }
                                        }
                                    }
                                });

                                config.udp_metrics.record_target_flow_created();

                                let flow = crate::flow::Socks5UdpTargetFlow {
                                    target: request.target.clone(),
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
                                config.udp_metrics.record_dropped();
                                drop(pending_lease);
                                return Ok(());
                            }
                        }
                    }
                };

                match &entry.flow {
                    UdpFlowKind::Socks5Upstream(f) => {
                        if let Err(_e) = f.send(&request.target, request.payload).await {
                            config.udp_metrics.record_dropped();
                            return Ok(());
                        }
                    }
                    other => {
                        tracing::error!(
                            "unexpected flow kind for Socks5Upstream key: {:?}",
                            std::mem::discriminant(other)
                        );
                        config.udp_metrics.record_dropped();
                        return Ok(());
                    }
                }

                config
                    .udp_metrics
                    .record_packet_up(request.payload.len() as u64);
                return Ok(());
            }
            #[cfg(feature = "shadowsocks")]
            UdpRelayCapability::SupportedShadowsocks { method, password } => {
                let key = UdpFlowKey::ShadowsocksUpstream {
                    target: request.target.clone(),
                    upstream_id: upstream.clone(),
                };

                if flows.len() >= config.limits.max_targets_per_association
                    && !flows.contains_key(&key)
                {
                    config.udp_metrics.record_dropped();
                    drop(pending_lease);
                    return Ok(());
                }

                let entry = match flows.entry(key) {
                    std::collections::hash_map::Entry::Occupied(mut e) => {
                        e.get_mut().touch();
                        e.into_mut()
                    }
                    std::collections::hash_map::Entry::Vacant(e) => {
                        let hop = &chain.hops[0];
                        let upstream_addr = crate::flow::resolve_endpoint(&hop.endpoint).await?;

                        let udp_socket = Arc::new(
                            UdpSocket::bind(crate::upstream_socks5::effective_udp_bind(
                                config.upstream_udp_bind,
                                &upstream_addr,
                            ))
                            .await
                            .map_err(|e| UdpError::Other(e.to_string()))?,
                        );

                        let flow_response_tx = response_tx.clone();
                        let flow_metrics = config.udp_metrics.clone();
                        let flow_target = request.target.clone();
                        let flow_socket = udp_socket.clone();
                        let flow_method = method;
                        let flow_password: Arc<[u8]> = Arc::from(password.as_bytes());
                        let flow_password_ikm: Arc<[u8]> = Arc::from(
                            eggress_protocol_shadowsocks::CipherMethod::password_key_material(
                                &flow_password,
                            ),
                        );
                        let flow_password_ikm_for_recv = flow_password_ikm.clone();
                        let flow_cancel = cancel.clone();

                        let recv_task = tokio::spawn(async move {
                            let mut recv_buf = [0u8; 65535];
                            loop {
                                let result = tokio::select! {
                                    _ = flow_cancel.cancelled() => break,
                                    result = flow_socket.recv_from(&mut recv_buf) => result,
                                };
                                let Ok((n, _peer)) = result else { break };
                                if let Ok((resp_target, resp_payload)) =
                                    eggress_protocol_shadowsocks::udp::decode_udp_packet_with_ikm(
                                        flow_method,
                                        &flow_password_ikm_for_recv,
                                        &recv_buf[..n],
                                    )
                                {
                                    let resp_socks_addr = target_to_socks_addr(&resp_target);
                                    if socks_addr_equivalent(&resp_socks_addr, &flow_target) {
                                        match flow_response_tx.try_send(ResponseMsg {
                                            target: resp_socks_addr,
                                            payload: resp_payload,
                                        }) {
                                            Ok(()) => {}
                                            Err(tokio::sync::mpsc::error::TrySendError::Full(
                                                _,
                                            )) => {
                                                flow_metrics.record_dropped_response_channel_full();
                                                tracing::debug!("UDP response channel full; response datagram dropped");
                                            }
                                            Err(
                                                tokio::sync::mpsc::error::TrySendError::Closed(_),
                                            ) => {
                                                tracing::debug!("udp relay: response channel closed, dropping datagram");
                                            }
                                        }
                                    } else {
                                        tracing::trace!(
                                            "shadowsocks upstream response target mismatch: expected {:?}, got {:?}",
                                            flow_target,
                                            resp_target
                                        );
                                    }
                                }
                            }
                        });

                        let active_lease = pending_lease.established();

                        config.udp_metrics.record_target_flow_created();

                        let flow = crate::flow::ShadowsocksUdpTargetFlow {
                            target: request.target.clone(),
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

                match &entry.flow {
                    UdpFlowKind::ShadowsocksUpstream(f) => {
                        if let Err(_e) = f.send(&request.target, request.payload).await {
                            config.udp_metrics.record_dropped();
                            return Ok(());
                        }
                    }
                    other => {
                        tracing::error!(
                            "unexpected flow kind for ShadowsocksUpstream key: {:?}",
                            std::mem::discriminant(other)
                        );
                        config.udp_metrics.record_dropped();
                        return Ok(());
                    }
                }

                config
                    .udp_metrics
                    .record_packet_up(request.payload.len() as u64);
                return Ok(());
            }
            UdpRelayCapability::SupportedComposed => {
                let key = UdpFlowKey::Composed {
                    target: request.target.clone(),
                    upstream_id: upstream.clone(),
                };
                if flows.len() >= config.limits.max_targets_per_association
                    && !flows.contains_key(&key)
                {
                    config.udp_metrics.record_dropped();
                    drop(pending_lease);
                    return Ok(());
                }

                let entry = match flows.entry(key) {
                    std::collections::hash_map::Entry::Occupied(mut e) => {
                        e.get_mut().touch();
                        e.into_mut()
                    }
                    std::collections::hash_map::Entry::Vacant(e) => {
                        let flow = match open_composed_udp_upstream(
                            upstream.clone(),
                            (*chain).clone(),
                            config.upstream_udp_bind,
                            pending_lease.established(),
                        )
                        .await
                        {
                            Ok(flow) => flow,
                            Err(error) => {
                                tracing::debug!(%error, "failed to create composed UDP flow");
                                config.udp_metrics.record_dropped();
                                return Ok(());
                            }
                        };
                        let flow_socket = flow.socket.clone();
                        let flow_stack = flow.stack.clone();
                        let flow_response_tx = response_tx.clone();
                        let flow_metrics = config.udp_metrics.clone();
                        let flow_cancel = cancel.clone();
                        let recv_task = tokio::spawn(async move {
                            let mut recv_buf = [0u8; 65535];
                            loop {
                                let result = tokio::select! {
                                    _ = flow_cancel.cancelled() => break,
                                    result = flow_socket.recv_from(&mut recv_buf) => result,
                                };
                                let Ok((n, _peer)) = result else { break };
                                if let Ok((target, payload)) =
                                    flow_stack.decode_response(&recv_buf[..n])
                                {
                                    match flow_response_tx.try_send(ResponseMsg {
                                        target: target_to_socks_addr(&target),
                                        payload,
                                    }) {
                                        Ok(()) => {}
                                        Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                                            flow_metrics.record_dropped_response_channel_full();
                                            tracing::debug!("UDP response channel full; response datagram dropped");
                                        }
                                        Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                                            tracing::debug!("udp relay: response channel closed, dropping datagram");
                                        }
                                    }
                                }
                            }
                        });
                        config.udp_metrics.record_target_flow_created();
                        e.insert(TargetFlowEntry {
                            flow: UdpFlowKind::Composed(flow),
                            recv_task,
                        })
                    }
                };

                if let UdpFlowKind::Composed(flow) = &mut entry.flow {
                    if flow.send(&request.target, request.payload).await.is_err() {
                        config.udp_metrics.record_dropped();
                        return Ok(());
                    }
                } else {
                    config.udp_metrics.record_dropped();
                    return Ok(());
                }
                config
                    .udp_metrics
                    .record_packet_up(request.payload.len() as u64);
                return Ok(());
            }
            UdpRelayCapability::UnsupportedProtocol { .. } => {
                config.udp_metrics.record_dropped();
                drop(pending_lease);
                return Ok(());
            }
            UdpRelayCapability::UnsupportedMultiHop => {
                config.udp_metrics.record_dropped();
                drop(pending_lease);
                return Ok(());
            }
        },
    }

    let key = UdpFlowKey::Direct {
        target: request.target.clone(),
    };

    if flows.len() >= config.limits.max_targets_per_association && !flows.contains_key(&key) {
        config.udp_metrics.record_dropped();
        return Ok(());
    }

    let entry = match flows.entry(key) {
        std::collections::hash_map::Entry::Occupied(mut e) => {
            e.get_mut().touch();
            e.into_mut()
        }
        std::collections::hash_map::Entry::Vacant(e) => {
            // The post-DNS destination policy runs here: a domain whose
            // answers are all private/reserved fails closed and drops this
            // datagram instead of creating a flow.
            let flow = match UdpTargetFlow::new(
                request.target.clone(),
                config.upstream_udp_bind,
                config.allow_private_egress,
            )
            .await
            {
                Ok(flow) => flow,
                Err(error) => {
                    tracing::debug!(%error, "failed to create direct UDP target flow");
                    config.udp_metrics.record_dropped();
                    return Ok(());
                }
            };

            let target_addr_clone = request.target.clone();
            let flow_response_tx = response_tx.clone();
            let flow_metrics = config.udp_metrics.clone();
            let flow_socket = flow.socket.clone();
            let flow_cancel = cancel.clone();

            let recv_task = tokio::spawn(async move {
                let mut recv_buf = Box::new([0u8; 65535]);
                loop {
                    let result = tokio::select! {
                        _ = flow_cancel.cancelled() => break,
                        result = flow_socket.recv(&mut recv_buf[..]) => result,
                    };
                    let Ok(n) = result else { break };
                    let payload = recv_buf[..n].to_vec();
                    match flow_response_tx.try_send(ResponseMsg {
                        target: target_addr_clone.clone(),
                        payload,
                    }) {
                        Ok(()) => {}
                        Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                            flow_metrics.record_dropped_response_channel_full();
                            tracing::debug!("UDP response channel full; response datagram dropped");
                        }
                        Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                            tracing::debug!(
                                "udp relay: response channel closed, dropping datagram"
                            );
                        }
                    }
                }
            });

            config.udp_metrics.record_target_flow_created();

            e.insert(TargetFlowEntry {
                flow: UdpFlowKind::Direct(flow),
                recv_task,
            })
        }
    };

    if let UdpFlowKind::Direct(ref f) = entry.flow {
        if let Err(_e) = f.send(request.payload).await {
            config.udp_metrics.record_dropped();
            return Ok(());
        }
    }

    config
        .udp_metrics
        .record_packet_up(request.payload.len() as u64);
    Ok(())
}

pub async fn udp_relay_loop(
    relay_socket: Arc<UdpSocket>,
    association: Arc<UdpAssociation>,
    config: RelayConfig,
    cancel: CancellationToken,
) -> Result<(), UdpError> {
    let mut buf = vec![0u8; config.limits.max_datagram_size];
    let mut flows = RelayFlows::new(Arc::clone(&config.udp_metrics));

    let (response_tx, mut response_rx) = mpsc::channel::<ResponseMsg>(RESPONSE_CHANNEL_CAPACITY);
    let mut response_buf = Vec::new();

    let mut idle_tick = tokio::time::interval(config.limits.idle_timeout);
    idle_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut target_cleanup_tick = tokio::time::interval(config.limits.target_idle_timeout);
    target_cleanup_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    config.udp_metrics.record_association_created();

    let assoc_id = association.id;
    let registry = config.registry.clone();

    // Abort/panic-safe cleanup: if the task running the loop below is
    // aborted mid-await or panics, the inline cleanup after it would never
    // run and the registry slot would stay consumed until process exit.
    // The guard releases the slot (and closes the association) unconditionally.
    let mut cleanup_guard = RelayCleanupGuard {
        registry: Arc::clone(&registry),
        metrics: Arc::clone(&config.udp_metrics),
        association: Arc::clone(&association),
        assoc_id: Some(assoc_id),
    };

    let result = (async {
        loop {
            tokio::select! {
                _ = idle_tick.tick() => {
                    if association.last_activity().elapsed() >= config.limits.idle_timeout {
                        tracing::debug!(
                            association_id = ?assoc_id,
                            "UDP association idle timeout"
                        );
                        config.udp_metrics.record_association_timeout();
                        break;
                    }
                }
                _ = target_cleanup_tick.tick() => {
                    let now = Instant::now();
                    reap_idle_flows(&mut flows, now, config.limits.target_idle_timeout, &config.udp_metrics);
                }
                result = relay_socket.recv_from(&mut buf) => {
                    let (n, client_addr) = result?;

                    if config.limits.client_pin {
                        if let Err(e) = association.pin_client_addr(client_addr) {
                            tracing::trace!(
                                association_id = ?assoc_id,
                                client_addr = %client_addr,
                                "rejecting packet from unpinned client: {e}"
                            );
                            config.udp_metrics.record_dropped();
                            continue;
                        }
                    } else {
                        association.record_client_addr(client_addr);
                    }

                    if let Err(e) = handle_client_datagram(
                        &buf[..n],
                        client_addr,
                        &mut flows,
                        &config,
                        &response_tx,
                        &association,
                        &cancel,
                    ).await {
                        tracing::trace!(
                            association_id = ?assoc_id,
                            "datagram handling error: {e}"
                        );
                    } else {
                        association.touch();
                    }
                }
                Some(msg) = response_rx.recv() => {
                    if let Some(client_addr) = association.client_udp_addr() {
                        response_buf.clear();
                        match encode_socks5_udp_datagram(
                            &msg.target,
                            &msg.payload,
                            &mut response_buf,
                        ) {
                            Ok(()) => match relay_socket.send_to(&response_buf, client_addr).await {
                                Ok(_) => config.udp_metrics.record_packet_down(msg.payload.len() as u64),
                                Err(error) => {
                                    tracing::debug!(%error, client = %client_addr, "failed to send UDP response");
                                    config.udp_metrics.record_dropped_send_error();
                                }
                            },
                            Err(error) => {
                                tracing::debug!(%error, "failed to encode UDP response");
                                config.udp_metrics.record_dropped_encode_error();
                            }
                        }
                    }
                }
                _ = cancel.cancelled() => {
                    break;
                }
            }
        }

        Ok::<(), UdpError>(())
    })
    .await;

    config.udp_metrics.record_association_closed();
    flows.finish();

    association.close();
    cleanup_guard.disarm();
    registry.remove(assoc_id).await;

    result
}

/// Association flow map with drop-time metric accounting.
///
/// Target entries are inserted after `record_target_flow_created` and removed
/// either by `reap_idle_flows` (which records the timeout) or by
/// `finish` on the normal cleanup path. If the relay future is aborted or
/// panics, `Drop` drains whatever remains and records each close so
/// `target_flows_active` cannot stay elevated.
struct RelayFlows {
    entries: HashMap<UdpFlowKey, TargetFlowEntry>,
    metrics: Arc<UdpMetrics>,
}

impl RelayFlows {
    fn new(metrics: Arc<UdpMetrics>) -> Self {
        Self {
            entries: HashMap::new(),
            metrics,
        }
    }

    fn finish(&mut self) {
        for (_, entry) in self.entries.drain() {
            drop(entry);
            self.metrics.record_target_flow_closed();
        }
    }
}

impl Drop for RelayFlows {
    fn drop(&mut self) {
        self.finish();
    }
}

impl std::ops::Deref for RelayFlows {
    type Target = HashMap<UdpFlowKey, TargetFlowEntry>;

    fn deref(&self) -> &Self::Target {
        &self.entries
    }
}

impl std::ops::DerefMut for RelayFlows {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.entries
    }
}

/// Drop-guard releasing an association's registry slot unconditionally.
///
/// Normal completion disarms the guard and performs full inline cleanup
/// (flow teardown, metrics, async removal). On abort or panic the `Drop`
/// impl still closes the association, records closure metrics, and removes
/// the registry slot so global/per-listener association limits cannot be
/// permanently exhausted by leaked slots.
struct RelayCleanupGuard {
    registry: Arc<UdpAssociationRegistry>,
    metrics: Arc<UdpMetrics>,
    association: Arc<UdpAssociation>,
    assoc_id: Option<crate::assoc::UdpAssociationId>,
}

impl RelayCleanupGuard {
    fn disarm(&mut self) {
        self.assoc_id = None;
    }
}

impl Drop for RelayCleanupGuard {
    fn drop(&mut self) {
        let Some(assoc_id) = self.assoc_id.take() else {
            return;
        };
        // Normal-path cleanup did not run: emulate its essential effects.
        self.metrics.record_association_closed();
        self.association.close();
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                let registry = Arc::clone(&self.registry);
                handle.spawn(async move {
                    registry.remove(assoc_id).await;
                });
            }
            Err(_) => {
                // No runtime (teardown path): best-effort synchronous removal.
                self.registry.try_remove_now(assoc_id);
            }
        }
    }
}

fn socks_to_target_addr(addr: &SocksAddr) -> TargetAddr {
    match addr {
        SocksAddr::IPv4(octets, port) => TargetAddr {
            host: TargetHost::Ip(std::net::IpAddr::V4((*octets).into())),
            port: *port,
        },
        SocksAddr::IPv6(octets, port) => TargetAddr {
            host: TargetHost::Ip(std::net::IpAddr::V6((*octets).into())),
            port: *port,
        },
        SocksAddr::Domain(domain, port) => TargetAddr {
            host: TargetHost::Domain(domain.clone()),
            port: *port,
        },
    }
}

fn target_to_socks_addr(target: &TargetAddr) -> SocksAddr {
    match &target.host {
        TargetHost::Ip(std::net::IpAddr::V4(ip)) => SocksAddr::IPv4(ip.octets(), target.port),
        TargetHost::Ip(std::net::IpAddr::V6(ip)) => SocksAddr::IPv6(ip.octets(), target.port),
        TargetHost::Domain(domain) => SocksAddr::Domain(domain.clone(), target.port),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assoc::UdpAssociationId;
    use crate::limits::UdpLimits;
    use crate::metrics::UdpMetrics;
    use crate::registry::UdpAssociationRegistry;
    use eggress_core::UpstreamId;
    use eggress_routing::lease::PendingLease;
    use eggress_routing::upstream::{GroupFallback, UpstreamGroup, UpstreamRuntime};
    use eggress_routing::{
        CompiledRule, MatchExpr, RouteActionSpec, Router, RuleId, UpstreamGroupId,
    };
    use std::sync::atomic::Ordering;

    fn test_addr() -> SocketAddr {
        "127.0.0.1:1080".parse().unwrap()
    }

    fn test_assoc() -> Arc<UdpAssociation> {
        Arc::new(UdpAssociation::new(
            UdpAssociationId(1),
            "test".to_string(),
            test_addr(),
            ClientIdentity::Anonymous,
            1,
        ))
    }

    fn test_registry() -> Arc<UdpAssociationRegistry> {
        Arc::new(UdpAssociationRegistry::new(UdpLimits::default()))
    }

    fn direct_router() -> Arc<dyn RouteService> {
        Arc::new(Router::new(vec![], RouteActionSpec::Direct))
    }

    fn reject_router() -> Arc<dyn RouteService> {
        let rules = vec![CompiledRule {
            id: RuleId(std::sync::Arc::from("reject-all")),
            matcher: eggress_routing::MatchExpr::Any,
            action: RouteActionSpec::Reject(eggress_core::RejectReason::AccessDenied),
        }];
        Arc::new(Router::new(rules, RouteActionSpec::Direct))
    }

    fn relay_config(routing: Arc<dyn RouteService>) -> RelayConfig {
        RelayConfig {
            routing,
            udp_metrics: Arc::new(UdpMetrics::new()),
            limits: UdpLimits::default(),
            listener: "test".to_string(),
            generation: 1,
            identity: ClientIdentity::Anonymous,
            client_tcp_peer: Some(test_addr()),
            registry: test_registry(),
            allow_private_egress: true,
            upstream_connect_timeout: std::time::Duration::from_secs(10),
            upstream_udp_bind: "127.0.0.1:0".parse().unwrap(),
        }
    }

    fn ipv4_socks5_packet(target: [u8; 4], port: u16, payload: &[u8]) -> Vec<u8> {
        let mut pkt = vec![0x00, 0x00, 0x00, 0x01];
        pkt.extend_from_slice(&target);
        pkt.extend_from_slice(&port.to_be_bytes());
        pkt.extend_from_slice(payload);
        pkt
    }

    fn domain_socks5_packet(domain: &str, port: u16, payload: &[u8]) -> Vec<u8> {
        let mut pkt = vec![0x00, 0x00, 0x00, 0x03];
        pkt.push(domain.len() as u8);
        pkt.extend_from_slice(domain.as_bytes());
        pkt.extend_from_slice(&port.to_be_bytes());
        pkt.extend_from_slice(payload);
        pkt
    }

    async fn start_udp_echo() -> SocketAddr {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = socket.local_addr().unwrap();
        tokio::spawn(async move {
            let mut buf = [0u8; 65535];
            while let Ok((n, peer)) = socket.recv_from(&mut buf).await {
                let _ = socket.send_to(&buf[..n], peer).await;
            }
        });
        addr
    }

    async fn start_counting_udp_echo() -> (SocketAddr, Arc<std::sync::atomic::AtomicU64>) {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = socket.local_addr().unwrap();
        let received = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let counter = Arc::clone(&received);
        tokio::spawn(async move {
            let mut buf = [0u8; 65535];
            while let Ok((n, peer)) = socket.recv_from(&mut buf).await {
                counter.fetch_add(1, Ordering::Relaxed);
                let _ = socket.send_to(&buf[..n], peer).await;
            }
        });
        (addr, received)
    }

    /// SOCKS5 UDP ASSOCIATE direct path: `allow_private_egress = false` must
    /// drop a domain target whose answers are private, record the dropped
    /// metric, and never send a datagram to the resolved destination.
    #[tokio::test]
    async fn relay_private_domain_dropped_when_policy_disallows() {
        let (echo_addr, received) = start_counting_udp_echo().await;
        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = relay_config(direct_router());
        config.udp_metrics = udp_metrics.clone();
        config.allow_private_egress = false;
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let pkt = domain_socks5_packet("localhost", echo_addr.port(), b"private domain");
        client_socket.send(&pkt).await.unwrap();

        let mut recv_buf = [0u8; 65535];
        let response = tokio::time::timeout(
            std::time::Duration::from_millis(300),
            client_socket.recv(&mut recv_buf),
        )
        .await;
        assert!(
            response.is_err(),
            "private-resolving target must be dropped"
        );
        assert_eq!(
            udp_metrics.dropped_packets.load(Ordering::Relaxed),
            1,
            "post-DNS policy rejection must count as a dropped datagram"
        );
        assert_eq!(
            received.load(Ordering::Relaxed),
            0,
            "no datagram may reach the private target"
        );

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn relay_private_domain_allowed_when_policy_permits() {
        let echo_addr = start_udp_echo().await;
        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let config = relay_config(direct_router());
        assert!(config.allow_private_egress);
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        // Numeric domain form keeps a real lookup while staying resolver-family
        // independent.
        let pkt = domain_socks5_packet("127.0.0.1", echo_addr.port(), b"permitted");
        client_socket.send(&pkt).await.unwrap();

        let mut recv_buf = [0u8; 65535];
        let n = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            client_socket.recv(&mut recv_buf).await
        })
        .await
        .expect("permissive policy must keep private UDP egress working")
        .expect("recv should succeed");
        let resp = decode_packet(&recv_buf[..n], &UdpLimits::default()).unwrap();
        assert_eq!(resp.payload, b"permitted");

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn relay_echo_ipv4() {
        let echo_addr = start_udp_echo().await;
        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let config = relay_config(direct_router());
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let pkt = ipv4_socks5_packet([127, 0, 0, 1], echo_addr.port(), b"hello relay");
        client_socket.send(&pkt).await.unwrap();

        let mut recv_buf = [0u8; 65535];
        let n = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            client_socket.recv(&mut recv_buf).await
        })
        .await
        .unwrap()
        .unwrap();
        let resp = decode_packet(&recv_buf[..n], &UdpLimits::default()).unwrap();
        assert_eq!(resp.payload, b"hello relay");

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn relay_rejects_unpinned_client() {
        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let config = relay_config(direct_router());
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        let pkt = ipv4_socks5_packet([127, 0, 0, 1], 8080, b"test");

        let client1 = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client1.connect(relay_addr).await.unwrap();
        client1.send(&pkt).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let client2 = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client2.connect(relay_addr).await.unwrap();
        client2.send(&pkt).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        assert_eq!(assoc.client_udp_addr(), Some(client1.local_addr().unwrap()));

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn relay_route_reject_drops_packet() {
        let echo_addr = start_udp_echo().await;
        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let config = relay_config(reject_router());
        let udp_metrics = config.udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let pkt = ipv4_socks5_packet([127, 0, 0, 1], echo_addr.port(), b"should be dropped");
        client_socket.send(&pkt).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        assert_eq!(udp_metrics.dropped_packets.load(Ordering::Relaxed), 1);

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn relay_records_metrics() {
        let echo_addr = start_udp_echo().await;
        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = relay_config(direct_router());
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let pkt = ipv4_socks5_packet([127, 0, 0, 1], echo_addr.port(), b"metrics test");
        client_socket.send(&pkt).await.unwrap();

        let mut recv_buf = [0u8; 65535];
        let n = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            client_socket.recv(&mut recv_buf).await
        })
        .await
        .unwrap()
        .unwrap();
        let resp = decode_packet(&recv_buf[..n], &UdpLimits::default()).unwrap();
        assert_eq!(resp.payload, b"metrics test");

        assert!(udp_metrics.packets_up.load(Ordering::Relaxed) >= 1);
        assert!(udp_metrics.packets_down.load(Ordering::Relaxed) >= 1);
        assert!(udp_metrics.target_flows_active.load(Ordering::Relaxed) >= 1);

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn relay_closes_on_cancel() {
        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());

        let config = relay_config(direct_router());
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        cancel.cancel();

        let result = relay_handle.await.unwrap();
        assert!(result.is_ok());
        assert!(!assoc.is_open());
    }

    #[test]
    fn socks_to_target_addr_conversion() {
        let ipv4 = SocksAddr::IPv4([192, 168, 1, 1], 8080);
        let addr = socks_to_target_addr(&ipv4);
        assert_eq!(addr.port, 8080);
        assert_eq!(addr.host, TargetHost::Ip("192.168.1.1".parse().unwrap()));

        let domain = SocksAddr::Domain("example.com".to_string(), 443);
        let addr = socks_to_target_addr(&domain);
        assert_eq!(addr.port, 443);
        assert_eq!(addr.host, TargetHost::Domain("example.com".to_string()));
    }

    fn make_upstream(id: &str) -> std::sync::Arc<UpstreamRuntime> {
        std::sync::Arc::new(UpstreamRuntime::new(
            UpstreamId::new(id),
            eggress_uri::ProxyChainSpec { hops: vec![] },
        ))
    }

    fn upstream_group_router(fallback: GroupFallback) -> Arc<dyn RouteService> {
        let upstream = make_upstream("up-udp-1");
        upstream.set_enabled(false);
        let group_id = UpstreamGroupId(std::sync::Arc::from("udp-proxy"));
        let group = UpstreamGroup::new(
            group_id.clone(),
            eggress_routing::scheduler::SchedulerKind::FirstAvailable,
            std::sync::Arc::from(vec![upstream]),
            fallback,
        );
        let rules = vec![CompiledRule {
            id: RuleId(std::sync::Arc::from("to-proxy")),
            matcher: MatchExpr::Any,
            action: RouteActionSpec::UpstreamGroup(group_id.clone()),
        }];
        Arc::new(Router::with_groups(
            rules,
            RouteActionSpec::Direct,
            vec![(group_id, group)],
        ))
    }

    #[tokio::test]
    async fn relay_upstream_group_direct_fallback_forwards() {
        let echo_addr = start_udp_echo().await;
        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let config = relay_config(upstream_group_router(GroupFallback::Direct));
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let pkt = ipv4_socks5_packet([127, 0, 0, 1], echo_addr.port(), b"fallback test");
        client_socket.send(&pkt).await.unwrap();

        let mut recv_buf = [0u8; 65535];
        let n = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            client_socket.recv(&mut recv_buf).await
        })
        .await
        .unwrap()
        .unwrap();
        let resp = decode_packet(&recv_buf[..n], &UdpLimits::default()).unwrap();
        assert_eq!(resp.payload, b"fallback test");

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn relay_upstream_group_reject_fallback_drops() {
        let echo_addr = start_udp_echo().await;
        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let config = relay_config(upstream_group_router(GroupFallback::Reject));
        let udp_metrics = config.udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let pkt = ipv4_socks5_packet([127, 0, 0, 1], echo_addr.port(), b"should drop");
        client_socket.send(&pkt).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        assert_eq!(udp_metrics.dropped_packets.load(Ordering::Relaxed), 1);

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn relay_upstream_group_unsupported_drops_no_inflight_leak() {
        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let config = relay_config(upstream_group_router(GroupFallback::Reject));
        let udp_metrics = config.udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let pkt = ipv4_socks5_packet([127, 0, 0, 1], 8080, b"drop me");
        client_socket.send(&pkt).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        assert_eq!(udp_metrics.dropped_packets.load(Ordering::Relaxed), 1);

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn relay_upstream_group_unhealthy_fallback_drops() {
        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let config = relay_config(upstream_group_router(GroupFallback::UseUnhealthy));
        let udp_metrics = config.udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let pkt = ipv4_socks5_packet([127, 0, 0, 1], 8080, b"unhealthy drop");
        client_socket.send(&pkt).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        assert_eq!(udp_metrics.dropped_packets.load(Ordering::Relaxed), 1);

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[test]
    fn upstream_lease_released_on_drop() {
        let upstream = make_upstream("lease-check");
        let lease = PendingLease::new(upstream.clone());
        assert_eq!(upstream.in_flight.load(Ordering::Relaxed), 1);
        drop(lease);
        assert_eq!(upstream.in_flight.load(Ordering::Relaxed), 0);
    }

    fn relay_config_with_limits(routing: Arc<dyn RouteService>, limits: UdpLimits) -> RelayConfig {
        RelayConfig {
            routing,
            udp_metrics: Arc::new(UdpMetrics::new()),
            limits,
            listener: "test".to_string(),
            generation: 1,
            identity: ClientIdentity::Anonymous,
            client_tcp_peer: Some(test_addr()),
            registry: test_registry(),
            allow_private_egress: true,
            upstream_connect_timeout: std::time::Duration::from_secs(10),
            upstream_udp_bind: "127.0.0.1:0".parse().unwrap(),
        }
    }

    #[tokio::test]
    async fn relay_double_close_does_not_panic() {
        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());

        let config = relay_config(direct_router());
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        cancel.cancel();
        relay_handle.await.unwrap().unwrap();

        assoc.close();
        assoc.close();

        let registry = test_registry();
        registry.remove(assoc.id).await;
        registry.remove(assoc.id).await;
    }

    #[tokio::test]
    async fn relay_idle_timeout_closes_association() {
        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());

        let limits = UdpLimits {
            idle_timeout: std::time::Duration::from_millis(150),
            ..UdpLimits::default()
        };
        let config = relay_config_with_limits(direct_router(), limits);
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        let result = tokio::time::timeout(std::time::Duration::from_secs(2), relay_handle).await;
        assert!(result.is_ok(), "relay should exit within timeout");
        assert!(
            !assoc.is_open(),
            "association should be closed after idle timeout"
        );
    }

    #[tokio::test]
    async fn relay_valid_packet_extends_lifetime() {
        let echo_addr = start_udp_echo().await;
        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let limits = UdpLimits {
            idle_timeout: std::time::Duration::from_millis(300),
            ..UdpLimits::default()
        };
        let config = relay_config_with_limits(direct_router(), limits);
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let pkt = ipv4_socks5_packet([127, 0, 0, 1], echo_addr.port(), b"extend");

        client_socket.send(&pkt).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;

        client_socket.send(&pkt).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;

        let mut recv_buf = [0u8; 65535];
        let n = tokio::time::timeout(std::time::Duration::from_secs(1), async {
            client_socket.recv(&mut recv_buf).await
        })
        .await
        .expect("relay should still be alive");
        assert!(n.unwrap() > 0);

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn relay_wrong_client_packet_does_not_extend() {
        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let limits = UdpLimits {
            idle_timeout: std::time::Duration::from_millis(200),
            client_pin: true,
            ..UdpLimits::default()
        };
        let config = relay_config_with_limits(direct_router(), limits);
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        let client1 = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client1.connect(relay_addr).await.unwrap();
        let pkt = ipv4_socks5_packet([127, 0, 0, 1], 8080, b"pin");
        client1.send(&pkt).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let client2 = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client2.connect(relay_addr).await.unwrap();
        let pkt2 = ipv4_socks5_packet([127, 0, 0, 1], 8080, b"wrong");
        client2.send(&pkt2).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        assert_eq!(assoc.client_udp_addr(), Some(client1.local_addr().unwrap()));

        let result = tokio::time::timeout(std::time::Duration::from_secs(1), relay_handle).await;
        assert!(result.is_ok(), "relay should exit after idle timeout");
        assert!(!assoc.is_open());
    }

    #[tokio::test]
    async fn relay_policy_rejected_packet_extends_lifetime() {
        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let limits = UdpLimits {
            idle_timeout: std::time::Duration::from_millis(500),
            ..UdpLimits::default()
        };
        let config = relay_config_with_limits(reject_router(), limits);
        let udp_metrics = config.udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let pkt = ipv4_socks5_packet([127, 0, 0, 1], 8080, b"rejected");
        client_socket.send(&pkt).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        assert_eq!(udp_metrics.dropped_packets.load(Ordering::Relaxed), 1);
        assert!(
            assoc.is_open(),
            "association should still be open after policy reject"
        );

        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(
            assoc.is_open(),
            "association should still be open - rejected packet extended lifetime"
        );

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn relay_idle_timeout_records_metric() {
        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());

        let limits = UdpLimits {
            idle_timeout: std::time::Duration::from_millis(150),
            ..UdpLimits::default()
        };
        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = relay_config_with_limits(direct_router(), limits);
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        relay_handle.await.unwrap().unwrap();

        assert_eq!(udp_metrics.associations_total.load(Ordering::Relaxed), 1);
        assert!(!assoc.is_open());
    }

    #[tokio::test]
    async fn relay_flow_created_on_first_packet() {
        let echo_addr = start_udp_echo().await;
        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = relay_config(direct_router());
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let pkt = ipv4_socks5_packet([127, 0, 0, 1], echo_addr.port(), b"flow1");
        client_socket.send(&pkt).await.unwrap();

        let mut recv_buf = [0u8; 65535];
        let n = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            client_socket.recv(&mut recv_buf).await
        })
        .await
        .unwrap()
        .unwrap();
        assert!(n > 0);

        assert_eq!(udp_metrics.target_flows_active.load(Ordering::Relaxed), 1);

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn relay_flow_reused_for_same_target() {
        let echo_addr = start_udp_echo().await;
        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = relay_config(direct_router());
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let pkt = ipv4_socks5_packet([127, 0, 0, 1], echo_addr.port(), b"reuse1");
        client_socket.send(&pkt).await.unwrap();

        let mut recv_buf = [0u8; 65535];
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            client_socket.recv(&mut recv_buf).await
        })
        .await
        .unwrap()
        .unwrap();

        let pkt2 = ipv4_socks5_packet([127, 0, 0, 1], echo_addr.port(), b"reuse2");
        client_socket.send(&pkt2).await.unwrap();

        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            client_socket.recv(&mut recv_buf).await
        })
        .await
        .unwrap()
        .unwrap();

        assert_eq!(udp_metrics.target_flows_active.load(Ordering::Relaxed), 1);
        assert_eq!(udp_metrics.target_flows_total.load(Ordering::Relaxed), 1);

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn relay_flow_evicted_after_target_idle_timeout() {
        let echo_addr = start_udp_echo().await;
        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let udp_metrics = Arc::new(UdpMetrics::new());
        let limits = UdpLimits {
            target_idle_timeout: std::time::Duration::from_millis(150),
            ..UdpLimits::default()
        };
        let mut config = relay_config_with_limits(direct_router(), limits);
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let pkt = ipv4_socks5_packet([127, 0, 0, 1], echo_addr.port(), b"evict-me");
        client_socket.send(&pkt).await.unwrap();

        let mut recv_buf = [0u8; 65535];
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            client_socket.recv(&mut recv_buf).await
        })
        .await
        .unwrap()
        .unwrap();

        assert_eq!(udp_metrics.target_flows_active.load(Ordering::Relaxed), 1);

        tokio::time::sleep(std::time::Duration::from_millis(400)).await;

        let flows_active = udp_metrics.target_flows_active.load(Ordering::Relaxed);
        assert_eq!(
            flows_active, 0,
            "flow should be evicted after target idle timeout"
        );

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn relay_new_flow_after_eviction() {
        let echo_addr = start_udp_echo().await;
        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let udp_metrics = Arc::new(UdpMetrics::new());
        let limits = UdpLimits {
            target_idle_timeout: std::time::Duration::from_millis(150),
            ..UdpLimits::default()
        };
        let mut config = relay_config_with_limits(direct_router(), limits);
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let pkt = ipv4_socks5_packet([127, 0, 0, 1], echo_addr.port(), b"first");
        client_socket.send(&pkt).await.unwrap();

        let mut recv_buf = [0u8; 65535];
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            client_socket.recv(&mut recv_buf).await
        })
        .await
        .unwrap()
        .unwrap();

        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        assert_eq!(udp_metrics.target_flows_active.load(Ordering::Relaxed), 0);

        let pkt2 = ipv4_socks5_packet([127, 0, 0, 1], echo_addr.port(), b"after-evict");
        client_socket.send(&pkt2).await.unwrap();

        let n = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            client_socket.recv(&mut recv_buf).await
        })
        .await
        .unwrap()
        .unwrap();
        let resp = decode_packet(&recv_buf[..n], &UdpLimits::default()).unwrap();
        assert_eq!(resp.payload, b"after-evict");

        assert_eq!(udp_metrics.target_flows_active.load(Ordering::Relaxed), 1);

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn relay_target_slot_reusable_after_eviction() {
        let echo_addr = start_udp_echo().await;
        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let udp_metrics = Arc::new(UdpMetrics::new());
        let limits = UdpLimits {
            max_targets_per_association: 2,
            target_idle_timeout: std::time::Duration::from_millis(150),
            ..UdpLimits::default()
        };
        let mut config = relay_config_with_limits(direct_router(), limits);
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let echo_addr2 = start_udp_echo().await;

        let pkt1 = ipv4_socks5_packet([127, 0, 0, 1], echo_addr.port(), b"target1");
        client_socket.send(&pkt1).await.unwrap();
        let mut recv_buf = [0u8; 65535];
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            client_socket.recv(&mut recv_buf).await
        })
        .await
        .unwrap()
        .unwrap();

        let pkt2 = ipv4_socks5_packet([127, 0, 0, 1], echo_addr2.port(), b"target2");
        client_socket.send(&pkt2).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            client_socket.recv(&mut recv_buf).await
        })
        .await
        .unwrap()
        .unwrap();

        assert_eq!(udp_metrics.target_flows_active.load(Ordering::Relaxed), 2);

        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        assert_eq!(udp_metrics.target_flows_active.load(Ordering::Relaxed), 0);

        let pkt3 = ipv4_socks5_packet([127, 0, 0, 1], echo_addr.port(), b"target3");
        client_socket.send(&pkt3).await.unwrap();
        let n = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            client_socket.recv(&mut recv_buf).await
        })
        .await
        .unwrap()
        .unwrap();
        assert!(n > 0);

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[test]
    fn socks_addr_equivalent_works() {
        assert!(socks_addr_equivalent(
            &SocksAddr::IPv4([127, 0, 0, 1], 80),
            &SocksAddr::IPv4([127, 0, 0, 1], 80)
        ));
        assert!(!socks_addr_equivalent(
            &SocksAddr::IPv4([127, 0, 0, 1], 80),
            &SocksAddr::IPv4([127, 0, 0, 2], 80)
        ));
        assert!(socks_addr_equivalent(
            &SocksAddr::Domain("example.com".to_string(), 443),
            &SocksAddr::Domain("example.com".to_string(), 443)
        ));
        assert!(!socks_addr_equivalent(
            &SocksAddr::IPv4([127, 0, 0, 1], 80),
            &SocksAddr::Domain("example.com".to_string(), 80)
        ));
        // IPv4-mapped IPv6 should match plain IPv4 (RFC 4291 §2.5.5.2)
        // 192.168.1.1 = [192, 168, 1, 1] = [0xc0, 0xa8, 0x01, 0x01]
        // ::ffff:192.168.1.1 = [0,0,0,0, 0,0,0,0, 0,0, 0xff,0xff, 0xc0,0xa8, 0x01,0x01]
        let mapped_v6 = std::net::Ipv6Addr::new(0, 0, 0, 0, 0, 0xffff, 0xc0a8, 0x0101);
        let plain_v4 = std::net::Ipv4Addr::new(192, 168, 1, 1);
        assert!(
            socks_addr_equivalent(
                &SocksAddr::IPv6(mapped_v6.octets(), 80),
                &SocksAddr::IPv4(plain_v4.octets(), 80)
            ),
            "IPv4-mapped IPv6 must match plain IPv4"
        );
        assert!(
            socks_addr_equivalent(
                &SocksAddr::IPv4(plain_v4.octets(), 80),
                &SocksAddr::IPv6(mapped_v6.octets(), 80)
            ),
            "plain IPv4 must match IPv4-mapped IPv6"
        );
    }

    #[tokio::test]
    #[cfg(feature = "shadowsocks")]
    async fn relay_shadowsocks_upstream_encrypts_and_relay() {
        use crate::udp_capability::udp_capability;
        use eggress_protocol_shadowsocks::udp::{decode_udp_packet, encode_udp_packet};
        use eggress_protocol_shadowsocks::CipherMethod;
        use eggress_uri::{CredentialSpec, EndpointSpec, ProtocolSpec, ProxyHopSpec};
        use rand::RngCore;

        // Use a hostname endpoint so the relay must resolve it instead of
        // parsing format!("host:port") as a SocketAddr literal.
        let ss_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let ss_addr = ss_socket.local_addr().unwrap();
        let ss_method = CipherMethod::Aes256Gcm;
        let ss_password = "test-ss-password";

        let ss_password_owned = ss_password.as_bytes().to_vec();
        let ss_method_clone = ss_method;

        tokio::spawn(async move {
            let mut buf = [0u8; 65535];
            while let Ok((n, peer)) = ss_socket.recv_from(&mut buf).await {
                if let Ok((target, payload)) =
                    decode_udp_packet(ss_method_clone, &ss_password_owned, &buf[..n])
                {
                    // Echo back the payload re-encrypted with a random salt
                    let mut resp_salt = vec![0u8; ss_method_clone.salt_size()];
                    rand::thread_rng().fill_bytes(&mut resp_salt);
                    if let Ok(response) = encode_udp_packet(
                        ss_method_clone,
                        &ss_password_owned,
                        &target,
                        &payload,
                        &resp_salt,
                    ) {
                        let _ = ss_socket.send_to(&response, peer).await;
                    }
                }
            }
        });

        // Create upstream chain with Shadowsocks credentials
        let hop = ProxyHopSpec {
            protocols: vec![ProtocolSpec::Shadowsocks],
            endpoint: EndpointSpec {
                host: "localhost".to_string(),
                port: ss_addr.port(),
            },
            credentials: Some(CredentialSpec {
                username: "aes-256-gcm".to_string(),
                password: ss_password.to_string(),
            }),
            rule: None,
            local_bind: None,
            tls: false,
            server_name: None,
            insecure: false,
            plugins: Vec::new(),
            auth_prefix: None,
        };

        let chain = eggress_uri::ProxyChainSpec {
            hops: vec![hop.clone()],
        };

        // Verify capability detection works for Shadowsocks
        let cap = udp_capability(&chain);
        assert!(
            matches!(
                cap,
                crate::udp_capability::UdpRelayCapability::SupportedShadowsocks { .. }
            ),
            "expected SupportedShadowsocks, got {cap:?}"
        );

        // Create upstream with the proper chain
        let upstream = std::sync::Arc::new(UpstreamRuntime::new(UpstreamId::new("ss-up-1"), chain));
        let group_id = UpstreamGroupId(std::sync::Arc::from("ss-proxy"));
        let group = UpstreamGroup::new(
            group_id.clone(),
            eggress_routing::scheduler::SchedulerKind::FirstAvailable,
            std::sync::Arc::from(vec![upstream]),
            GroupFallback::Reject,
        );

        let rules = vec![CompiledRule {
            id: RuleId(std::sync::Arc::from("to-ss")),
            matcher: MatchExpr::Any,
            action: RouteActionSpec::UpstreamGroup(group_id.clone()),
        }];

        let router = Arc::new(Router::with_groups(
            rules,
            RouteActionSpec::Direct,
            vec![(group_id, group)],
        ));

        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let config = relay_config(router);
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let pkt = ipv4_socks5_packet([127, 0, 0, 1], 9090, b"ss relay test");
        client_socket.send(&pkt).await.unwrap();

        let mut recv_buf = [0u8; 65535];
        let n = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            client_socket.recv(&mut recv_buf).await
        })
        .await
        .unwrap()
        .unwrap();
        let resp = decode_packet(&recv_buf[..n], &UdpLimits::default()).unwrap();
        assert_eq!(resp.payload, b"ss relay test");

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn relay_exit_cleans_up_registry() {
        let registry = Arc::new(UdpAssociationRegistry::new(UdpLimits::default()));
        let assoc = registry
            .create_association("test", test_addr(), ClientIdentity::Anonymous, 1)
            .await
            .unwrap();
        assert_eq!(registry.active_count().await, 1);

        let registry_ref = registry.clone();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let config = RelayConfig {
            routing: direct_router(),
            udp_metrics: Arc::new(UdpMetrics::new()),
            limits: UdpLimits::default(),
            listener: "test".to_string(),
            generation: 1,
            identity: ClientIdentity::Anonymous,
            client_tcp_peer: Some(test_addr()),
            registry,
            allow_private_egress: true,
            upstream_connect_timeout: std::time::Duration::from_secs(10),
            upstream_udp_bind: "127.0.0.1:0".parse().unwrap(),
        };
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        cancel.cancel();
        relay_handle.await.unwrap().unwrap();

        let final_count = registry_ref.active_count().await;
        assert_eq!(final_count, 0, "registry must be empty after relay exit");
    }

    #[tokio::test]
    async fn relay_client_pin_disabled_delivers_response_and_tracks_roaming_client() {
        let echo_addr = start_udp_echo().await;
        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let mut config = relay_config(direct_router());
        config.limits.client_pin = false;
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        let mut recv_buf = [0u8; 65535];
        for payload in [b"first".as_slice(), b"roamed".as_slice()] {
            let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let client_addr = client_socket.local_addr().unwrap();
            client_socket.connect(relay_addr).await.unwrap();

            let pkt = ipv4_socks5_packet([127, 0, 0, 1], echo_addr.port(), payload);
            client_socket.send(&pkt).await.unwrap();

            let n = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                client_socket.recv(&mut recv_buf),
            )
            .await
            .expect("client received no response")
            .unwrap();
            let resp = decode_packet(&recv_buf[..n], &UdpLimits::default()).unwrap();
            assert_eq!(resp.payload, payload);
            assert_eq!(assoc.client_udp_addr(), Some(client_addr));
        }

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn relay_receive_task_survives_target_idle_period_without_response() {
        let target_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let target_addr = target_socket.local_addr().unwrap();
        let target_task = tokio::spawn(async move {
            let started = tokio::time::Instant::now();
            let mut buf = [0u8; 65535];
            while let Ok((n, peer)) = target_socket.recv_from(&mut buf).await {
                if started.elapsed() >= std::time::Duration::from_millis(400) {
                    let _ = target_socket.send_to(&buf[..n], peer).await;
                }
            }
        });

        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let mut config = relay_config(direct_router());
        config.limits.target_idle_timeout = std::time::Duration::from_millis(150);
        config.limits.idle_timeout = std::time::Duration::from_secs(10);
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_assoc = assoc.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            udp_relay_loop(relay_sock, relay_assoc, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let pkt = ipv4_socks5_packet([127, 0, 0, 1], target_addr.port(), b"survive");
        let mut recv_buf = [0u8; 65535];
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut received = None;
        while tokio::time::Instant::now() < deadline {
            client_socket.send(&pkt).await.unwrap();
            match tokio::time::timeout(
                std::time::Duration::from_millis(25),
                client_socket.recv(&mut recv_buf),
            )
            .await
            {
                Ok(Ok(n)) => {
                    received = Some(n);
                    break;
                }
                Ok(Err(error)) => panic!("client receive failed: {error}"),
                Err(_) => {}
            }
        }
        let n = received.expect("response must arrive after target idle period");
        let resp = decode_packet(&recv_buf[..n], &UdpLimits::default()).unwrap();
        assert_eq!(resp.payload, b"survive");

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
        target_task.abort();
    }

    #[tokio::test]
    async fn aborting_relay_releases_target_flow_metric() {
        let echo_addr = start_udp_echo().await;
        let assoc = test_assoc();
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let metrics = Arc::new(UdpMetrics::new());
        let mut config = relay_config(direct_router());
        config.udp_metrics = metrics.clone();
        let cancel = CancellationToken::new();
        let relay_handle =
            tokio::spawn(udp_relay_loop(relay_socket, assoc, config, cancel.clone()));

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();
        let pkt = ipv4_socks5_packet([127, 0, 0, 1], echo_addr.port(), b"abort flow");
        client_socket.send(&pkt).await.unwrap();
        let mut recv_buf = [0u8; 65535];
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            client_socket.recv(&mut recv_buf),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(metrics.target_flows_active.load(Ordering::Relaxed), 1);

        relay_handle.abort();
        let _ = relay_handle.await;
        assert_eq!(metrics.target_flows_active.load(Ordering::Relaxed), 0);

        cancel.cancel();
    }
}
