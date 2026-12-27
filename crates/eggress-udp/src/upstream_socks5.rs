use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use eggress_core::UpstreamId;
use eggress_protocol_socks::socks5::server::{SocksAddr, ATYP_DOMAIN, ATYP_IPV4, ATYP_IPV6};
use eggress_uri::ProxyHopSpec;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::task::JoinHandle;
use tokio::time;
use tokio_util::sync::CancellationToken;

const SOCKS5_VERSION: u8 = 0x05;
const AUTH_NONE: u8 = 0x00;
const AUTH_USERNAME_PASSWORD: u8 = 0x02;
const AUTH_VERSION: u8 = 0x01;
const CMD_UDP_ASSOCIATE: u8 = 0x03;

#[derive(Debug, thiserror::Error)]
pub enum UdpUpstreamError {
    #[error("unsupported protocol")]
    UnsupportedProtocol,
    #[error("unsupported multi-hop chain")]
    UnsupportedMultiHop,
    #[error("TCP connect failed: {0}")]
    TcpConnect(#[source] std::io::Error),
    #[error("SOCKS5 method negotiation rejected")]
    SocksMethodRejected,
    #[error("SOCKS5 authentication failed")]
    SocksAuthFailed,
    #[error("SOCKS5 UDP ASSOCIATE rejected: {0}")]
    SocksAssociateRejected(u8),
    #[error("malformed SOCKS5 reply")]
    MalformedSocksReply,
    #[error("UDP relay address invalid")]
    UdpRelayAddressInvalid,
    #[error("handshake timed out")]
    Timeout,
    #[error("credential too long for SOCKS5 encoding")]
    CredentialTooLong,
    #[error("domain too long for SOCKS5 encoding")]
    DomainTooLong,
    #[error("I/O error: {0}")]
    Io(#[source] std::io::Error),
}

impl UdpUpstreamError {
    pub fn reason_label(&self) -> &'static str {
        match self {
            Self::UnsupportedProtocol => "unsupported_protocol",
            Self::UnsupportedMultiHop => "unsupported_multi_hop",
            Self::TcpConnect(_) => "tcp_connect",
            Self::SocksMethodRejected => "method_rejected",
            Self::SocksAuthFailed => "auth_failed",
            Self::SocksAssociateRejected(_) => "associate_rejected",
            Self::MalformedSocksReply => "malformed_reply",
            Self::UdpRelayAddressInvalid => "bad_relay_addr",
            Self::Timeout => "timeout",
            Self::CredentialTooLong => "credential_too_long",
            Self::DomainTooLong => "domain_too_long",
            Self::Io(_) => "io",
        }
    }
}

pub struct Socks5UdpUpstreamConfig {
    pub upstream_id: UpstreamId,
    pub hop: ProxyHopSpec,
    pub connect_timeout: Duration,
    /// Preferred local UDP bind for the upstream socket.
    ///
    /// The effective bind is family-corrected against the negotiated
    /// relay address (see [`effective_udp_bind`]): when the requested
    /// family matches the relay family it is used as-is (preserving
    /// operator-configured listener binds); on mismatch a wildcard
    /// ephemeral bind for the relay family is used so IPv6 relays do
    /// not fail with a cryptic address-family OS error.
    pub udp_bind: SocketAddr,
    /// Bound for the UDP-associate control TCP hold.
    ///
    /// `None` preserves the historical 300s default; callers with an idle
    /// policy (e.g. the relay's `target_idle_timeout`) pass `Some(timeout)`
    /// so the control task cannot outlive flow reaping.
    pub control_timeout: Option<Duration>,
}

/// Wildcard ephemeral bind matching the relay address family.
///
/// IPv4 relays bind `0.0.0.0:0`; IPv6 relays bind `[::]:0`. Kept local
/// to the UDP subsystem; not a generalized datagram socket factory.
pub fn wildcard_udp_bind_for_relay(relay: &SocketAddr) -> SocketAddr {
    match relay {
        SocketAddr::V4(_) => SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0),
        SocketAddr::V6(_) => SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0),
    }
}

/// Effective local bind for a SOCKS5 UDP upstream socket.
///
/// Returns `requested` when its family matches `relay`; otherwise
/// returns the wildcard bind for the relay family. This preserves
/// existing IPv4 listener behavior (configured `127.0.0.1:0` or
/// operator `upstream_udp_bind`) while making IPv6 relays usable.
pub fn effective_udp_bind(requested: SocketAddr, relay: &SocketAddr) -> SocketAddr {
    let same_family = matches!(
        (&requested, &relay),
        (SocketAddr::V4(_), SocketAddr::V4(_)) | (SocketAddr::V6(_), SocketAddr::V6(_))
    );
    if same_family {
        requested
    } else {
        wildcard_udp_bind_for_relay(relay)
    }
}

