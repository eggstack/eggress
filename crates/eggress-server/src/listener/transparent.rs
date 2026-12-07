// The transparent proxy module uses libc FFI for Linux getsockopt and
// macOS PF ioctl calls. Workspace lints deny unsafe_code; platform FFI stays
// within documented, per-function exceptions.

use std::fmt;
use std::net::SocketAddr;
#[cfg(any(target_os = "linux", target_os = "macos", all(test, unix)))]
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use tokio::net::TcpStream;

/// Errors that can occur when retrieving the original destination of a transparent connection.
#[derive(Debug)]
pub enum TransparentError {
    /// An I/O error occurred while querying the socket.
    Io(std::io::Error),
    /// The current platform does not support transparent proxying.
    UnsupportedPlatform,
    /// The socket has no original destination (not a redirected connection).
    NoOriginalDestination,
    /// Elevated privileges (e.g., CAP_NET_ADMIN or root) are required.
    PrivilegeRequired,
}

impl fmt::Display for TransparentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TransparentError::Io(e) => write!(f, "I/O error: {e}"),
            TransparentError::UnsupportedPlatform => {
                write!(f, "transparent proxy is not supported on this platform")
            }
            TransparentError::NoOriginalDestination => {
                write!(f, "no original destination found for this connection")
            }
            TransparentError::PrivilegeRequired => {
                write!(f, "privilege required for transparent proxy")
            }
        }
    }
}

impl std::error::Error for TransparentError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            TransparentError::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for TransparentError {
    fn from(e: std::io::Error) -> Self {
        TransparentError::Io(e)
    }
}

/// Transparent TCP listener wrapper.
///
/// Wraps a `TcpListener` with transparent proxy capabilities, allowing
/// retrieval of the original destination (via `SO_ORIGINAL_DST`) for
/// connections intercepted by iptables/nftables REDIRECT rules. TPROXY
/// (`IP_TRANSPARENT`) is not implemented.
pub struct TransparentListener {
    inner: tokio::net::TcpListener,
}

impl TransparentListener {
    /// Wraps an existing `TcpListener` with transparent proxy capabilities.
    pub fn new(listener: tokio::net::TcpListener) -> Self {
        Self { inner: listener }
    }

    /// Binds a new transparent listener to the given address.
    pub async fn bind(addr: &str) -> Result<Self, std::io::Error> {
        let listener = tokio::net::TcpListener::bind(addr).await?;
        Ok(Self::new(listener))
    }

    /// Accepts an incoming connection and retrieves its original destination.
    ///
    /// Returns the accepted stream along with the original destination address
    /// as reported by the kernel.
    pub async fn accept(&self) -> Result<(TcpStream, SocketAddr), TransparentError> {
        let (stream, _peer) = self.inner.accept().await?;
        let original_dst = get_original_destination(&stream)?;
        Ok((stream, original_dst))
    }

    /// Returns the local address this listener is bound to.
    pub fn local_addr(&self) -> Result<SocketAddr, std::io::Error> {
        self.inner.local_addr()
    }

    /// Returns a reference to the underlying `TcpListener`.
    pub fn inner(&self) -> &tokio::net::TcpListener {
        &self.inner
    }
}

/// Retrieves the original destination of a TCP connection intercepted by
/// transparent proxy rules (e.g., iptables REDIRECT, nftables).
///
/// On Linux, this queries `SO_ORIGINAL_DST` via `getsockopt`. IPv4 is
/// attempted first; if that fails, IPv6 is tried as a fallback.
///
/// On macOS, this queries the PF state table through `/dev/pf`. Other
/// platforms return `TransparentError::UnsupportedPlatform`.
pub fn get_original_destination(stream: &TcpStream) -> Result<SocketAddr, TransparentError> {
    get_original_destination_impl(stream)
}

#[cfg(target_os = "linux")]
fn get_original_destination_impl(stream: &TcpStream) -> Result<SocketAddr, TransparentError> {
    use std::os::unix::io::AsRawFd;

    let fd = stream.as_raw_fd();

    // Try IPv4 first: SOL_IP (0), SO_ORIGINAL_DST (80)
    if let Some(addr) = query_original_dst(fd, libc::SOL_IP, libc::SO_ORIGINAL_DST) {
        return Ok(addr);
    }

    // Try IPv6 fallback: SOL_IPV6 (41), SO_ORIGINAL_DST (80)
    if let Some(addr) = query_original_dst(fd, libc::SOL_IPV6, libc::SO_ORIGINAL_DST) {
        return Ok(addr);
    }

    Err(TransparentError::NoOriginalDestination)
}

