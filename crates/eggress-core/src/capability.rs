use eggress_uri::CredentialSpec;
use eggress_uri::ProtocolSpec;
use eggress_uri::ProxyChainSpec;

/// Transport capability for upstream chains.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportCapability {
    TcpConnect,
    UdpAssociate,
}

/// Result of checking a specific transport capability.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CapabilityResult {
    Supported,
    UnsupportedProtocol { protocol: String },
    UnsupportedChain { reason: String },
}

/// Combined capabilities for an upstream chain.
#[derive(Debug, Clone)]
pub struct UpstreamCapabilities {
    pub tcp_connect: CapabilityResult,
    pub udp_associate: CapabilityResult,
}

impl UpstreamCapabilities {
    pub fn is_tcp_supported(&self) -> bool {
        self.tcp_connect == CapabilityResult::Supported
    }

    pub fn is_udp_supported(&self) -> bool {
        self.udp_associate == CapabilityResult::Supported
    }
}

/// Whether `method` is a Shadowsocks AEAD method supported by the UDP
/// relay codec.
///
/// Mirrors `CipherMethod::parse_method` exactly: the four AEAD names are
/// matched case-insensitively and legacy or unknown methods are rejected.
pub fn shadowsocks_udp_method_supported(method: &str) -> bool {
    matches!(
        method.to_lowercase().as_str(),
        "aes-128-gcm" | "aes-192-gcm" | "aes-256-gcm" | "chacha20-ietf-poly1305"
    )
}

/// Classify the capabilities of a proxy chain.
///
/// Rules:
/// - Direct route (0 hops): TCP and UDP are not handled via upstream capability
/// - HTTP upstream: TCP CONNECT supported; UDP unsupported
/// - SOCKS4 upstream: TCP CONNECT supported; UDP unsupported
/// - SOCKS5 upstream: TCP CONNECT supported; UDP supported
/// - Shadowsocks upstream: TCP CONNECT supported; UDP supported
/// - Multi-hop: TCP may be supported; UDP is supported when every hop has a
///   proven UDP codec (SOCKS5 or Shadowsocks)
pub fn classify_upstream_chain(chain: &ProxyChainSpec) -> UpstreamCapabilities {
    match chain.hops.len() {
        0 => UpstreamCapabilities {
            tcp_connect: CapabilityResult::UnsupportedChain {
                reason: "direct".to_string(),
            },
            udp_associate: CapabilityResult::UnsupportedChain {
                reason: "direct".to_string(),
            },
        },
        1 => {
            let hop = &chain.hops[0];
            if hop.protocols.len() == 1 {
                classify_single_protocol(hop.protocols[0], hop.credentials.as_ref())
            } else if hop.protocols.contains(&ProtocolSpec::Quic)
                && hop.protocols.iter().any(|protocol| {
                    matches!(
                        protocol,
                        ProtocolSpec::Http
                            | ProtocolSpec::HttpOnly
                            | ProtocolSpec::Socks4
                            | ProtocolSpec::Socks5
                            | ProtocolSpec::Raw
                    )
                })
            {
                UpstreamCapabilities {
                    tcp_connect: CapabilityResult::Supported,
                    udp_associate: CapabilityResult::UnsupportedProtocol {
                        protocol: "QUIC UDP stream mapping".to_string(),
                    },
                }
            } else {
                UpstreamCapabilities {
                    tcp_connect: CapabilityResult::UnsupportedChain {
                        reason: "multi-protocol".to_string(),
                    },
                    udp_associate: CapabilityResult::UnsupportedChain {
                        reason: "multi-protocol".to_string(),
                    },
                }
            }
        }
        _ if chain.hops.len() > 1 && chain.hops[0].protocols.contains(&ProtocolSpec::Quic) => {
            UpstreamCapabilities {
                tcp_connect: CapabilityResult::Supported,
                udp_associate: CapabilityResult::UnsupportedChain {
                    reason: "QUIC UDP stream mapping is only supported at the first hop"
                        .to_string(),
                },
            }
        }
        _ => {
            let udp_supported = chain.hops.iter().all(hop_supports_udp);
            UpstreamCapabilities {
                tcp_connect: CapabilityResult::Supported,
                udp_associate: if udp_supported {
                    CapabilityResult::Supported
                } else {
                    let all_udp_protocols = chain.hops.iter().all(|hop| {
                        hop.protocols.len() == 1
                            && matches!(
                                hop.protocols[0],
                                ProtocolSpec::Socks5 | ProtocolSpec::Shadowsocks
                            )
                    });
                    CapabilityResult::UnsupportedChain {
                        reason: if !all_udp_protocols {
                            "multi-hop contains a non-UDP protocol".to_string()
                        } else if chain.hops.iter().any(|hop| {
                            hop.protocols[0] == ProtocolSpec::Shadowsocks
                                && hop.credentials.is_none()
                        }) {
                            "multi-hop contains a credential-less Shadowsocks hop".to_string()
                        } else {
                            "multi-hop contains a Shadowsocks hop with an unsupported method"
                                .to_string()
                        },
                    }
                },
            }
        }
    }
}