pub struct Socks5UdpUpstreamAssociation {
    pub upstream_id: UpstreamId,
    pub relay_addr: SocketAddr,
    pub control_task: JoinHandle<()>,
    pub control_cancel: CancellationToken,
    pub udp_socket: Arc<tokio::net::UdpSocket>,
}

fn checked_u8_len(value: &str, field: &'static str) -> Result<u8, UdpUpstreamError> {
    if value.len() > u8::MAX as usize {
        match field {
            "credential" => Err(UdpUpstreamError::CredentialTooLong),
            "domain" => Err(UdpUpstreamError::DomainTooLong),
            _ => Err(UdpUpstreamError::MalformedSocksReply),
        }
    } else {
        Ok(value.len() as u8)
    }
}

pub async fn open_socks5_udp_upstream(
    config: Socks5UdpUpstreamConfig,
    target_hint: Option<SocksAddr>,
) -> Result<Socks5UdpUpstreamAssociation, UdpUpstreamError> {
    time::timeout(
        config.connect_timeout,
        open_socks5_udp_upstream_inner(config, target_hint),
    )
    .await
    .map_err(|_| UdpUpstreamError::Timeout)?
}

async fn open_socks5_udp_upstream_inner(
    config: Socks5UdpUpstreamConfig,
    target_hint: Option<SocksAddr>,
) -> Result<Socks5UdpUpstreamAssociation, UdpUpstreamError> {
    if config.hop.protocols.len() > 1 {
        return Err(UdpUpstreamError::UnsupportedMultiHop);
    }

    let has_socks5 = config
        .hop
        .protocols
        .contains(&eggress_uri::ProtocolSpec::Socks5);
    if !has_socks5 {
        return Err(UdpUpstreamError::UnsupportedProtocol);
    }

    let endpoint = &config.hop.endpoint;
    let connect_addr: SocketAddr = resolve_endpoint(endpoint)
        .await
        .map_err(UdpUpstreamError::TcpConnect)?;

    let mut stream = TcpStream::connect(connect_addr)
        .await
        .map_err(UdpUpstreamError::TcpConnect)?;
    stream.set_nodelay(true).map_err(UdpUpstreamError::Io)?;

    let auth = config
        .hop
        .credentials
        .as_ref()
        .map(|c| (c.username.as_str(), c.password.as_str()));
    socks5_method_negotiate(&mut stream, auth).await?;
    if let Some((username, password)) = auth {
        socks5_auth(&mut stream, username, password).await?;
    }

    let hint = target_hint.unwrap_or(SocksAddr::IPv4([0, 0, 0, 0], 0));
    let relay_addr = socks5_udp_associate(&mut stream, &hint).await?;

    let relay_addr = if is_unspecified(&relay_addr) {
        let peer_ip = stream.peer_addr().map_err(UdpUpstreamError::Io)?.ip();
        SocketAddr::new(peer_ip, relay_addr.port())
    } else {
        relay_addr
    };

    // The relay family is known here (post-ASSOCIATE, post-unspecified
    // substitution), so select a family-compatible local bind. IPv4
    // callers keep their requested bind; IPv6 relays get `[::]:0`
    // instead of a hard-coded IPv4 loopback failure.
    let effective_bind = effective_udp_bind(config.udp_bind, &relay_addr);
    let udp_socket = tokio::net::UdpSocket::bind(effective_bind)
        .await
        .map_err(UdpUpstreamError::Io)?;
    let udp_socket = Arc::new(udp_socket);

    let control_cancel = CancellationToken::new();
    let control_task_cancel = control_cancel.clone();
    let control_timeout = config.control_timeout.unwrap_or(Duration::from_secs(300));
    let control_task = tokio::spawn(async move {
        let mut buf = [0u8; 1];
        // Surface a half-closed control connection: a timeout (idle peer)
        // and an orderly `Ok(0)`/error both mean the relay half is gone.
        if tokio::time::timeout(control_timeout, stream.read_exact(&mut buf))
            .await
            .is_err()
        {
            tracing::debug!("SOCKS5 UDP control connection idle timeout");
        }
        control_task_cancel.cancel();
    });

    Ok(Socks5UdpUpstreamAssociation {
        upstream_id: config.upstream_id,
        relay_addr,
        control_task,
        control_cancel,
        udp_socket,
    })
}

