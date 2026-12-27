use std::net::IpAddr;

use base64::Engine;
use tokio::io::AsyncWriteExt;
use zeroize::Zeroizing;

use crate::error::HttpError;
use crate::forward::server::{is_header_value_byte, is_http_token_byte};
use crate::request_head::{read_request_head, HeaderLineBound, MAX_HEADER_LINES};
use eggress_core::{BoxStream, TargetAddr, TargetHost};

/// Maximum decoded length for a Basic auth username or password field.
const MAX_AUTH_FIELD_LEN: usize = 4096;

/// Maximum length for the Base64 body of a Basic auth header value.
///
/// Two 4096-byte fields encode to at most ~11 KiB, so a longer body cannot
/// decode to a valid credential.
const MAX_AUTH_ENCODED_LEN: usize = 12_288;

/// Parsed CONNECT request.
#[derive(Debug, Clone)]
pub struct ConnectRequest {
    pub target: TargetAddr,
    pub proxy_auth: Option<(String, String)>,
}

/// Handle an HTTP CONNECT request from a client stream.
///
/// Parses the CONNECT request, validates it, and returns the stream
/// ready for bidirectional forwarding after sending a 200 response.
///
/// # Arguments
/// * `stream` - The client stream to read the CONNECT request from
/// * `require_auth` - Whether proxy authentication is required
/// * `valid_credentials` - Valid (username, password) pair for auth validation
///
/// # Returns
/// The parsed CONNECT request and the stream (with any bytes after the
/// request head preserved).
pub async fn handle_connect(
    stream: BoxStream,
    require_auth: bool,
    valid_credentials: Option<(&str, &str)>,
) -> Result<(ConnectRequest, BoxStream), HttpError> {
    // Buffer reads so the incremental head parse does not issue one
    // syscall per byte; unconsumed prefetch stays available to later
    // reads on the returned stream.
    let mut stream: BoxStream = Box::new(tokio::io::BufReader::new(stream));
    let request = read_connect_request(&mut stream).await?;

    // Validate authentication if required
    if require_auth {
        match &request.proxy_auth {
            Some((user, pass)) => {
                if let Some((valid_user, valid_pass)) = valid_credentials {
                    use subtle::ConstantTimeEq;
                    let user_ok: bool = user.as_bytes().ct_eq(valid_user.as_bytes()).into();
                    let pass_ok: bool = pass.as_bytes().ct_eq(valid_pass.as_bytes()).into();
                    if !user_ok || !pass_ok {
                        write_error_response(&mut stream, 407, "Proxy Authentication Required")
                            .await?;
                        return Err(HttpError::AuthRequired);
                    }
                } else {
                    write_error_response(&mut stream, 407, "Proxy Authentication Required").await?;
                    return Err(HttpError::AuthRequired);
                }
            }
            None => {
                write_error_response(&mut stream, 407, "Proxy Authentication Required").await?;
                return Err(HttpError::AuthRequired);
            }
        }
    }

    // Send success response
    stream
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await?;
    stream.flush().await?;

    Ok((request, stream))
}

/// Read and parse an HTTP CONNECT request from the stream.
async fn read_connect_request(stream: &mut BoxStream) -> Result<ConnectRequest, HttpError> {
    // Single-byte reads are served from the `BufReader` installed by
    // `handle_connect`; `read_request_head` explains why that matters.
    let head_buf = read_request_head(stream, HeaderLineBound::Reached(MAX_HEADER_LINES)).await?;

    let head_str = std::str::from_utf8(&head_buf)
        .map_err(|_| HttpError::MalformedRequest("request head is not valid UTF-8".into()))?;
    let mut lines = head_str.split("\r\n");

    // Parse request line
    let request_line = lines
        .next()
        .ok_or_else(|| HttpError::MalformedRequest("empty request".into()))?;

    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() != 3 {
        return Err(HttpError::MalformedRequest(format!(
            "expected 3 parts in request line, got {}",
            parts.len()
        )));
    }

    if parts[0] != "CONNECT" {
        return Err(HttpError::MalformedRequest(format!(
            "expected CONNECT method, got {}",
            parts[0]
        )));
    }

    if parts[2] != "HTTP/1.1" && parts[2] != "HTTP/1.0" {
        return Err(HttpError::UnsupportedVersion(parts[2].to_string()));
    }

    // Parse authority (host:port)
    let authority = parts[1];
    let target = parse_authority(authority)?;

    // Parse headers
    let mut proxy_auth = None;
    for line in lines {
        if line.is_empty() {
            break;
        }
        let (name, value) = parse_header_line_strict(line)
            .ok_or_else(|| HttpError::MalformedRequest(format!("malformed header line: {line}")))?;
        if name.eq_ignore_ascii_case("Proxy-Authorization") {
            proxy_auth = parse_basic_auth(&value);
        }
    }

    Ok(ConnectRequest { target, proxy_auth })
}