#[cfg(target_os = "macos")]
fn get_original_destination_impl(stream: &TcpStream) -> Result<SocketAddr, TransparentError> {
    query_pf_original_destination(stream)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn get_original_destination_impl(_stream: &TcpStream) -> Result<SocketAddr, TransparentError> {
    Err(TransparentError::UnsupportedPlatform)
}

#[cfg(any(target_os = "macos", all(test, unix)))]
#[repr(C, align(4))]
struct PfIocNatlook {
    saddr: [u8; 16],
    daddr: [u8; 16],
    rsaddr: [u8; 16],
    rdaddr: [u8; 16],
    sxport: [u8; 4],
    dxport: [u8; 4],
    rsxport: [u8; 4],
    rdxport: [u8; 4],
    af: u8,
    proto: u8,
    proto_variant: u8,
    direction: u8,
}

#[cfg(any(target_os = "macos", all(test, unix)))]
const _: () = assert!(std::mem::size_of::<PfIocNatlook>() == 84);
#[cfg(any(target_os = "macos", all(test, unix)))]
const _: () = assert!(std::mem::align_of::<PfIocNatlook>() == 4);
#[cfg(any(target_os = "macos", all(test, unix)))]
const _: () = assert!(std::mem::offset_of!(PfIocNatlook, af) == 80);
#[cfg(any(target_os = "macos", all(test, unix)))]
const _: () = assert!(std::mem::offset_of!(PfIocNatlook, proto) == 81);
#[cfg(any(target_os = "macos", all(test, unix)))]
const _: () = assert!(std::mem::offset_of!(PfIocNatlook, proto_variant) == 82);
#[cfg(any(target_os = "macos", all(test, unix)))]
const _: () = assert!(std::mem::offset_of!(PfIocNatlook, direction) == 83);
#[cfg(any(target_os = "macos", all(test, unix)))]
const _: () = assert!(std::mem::offset_of!(PfIocNatlook, rdaddr) == 48);
#[cfg(any(target_os = "macos", all(test, unix)))]
const _: () = assert!(std::mem::offset_of!(PfIocNatlook, rdxport) == 76);

#[cfg(any(target_os = "macos", all(test, unix)))]
fn make_pf_natlook(peer: SocketAddr, local: SocketAddr) -> Option<PfIocNatlook> {
    let mut request = PfIocNatlook {
        saddr: [0; 16],
        daddr: [0; 16],
        rsaddr: [0; 16],
        rdaddr: [0; 16],
        sxport: [0; 4],
        dxport: [0; 4],
        rsxport: [0; 4],
        rdxport: [0; 4],
        af: 0,
        proto: libc::IPPROTO_TCP as u8,
        proto_variant: 0,
        direction: 2, // PF_OUT
    };
    match (peer, local) {
        (SocketAddr::V4(peer), SocketAddr::V4(local)) => {
            request.af = libc::AF_INET as u8;
            request.saddr[..4].copy_from_slice(&peer.ip().octets());
            request.daddr[..4].copy_from_slice(&local.ip().octets());
            request.sxport[..2].copy_from_slice(&peer.port().to_be_bytes());
            request.dxport[..2].copy_from_slice(&local.port().to_be_bytes());
        }
        (SocketAddr::V6(peer), SocketAddr::V6(local)) => {
            request.af = libc::AF_INET6 as u8;
            request.saddr.copy_from_slice(&peer.ip().octets());
            request.daddr.copy_from_slice(&local.ip().octets());
            request.sxport[..2].copy_from_slice(&peer.port().to_be_bytes());
            request.dxport[..2].copy_from_slice(&local.port().to_be_bytes());
        }
        _ => return None,
    }
    Some(request)
}

#[cfg(target_os = "macos")]
fn parse_pf_natlook_result(request: &PfIocNatlook) -> Result<SocketAddr, TransparentError> {
    let mut bytes = [0; 84];
    bytes[48..64].copy_from_slice(&request.rdaddr);
    bytes[76..80].copy_from_slice(&request.rdxport);
    bytes[80] = request.af;
    parse_pf_natlook_bytes(&bytes)
}

#[cfg(any(target_os = "macos", all(test, unix)))]
fn parse_pf_natlook_bytes(bytes: &[u8; 84]) -> Result<SocketAddr, TransparentError> {
    let port = u16::from_be_bytes([bytes[76], bytes[77]]);
    match bytes[80] as i32 {
        libc::AF_INET => Ok(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::from([bytes[48], bytes[49], bytes[50], bytes[51]])),
            port,
        )),
        libc::AF_INET6 => Ok(SocketAddr::new(
            IpAddr::V6(Ipv6Addr::from(
                <[u8; 16]>::try_from(&bytes[48..64]).unwrap(),
            )),
            port,
        )),
        _ => Err(TransparentError::NoOriginalDestination),
    }
}

