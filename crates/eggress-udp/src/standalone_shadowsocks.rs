use std::borrow::Cow;
#[cfg(test)]
use std::net::SocketAddr;
use std::sync::Arc;

use tokio::net::UdpSocket;
use tokio_util::sync::CancellationToken;

use crate::error::UdpError;
use crate::flow::{socks_addr_equivalent, socks_to_target_addr, target_to_socks_addr};
use crate::limits::UdpLimits;
use crate::metrics::UdpMetrics;
use crate::standalone_scaffold::{
    response_channel, run_standalone_session, DecodedRequest, SessionParams, StandaloneWire,
    TaskShutdown,
};
use eggress_core::ProtocolId;
#[cfg(test)]
use eggress_core::TargetAddr;
#[cfg(test)]
use eggress_protocol_shadowsocks::udp::{decode_pproxy_udp_packet, encode_pproxy_udp_packet};
use eggress_protocol_socks::socks5::server::SocksAddr;
use eggress_routing::RouteService;

pub struct ShadowsocksStandaloneUdpConfig {
    pub routing: Arc<dyn RouteService>,
    pub udp_metrics: Arc<UdpMetrics>,
    pub shadowsocks_metrics: Option<Arc<eggress_protocol_shadowsocks::ShadowsocksMetrics>>,
    pub limits: UdpLimits,
    pub listener: String,
    pub generation: u64,
    pub method: eggress_protocol_shadowsocks::CipherMethod,
    pub password: String,
    pub allow_private_egress: bool,
}

pub async fn shadowsocks_standalone_udp_relay(
    socket: Arc<UdpSocket>,
    config: ShadowsocksStandaloneUdpConfig,
    cancel: CancellationToken,
) -> Result<(), UdpError> {
    // The key material depends only on the listener password, so every
    // datagram on this listener shares one derivation.
    let password_ikm: Arc<[u8]> = Arc::from(
        eggress_protocol_shadowsocks::CipherMethod::password_key_material(
            config.password.as_bytes(),
        ),
    );
    let (response_tx, mut response_rx) = response_channel();

    let socket_clone = socket.clone();
    let metrics_clone = config.udp_metrics.clone();
    let ss_metrics_clone = config.shadowsocks_metrics.clone();
    let resp_method = config.method;
    let resp_password_ikm = password_ikm.clone();
    let response_shutdown = TaskShutdown::Detached;
    tokio::spawn(async move {
        let mut salt_buf = [0u8; 32];
        while let Some(msg) = response_shutdown.next_message(&mut response_rx).await {
            let target_addr = socks_to_target_addr(&msg.target);
            rand::RngCore::fill_bytes(
                &mut rand::thread_rng(),
                &mut salt_buf[..resp_method.salt_size()],
            );
            let salt = &salt_buf[..resp_method.salt_size()];
            match eggress_protocol_shadowsocks::udp::encode_pproxy_udp_packet_with_ikm(
                resp_method,
                &resp_password_ikm,
                &target_addr,
                &msg.payload,
                salt,
            ) {
                Ok(encoded) => {
                    if socket_clone.send_to(&encoded, msg.client).await.is_ok() {
                        metrics_clone.record_standalone_packet_out(encoded.len() as u64);
                        if let Some(ss) = ss_metrics_clone.as_ref() {
                            ss.record_udp_packet_out(encoded.len() as u64);
                        }
                    } else {
                        metrics_clone.record_dropped();
                    }
                }
                Err(_) => {
                    metrics_clone.record_dropped();
                }
            }
        }
    });

    let wire = ShadowsocksWire {
        method: config.method,
        password_ikm,
        metrics: config.udp_metrics.clone(),
        shadowsocks_metrics: config.shadowsocks_metrics.clone(),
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
            direct_fallback_message: "Shadowsocks UDP standalone using direct fallback",
            shutdown: TaskShutdown::Detached,
        },
        cancel,
    )
    .await
}

/// Shadowsocks AEAD wire layer: pproxy-compatible encrypted datagrams.
struct ShadowsocksWire {
    method: eggress_protocol_shadowsocks::CipherMethod,
    password_ikm: Arc<[u8]>,
    metrics: Arc<UdpMetrics>,
    shadowsocks_metrics: Option<Arc<eggress_protocol_shadowsocks::ShadowsocksMetrics>>,
}

impl StandaloneWire for ShadowsocksWire {
    fn inbound_protocol(&self) -> ProtocolId {
        ProtocolId::Shadowsocks
    }