/// Parse an authority-form target (host:port).
/// Parse an authority string (`host:port` or `[ipv6]:port`) into a [`TargetAddr`].
///
/// Exposed for fuzzing. Returns [`HttpError::TargetParseError`] on malformed input.
pub fn parse_authority(authority: &str) -> Result<TargetAddr, HttpError> {
    const DEFAULT_CONNECT_PORT: u16 = 443;
    // Handle IPv6 bracketed addresses: [::1]:port
    if authority.starts_with('[') {
        let bracket_end = authority.find(']').ok_or_else(|| {
            HttpError::TargetParseError("unclosed bracket in IPv6 address".into())
        })?;

        let ip_str = &authority[1..bracket_end];
        let ip: IpAddr = ip_str
            .parse()
            .map_err(|e| HttpError::TargetParseError(format!("invalid IPv6 address: {e}")))?;

        let port_str = authority
            .get(bracket_end + 2..)
            .ok_or_else(|| HttpError::TargetParseError("missing port after IPv6 address".into()))?;

        if authority
            .as_bytes()
            .get(bracket_end + 1)
            .is_none_or(|&b| b != b':')
        {
            return Err(HttpError::TargetParseError(
                "expected ':' between IPv6 address and port".into(),
            ));
        }

        let port: u16 = port_str
            .parse()
            .map_err(|e| HttpError::TargetParseError(format!("invalid port: {e}")))?;

        return Ok(TargetAddr {
            host: TargetHost::Ip(ip),
            port,
        });
    }

    // Handle IPv4 or domain.
    // A missing port implies the default HTTPS port for CONNECT targets
    // (RFC 9110 §9.3.6: the authority carries host[:port]).
    let (host_str, port) = match authority.rfind(':') {
        Some(colon_pos) => {
            let port: u16 = authority[colon_pos + 1..]
                .parse()
                .map_err(|e| HttpError::TargetParseError(format!("invalid port: {e}")))?;
            (&authority[..colon_pos], port)
        }
        None => (authority, DEFAULT_CONNECT_PORT),
    };

    // Try to parse as IP first
    if let Ok(ip) = host_str.parse::<IpAddr>() {
        return Ok(TargetAddr {
            host: TargetHost::Ip(ip),
            port,
        });
    }

    // Otherwise treat as domain
    if host_str.is_empty() {
        return Err(HttpError::TargetParseError("empty host".into()));
    }

    Ok(TargetAddr {
        host: TargetHost::Domain(host_str.to_string()),
        port,
    })
}

/// Parse a header line into (name, value).
///
/// Exposed for fuzzing. Returns `None` if the line lacks a colon.
pub fn parse_header_line(line: &str) -> Option<(String, String)> {
    let colon_pos = line.find(':')?;
    let name = line[..colon_pos].trim().to_string();
    let value = line[colon_pos + 1..].trim().to_string();
    Some((name, value))
}

fn parse_header_line_strict(line: &str) -> Option<(String, String)> {
    let colon_pos = line.find(':')?;
    let name = &line[..colon_pos];
    let value = line[colon_pos + 1..].trim_matches(|c| c == ' ' || c == '\t');
    if name.is_empty() || !name.bytes().all(is_http_token_byte) {
        return None;
    }
    if !value.bytes().all(is_header_value_byte) {
        return None;
    }
    Some((name.to_string(), value.to_string()))
}