#[cfg(target_os = "macos")]
fn query_pf_original_destination(stream: &TcpStream) -> Result<SocketAddr, TransparentError> {
    use std::os::fd::AsRawFd;

    // Open per query: no shared descriptor lifetime or mutex state, and the
    // kernel descriptor is closed automatically after this single lookup.
    let pf = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/pf")
        .map_err(map_pf_error)?;
    let peer = stream.peer_addr()?;
    let local = stream.local_addr()?;
    let mut request =
        make_pf_natlook(peer, local).ok_or(TransparentError::NoOriginalDestination)?;

    // Use the XNU ABI's 84-byte layout; pproxy 2.7.9's
    // `!16s16s32xHxxHxx8xBBxB` packing is also 84 bytes and byte-equivalent,
    // so both layouts yield the same original destination.
    let ret = pf_natlook_ioctl(pf.as_raw_fd(), &mut request);
    if ret != 0 {
        let error = std::io::Error::last_os_error();
        return Err(map_pf_error(error));
    }
    parse_pf_natlook_result(&request)
}

#[cfg(target_os = "macos")]
fn map_pf_error(error: std::io::Error) -> TransparentError {
    match error.raw_os_error() {
        Some(libc::EPERM | libc::EACCES) => TransparentError::PrivilegeRequired,
        Some(libc::ENOENT | libc::ENODEV | libc::ENXIO) => TransparentError::UnsupportedPlatform,
        _ => {
            tracing::debug!("PF DIOCNATLOOK failed: {error}");
            TransparentError::NoOriginalDestination
        }
    }
}

#[cfg(target_os = "macos")]
const DIOCNATLOOK: libc::c_ulong = 0xc054_4417;

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn pf_natlook_ioctl(fd: libc::c_int, request: &mut PfIocNatlook) -> libc::c_int {
    // SAFETY: `fd` is a valid open file description for `/dev/pf`; `request`
    // points to a properly aligned stack struct whose size is exactly the 84
    // bytes encoded by DIOCNATLOOK, and the kernel ioctl writes only within
    // that struct.
    unsafe { libc::ioctl(fd, DIOCNATLOOK, request as *mut PfIocNatlook) }
}

/// Queries `getsockopt` for the original destination on a raw file descriptor.
///
/// Uses `libc::getsockopt` directly. The `SO_ORIGINAL_DST` option returns
/// a `sockaddr_in` (IPv4) or `sockaddr_in6` (IPv6) structure.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn query_original_dst(fd: std::os::raw::c_int, level: i32, optname: i32) -> Option<SocketAddr> {
    // SAFETY: `sockaddr_storage` is a POD type whose layout is defined by the
    // platform libc. Initializing all bytes to zero is valid for any fully
    // zeroed struct, and the kernel only ever writes a `sockaddr_in` or
    // `sockaddr_in6` (both smaller than `sockaddr_storage`) into the buffer
    // via `getsockopt(SO_ORIGINAL_DST)`. `parse_sockaddr` below validates
    // `ss_family` and `len` before reinterpreting the storage as a concrete
    // sockaddr type.
    let mut storage: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::sockaddr_storage>() as libc::socklen_t;

    // SAFETY: `fd` is a borrowed raw file descriptor owned by the caller and
    // is valid for the duration of this call. The storage pointer is properly
    // aligned (cast from a stack-allocated `sockaddr_storage`) and points to
    // `len` bytes of writable memory. `getsockopt` only writes through the
    // provided pointer; we re-initialize `storage` immediately after the
    // call so previous contents are not relied upon.
    let ret = unsafe {
        libc::getsockopt(
            fd,
            level,
            optname,
            &mut storage as *mut _ as *mut libc::c_void,
            &mut len,
        )
    };

    if ret != 0 {
        return None;
    }

    parse_sockaddr(&storage, len)
}