    fn decode_request<'a>(
        &self,
        packet: &'a [u8],
        _limits: &UdpLimits,
    ) -> Result<DecodedRequest<'a>, ()> {
        eggress_protocol_shadowsocks::udp::decode_pproxy_udp_packet_with_ikm(
            self.method,
            &self.password_ikm,
            packet,
        )
        .map(|(target, payload)| DecodedRequest {
            target: target_to_socks_addr(&target),
            payload: Cow::Owned(payload),
        })
        .map_err(|_| ())
    }

    fn decode_socks5_reply(
        &self,
        packet: &[u8],
        expected: &SocksAddr,
    ) -> Option<(SocksAddr, Vec<u8>)> {
        let response =
            eggress_protocol_socks::socks5::udp_codec::decode_socks5_udp_datagram(packet).ok()?;
        if !socks_addr_equivalent(&response.target, expected) {
            tracing::trace!(
                "upstream response target mismatch: expected {:?}, got {:?}",
                expected,
                response.target
            );
            return None;
        }
        Some((response.target.clone(), response.payload.to_vec()))
    }

    fn record_accepted(&self, bytes: usize) {
        self.metrics.record_standalone_packet_in(bytes as u64);
        if let Some(ss) = self.shadowsocks_metrics.as_ref() {
            ss.record_udp_packet_in(bytes as u64);
        }
    }

    fn record_undecodable(&self) {
        self.metrics.record_standalone_malformed();
        if let Some(ss) = self.shadowsocks_metrics.as_ref() {
            ss.record_udp_decrypt_failure();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::UdpLimits;
    use crate::metrics::UdpMetrics;
    use eggress_core::TargetHost;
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

    fn shadowsocks_config(routing: Arc<dyn RouteService>) -> ShadowsocksStandaloneUdpConfig {
        ShadowsocksStandaloneUdpConfig {
            routing,
            udp_metrics: Arc::new(UdpMetrics::new()),
            shadowsocks_metrics: None,
            limits: UdpLimits::default(),
            listener: "test-shadowsocks-standalone".to_string(),
            generation: 1,
            method: eggress_protocol_shadowsocks::CipherMethod::Aes256Gcm,
            password: "test-password-123456".to_string(),
            allow_private_egress: true,
        }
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

    fn encode_ss_packet(
        method: eggress_protocol_shadowsocks::CipherMethod,
        password: &[u8],
        target: &TargetAddr,
        payload: &[u8],
    ) -> Vec<u8> {
        let salt = vec![0x42u8; method.salt_size()];
        encode_pproxy_udp_packet(method, password, target, payload, &salt).unwrap()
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

    /// Standalone Shadowsocks UDP: `allow_private_egress = false` must drop a
    /// domain target whose answers are private, record the rejection, and never
    /// send a datagram to the resolved destination.
    #[tokio::test]
    async fn shadowsocks_standalone_private_domain_dropped_when_policy_disallows() {
        let (echo_addr, received) = start_counting_udp_echo().await;
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = shadowsocks_config(direct_router());
        config.udp_metrics = udp_metrics.clone();
        config.allow_private_egress = false;
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            shadowsocks_standalone_udp_relay(relay_sock, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let target = TargetAddr {
            host: TargetHost::Domain("localhost".to_string()),
            port: echo_addr.port(),
        };
        let pkt = encode_ss_packet(
            eggress_protocol_shadowsocks::CipherMethod::Aes256Gcm,
            b"test-password-123456",
            &target,
            b"private domain",
        );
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
            udp_metrics
                .standalone_rejected_datagrams
                .load(Ordering::Relaxed),
            1,
            "post-DNS policy rejection must count as a rejected datagram"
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
    async fn shadowsocks_standalone_echo_ipv4() {
        let echo_addr = start_udp_echo().await;
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let config = shadowsocks_config(direct_router());
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            shadowsocks_standalone_udp_relay(relay_sock, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let target = TargetAddr {
            host: TargetHost::Ip("127.0.0.1".parse().unwrap()),
            port: echo_addr.port(),
        };
        let pkt = encode_ss_packet(
            eggress_protocol_shadowsocks::CipherMethod::Aes256Gcm,
            b"test-password-123456",
            &target,
            b"hello shadowsocks",
        );
        client_socket.send(&pkt).await.unwrap();

        let mut recv_buf = [0u8; 65535];
        let n = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            client_socket.recv(&mut recv_buf).await
        })
        .await
        .unwrap()
        .unwrap();
        let (resp_target, resp_payload) = decode_pproxy_udp_packet(
            eggress_protocol_shadowsocks::CipherMethod::Aes256Gcm,
            b"test-password-123456",
            &recv_buf[..n],
        )
        .unwrap();
        assert_eq!(resp_payload, b"hello shadowsocks");
        assert_eq!(resp_target.port, echo_addr.port());

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn shadowsocks_standalone_route_reject_drops_packet() {
        let echo_addr = start_udp_echo().await;
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = shadowsocks_config(reject_router());
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            shadowsocks_standalone_udp_relay(relay_sock, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let target = TargetAddr {
            host: TargetHost::Ip("127.0.0.1".parse().unwrap()),
            port: echo_addr.port(),
        };
        let pkt = encode_ss_packet(
            eggress_protocol_shadowsocks::CipherMethod::Aes256Gcm,
            b"test-password-123456",
            &target,
            b"should be dropped",
        );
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
    async fn shadowsocks_standalone_records_metrics() {
        let echo_addr = start_udp_echo().await;
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = shadowsocks_config(direct_router());
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            shadowsocks_standalone_udp_relay(relay_sock, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let target = TargetAddr {
            host: TargetHost::Ip("127.0.0.1".parse().unwrap()),
            port: echo_addr.port(),
        };
        let pkt = encode_ss_packet(
            eggress_protocol_shadowsocks::CipherMethod::Aes256Gcm,
            b"test-password-123456",
            &target,
            b"metrics test",
        );
        client_socket.send(&pkt).await.unwrap();

        let mut recv_buf = [0u8; 65535];
        let n = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            client_socket.recv(&mut recv_buf).await
        })
        .await
        .unwrap()
        .unwrap();
        let (_, resp_payload) = decode_pproxy_udp_packet(
            eggress_protocol_shadowsocks::CipherMethod::Aes256Gcm,
            b"test-password-123456",
            &recv_buf[..n],
        )
        .unwrap();
        assert_eq!(resp_payload, b"metrics test");

        assert!(udp_metrics.standalone_packets_in.load(Ordering::Relaxed) >= 1);
        assert!(udp_metrics.standalone_packets_out.load(Ordering::Relaxed) >= 1);
        assert!(udp_metrics.standalone_flows_active.load(Ordering::Relaxed) >= 1);

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn shadowsocks_standalone_closes_on_cancel() {
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());

        let config = shadowsocks_config(direct_router());
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            shadowsocks_standalone_udp_relay(relay_sock, config, relay_cancel).await
        });

        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        cancel.cancel();

        let result = relay_handle.await.unwrap();
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn shadowsocks_standalone_malformed_packet_recorded() {
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = shadowsocks_config(direct_router());
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            shadowsocks_standalone_udp_relay(relay_sock, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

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
    async fn shadowsocks_standalone_flow_reused_for_same_target() {
        let echo_addr = start_udp_echo().await;
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = shadowsocks_config(direct_router());
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            shadowsocks_standalone_udp_relay(relay_sock, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let target = TargetAddr {
            host: TargetHost::Ip("127.0.0.1".parse().unwrap()),
            port: echo_addr.port(),
        };
        let pkt1 = encode_ss_packet(
            eggress_protocol_shadowsocks::CipherMethod::Aes256Gcm,
            b"test-password-123456",
            &target,
            b"reuse1",
        );
        client_socket.send(&pkt1).await.unwrap();

        let mut recv_buf = [0u8; 65535];
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            client_socket.recv(&mut recv_buf).await
        })
        .await
        .unwrap()
        .unwrap();

        let pkt2 = encode_ss_packet(
            eggress_protocol_shadowsocks::CipherMethod::Aes256Gcm,
            b"test-password-123456",
            &target,
            b"reuse2",
        );
        client_socket.send(&pkt2).await.unwrap();

        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            client_socket.recv(&mut recv_buf).await
        })
        .await
        .unwrap()
        .unwrap();

        assert_eq!(
            udp_metrics.standalone_flows_active.load(Ordering::Relaxed),
            1
        );

        cancel.cancel();
        relay_handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn shadowsocks_standalone_per_client_limit_enforced() {
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let limits = UdpLimits {
            max_targets_per_association: 1,
            ..UdpLimits::default()
        };
        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = shadowsocks_config(direct_router());
        config.limits = limits;
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            shadowsocks_standalone_udp_relay(relay_sock, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let target1 = TargetAddr {
            host: TargetHost::Ip("127.0.0.1".parse().unwrap()),
            port: 8081,
        };
        let pkt1 = encode_ss_packet(
            eggress_protocol_shadowsocks::CipherMethod::Aes256Gcm,
            b"test-password-123456",
            &target1,
            b"first",
        );
        client_socket.send(&pkt1).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let target2 = TargetAddr {
            host: TargetHost::Ip("127.0.0.1".parse().unwrap()),
            port: 8082,
        };
        let pkt2 = encode_ss_packet(
            eggress_protocol_shadowsocks::CipherMethod::Aes256Gcm,
            b"test-password-123456",
            &target2,
            b"second",
        );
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
    async fn shadowsocks_standalone_per_client_limit_allows_reuse() {
        let echo_addr = start_udp_echo().await;
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let limits = UdpLimits {
            max_targets_per_association: 1,
            ..UdpLimits::default()
        };
        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = shadowsocks_config(direct_router());
        config.limits = limits;
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            shadowsocks_standalone_udp_relay(relay_sock, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let target = TargetAddr {
            host: TargetHost::Ip("127.0.0.1".parse().unwrap()),
            port: echo_addr.port(),
        };
        let pkt1 = encode_ss_packet(
            eggress_protocol_shadowsocks::CipherMethod::Aes256Gcm,
            b"test-password-123456",
            &target,
            b"first",
        );
        client_socket.send(&pkt1).await.unwrap();

        let mut recv_buf = [0u8; 65535];
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            client_socket.recv(&mut recv_buf).await
        })
        .await
        .unwrap()
        .unwrap();

        let pkt2 = encode_ss_packet(
            eggress_protocol_shadowsocks::CipherMethod::Aes256Gcm,
            b"test-password-123456",
            &target,
            b"reuse",
        );
        client_socket.send(&pkt2).await.unwrap();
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
    async fn shadowsocks_standalone_wrong_password_fails() {
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = shadowsocks_config(direct_router());
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            shadowsocks_standalone_udp_relay(relay_sock, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let target = TargetAddr {
            host: TargetHost::Ip("127.0.0.1".parse().unwrap()),
            port: 8080,
        };
        let pkt = encode_ss_packet(
            eggress_protocol_shadowsocks::CipherMethod::Aes256Gcm,
            b"wrong-password-xxxxx",
            &target,
            b"wrong password",
        );
        client_socket.send(&pkt).await.unwrap();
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
    async fn shadowsocks_standalone_global_flow_cap_enforced() {
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let limits = UdpLimits {
            max_standalone_flows: 2,
            max_targets_per_association: 10,
            ..UdpLimits::default()
        };
        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = shadowsocks_config(direct_router());
        config.limits = limits;
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            shadowsocks_standalone_udp_relay(relay_sock, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let target1 = TargetAddr {
            host: TargetHost::Ip("127.0.0.1".parse().unwrap()),
            port: 8081,
        };
        let pkt1 = encode_ss_packet(
            eggress_protocol_shadowsocks::CipherMethod::Aes256Gcm,
            b"test-password-123456",
            &target1,
            b"flow1",
        );
        client_socket.send(&pkt1).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let target2 = TargetAddr {
            host: TargetHost::Ip("127.0.0.1".parse().unwrap()),
            port: 8082,
        };
        let pkt2 = encode_ss_packet(
            eggress_protocol_shadowsocks::CipherMethod::Aes256Gcm,
            b"test-password-123456",
            &target2,
            b"flow2",
        );
        client_socket.send(&pkt2).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let client2 = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client2.connect(relay_addr).await.unwrap();

        let target3 = TargetAddr {
            host: TargetHost::Ip("127.0.0.1".parse().unwrap()),
            port: 8083,
        };
        let pkt3 = encode_ss_packet(
            eggress_protocol_shadowsocks::CipherMethod::Aes256Gcm,
            b"test-password-123456",
            &target3,
            b"flow3",
        );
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
    async fn shadowsocks_standalone_global_flow_cap_rejects_new_target_from_existing_client() {
        let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let relay_addr = relay_socket.local_addr().unwrap();

        let limits = UdpLimits {
            max_standalone_flows: 1,
            max_targets_per_association: 10,
            ..UdpLimits::default()
        };
        let udp_metrics = Arc::new(UdpMetrics::new());
        let mut config = shadowsocks_config(direct_router());
        config.limits = limits;
        config.udp_metrics = udp_metrics.clone();
        let cancel = CancellationToken::new();

        let relay_cancel = cancel.clone();
        let relay_sock = relay_socket.clone();
        let relay_handle = tokio::spawn(async move {
            shadowsocks_standalone_udp_relay(relay_sock, config, relay_cancel).await
        });

        let client_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client_socket.connect(relay_addr).await.unwrap();

        let target1 = TargetAddr {
            host: TargetHost::Ip("127.0.0.1".parse().unwrap()),
            port: 8081,
        };
        let pkt1 = encode_ss_packet(
            eggress_protocol_shadowsocks::CipherMethod::Aes256Gcm,
            b"test-password-123456",
            &target1,
            b"flow1",
        );
        client_socket.send(&pkt1).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let target2 = TargetAddr {
            host: TargetHost::Ip("127.0.0.1".parse().unwrap()),
            port: 8082,
        };
        let pkt2 = encode_ss_packet(
            eggress_protocol_shadowsocks::CipherMethod::Aes256Gcm,
            b"test-password-123456",
            &target2,
            b"flow2",
        );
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
}