async fn resolve_endpoint(
    endpoint: &eggress_uri::EndpointSpec,
) -> Result<SocketAddr, std::io::Error> {
    let host = if endpoint.host.is_empty() {
        "127.0.0.1"
    } else {
        endpoint.host.as_str()
    };

    // Tuple form handles bare IPv6 literals (`::1`) without requiring
    // bracketed `[::1]:port` string formatting.
    let socket_addr = tokio::net::lookup_host((host, endpoint.port))
        .await?
        .next()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no addresses found"))?;

    Ok(socket_addr)
}

fn is_unspecified(addr: &SocketAddr) -> bool {
    match addr {
        SocketAddr::V4(v4) => {
            let ip = v4.ip();
            *ip == Ipv4Addr::UNSPECIFIED || *ip == Ipv4Addr::new(0, 0, 0, 0)
        }
        SocketAddr::V6(v6) => {
            let ip = v6.ip();
            *ip == Ipv6Addr::UNSPECIFIED
        }
    }
}

async fn resolve_domain_relay(domain: &str, port: u16) -> Result<SocketAddr, UdpUpstreamError> {
    tokio::net::lookup_host((domain, port))
        .await
        .map_err(UdpUpstreamError::Io)?
        .next()
        .ok_or(UdpUpstreamError::UdpRelayAddressInvalid)
}

async fn socks5_method_negotiate(
    stream: &mut TcpStream,
    auth: Option<(&str, &str)>,
) -> Result<(), UdpUpstreamError> {
    // Offer only the method we can complete: when credentials are
    // configured, accepting AUTH_NONE lets a server downgrade the
    // association and desync the unconditional client-side auth step.
    let offered = if auth.is_some() {
        AUTH_USERNAME_PASSWORD
    } else {
        AUTH_NONE
    };
    let buf = encode_method_negotiation(&[offered]);
    stream.write_all(&buf).await.map_err(UdpUpstreamError::Io)?;
    stream.flush().await.map_err(UdpUpstreamError::Io)?;

    let mut reply = [0u8; 2];
    stream
        .read_exact(&mut reply)
        .await
        .map_err(UdpUpstreamError::Io)?;
    let selected = decode_method_selection(&reply)?;
    if selected != offered {
        return Err(UdpUpstreamError::SocksMethodRejected);
    }
    Ok(())
}

async fn socks5_auth(
    stream: &mut TcpStream,
    username: &str,
    password: &str,
) -> Result<(), UdpUpstreamError> {
    let u_len = checked_u8_len(username, "credential")?;
    let p_len = checked_u8_len(password, "credential")?;
    let mut buf = Vec::with_capacity(3 + username.len() + password.len());
    buf.push(AUTH_VERSION);
    buf.push(u_len);
    buf.extend_from_slice(username.as_bytes());
    buf.push(p_len);
    buf.extend_from_slice(password.as_bytes());
    stream.write_all(&buf).await.map_err(UdpUpstreamError::Io)?;
    stream.flush().await.map_err(UdpUpstreamError::Io)?;

    let version = stream.read_u8().await.map_err(UdpUpstreamError::Io)?;
    if version != AUTH_VERSION {
        return Err(UdpUpstreamError::SocksAuthFailed);
    }
    let status = stream.read_u8().await.map_err(UdpUpstreamError::Io)?;
    if status != 0x00 {
        return Err(UdpUpstreamError::SocksAuthFailed);
    }
    Ok(())
}

