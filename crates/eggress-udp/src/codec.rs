pub use eggress_protocol_socks::socks5::server::{SocksAddr, ATYP_DOMAIN, ATYP_IPV4, ATYP_IPV6};
pub use eggress_protocol_socks::socks5::udp_codec::*;

use crate::error::UdpError;
use crate::limits::UdpLimits;

/// Selects the response framing used by standalone SOCKS5 UDP relay flows.
///
/// `Rfc1928` includes the SOCKS5 UDP address header in replies. `Pproxy`
/// matches pproxy 2.7.9's `Socks5` behavior: requests remain standard RFC 1928,
/// but replies are bare payload bytes because its `udp_pack` returns data
/// unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UdpFraming {
    /// RFC 1928 headers in both request and response directions.
    Rfc1928,
    /// RFC 1928 request headers and bare-payload responses, as in pproxy 2.7.9.
    Pproxy,
}

impl UdpFraming {
    /// Map an explicit compiled UDP listener mode to standalone SOCKS5 UDP
    /// framing. Non-SOCKS5 UDP modes have no value here.
    pub const fn for_mode(mode: crate::UdpMode) -> Option<Self> {
        match mode {
            crate::UdpMode::Socks5UdpAssociate => Some(Self::Rfc1928),
            crate::UdpMode::StandalonePproxyUdp => Some(Self::Pproxy),
            crate::UdpMode::ShadowsocksUdp | crate::UdpMode::Echo | crate::UdpMode::FixedTarget => {
                None
            }
        }
    }

    /// Decode a client request. Both modes use the same RFC 1928 request
    /// format; pproxy's compatibility difference exists only in replies.
    pub fn decode_request<'a>(
        self,
        packet: &'a [u8],
        limits: &UdpLimits,
    ) -> Result<Socks5UdpRequest<'a>, UdpError> {
        let _ = self;
        decode_packet(packet, limits)
    }

    /// Encode a standalone relay response according to the selected framing.
    pub fn encode_reply(
        self,
        target: &SocksAddr,
        payload: &[u8],
        out: &mut Vec<u8>,
    ) -> Result<(), UdpCodecError> {
        match self {
            Self::Rfc1928 => encode_socks5_udp_datagram(target, payload, out),
            Self::Pproxy => {
                out.extend_from_slice(payload);
                Ok(())
            }
        }
    }
}

pub fn decode_packet<'a>(
    packet: &'a [u8],
    limits: &UdpLimits,
) -> Result<Socks5UdpRequest<'a>, UdpError> {
    if packet.len() > limits.max_datagram_size {
        return Err(UdpError::DatagramTooLarge(
            packet.len(),
            limits.max_datagram_size,
        ));
    }
    Ok(decode_socks5_udp_datagram(packet)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ipv4_packet(target: [u8; 4], port: u16, payload: &[u8]) -> Vec<u8> {
        let mut pkt = vec![0x00, 0x00, 0x00, ATYP_IPV4];
        pkt.extend_from_slice(&target);
        pkt.extend_from_slice(&port.to_be_bytes());
        pkt.extend_from_slice(payload);
        pkt
    }

    #[test]
    fn framing_maps_only_the_socks5_modes() {
        assert_eq!(
            UdpFraming::for_mode(crate::UdpMode::Socks5UdpAssociate),
            Some(UdpFraming::Rfc1928)
        );
        assert_eq!(
            UdpFraming::for_mode(crate::UdpMode::StandalonePproxyUdp),
            Some(UdpFraming::Pproxy)
        );
        assert_eq!(UdpFraming::for_mode(crate::UdpMode::ShadowsocksUdp), None);
        assert_eq!(UdpFraming::for_mode(crate::UdpMode::Echo), None);
        assert_eq!(UdpFraming::for_mode(crate::UdpMode::FixedTarget), None);
    }

    #[test]
    fn framing_modes_encode_replies_and_decode_requests_identically() {
        let target = SocksAddr::IPv4([192, 168, 1, 1], 8080);
        let payload = b"hello";
        let limits = UdpLimits {
            max_datagram_size: 65535,
            ..Default::default()
        };
        let request_packet = ipv4_packet([192, 168, 1, 1], 8080, payload);

        let mut rfc_reply = Vec::new();
        UdpFraming::Rfc1928
            .encode_reply(&target, payload, &mut rfc_reply)
            .unwrap();
        assert_eq!(rfc_reply, request_packet);

        let mut pproxy_reply = Vec::new();
        UdpFraming::Pproxy
            .encode_reply(&target, payload, &mut pproxy_reply)
            .unwrap();
        assert_eq!(pproxy_reply, payload);

        for framing in [UdpFraming::Rfc1928, UdpFraming::Pproxy] {
            let request = framing.decode_request(&request_packet, &limits).unwrap();
            assert_eq!(request.target, target);
            assert_eq!(request.payload, payload);
        }
    }

    #[test]
    fn decode_within_limits() {
        let limits = UdpLimits {
            max_datagram_size: 65535,
            ..Default::default()
        };
        let pkt = ipv4_packet([192, 168, 1, 1], 8080, b"hello");
        let req = decode_packet(&pkt, &limits).unwrap();
        assert_eq!(req.target, SocksAddr::IPv4([192, 168, 1, 1], 8080));
        assert_eq!(req.payload, b"hello");
    }

    #[test]
    fn decode_rejects_oversized_packet() {
        let limits = UdpLimits {
            max_datagram_size: 10,
            ..Default::default()
        };
        let pkt = ipv4_packet([192, 168, 1, 1], 8080, b"hello world this is long");
        // 4 (header) + 4 (ip) + 2 (port) + 24 (payload) = 34
        assert_eq!(pkt.len(), 34);
        let result = decode_packet(&pkt, &limits);
        assert!(matches!(result, Err(UdpError::DatagramTooLarge(34, 10))));
    }

    #[test]
    fn decode_exactly_at_limit() {
        let limits = UdpLimits {
            max_datagram_size: 12,
            ..Default::default()
        };
        let pkt = ipv4_packet([192, 168, 1, 1], 80, b"hi");
        // 4 (header) + 4 (ip) + 2 (port) + 2 (payload) = 12
        assert_eq!(pkt.len(), 12);
        let req = decode_packet(&pkt, &limits).unwrap();
        assert_eq!(req.payload, b"hi");
    }

    #[test]
    fn decode_one_over_limit() {
        let limits = UdpLimits {
            max_datagram_size: 11,
            ..Default::default()
        };
        let pkt = ipv4_packet([192, 168, 1, 1], 80, b"hi");
        // 4 (header) + 4 (ip) + 2 (port) + 2 (payload) = 12
        assert_eq!(pkt.len(), 12);
        let result = decode_packet(&pkt, &limits);
        assert!(matches!(result, Err(UdpError::DatagramTooLarge(12, 11))));
    }

    #[test]
    fn codec_error_converts() {
        let limits = UdpLimits {
            max_datagram_size: 65535,
            ..Default::default()
        };
        let pkt = vec![0x00, 0x00];
        let result = decode_packet(&pkt, &limits);
        assert!(matches!(
            result,
            Err(UdpError::Codec(UdpCodecError::TooShort))
        ));
    }
}