fn hop_supports_udp(hop: &eggress_uri::ProxyHopSpec) -> bool {
    if hop.protocols.len() != 1 {
        return false;
    }
    match hop.protocols[0] {
        ProtocolSpec::Socks5 => true,
        ProtocolSpec::Shadowsocks => hop
            .credentials
            .as_ref()
            .is_some_and(|credentials| shadowsocks_udp_method_supported(&credentials.username)),
        _ => false,
    }
}

fn classify_single_protocol(
    protocol: ProtocolSpec,
    credentials: Option<&CredentialSpec>,
) -> UpstreamCapabilities {
    match protocol {
        ProtocolSpec::Http | ProtocolSpec::HttpOnly => UpstreamCapabilities {
            tcp_connect: CapabilityResult::Supported,
            udp_associate: CapabilityResult::UnsupportedProtocol {
                protocol: "Http".to_string(),
            },
        },
        ProtocolSpec::Socks4 => UpstreamCapabilities {
            tcp_connect: CapabilityResult::Supported,
            udp_associate: CapabilityResult::UnsupportedProtocol {
                protocol: "Socks4".to_string(),
            },
        },
        ProtocolSpec::Socks5 => UpstreamCapabilities {
            tcp_connect: CapabilityResult::Supported,
            udp_associate: CapabilityResult::Supported,
        },
        ProtocolSpec::Shadowsocks => UpstreamCapabilities {
            tcp_connect: CapabilityResult::Supported,
            udp_associate: match credentials {
                None => CapabilityResult::UnsupportedProtocol {
                    protocol: "Shadowsocks (missing credentials)".to_string(),
                },
                Some(credentials) if !shadowsocks_udp_method_supported(&credentials.username) => {
                    CapabilityResult::UnsupportedProtocol {
                        protocol: "Shadowsocks (unsupported method)".to_string(),
                    }
                }
                Some(_) => CapabilityResult::Supported,
            },
        },
        ProtocolSpec::ShadowsocksR => UpstreamCapabilities {
            tcp_connect: CapabilityResult::Supported,
            udp_associate: CapabilityResult::UnsupportedProtocol {
                protocol: "ShadowsocksR".to_string(),
            },
        },
        ProtocolSpec::Trojan => UpstreamCapabilities {
            tcp_connect: CapabilityResult::Supported,
            udp_associate: CapabilityResult::UnsupportedProtocol {
                protocol: "Trojan".to_string(),
            },
        },
        ProtocolSpec::Http2 => UpstreamCapabilities {
            tcp_connect: CapabilityResult::Supported,
            udp_associate: CapabilityResult::UnsupportedProtocol {
                protocol: "Http2".to_string(),
            },
        },
        ProtocolSpec::Http3 => UpstreamCapabilities {
            tcp_connect: CapabilityResult::Supported,
            udp_associate: CapabilityResult::UnsupportedProtocol {
                protocol: "Http3".to_string(),
            },
        },
        ProtocolSpec::Quic => UpstreamCapabilities {
            tcp_connect: CapabilityResult::UnsupportedChain {
                reason: "QUIC requires an application protocol".to_string(),
            },
            udp_associate: CapabilityResult::UnsupportedProtocol {
                protocol: "Quic".to_string(),
            },
        },
        ProtocolSpec::WebSocket => UpstreamCapabilities {
            tcp_connect: CapabilityResult::Supported,
            udp_associate: CapabilityResult::UnsupportedProtocol {
                protocol: "WebSocket".to_string(),
            },
        },
        ProtocolSpec::Raw => UpstreamCapabilities {
            tcp_connect: CapabilityResult::Supported,
            udp_associate: CapabilityResult::UnsupportedProtocol {
                protocol: "Raw".to_string(),
            },
        },
        ProtocolSpec::Ssh => UpstreamCapabilities {
            tcp_connect: CapabilityResult::Supported,
            udp_associate: CapabilityResult::UnsupportedProtocol {
                protocol: "Ssh".to_string(),
            },
        },
        ProtocolSpec::Unix => UpstreamCapabilities {
            tcp_connect: CapabilityResult::Supported,
            udp_associate: CapabilityResult::UnsupportedProtocol {
                protocol: "Unix".to_string(),
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eggress_uri::{CredentialSpec, EndpointSpec, ProxyHopSpec};

    fn chain(hops: Vec<ProxyHopSpec>) -> ProxyChainSpec {
        ProxyChainSpec { hops }
    }

    fn hop(protocols: Vec<ProtocolSpec>) -> ProxyHopSpec {
        ProxyHopSpec {
            protocols,
            endpoint: EndpointSpec {
                host: "proxy.example".to_string(),
                port: 1080,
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

    fn hop_with_creds(protocols: Vec<ProtocolSpec>) -> ProxyHopSpec {
        ProxyHopSpec {
            protocols,
            endpoint: EndpointSpec {
                host: "proxy.example".to_string(),
                port: 1080,
            },
            credentials: Some(CredentialSpec {
                username: "user".to_string(),
                password: "pass".to_string(),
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

    #[test]
    fn single_socks5_hop_supported() {
        let c = chain(vec![hop(vec![ProtocolSpec::Socks5])]);
        let caps = classify_upstream_chain(&c);
        assert!(caps.is_tcp_supported());
        assert!(caps.is_udp_supported());
        assert_eq!(caps.tcp_connect, CapabilityResult::Supported);
        assert_eq!(caps.udp_associate, CapabilityResult::Supported);
    }

    #[test]
    fn single_socks5_with_credentials_supported() {
        let c = chain(vec![hop_with_creds(vec![ProtocolSpec::Socks5])]);
        let caps = classify_upstream_chain(&c);
        assert!(caps.is_tcp_supported());
        assert!(caps.is_udp_supported());
    }

    #[test]
    fn single_http_hop() {
        let c = chain(vec![hop(vec![ProtocolSpec::Http])]);
        let caps = classify_upstream_chain(&c);
        assert!(caps.is_tcp_supported());
        assert!(!caps.is_udp_supported());
        assert_eq!(caps.tcp_connect, CapabilityResult::Supported);
        assert_eq!(
            caps.udp_associate,
            CapabilityResult::UnsupportedProtocol {
                protocol: "Http".to_string()
            }
        );
    }

    #[test]
    fn single_socks4_hop() {
        let c = chain(vec![hop(vec![ProtocolSpec::Socks4])]);
        let caps = classify_upstream_chain(&c);
        assert!(caps.is_tcp_supported());
        assert!(!caps.is_udp_supported());
        assert_eq!(
            caps.udp_associate,
            CapabilityResult::UnsupportedProtocol {
                protocol: "Socks4".to_string()
            }
        );
    }

    fn shadowsocks_hop(method: &str) -> ProxyHopSpec {
        let mut hop = hop_with_creds(vec![ProtocolSpec::Shadowsocks]);
        hop.credentials.as_mut().unwrap().username = method.to_string();
        hop
    }

    #[test]
    fn single_shadowsocks_hop() {
        let c = chain(vec![shadowsocks_hop("aes-256-gcm")]);
        let caps = classify_upstream_chain(&c);
        assert!(caps.is_tcp_supported());
        assert!(caps.is_udp_supported());
        assert_eq!(caps.tcp_connect, CapabilityResult::Supported);
        assert_eq!(caps.udp_associate, CapabilityResult::Supported);
    }

    #[test]
    fn single_shadowsocks_hop_without_credentials_udp_unsupported() {
        let c = chain(vec![hop(vec![ProtocolSpec::Shadowsocks])]);
        let caps = classify_upstream_chain(&c);
        assert!(caps.is_tcp_supported());
        assert!(!caps.is_udp_supported());
        assert_eq!(
            caps.udp_associate,
            CapabilityResult::UnsupportedProtocol {
                protocol: "Shadowsocks (missing credentials)".to_string()
            }
        );
    }

    #[test]
    fn multi_hop_shadowsocks_without_credentials_udp_unsupported() {
        let c = chain(vec![
            shadowsocks_hop("aes-256-gcm"),
            hop(vec![ProtocolSpec::Shadowsocks]),
        ]);
        let caps = classify_upstream_chain(&c);
        assert!(caps.is_tcp_supported());
        assert!(!caps.is_udp_supported());
        assert!(matches!(
            caps.udp_associate,
            CapabilityResult::UnsupportedChain { ref reason }
                if reason == "multi-hop contains a credential-less Shadowsocks hop"
        ));
    }

    #[test]
    fn shadowsocks_udp_method_predicate_matches_supported_aead_set() {
        for method in [
            "aes-128-gcm",
            "aes-192-gcm",
            "aes-256-gcm",
            "chacha20-ietf-poly1305",
            "AES-256-GCM",
            "ChaCha20-IETF-Poly1305",
        ] {
            assert!(shadowsocks_udp_method_supported(method), "{method}");
        }
        for method in ["aes-256-cfb", "rc4-md5", "chacha20", "", "aes-256-gcm "] {
            assert!(!shadowsocks_udp_method_supported(method), "{method}");
        }
    }

    #[test]
    fn single_shadowsocks_hop_with_legacy_or_unknown_method_udp_unsupported() {
        for method in ["aes-256-cfb", "not-a-cipher"] {
            let c = chain(vec![shadowsocks_hop(method)]);
            let caps = classify_upstream_chain(&c);
            assert!(caps.is_tcp_supported());
            assert!(!caps.is_udp_supported());
            assert_eq!(
                caps.udp_associate,
                CapabilityResult::UnsupportedProtocol {
                    protocol: "Shadowsocks (unsupported method)".to_string()
                }
            );
        }
    }

    #[test]
    fn multi_hop_shadowsocks_with_unsupported_method_udp_unsupported() {
        let c = chain(vec![
            shadowsocks_hop("aes-256-gcm"),
            shadowsocks_hop("aes-256-cfb"),
        ]);
        let caps = classify_upstream_chain(&c);
        assert!(caps.is_tcp_supported());
        assert!(!caps.is_udp_supported());
        assert!(matches!(
            caps.udp_associate,
            CapabilityResult::UnsupportedChain { ref reason }
                if reason == "multi-hop contains a Shadowsocks hop with an unsupported method"
        ));
    }

    #[test]
    fn multi_hop_socks5_and_shadowsocks_supported() {
        let c = chain(vec![
            hop(vec![ProtocolSpec::Socks5]),
            shadowsocks_hop("chacha20-ietf-poly1305"),
        ]);
        let caps = classify_upstream_chain(&c);
        assert!(caps.is_tcp_supported());
        assert!(caps.is_udp_supported());
    }

    #[test]
    fn multi_protocol_hop_unsupported() {
        let c = chain(vec![hop(vec![ProtocolSpec::Http, ProtocolSpec::Socks5])]);
        let caps = classify_upstream_chain(&c);
        assert!(!caps.is_tcp_supported());
        assert!(!caps.is_udp_supported());
        assert_eq!(
            caps.tcp_connect,
            CapabilityResult::UnsupportedChain {
                reason: "multi-protocol".to_string()
            }
        );
    }

    #[test]
    fn multi_hop_chain_tcp_supported_udp_unsupported() {
        let c = chain(vec![
            hop(vec![ProtocolSpec::Socks5]),
            hop(vec![ProtocolSpec::Http]),
        ]);
        let caps = classify_upstream_chain(&c);
        assert!(caps.is_tcp_supported());
        assert!(!caps.is_udp_supported());
        assert_eq!(caps.tcp_connect, CapabilityResult::Supported);
        assert_eq!(
            caps.udp_associate,
            CapabilityResult::UnsupportedChain {
                reason: "multi-hop contains a non-UDP protocol".to_string()
            }
        );
    }

    #[test]
    fn empty_hops_direct() {
        let c = chain(vec![]);
        let caps = classify_upstream_chain(&c);
        assert!(!caps.is_tcp_supported());
        assert!(!caps.is_udp_supported());
        assert_eq!(
            caps.tcp_connect,
            CapabilityResult::UnsupportedChain {
                reason: "direct".to_string()
            }
        );
        assert_eq!(
            caps.udp_associate,
            CapabilityResult::UnsupportedChain {
                reason: "direct".to_string()
            }
        );
    }

    #[test]
    fn unsupported_reason_labels_stable() {
        let c = chain(vec![]);
        let caps = classify_upstream_chain(&c);
        match &caps.tcp_connect {
            CapabilityResult::UnsupportedChain { reason } => {
                assert_eq!(reason, "direct");
            }
            _ => panic!("expected UnsupportedChain"),
        }

        let c = chain(vec![
            hop(vec![ProtocolSpec::Socks5]),
            hop(vec![ProtocolSpec::Http]),
        ]);
        let caps = classify_upstream_chain(&c);
        match &caps.udp_associate {
            CapabilityResult::UnsupportedChain { reason } => {
                assert_eq!(reason, "multi-hop contains a non-UDP protocol");
            }
            _ => panic!("expected UnsupportedChain"),
        }

        let c = chain(vec![hop(vec![ProtocolSpec::Http])]);
        let caps = classify_upstream_chain(&c);
        match &caps.udp_associate {
            CapabilityResult::UnsupportedProtocol { protocol } => {
                assert_eq!(protocol, "Http");
            }
            _ => panic!("expected UnsupportedProtocol"),
        }
    }
}