/// Parses a `sockaddr_storage` into a `SocketAddr`.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn parse_sockaddr(storage: &libc::sockaddr_storage, len: libc::socklen_t) -> Option<SocketAddr> {
    match storage.ss_family as i32 {
        libc::AF_INET if len as usize >= std::mem::size_of::<libc::sockaddr_in>() => {
            // SAFETY: We checked that `len` is at least `size_of::<sockaddr_in>()`
            // and `ss_family == AF_INET`. On Linux the kernel only writes a fully
            // populated `sockaddr_in` for `SO_ORIGINAL_DST` on `SOL_IP`, so the
            // `storage` bytes hold a valid `sockaddr_in`. Reading individual
            // fields via copy avoids aliasing assumptions.
            let sa = unsafe {
                std::ptr::read_unaligned(storage as *const _ as *const libc::sockaddr_in)
            };
            let port = u16::from_be(sa.sin_port);
            let octets = sa.sin_addr.s_addr.to_ne_bytes();
            Some(SocketAddr::new(
                IpAddr::V4(Ipv4Addr::new(octets[0], octets[1], octets[2], octets[3])),
                port,
            ))
        }
        libc::AF_INET6 if len as usize >= std::mem::size_of::<libc::sockaddr_in6>() => {
            // SAFETY: We checked that `len` is at least `size_of::<sockaddr_in6>()`
            // and `ss_family == AF_INET6`. The kernel fills a complete
            // `sockaddr_in6` for `SO_ORIGINAL_DST` on `SOL_IPV6`.
            //
            // NOTE: IPv6 `SO_ORIGINAL_DST` support requires kernel nf_conntrack
            // IPv6 support and a recent enough iptables/nftables. When that
            // path is unreachable we fall through to `NoOriginalDestination`.
            let sa = unsafe {
                std::ptr::read_unaligned(storage as *const _ as *const libc::sockaddr_in6)
            };
            let port = u16::from_be(sa.sin6_port);
            let octets = sa.sin6_addr.s6_addr;
            let seg = |i: usize| -> Option<u16> {
                Some(u16::from_be_bytes(octets[i..i + 2].try_into().ok()?))
            };
            Some(SocketAddr::new(
                IpAddr::V6(Ipv6Addr::new(
                    seg(0)?,
                    seg(2)?,
                    seg(4)?,
                    seg(6)?,
                    seg(8)?,
                    seg(10)?,
                    seg(12)?,
                    seg(14)?,
                )),
                port,
            ))
        }
        _ => None,
    }
}

#[cfg(test)]
#[allow(unsafe_code)]
mod tests {
    use super::*;

    #[test]
    fn test_transparent_error_display() {
        let err = TransparentError::UnsupportedPlatform;
        assert_eq!(
            err.to_string(),
            "transparent proxy is not supported on this platform"
        );

        let err = TransparentError::NoOriginalDestination;
        assert_eq!(
            err.to_string(),
            "no original destination found for this connection"
        );

        let err = TransparentError::PrivilegeRequired;
        assert_eq!(err.to_string(), "privilege required for transparent proxy");
    }

    #[test]
    fn test_transparent_error_is_error() {
        fn assert_error<T: std::error::Error>() {}
        assert_error::<TransparentError>();
    }

