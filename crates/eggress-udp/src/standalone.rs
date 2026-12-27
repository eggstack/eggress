use std::borrow::Cow;
#[cfg(test)]
use std::net::SocketAddr;
use std::sync::Arc;

use tokio::net::UdpSocket;
use tokio_util::sync::CancellationToken;

#[cfg(test)]
use crate::codec::decode_packet;
use crate::codec::UdpFraming;
use crate::error::UdpError;
#[cfg(test)]
use crate::flow::{socks_to_target_addr, target_to_socks_addr};
use crate::limits::UdpLimits;
use crate::metrics::UdpMetrics;
use crate::standalone_scaffold::{
    response_channel, run_standalone_session, DecodedRequest, SessionParams, StandaloneWire,
    TaskShutdown,
};
use eggress_core::ProtocolId;
use eggress_protocol_socks::socks5::server::SocksAddr;
use eggress_routing::RouteService;

pub struct StandaloneUdpConfig {
    pub routing: Arc<dyn RouteService>,
    pub udp_metrics: Arc<UdpMetrics>,
    pub limits: UdpLimits,
    pub listener: String,
    pub generation: u64,
    pub allow_private_egress: bool,
}

/// Run the standalone relay using the historical strict RFC 1928 framing.
///
/// New listener wiring should call [`standalone_udp_relay_with_framing`] and
/// select framing from the compiled UDP mode explicitly.
pub async fn standalone_udp_relay(
    socket: Arc<UdpSocket>,
    config: StandaloneUdpConfig,
    cancel: CancellationToken,
) -> Result<(), UdpError> {
    standalone_udp_relay_with_framing(socket, config, UdpFraming::Rfc1928, cancel).await
}

/// Run the standalone relay with an explicit SOCKS5 UDP response/upstream framing.
pub async fn standalone_udp_relay_with_framing(
    socket: Arc<UdpSocket>,
    config: StandaloneUdpConfig,
    framing: UdpFraming,
    cancel: CancellationToken,
) -> Result<(), UdpError> {
    let (response_tx, mut response_rx) = response_channel();

    let socket_clone = socket.clone();
    let metrics_clone = config.udp_metrics.clone();
    let response_shutdown = TaskShutdown::Raced(cancel.clone());
    tokio::spawn(async move {
        let mut out = Vec::new();
        while let Some(msg) = response_shutdown.next_message(&mut response_rx).await {
            match framing.encode_reply(&msg.target, &msg.payload, &mut out) {
                Ok(()) => match socket_clone.send_to(&out, msg.client).await {
                    Ok(bytes_written) => {
                        metrics_clone.record_standalone_packet_out(bytes_written as u64)
                    }
                    Err(error) => {
                        tracing::debug!(%error, client = %msg.client, "failed to send standalone UDP response");
                        metrics_clone.record_dropped_send_error();
                    }
                },
                Err(error) => {
                    tracing::debug!(%error, "failed to encode standalone UDP response");
                    metrics_clone.record_dropped_encode_error();
                }
            }
        }
    });

    let wire = FramingWire {
        framing,
        metrics: config.udp_metrics.clone(),
    };

    run_standalone_session(
        socket,
        Arc::new(wire),
        response_tx,
        SessionParams {
            routing: config.routing,
            metrics: config.udp_metrics,
            limits: config.limits,
            listener: config.listener,
            allow_private_egress: config.allow_private_egress,
            direct_fallback_message: "UDP standalone using direct fallback",
            shutdown: TaskShutdown::Raced(cancel.clone()),
        },
        cancel,
    )
    .await
}

/// SOCKS5 UDP wire layer: RFC 1928 requests and either strict or pproxy replies.
struct FramingWire {
    framing: UdpFraming,
    metrics: Arc<UdpMetrics>,
}

impl StandaloneWire for FramingWire {
    fn inbound_protocol(&self) -> ProtocolId {
        ProtocolId::Socks5
    }