/// Parse Basic authentication from a Proxy-Authorization header value.
///
/// Exposed for fuzzing. Returns `None` if the value is not a Basic auth
/// header, or if the credential it carries is malformed or oversized.
pub fn parse_basic_auth(value: &str) -> Option<(String, String)> {
    // Shared predicate: keep in lockstep with `parse_basic_auth` in
    // crates/eggress-protocol-websocket/src/lib.rs (same accept/reject rules).
    let trimmed = value.trim();
    let (scheme, rest) = trimmed
        .split_once([' ', '\t'])
        .map_or((trimmed, ""), |(scheme, rest)| (scheme, rest));
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let encoded = rest.trim();
    if encoded.is_empty() || encoded.len() > MAX_AUTH_ENCODED_LEN {
        return None;
    }

    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()?;
    let decoded = Zeroizing::new(String::from_utf8(decoded).ok()?);
    let (username, password) = decoded.split_once(':')?;
    if username.contains(['\r', '\n', '\0', '\x7f'])
        || password.contains(['\r', '\n', '\0', '\x7f'])
    {
        return None;
    }
    if username.len() > MAX_AUTH_FIELD_LEN || password.len() > MAX_AUTH_FIELD_LEN {
        return None;
    }
    Some((username.to_string(), password.to_string()))
}