async fn socks5_udp_associate(
    stream: &mut TcpStream,
    target: &SocksAddr,
) -> Result<SocketAddr, UdpUpstreamError> {
    let mut buf = Vec::with_capacity(32);
    buf.push(SOCKS5_VERSION);
    buf.push(CMD_UDP_ASSOCIATE);
    buf.push(0x00);
    encode_socks_addr(target, &mut buf)?;
    stream.write_all(&buf).await.map_err(UdpUpstreamError::Io)?;
    stream.flush().await.map_err(UdpUpstreamError::Io)?;

    let version = stream.read_u8().await.map_err(UdpUpstreamError::Io)?;
    if version != SOCKS5_VERSION {
        return Err(UdpUpstreamError::MalformedSocksReply);
    }
    let rep = stream.read_u8().await.map_err(UdpUpstreamError::Io)?;
    if rep != 0x00 {
        return Err(UdpUpstreamError::SocksAssociateRejected(rep));
    }
    let _rsv = stream.read_u8().await.map_err(UdpUpstreamError::Io)?;

    let atyp = stream.read_u8().await.map_err(UdpUpstreamError::Io)?;
    let addr = match atyp {
        ATYP_IPV4 => {
            let mut addr = [0u8; 4];
            stream
                .read_exact(&mut addr)
                .await
                .map_err(UdpUpstreamError::Io)?;
            let port = stream.read_u16().await.map_err(UdpUpstreamError::Io)?;
            SocketAddr::new(IpAddr::V4(Ipv4Addr::from(addr)), port)
        }
        ATYP_IPV6 => {
            let mut addr = [0u8; 16];
            stream
                .read_exact(&mut addr)
                .await
                .map_err(UdpUpstreamError::Io)?;
            let port = stream.read_u16().await.map_err(UdpUpstreamError::Io)?;
            SocketAddr::new(IpAddr::V6(Ipv6Addr::from(addr)), port)
        }
        ATYP_DOMAIN => {
            let len = stream.read_u8().await.map_err(UdpUpstreamError::Io)? as usize;
            if len == 0 {
                return Err(UdpUpstreamError::UdpRelayAddressInvalid);
            }
            let mut domain = vec![0u8; len];
            stream
                .read_exact(&mut domain)
                .await
                .map_err(UdpUpstreamError::Io)?;
            let port = stream.read_u16().await.map_err(UdpUpstreamError::Io)?;
            let domain =
                String::from_utf8(domain).map_err(|_| UdpUpstreamError::UdpRelayAddressInvalid)?;
            resolve_domain_relay(&domain, port).await?
        }
        _ => return Err(UdpUpstreamError::UdpRelayAddressInvalid),
    };

    Ok(addr)
}

fn encode_socks_addr(addr: &SocksAddr, buf: &mut Vec<u8>) -> Result<(), UdpUpstreamError> {
    match addr {
        SocksAddr::IPv4(addr, port) => {
            buf.push(ATYP_IPV4);
            buf.extend_from_slice(addr);
            buf.extend_from_slice(&port.to_be_bytes());
        }
        SocksAddr::Domain(domain, port) => {
            buf.push(ATYP_DOMAIN);
            buf.push(checked_u8_len(domain, "domain")?);
            buf.extend_from_slice(domain.as_bytes());
            buf.extend_from_slice(&port.to_be_bytes());
        }
        SocksAddr::IPv6(addr, port) => {
            buf.push(ATYP_IPV6);
            buf.extend_from_slice(addr);
            buf.extend_from_slice(&port.to_be_bytes());
        }
    }
    Ok(())
}

pub fn encode_method_negotiation(methods: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(2 + methods.len());
    buf.push(SOCKS5_VERSION);
    buf.push(methods.len() as u8);
    buf.extend_from_slice(methods);
    buf
}

pub fn encode_auth_request(username: &str, password: &str) -> Result<Vec<u8>, UdpUpstreamError> {
    let u_len = checked_u8_len(username, "credential")?;
    let p_len = checked_u8_len(password, "credential")?;
    let mut buf = Vec::with_capacity(3 + username.len() + password.len());
    buf.push(AUTH_VERSION);
    buf.push(u_len);
    buf.extend_from_slice(username.as_bytes());
    buf.push(p_len);
    buf.extend_from_slice(password.as_bytes());
    Ok(buf)
}

pub fn encode_udp_associate_request(target: &SocksAddr) -> Result<Vec<u8>, UdpUpstreamError> {
    let mut buf = Vec::with_capacity(32);
    buf.push(SOCKS5_VERSION);
    buf.push(CMD_UDP_ASSOCIATE);
    buf.push(0x00);
    encode_socks_addr(target, &mut buf)?;
    Ok(buf)
}

pub fn decode_method_selection(buf: &[u8]) -> Result<u8, UdpUpstreamError> {
    if buf.len() < 2 {
        return Err(UdpUpstreamError::MalformedSocksReply);
    }
    if buf[0] != SOCKS5_VERSION {
        return Err(UdpUpstreamError::MalformedSocksReply);
    }
    Ok(buf[1])
}

pub fn decode_auth_response(buf: &[u8]) -> Result<(), UdpUpstreamError> {
    if buf.len() < 2 {
        return Err(UdpUpstreamError::MalformedSocksReply);
    }
    if buf[0] != AUTH_VERSION {
        return Err(UdpUpstreamError::MalformedSocksReply);
    }
    if buf[1] != 0x00 {
        return Err(UdpUpstreamError::SocksAuthFailed);
    }
    Ok(())
}