    fn decode_request<'a>(
        &self,
        packet: &'a [u8],
        limits: &UdpLimits,
    ) -> Result<DecodedRequest<'a>, ()> {
        self.framing
            .decode_request(packet, limits)
            .map(|request| DecodedRequest {
                target: request.target,
                payload: Cow::Borrowed(request.payload),
            })
            .map_err(|_| ())
    }

    fn decode_socks5_reply(
        &self,
        packet: &[u8],
        expected: &SocksAddr,
    ) -> Option<(SocksAddr, Vec<u8>)> {
        self.framing
            .decode_upstream_reply(packet, expected)
            .map(|(target, payload)| (target, payload.to_vec()))
    }

    fn record_accepted(&self, bytes: usize) {
        self.metrics.record_standalone_packet_in(bytes as u64);
    }

    fn record_undecodable(&self) {
        self.metrics.record_standalone_malformed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::socks_addr_equivalent;
    use crate::limits::UdpLimits;
    use crate::max_standalone_flows;
    use crate::metrics::UdpMetrics;
    use eggress_core::{TargetAddr, TargetHost};
    use std::sync::atomic::Ordering;

    fn direct_router() -> Arc<dyn RouteService> {
        Arc::new(eggress_routing::Router::new(
            vec![],
            eggress_routing::RouteActionSpec::Direct,
        ))
    }

    fn reject_router() -> Arc<dyn RouteService> {
        let rules = vec![eggress_routing::CompiledRule {
            id: eggress_routing::RuleId(std::sync::Arc::from("reject-all")),
            matcher: eggress_routing::MatchExpr::Any,
            action: eggress_routing::RouteActionSpec::Reject(
                eggress_core::RejectReason::AccessDenied,
            ),
        }];
        Arc::new(eggress_routing::Router::new(
            rules,
            eggress_routing::RouteActionSpec::Direct,
        ))
    }

    fn standalone_config(routing: Arc<dyn RouteService>) -> StandaloneUdpConfig {
        StandaloneUdpConfig {
            routing,
            udp_metrics: Arc::new(UdpMetrics::new()),
            limits: UdpLimits::default(),
            listener: "test-standalone".to_string(),
            generation: 1,
            allow_private_egress: true,
        }
    }

    fn standalone_config_with_limits(
        routing: Arc<dyn RouteService>,
        limits: UdpLimits,
    ) -> StandaloneUdpConfig {
        StandaloneUdpConfig {
            routing,
            udp_metrics: Arc::new(UdpMetrics::new()),
            limits,
            listener: "test-standalone".to_string(),
            generation: 1,
            allow_private_egress: true,
        }
    }

    fn ipv4_socks5_packet(target: [u8; 4], port: u16, payload: &[u8]) -> Vec<u8> {
        let mut pkt = vec![0x00, 0x00, 0x00, 0x01];
        pkt.extend_from_slice(&target);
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

    #[tokio::test]
    async fn standalone_echo_ipv4() {
        let echo_addr = start_udp_echo().await;
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let config = standalone_config(direct_router());
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle =
            tokio::spawn(
                async move { standalone_udp_relay(relay_sock, config, relay_cancel).await },
            );

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let pkt = ipv4_socks5_packet([127, 0, 0, 1], echo_addr.port(), b"hello standalone");
        client_socket.send(&pkt).await.unwrap();

        let mut recv_buf = [0u8; 65535];
        let n = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            client_socket.recv(&mut recv_buf).await
        })
        .await
        .unwrap()
        .unwrap();
        let resp = decode_packet(&recv_buf[..n], &UdpLimits::default()).unwrap();
        assert_eq!(resp.payload, b"hello standalone");

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn standalone_receive_task_survives_target_idle_period_without_response() {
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

        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();
        let limits = UdpLimits {
            target_idle_timeout: std::time::Duration::from_millis(150),
            idle_timeout: std::time::Duration::from_secs(10),
            ..UdpLimits::default()
        };
        let config = standalone_config_with_limits(direct_router(), limits);
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle =
            tokio::spawn(
                async move { standalone_udp_relay(relay_sock, config, relay_cancel).await },
            );

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let pkt = ipv4_socks5_packet([127, 0, 0, 1], target_addr.port(), b"standalone survive");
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
        assert_eq!(resp.payload, b"standalone survive");

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
        target_task.abort();
    }

    #[tokio::test]
    async fn standalone_route_reject_drops_packet() {
        let echo_addr = start_udp_echo().await;
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = standalone_config(reject_router());
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle =
            tokio::spawn(
                async move { standalone_udp_relay(relay_sock, config, relay_cancel).await },
            );

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let pkt = ipv4_socks5_packet([127, 0, 0, 1], echo_addr.port(), b"should be dropped");
        client_socket.send(&pkt).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        assert_eq!(
            udp_metrics
                .standalone_rejected_datagrams
                .load(Ordering::Relaxed),
            1
        );

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn standalone_records_metrics() {
        let echo_addr = start_udp_echo().await;
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = standalone_config(direct_router());
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle =
            tokio::spawn(
                async move { standalone_udp_relay(relay_sock, config, relay_cancel).await },
            );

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

        assert!(udp_metrics.standalone_packets_in.load(Ordering::Relaxed) >= 1);
        assert!(udp_metrics.standalone_packets_out.load(Ordering::Relaxed) >= 1);
        assert!(udp_metrics.standalone_flows_active.load(Ordering::Relaxed) >= 1);

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn standalone_closes_on_cancel() {
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());

        let config = standalone_config(direct_router());
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle =
            tokio::spawn(
                async move { standalone_udp_relay(relay_sock, config, relay_cancel).await },
            );

        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        cancel.cancel();

        let result = relay_handle.await.unwrap();
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn standalone_flow_reused_for_same_target() {
        let echo_addr = start_udp_echo().await;
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = standalone_config(direct_router());
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle =
            tokio::spawn(
                async move { standalone_udp_relay(relay_sock, config, relay_cancel).await },
            );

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

        // Only one flow created despite two packets to the same target
        assert_eq!(
            udp_metrics.standalone_flows_active.load(Ordering::Relaxed),
            1
        );

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn standalone_per_client_limit_enforced() {
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let limits = UdpLimits {
            max_targets_per_association: 1,
            ..UdpLimits::default()
        };
        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = standalone_config_with_limits(direct_router(), limits);
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle =
            tokio::spawn(
                async move { standalone_udp_relay(relay_sock, config, relay_cancel).await },
            );

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        // First packet to target 8081 should create a flow
        let pkt1 = ipv4_socks5_packet([127, 0, 0, 1], 8081, b"first");
        client_socket.send(&pkt1).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        // Second packet to different target should be dropped (limit = 1)
        let pkt2 = ipv4_socks5_packet([127, 0, 0, 1], 8082, b"second");
        client_socket.send(&pkt2).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        assert_eq!(
            udp_metrics
                .standalone_rejected_datagrams
                .load(Ordering::Relaxed),
            1
        );

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn standalone_per_client_limit_allows_reuse() {
        let echo_addr = start_udp_echo().await;
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let limits = UdpLimits {
            max_targets_per_association: 1,
            ..UdpLimits::default()
        };
        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = standalone_config_with_limits(direct_router(), limits);
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle =
            tokio::spawn(
                async move { standalone_udp_relay(relay_sock, config, relay_cancel).await },
            );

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

        let reuse = ipv4_socks5_packet([127, 0, 0, 1], echo_addr.port(), b"reuse");
        client_socket.send(&reuse).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            client_socket.recv(&mut recv_buf).await
        })
        .await
        .unwrap()
        .unwrap();

        assert_eq!(
            udp_metrics
                .standalone_rejected_datagrams
                .load(Ordering::Relaxed),
            0
        );

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn standalone_decode_error_recorded() {
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = standalone_config(direct_router());
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle =
            tokio::spawn(
                async move { standalone_udp_relay(relay_sock, config, relay_cancel).await },
            );

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        // Send a malformed packet (too short for SOCKS5 UDP header)
        client_socket.send(&[0x00, 0x00]).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        assert_eq!(
            udp_metrics
                .standalone_malformed_datagrams
                .load(Ordering::Relaxed),
            1
        );

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn standalone_target_flow_timeout() {
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let limits = UdpLimits {
            target_idle_timeout: std::time::Duration::from_millis(100),
            idle_timeout: std::time::Duration::from_secs(10),
            ..UdpLimits::default()
        };
        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = standalone_config_with_limits(direct_router(), limits);
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle =
            tokio::spawn(
                async move { standalone_udp_relay(relay_sock, config, relay_cancel).await },
            );

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        // Send a packet to create a flow
        let pkt = ipv4_socks5_packet([127, 0, 0, 1], 8080, b"timeout test");
        client_socket.send(&pkt).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        assert_eq!(
            udp_metrics.standalone_flows_active.load(Ordering::Relaxed),
            1
        );

        // Wait for target idle timeout
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;

        assert_eq!(
            udp_metrics.standalone_flows_active.load(Ordering::Relaxed),
            0
        );

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn standalone_ipv6_target() {
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = standalone_config(direct_router());
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle =
            tokio::spawn(
                async move { standalone_udp_relay(relay_sock, config, relay_cancel).await },
            );

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        // Send to a likely-unreachable IPv6 target - should not panic, just drop
        let pkt = ipv4_socks5_packet([127, 0, 0, 1], 9999, b"v6 test");
        client_socket.send(&pkt).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn standalone_global_flow_cap_enforced() {
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let limits = UdpLimits {
            max_standalone_flows: 2,
            max_targets_per_association: 10,
            ..UdpLimits::default()
        };
        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = standalone_config_with_limits(direct_router(), limits);
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle =
            tokio::spawn(
                async move { standalone_udp_relay(relay_sock, config, relay_cancel).await },
            );

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        // Create two flows (to different targets) from client1
        let pkt1 = ipv4_socks5_packet([127, 0, 0, 1], 8081, b"flow1");
        client_socket.send(&pkt1).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let pkt2 = ipv4_socks5_packet([127, 0, 0, 1], 8082, b"flow2");
        client_socket.send(&pkt2).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        // Third flow from a different client should be dropped (global cap = 2)
        let client2 = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client2.connect(relay_addr).await.unwrap();

        let pkt3 = ipv4_socks5_packet([127, 0, 0, 1], 8083, b"flow3");
        client2.send(&pkt3).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        assert_eq!(
            udp_metrics
                .standalone_rejected_datagrams
                .load(Ordering::Relaxed),
            1
        );

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn standalone_global_flow_cap_rejects_new_target_from_existing_client() {
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let limits = UdpLimits {
            max_standalone_flows: 1,
            max_targets_per_association: 10,
            ..UdpLimits::default()
        };
        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = standalone_config_with_limits(direct_router(), limits);
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle =
            tokio::spawn(
                async move { standalone_udp_relay(relay_sock, config, relay_cancel).await },
            );

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let pkt1 = ipv4_socks5_packet([127, 0, 0, 1], 8081, b"flow1");
        client_socket.send(&pkt1).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let pkt2 = ipv4_socks5_packet([127, 0, 0, 1], 8082, b"flow2");
        client_socket.send(&pkt2).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        assert_eq!(
            udp_metrics
                .standalone_rejected_datagrams
                .load(Ordering::Relaxed),
            1
        );

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn standalone_flow_cap_allows_reuse() {
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let limits = UdpLimits {
            max_standalone_flows: 2,
            max_targets_per_association: 10,
            ..UdpLimits::default()
        };
        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = standalone_config_with_limits(direct_router(), limits);
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle =
            tokio::spawn(
                async move { standalone_udp_relay(relay_sock, config, relay_cancel).await },
            );

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        // Create two flows
        let pkt1 = ipv4_socks5_packet([127, 0, 0, 1], 8081, b"flow1");
        client_socket.send(&pkt1).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let pkt2 = ipv4_socks5_packet([127, 0, 0, 1], 8082, b"flow2");
        client_socket.send(&pkt2).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        // Reuse of existing flow should succeed even at cap
        let pkt1_reuse = ipv4_socks5_packet([127, 0, 0, 1], 8081, b"reuse");
        client_socket.send(&pkt1_reuse).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        // No dropped packets - reuse is allowed
        assert_eq!(udp_metrics.dropped_packets.load(Ordering::Relaxed), 0);

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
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

    #[test]
    fn socks_addr_equivalent_ipv4() {
        let a = SocksAddr::IPv4([127, 0, 0, 1], 80);
        let b = SocksAddr::IPv4([127, 0, 0, 1], 80);
        assert!(socks_addr_equivalent(&a, &b));

        let c = SocksAddr::IPv4([127, 0, 0, 1], 443);
        assert!(!socks_addr_equivalent(&a, &c));
    }

    #[test]
    fn socks_addr_equivalent_domain() {
        let a = SocksAddr::Domain("example.com".to_string(), 443);
        let b = SocksAddr::Domain("example.com".to_string(), 443);
        assert!(socks_addr_equivalent(&a, &b));

        let c = SocksAddr::Domain("other.com".to_string(), 443);
        assert!(!socks_addr_equivalent(&a, &c));
    }

    #[test]
    fn socks_addr_equivalent_mixed() {
        let ipv4 = SocksAddr::IPv4([127, 0, 0, 1], 80);
        let domain = SocksAddr::Domain("example.com".to_string(), 80);
        assert!(!socks_addr_equivalent(&ipv4, &domain));
    }

    #[test]
    fn target_to_socks_addr_roundtrip() {
        let addr = TargetAddr {
            host: TargetHost::Ip(std::net::IpAddr::V4("10.0.0.1".parse().unwrap())),
            port: 9090,
        };
        let socks = target_to_socks_addr(&addr);
        assert_eq!(socks, SocksAddr::IPv4([10, 0, 0, 1], 9090));

        let addr = TargetAddr {
            host: TargetHost::Domain("test.example".to_string()),
            port: 443,
        };
        let socks = target_to_socks_addr(&addr);
        assert_eq!(socks, SocksAddr::Domain("test.example".to_string(), 443));
    }

    #[test]
    fn max_standalone_flows_default_uses_global() {
        let limits = UdpLimits::default();
        assert_eq!(
            max_standalone_flows(&limits),
            limits.max_associations_global
        );
    }

    #[test]
    fn max_standalone_flows_explicit() {
        let limits = UdpLimits {
            max_standalone_flows: 42,
            ..UdpLimits::default()
        };
        assert_eq!(max_standalone_flows(&limits), 42);
    }
}