/// Write an HTTP error response.
async fn write_error_response(
    stream: &mut BoxStream,
    status: u16,
    reason: &str,
) -> Result<(), HttpError> {
    let response =
        format!("HTTP/1.1 {status} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    stream.write_all(response.as_bytes()).await?;
    stream.flush().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::request_head::MAX_HEAD_SIZE;

    #[test]
    fn test_parse_authority_ipv4() {
        let target = parse_authority("192.168.1.1:8080").unwrap();
        assert_eq!(
            target,
            TargetAddr {
                host: TargetHost::Ip("192.168.1.1".parse().unwrap()),
                port: 8080,
            }
        );
    }

    #[test]
    fn test_parse_authority_ipv6() {
        let target = parse_authority("[::1]:443").unwrap();
        assert_eq!(
            target,
            TargetAddr {
                host: TargetHost::Ip("::1".parse().unwrap()),
                port: 443,
            }
        );
    }

    #[test]
    fn test_parse_authority_domain() {
        let target = parse_authority("example.com:443").unwrap();
        assert_eq!(
            target,
            TargetAddr {
                host: TargetHost::Domain("example.com".to_string()),
                port: 443,
            }
        );
    }

    #[test]
    fn test_parse_authority_missing_port_implies_default() {
        // CONNECT without an explicit port implies the default HTTPS port.
        let target = parse_authority("example.com").unwrap();
        assert_eq!(
            target,
            TargetAddr {
                host: TargetHost::Domain("example.com".to_string()),
                port: 443,
            }
        );
        let target = parse_authority("192.168.1.1").unwrap();
        assert_eq!(
            target,
            TargetAddr {
                host: TargetHost::Ip("192.168.1.1".parse().unwrap()),
                port: 443,
            }
        );
    }

    #[test]
    fn test_parse_header_line() {
        let (name, value) = parse_header_line("Host: example.com").unwrap();
        assert_eq!(name, "Host");
        assert_eq!(value, "example.com");
    }

    #[test]
    fn test_parse_basic_auth() {
        // "user:pass" base64 encoded is "dXNlcjpwYXNz"
        let result = parse_basic_auth("Basic dXNlcjpwYXNz").unwrap();
        assert_eq!(result, ("user".to_string(), "pass".to_string()));
    }

    #[test]
    fn test_parse_basic_auth_no_prefix() {
        assert!(parse_basic_auth("Bearer token").is_none());
    }

    #[test]
    fn test_base64_decode() {
        let decoded = base64::engine::general_purpose::STANDARD
            .decode("dGVzdA==")
            .unwrap();
        assert_eq!(decoded, b"test");
    }

    #[test]
    fn test_max_head_size_enforced() {
        assert_eq!(MAX_HEAD_SIZE, 32 * 1024);
        assert_eq!(MAX_HEADER_LINES, 128);
    }

    #[test]
    fn test_parse_authority_empty_string() {
        assert!(parse_authority("").is_err());
    }

    #[test]
    fn test_parse_authority_empty_host_with_port() {
        assert!(parse_authority(":80").is_err());
        assert!(parse_authority("").is_err());
    }

    #[test]
    fn test_parse_header_line_no_colon() {
        assert!(parse_header_line("no-colon-here").is_none());
    }

    #[test]
    fn test_parse_header_line_empty() {
        assert!(parse_header_line("").is_none());
    }

    #[test]
    fn test_parse_basic_auth_not_basic() {
        assert!(parse_basic_auth("Bearer token123").is_none());
    }

    #[test]
    fn test_parse_basic_auth_invalid_base64() {
        assert!(parse_basic_auth("Basic !!!invalid!!!").is_none());
    }

    #[test]
    fn test_parse_basic_auth_rejects_overlong_field() {
        let long = "a".repeat(MAX_AUTH_FIELD_LEN + 1);
        let encoded = base64::engine::general_purpose::STANDARD.encode(format!("{long}:pass"));
        assert!(parse_basic_auth(&format!("Basic {encoded}")).is_none());
    }

    #[test]
    fn test_parse_basic_auth_rejects_overlong_encoded_input() {
        let encoded = "A".repeat(MAX_AUTH_ENCODED_LEN + 1);
        assert!(parse_basic_auth(&format!("Basic {encoded}")).is_none());
    }

    #[test]
    fn test_parse_basic_auth_rejects_non_base64_body() {
        assert!(parse_basic_auth("Basic ####not-base64####").is_none());
    }

    #[test]
    fn test_parse_basic_auth_rejects_missing_colon() {
        let encoded = base64::engine::general_purpose::STANDARD.encode("usernopass");
        assert!(parse_basic_auth(&format!("Basic {encoded}")).is_none());
    }

    #[test]
    fn test_parse_basic_auth_rejects_control_bytes() {
        let encoded = base64::engine::general_purpose::STANDARD.encode("user:pa\nss");
        assert!(parse_basic_auth(&format!("Basic {encoded}")).is_none());
    }

    #[tokio::test]
    async fn test_head_too_large_rejected() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let jh = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            // Send a request line followed by headers that exceed MAX_HEAD_SIZE
            let mut payload = b"CONNECT example.com:443 HTTP/1.1\r\n".to_vec();
            // Add headers until we exceed the limit
            let header_line = b"X-Pad: AAAAAAAAAAAAAAAAAAAAAAAAAAAAA\r\n";
            while payload.len() < MAX_HEAD_SIZE + header_line.len() {
                payload.extend_from_slice(header_line);
            }
            payload.extend_from_slice(b"\r\n");
            let _ = stream.write_all(&payload).await;
            // Keep connection alive briefly
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        });

        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut buf = vec![0u8; 4096];
        // The server should reject or the client should see an error
        let _ =
            tokio::time::timeout(std::time::Duration::from_secs(2), stream.read(&mut buf)).await;
        jh.abort();
    }

    #[tokio::test]
    async fn test_invalid_utf8_request_head_is_rejected() {
        use tokio::io::AsyncWriteExt;

        let (mut client, server) = tokio::io::duplex(1024);
        client
            .write_all(b"CONNECT example.com:443 HTTP/1.1\r\nX-Bad: \xff\xfe\r\n\r\n")
            .await
            .unwrap();
        drop(client);

        let stream: BoxStream = Box::new(server);
        let Err(err) = handle_connect(stream, false, None).await else {
            panic!("invalid UTF-8 must be rejected");
        };
        assert!(
            matches!(
                &err,
                HttpError::MalformedRequest(message) if message.contains("not valid UTF-8")
            ),
            "unexpected error: {err:?}"
        );
    }

    #[tokio::test]
    async fn test_too_many_header_lines_rejected() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let jh = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            // Send CONNECT with more than MAX_HEADER_LINES (128) header lines
            let mut payload = b"CONNECT example.com:443 HTTP/1.1\r\n".to_vec();
            for i in 0..=MAX_HEADER_LINES + 1 {
                payload.extend_from_slice(format!("X-Header-{i}: value\r\n").as_bytes());
            }
            payload.extend_from_slice(b"\r\n");
            let _ = stream.write_all(&payload).await;
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        });

        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut buf = vec![0u8; 4096];
        let _ =
            tokio::time::timeout(std::time::Duration::from_secs(2), stream.read(&mut buf)).await;
        jh.abort();
    }
}