pub async fn decode_udp_associate_reply(buf: &[u8]) -> Result<SocketAddr, UdpUpstreamError> {
    if buf.len() < 4 {
        return Err(UdpUpstreamError::MalformedSocksReply);
    }
    if buf[0] != SOCKS5_VERSION {
        return Err(UdpUpstreamError::MalformedSocksReply);
    }
    let rep = buf[1];
    if rep != 0x00 {
        return Err(UdpUpstreamError::SocksAssociateRejected(rep));
    }
    let atyp = buf[3];
    match atyp {
        ATYP_IPV4 => {
            if buf.len() < 10 {
                return Err(UdpUpstreamError::MalformedSocksReply);
            }
            let mut addr = [0u8; 4];
            addr.copy_from_slice(&buf[4..8]);
            let port = u16::from_be_bytes([buf[8], buf[9]]);
            Ok(SocketAddr::new(IpAddr::V4(Ipv4Addr::from(addr)), port))
        }
        ATYP_IPV6 => {
            if buf.len() < 22 {
                return Err(UdpUpstreamError::MalformedSocksReply);
            }
            let mut addr = [0u8; 16];
            addr.copy_from_slice(&buf[4..20]);
            let port = u16::from_be_bytes([buf[20], buf[21]]);
            Ok(SocketAddr::new(IpAddr::V6(Ipv6Addr::from(addr)), port))
        }
        ATYP_DOMAIN => {
            if buf.len() < 5 {
                return Err(UdpUpstreamError::MalformedSocksReply);
            }
            let len = buf[4] as usize;
            if len == 0 || buf.len() < 5 + len + 2 {
                return Err(UdpUpstreamError::MalformedSocksReply);
            }
            let domain_bytes = &buf[5..5 + len];
            let domain = String::from_utf8(domain_bytes.to_vec())
                .map_err(|_| UdpUpstreamError::UdpRelayAddressInvalid)?;
            let port = u16::from_be_bytes([buf[5 + len], buf[6 + len]]);
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((&*domain, port))
                .await
                .map_err(UdpUpstreamError::Io)?
                .collect();
            addrs
                .into_iter()
                .next()
                .ok_or(UdpUpstreamError::UdpRelayAddressInvalid)
        }
        _ => Err(UdpUpstreamError::UdpRelayAddressInvalid),
    }
}