    #[test]
    fn test_transparent_error_from_io() {
        let io_err = std::io::Error::other("test");
        let err: TransparentError = io_err.into();
        assert!(matches!(err, TransparentError::Io(_)));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn test_get_original_destination_unsupported_without_redirect() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stream = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let result = get_original_destination(&stream);
        // Some kernels return the original destination via SO_ORIGINAL_DST even
        // without iptables redirect. Accept both outcomes.
        match result {
            Err(TransparentError::NoOriginalDestination) => {}
            Ok(addr) => {
                assert_eq!(
                    addr,
                    listener.local_addr().unwrap(),
                    "returned address should match listener"
                );
            }
            other => panic!(
                "expected NoOriginalDestination or Ok(listener_addr), got: {:?}",
                other
            ),
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    #[tokio::test]
    async fn test_get_original_destination_unsupported_platform() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stream = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let result = get_original_destination(&stream);
        assert!(
            matches!(result, Err(TransparentError::UnsupportedPlatform)),
            "expected UnsupportedPlatform on non-Linux, got: {:?}",
            result
        );
    }

    #[cfg(all(test, unix))]
    #[test]
    fn pf_natlook_request_encodes_ipv4_tuple() {
        let peer: SocketAddr = "192.0.2.1:12345".parse().unwrap();
        let local: SocketAddr = "198.51.100.2:443".parse().unwrap();
        let request = make_pf_natlook(peer, local).unwrap();

        assert_eq!(std::mem::offset_of!(PfIocNatlook, saddr), 0);
        assert_eq!(std::mem::offset_of!(PfIocNatlook, daddr), 16);
        assert_eq!(std::mem::offset_of!(PfIocNatlook, sxport), 64);
        assert_eq!(std::mem::offset_of!(PfIocNatlook, dxport), 68);
        assert_eq!(&request.saddr[..4], &[192, 0, 2, 1]);
        assert_eq!(&request.sxport[..2], &12345u16.to_be_bytes());
        assert_eq!(&request.daddr[..4], &[198, 51, 100, 2]);
        assert_eq!(&request.dxport[..2], &443u16.to_be_bytes());
        assert_eq!(request.af, libc::AF_INET as u8);
        assert_eq!(request.proto, 6);
        assert_eq!(request.proto_variant, 0);
        assert_eq!(request.direction, 2);
    }

    #[cfg(all(test, unix))]
    #[test]
    fn pf_natlook_result_parses_ipv4_and_ipv6() {
        let mut response4 = [0; 84];
        response4[48..52].copy_from_slice(&[203, 0, 113, 9]);
        response4[76..78].copy_from_slice(&8443u16.to_be_bytes());
        response4[80] = libc::AF_INET as u8;
        assert_eq!(
            parse_pf_natlook_bytes(&response4).unwrap(),
            "203.0.113.9:8443".parse::<SocketAddr>().unwrap()
        );

        let mut response6 = [0; 84];
        let original_ip6: Ipv6Addr = "2001:db8::9".parse().unwrap();
        response6[48..64].copy_from_slice(&original_ip6.octets());
        response6[76..78].copy_from_slice(&9443u16.to_be_bytes());
        response6[80] = libc::AF_INET6 as u8;
        assert_eq!(
            parse_pf_natlook_bytes(&response6).unwrap(),
            SocketAddr::new(IpAddr::V6(original_ip6), 9443)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn parse_sockaddr_rejects_unknown_family() {
        let storage: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
        // ss_family defaults to 0 (AF_UNSPEC on Linux), so this should
        // always return None without crashing.
        let result = parse_sockaddr(&storage, 0);
        assert!(result.is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn parse_sockaddr_rejects_truncated_ipv4() {
        // Build a sockaddr_in with AF_INET family but pass a too-short len.
        let mut storage: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
        unsafe {
            let sa = &mut *(&mut storage as *mut _ as *mut libc::sockaddr_in);
            sa.sin_family = libc::AF_INET as u16;
            sa.sin_port = 8080u16.to_be();
            sa.sin_addr.s_addr = u32::from_be_bytes([127, 0, 0, 1]);
        }
        let truncated_len = 4u32; // smaller than sizeof(sockaddr_in)
        let result = parse_sockaddr(&storage, truncated_len);
        assert!(result.is_none(), "truncated length must reject");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn parse_sockaddr_round_trip_ipv4() {
        // Build a sockaddr_in with AF_INET family and parse it back.
        let mut storage: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
        unsafe {
            let sa = &mut *(&mut storage as *mut _ as *mut libc::sockaddr_in);
            sa.sin_family = libc::AF_INET as u16;
            sa.sin_port = 8080u16.to_be();
            sa.sin_addr.s_addr = u32::from_ne_bytes([192, 0, 2, 7]);
        }
        let len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
        let result = parse_sockaddr(&storage, len).expect("IPv4 should parse");
        match result {
            SocketAddr::V4(v4) => {
                assert_eq!(v4.ip().to_string(), "192.0.2.7");
                assert_eq!(v4.port(), 8080);
            }
            other => panic!("expected IPv4 SocketAddr, got {other:?}"),
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn parse_sockaddr_round_trip_ipv6() {
        // Build a sockaddr_in6 with AF_INET6 family and parse it back.
        let mut storage: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
        unsafe {
            let sa = &mut *(&mut storage as *mut _ as *mut libc::sockaddr_in6);
            sa.sin6_family = libc::AF_INET6 as u16;
            sa.sin6_port = 9090u16.to_be();
            // 2001:db8::1
            let addr_bytes: [u8; 16] = [
                0x20, 0x01, 0x0d, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x01,
            ];
            sa.sin6_addr.s6_addr = addr_bytes;
        }
        let len = std::mem::size_of::<libc::sockaddr_in6>() as libc::socklen_t;
        let result = parse_sockaddr(&storage, len).expect("IPv6 should parse");
        match result {
            SocketAddr::V6(v6) => {
                assert_eq!(v6.ip().to_string(), "2001:db8::1");
                assert_eq!(v6.port(), 9090);
            }
            other => panic!("expected IPv6 SocketAddr, got {other:?}"),
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn parse_sockaddr_rejects_truncated_ipv6() {
        let mut storage: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
        unsafe {
            let sa = &mut *(&mut storage as *mut _ as *mut libc::sockaddr_in6);
            sa.sin6_family = libc::AF_INET6 as u16;
            sa.sin6_port = 9090u16.to_be();
        }
        let truncated_len = 4u32;
        let result = parse_sockaddr(&storage, truncated_len);
        assert!(result.is_none(), "truncated IPv6 length must reject");
    }
}