pub fn substitute_unspecified(addr: SocketAddr, peer_ip: IpAddr) -> SocketAddr {
    if is_unspecified(&addr) {
        SocketAddr::new(peer_ip, addr.port())
    } else {
        addr
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn encode_method_negotiation_no_auth() {
        let buf = encode_method_negotiation(&[AUTH_NONE]);
        assert_eq!(buf, vec![SOCKS5_VERSION, 1, AUTH_NONE]);
    }

    #[test]
    fn encode_method_negotiation_with_auth() {
        let buf = encode_method_negotiation(&[AUTH_USERNAME_PASSWORD]);
        assert_eq!(buf, vec![SOCKS5_VERSION, 1, AUTH_USERNAME_PASSWORD]);
    }

    async fn negotiate_against_server_reply(
        auth: Option<(&str, &str)>,
        reply: [u8; 2],
    ) -> (Result<(), UdpUpstreamError>, Vec<u8>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 3];
            socket.read_exact(&mut request).await.unwrap();
            socket.write_all(&reply).await.unwrap();
            request.to_vec()
        });
        let mut client = TcpStream::connect(addr).await.unwrap();
        let result = socks5_method_negotiate(&mut client, auth).await;
        let request = server.await.unwrap();
        (result, request)
    }

    #[tokio::test]
    async fn method_negotiation_offers_only_the_completable_method() {
        let (result, request) = negotiate_against_server_reply(
            Some(("user", "pass")),
            [SOCKS5_VERSION, AUTH_USERNAME_PASSWORD],
        )
        .await;
        assert!(result.is_ok());
        assert_eq!(request, vec![SOCKS5_VERSION, 1, AUTH_USERNAME_PASSWORD]);

        let (result, request) =
            negotiate_against_server_reply(None, [SOCKS5_VERSION, AUTH_NONE]).await;
        assert!(result.is_ok());
        assert_eq!(request, vec![SOCKS5_VERSION, 1, AUTH_NONE]);
    }

    #[tokio::test]
    async fn method_negotiation_rejects_unoffered_selection() {
        let (result, request) =
            negotiate_against_server_reply(Some(("user", "pass")), [SOCKS5_VERSION, AUTH_NONE])
                .await;
        assert!(matches!(result, Err(UdpUpstreamError::SocksMethodRejected)));
        assert_eq!(request, vec![SOCKS5_VERSION, 1, AUTH_USERNAME_PASSWORD]);

        let (result, _) =
            negotiate_against_server_reply(None, [SOCKS5_VERSION, AUTH_USERNAME_PASSWORD]).await;
        assert!(matches!(result, Err(UdpUpstreamError::SocksMethodRejected)));
    }

    #[test]
    fn encode_auth_request_wire_format() {
        let buf = encode_auth_request("user", "pass").unwrap();
        let expected = vec![
            AUTH_VERSION,
            4,
            b'u',
            b's',
            b'e',
            b'r',
            4,
            b'p',
            b'a',
            b's',
            b's',
        ];
        assert_eq!(buf, expected);
    }

    #[test]
    fn encode_udp_associate_request_ipv4() {
        let target = SocksAddr::IPv4([192, 168, 1, 1], 8080);
        let buf = encode_udp_associate_request(&target).unwrap();
        assert_eq!(buf[0], SOCKS5_VERSION);
        assert_eq!(buf[1], CMD_UDP_ASSOCIATE);
        assert_eq!(buf[2], 0x00);
        assert_eq!(buf[3], ATYP_IPV4);
        assert_eq!(&buf[4..8], &[192, 168, 1, 1]);
        assert_eq!(&buf[8..10], &8080u16.to_be_bytes());
    }

    #[test]
    fn encode_udp_associate_request_domain() {
        let target = SocksAddr::Domain("example.com".to_string(), 443);
        let buf = encode_udp_associate_request(&target).unwrap();
        assert_eq!(buf[0], SOCKS5_VERSION);
        assert_eq!(buf[1], CMD_UDP_ASSOCIATE);
        assert_eq!(buf[3], ATYP_DOMAIN);
        assert_eq!(buf[4], 11);
        assert_eq!(&buf[5..16], b"example.com");
        assert_eq!(&buf[16..18], &443u16.to_be_bytes());
    }

    #[test]
    fn decode_method_selection_success() {
        let buf = [SOCKS5_VERSION, AUTH_NONE];
        assert_eq!(decode_method_selection(&buf).unwrap(), AUTH_NONE);
    }

    #[test]
    fn decode_method_selection_rejected() {
        let buf = [SOCKS5_VERSION, 0xFF];
        assert_eq!(decode_method_selection(&buf).unwrap(), 0xFF);
    }

    #[test]
    fn decode_method_selection_bad_version() {
        let buf = [0x04, AUTH_NONE];
        assert!(matches!(
            decode_method_selection(&buf),
            Err(UdpUpstreamError::MalformedSocksReply)
        ));
    }

    #[test]
    fn decode_method_selection_too_short() {
        let buf = [SOCKS5_VERSION];
        assert!(matches!(
            decode_method_selection(&buf),
            Err(UdpUpstreamError::MalformedSocksReply)
        ));
    }

    #[test]
    fn decode_auth_response_success() {
        let buf = [AUTH_VERSION, 0x00];
        assert!(decode_auth_response(&buf).is_ok());
    }

    #[test]
    fn decode_auth_response_failure() {
        let buf = [AUTH_VERSION, 0x01];
        assert!(matches!(
            decode_auth_response(&buf),
            Err(UdpUpstreamError::SocksAuthFailed)
        ));
    }

    #[test]
    fn decode_auth_response_bad_version() {
        let buf = [0x02, 0x00];
        assert!(matches!(
            decode_auth_response(&buf),
            Err(UdpUpstreamError::MalformedSocksReply)
        ));
    }

    #[tokio::test]
    async fn decode_udp_associate_reply_success_ipv4() {
        let mut buf = vec![SOCKS5_VERSION, 0x00, 0x00, ATYP_IPV4];
        buf.extend_from_slice(&[10, 0, 0, 1]);
        buf.extend_from_slice(&9090u16.to_be_bytes());
        let addr = decode_udp_associate_reply(&buf).await.unwrap();
        assert_eq!(
            addr,
            SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)), 9090)
        );
    }

    #[tokio::test]
    async fn decode_udp_associate_reply_success_ipv6() {
        let mut buf = vec![SOCKS5_VERSION, 0x00, 0x00, ATYP_IPV6];
        buf.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
        buf.extend_from_slice(&53u16.to_be_bytes());
        let addr = decode_udp_associate_reply(&buf).await.unwrap();
        assert_eq!(addr, SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 53));
    }

    #[tokio::test]
    async fn decode_udp_associate_reply_failure() {
        let mut buf = vec![SOCKS5_VERSION, 0x01, 0x00, ATYP_IPV4];
        buf.extend_from_slice(&[0, 0, 0, 0]);
        buf.extend_from_slice(&0u16.to_be_bytes());
        assert!(matches!(
            decode_udp_associate_reply(&buf).await,
            Err(UdpUpstreamError::SocksAssociateRejected(0x01))
        ));
    }

    #[tokio::test]
    async fn decode_udp_associate_reply_bad_version() {
        let mut buf = vec![0x04, 0x00, 0x00, ATYP_IPV4];
        buf.extend_from_slice(&[0, 0, 0, 0]);
        buf.extend_from_slice(&0u16.to_be_bytes());
        assert!(matches!(
            decode_udp_associate_reply(&buf).await,
            Err(UdpUpstreamError::MalformedSocksReply)
        ));
    }

    #[tokio::test]
    async fn decode_udp_associate_reply_unsupported_atyp() {
        let buf = vec![
            SOCKS5_VERSION,
            0x00,
            0x00,
            0x05,
            0x01,
            0x02,
            0x03,
            0x04,
            0x00,
            0x50,
        ];
        assert!(matches!(
            decode_udp_associate_reply(&buf).await,
            Err(UdpUpstreamError::UdpRelayAddressInvalid)
        ));
    }

    #[tokio::test]
    async fn decode_udp_associate_reply_success_domain() {
        let domain = "localhost";
        let mut buf = vec![SOCKS5_VERSION, 0x00, 0x00, ATYP_DOMAIN];
        buf.push(domain.len() as u8);
        buf.extend_from_slice(domain.as_bytes());
        buf.extend_from_slice(&8080u16.to_be_bytes());
        let addr = decode_udp_associate_reply(&buf).await.unwrap();
        assert_eq!(addr.port(), 8080);
        assert!(addr.ip().is_loopback());
    }

    #[tokio::test]
    async fn decode_udp_associate_reply_domain_zero_length() {
        let mut buf = vec![SOCKS5_VERSION, 0x00, 0x00, ATYP_DOMAIN, 0x00];
        buf.extend_from_slice(&80u16.to_be_bytes());
        assert!(matches!(
            decode_udp_associate_reply(&buf).await,
            Err(UdpUpstreamError::MalformedSocksReply)
        ));
    }

    #[test]
    fn substitute_unspecified_replaces_zero_ipv4() {
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 1080);
        let result = substitute_unspecified(addr, IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1)));
        assert_eq!(
            result,
            SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1)), 1080)
        );
    }

    #[test]
    fn substitute_unspecified_keeps_nonzero() {
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)), 1080);
        let result = substitute_unspecified(addr, IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1)));
        assert_eq!(
            result,
            SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)), 1080)
        );
    }

    #[test]
    fn substitute_unspecified_replaces_zero_ipv6() {
        let addr = SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 53);
        let result = substitute_unspecified(addr, IpAddr::V6(Ipv6Addr::LOCALHOST));
        assert_eq!(result, SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 53));
    }

    #[test]
    fn is_unspecified_true_for_zero_v4() {
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 80);
        assert!(is_unspecified(&addr));
    }

    #[test]
    fn is_unspecified_false_for_nonzero_v4() {
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)), 80);
        assert!(!is_unspecified(&addr));
    }

    #[test]
    fn reason_labels() {
        let cases: Vec<(UdpUpstreamError, &str)> = vec![
            (
                UdpUpstreamError::UnsupportedProtocol,
                "unsupported_protocol",
            ),
            (
                UdpUpstreamError::UnsupportedMultiHop,
                "unsupported_multi_hop",
            ),
            (UdpUpstreamError::SocksMethodRejected, "method_rejected"),
            (UdpUpstreamError::SocksAuthFailed, "auth_failed"),
            (
                UdpUpstreamError::SocksAssociateRejected(0x01),
                "associate_rejected",
            ),
            (UdpUpstreamError::MalformedSocksReply, "malformed_reply"),
            (UdpUpstreamError::UdpRelayAddressInvalid, "bad_relay_addr"),
            (UdpUpstreamError::Timeout, "timeout"),
            (UdpUpstreamError::CredentialTooLong, "credential_too_long"),
            (UdpUpstreamError::DomainTooLong, "domain_too_long"),
        ];
        for (err, label) in cases {
            assert_eq!(err.reason_label(), label);
        }

        let io_err = std::io::Error::other("test");
        let err = UdpUpstreamError::Io(io_err);
        assert_eq!(err.reason_label(), "io");

        let io_err = std::io::Error::new(std::io::ErrorKind::ConnectionRefused, "test");
        let err = UdpUpstreamError::TcpConnect(io_err);
        assert_eq!(err.reason_label(), "tcp_connect");
    }

    #[test]
    fn credential_too_long_error() {
        let long = "x".repeat(256);
        assert!(matches!(
            checked_u8_len(&long, "credential"),
            Err(UdpUpstreamError::CredentialTooLong)
        ));
    }

    #[test]
    fn domain_too_long_error() {
        let long = "x".repeat(256);
        assert!(matches!(
            checked_u8_len(&long, "domain"),
            Err(UdpUpstreamError::DomainTooLong)
        ));
    }

    #[test]
    fn max_length_255_succeeds() {
        let max = "x".repeat(255);
        assert!(checked_u8_len(&max, "credential").is_ok());
        assert!(checked_u8_len(&max, "domain").is_ok());
    }

    #[test]
    fn encode_auth_request_rejects_long_credentials() {
        let long = "x".repeat(256);
        assert!(matches!(
            encode_auth_request(&long, "pass"),
            Err(UdpUpstreamError::CredentialTooLong)
        ));
        assert!(matches!(
            encode_auth_request("user", &long),
            Err(UdpUpstreamError::CredentialTooLong)
        ));
    }

    #[test]
    fn encode_socks_addr_rejects_long_domain() {
        let long = "x".repeat(256);
        let addr = SocksAddr::Domain(long, 443);
        let mut buf = Vec::new();
        assert!(matches!(
            encode_socks_addr(&addr, &mut buf),
            Err(UdpUpstreamError::DomainTooLong)
        ));
    }

    #[test]
    fn reason_labels_include_new_variants() {
        assert_eq!(
            UdpUpstreamError::CredentialTooLong.reason_label(),
            "credential_too_long"
        );
        assert_eq!(
            UdpUpstreamError::DomainTooLong.reason_label(),
            "domain_too_long"
        );
    }

    #[test]
    fn wildcard_bind_matches_relay_family() {
        let v4: SocketAddr = "192.0.2.1:1080".parse().unwrap();
        let v6: SocketAddr = "[2001:db8::1]:1080".parse().unwrap();
        assert_eq!(
            wildcard_udp_bind_for_relay(&v4),
            SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0)
        );
        assert_eq!(
            wildcard_udp_bind_for_relay(&v6),
            SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0)
        );
    }

    #[test]
    fn effective_bind_preserves_matching_family() {
        let requested_v4: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let relay_v4: SocketAddr = "192.0.2.1:1080".parse().unwrap();
        assert_eq!(effective_udp_bind(requested_v4, &relay_v4), requested_v4);

        let requested_v6: SocketAddr = "[::1]:0".parse().unwrap();
        let relay_v6: SocketAddr = "[2001:db8::1]:1080".parse().unwrap();
        assert_eq!(effective_udp_bind(requested_v6, &relay_v6), requested_v6);
    }

    #[test]
    fn effective_bind_corrects_family_mismatch() {
        // Historical IPv4 loopback hint must not fail IPv6 relays with a
        // cryptic OS error; it corrects to the IPv6 wildcard.
        let requested_v4: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let relay_v6: SocketAddr = "[::1]:1080".parse().unwrap();
        assert_eq!(
            effective_udp_bind(requested_v4, &relay_v6),
            SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0)
        );

        let requested_v6: SocketAddr = "[::1]:0".parse().unwrap();
        let relay_v4: SocketAddr = "192.0.2.1:1080".parse().unwrap();
        assert_eq!(
            effective_udp_bind(requested_v6, &relay_v4),
            SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0)
        );
    }

    #[tokio::test]
    async fn resolve_endpoint_accepts_bare_ipv6_literal() {
        let endpoint = eggress_uri::EndpointSpec {
            host: "::1".to_string(),
            port: 1080,
        };
        let addr = resolve_endpoint(&endpoint).await.unwrap();
        assert!(addr.is_ipv6());
        assert_eq!(addr.port(), 1080);
    }
}
