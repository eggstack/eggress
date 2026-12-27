use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub mod client;
pub mod compat_pproxy;
pub mod metrics;
pub mod server;
pub mod tls;

/// Handshake response: accept.
pub const HANDSHAKE_ACCEPT: u8 = 0x01;

/// Handshake response: reject.
pub const HANDSHAKE_REJECT: u8 = 0x00;

/// Errors specific to the reverse protocol.
#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    #[error("authentication failed")]
    AuthFailed,
    #[error("authentication required")]
    AuthRequired,
    #[error("connection closed")]
    ConnectionClosed,
    #[error("bind address {0} is not in the allow_bind allowlist")]
    BindDenied(std::net::SocketAddr),
    #[error("invalid configuration: {0}")]
    ConfigInvalid(String),
    #[error("tls error: {0}")]
    Tls(String),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

/// State of a reverse control channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlState {
    Disconnected,
    Connecting,
    Authenticating,
    Ready,
    Draining,
    Closed,
}

/// Write auth credentials as raw bytes to a stream.
///
/// pproxy format: raw `user:pass` string bytes.
///
/// # Security
///
/// Credentials cross the wire in plaintext with no challenge, so captured
/// handshakes are replayable. Wrap the control channel in TLS when it leaves
/// a trusted network; see also `ReverseServerConfig::validate`, which refuses
/// unauthenticated non-loopback external binds.
///
/// Generic over any async stream so the same framing works over plaintext
/// TCP and TLS-wrapped control channels.
/// Resolve the effective reverse authentication mode.
///
/// Both fields absent means no authentication; both present and non-empty
/// means `user:pass` authentication. Any partial or empty pair is a
/// configuration error so callers fail closed instead of silently skipping
/// or weakening authentication.
pub(crate) fn resolve_auth<'a>(
    username: Option<&'a str>,
    password: Option<&'a str>,
) -> Result<Option<(&'a str, &'a str)>, ProtocolError> {
    match (username, password) {
        (None, None) => Ok(None),
        (Some(user), Some(pass)) if !user.is_empty() && !pass.is_empty() => Ok(Some((user, pass))),
        _ => Err(ProtocolError::ConfigInvalid(
            "reverse auth requires both username and password to be configured and non-empty"
                .to_string(),
        )),
    }
}

/// Validate one reverse-auth field before framing.
///
/// Mirrors the HTTP CONNECT `validate_credentials()` predicate (reject bytes
/// `< 0x20` and `0x7F`) and additionally rejects `:` — the `user:pass`
/// separator — so a credential can never inject framing (`:` splits user
/// from password, `\n` terminates the record). Errors never echo the value.
fn validate_auth_field(value: &str) -> Result<(), ProtocolError> {
    for byte in value.bytes() {
        if byte == b':' || byte < 0x20 || byte == 0x7F {
            return Err(ProtocolError::ConfigInvalid(
                "reverse auth field contains a forbidden character".to_string(),
            ));
        }
    }
    Ok(())
}

pub async fn write_auth<S>(
    stream: &mut S,
    username: &str,
    password: &str,
) -> Result<(), ProtocolError>
where
    S: AsyncWrite + Unpin,
{
    validate_auth_field(username)?;
    validate_auth_field(password)?;
    let auth = format!("{username}:{password}\n");
    stream.write_all(auth.as_bytes()).await?;
    stream.flush().await?;
    Ok(())
}

/// Read and validate the 1-byte handshake response.
pub async fn read_handshake<S>(stream: &mut S) -> Result<(), ProtocolError>
where
    S: AsyncRead + Unpin,
{
    let mut buf = [0u8; 1];
    stream.read_exact(&mut buf).await?;
    match buf[0] {
        HANDSHAKE_ACCEPT => Ok(()),
        HANDSHAKE_REJECT => Err(ProtocolError::AuthFailed),
        other => Err(ProtocolError::ConfigInvalid(format!(
            "invalid reverse handshake response byte: {other:#04x}"
        ))),
    }
}

/// Write the 1-byte handshake response (accept).
pub async fn write_handshake_accept<S>(stream: &mut S) -> Result<(), ProtocolError>
where
    S: AsyncWrite + Unpin,
{
    stream.write_all(&[HANDSHAKE_ACCEPT]).await?;
    Ok(())
}

/// Write the 1-byte handshake response (reject).
pub async fn write_handshake_reject<S>(stream: &mut S) -> Result<(), ProtocolError>
where
    S: AsyncWrite + Unpin,
{
    stream.write_all(&[HANDSHAKE_REJECT]).await?;
    Ok(())
}

/// Perform the client-side auth handshake: send credentials, read response.
pub async fn client_auth_handshake<S>(
    stream: &mut S,
    username: &str,
    password: &str,
) -> Result<(), ProtocolError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    write_auth(stream, username, password).await?;
    read_handshake(stream).await
}

/// Perform the server-side auth handshake: read credentials, validate, respond.
///
/// Returns the redacted auth representation `user:****` (never the password)
/// so callers can log it without leaking credentials. The full raw bytes are
/// only retained for the duration of the auth phase and then dropped.
pub async fn server_auth_handshake<S>(
    stream: &mut S,
    expected_user: Option<&str>,
    expected_pass: Option<&str>,
) -> Result<String, ProtocolError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    server_auth_handshake_with_timeout(stream, expected_user, expected_pass, None).await
}

/// Server-side auth handshake with an optional deadline covering the
/// credential read and the accept/reject reply write.
///
/// `None` preserves the historical unbounded behavior. A deadline expiry is
/// reported as `ProtocolError::Io` with `ErrorKind::TimedOut`; the error never
/// contains credential bytes.
pub async fn server_auth_handshake_with_timeout<S>(
    stream: &mut S,
    expected_user: Option<&str>,
    expected_pass: Option<&str>,
    deadline: Option<std::time::Duration>,
) -> Result<String, ProtocolError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let handshake = server_auth_handshake_inner(stream, expected_user, expected_pass);
    match deadline {
        Some(limit) => tokio::time::timeout(limit, handshake).await.map_err(|_| {
            ProtocolError::Io(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "reverse auth handshake timed out",
            ))
        })?,
        None => handshake.await,
    }
}

async fn server_auth_handshake_inner<S>(
    stream: &mut S,
    expected_user: Option<&str>,
    expected_pass: Option<&str>,
) -> Result<String, ProtocolError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    // Read auth bytes (newline-delimited user:pass string).
    // Cap at 4 KiB to prevent unbounded memory growth from malicious clients.
    const MAX_AUTH_BYTES: u64 = 4096;

    // Resolve configuration before reading or writing anything so invalid
    // partial/empty credentials fail closed without emitting an accept.
    let credentials = resolve_auth(expected_user, expected_pass)?;
    let mut auth_buf = Vec::with_capacity(1024);
    {
        let mut limited = (&mut *stream).take(MAX_AUTH_BYTES);
        let mut reader = tokio::io::BufReader::new(&mut limited);
        reader.read_until(b'\n', &mut auth_buf).await?;
    }
    if auth_buf.is_empty() {
        return Err(ProtocolError::ConnectionClosed);
    }
    if auth_buf.len() > MAX_AUTH_BYTES as usize {
        return Err(ProtocolError::ConfigInvalid(
            "auth payload exceeds maximum length".to_string(),
        ));
    }
    // The newline is part of the wire framing. Requiring it prevents a
    // truncated credential payload from being accepted at EOF.
    if auth_buf.last() != Some(&b'\n') {
        return Err(ProtocolError::AuthFailed);
    }
    auth_buf.pop();

    let auth_str = String::from_utf8_lossy(&auth_buf).to_string();

    if let Some((exp_user, exp_pass)) = credentials {
        use subtle::ConstantTimeEq;

        let (user, pass) = parse_auth_str(&auth_str);
        let user_ok: bool = user.as_bytes().ct_eq(exp_user.as_bytes()).into();
        let pass_ok: bool = pass.as_bytes().ct_eq(exp_pass.as_bytes()).into();
        if !user_ok || !pass_ok {
            write_handshake_reject(stream).await?;
            return Err(ProtocolError::AuthFailed);
        }
    }

    write_handshake_accept(stream).await?;
    Ok(redact_auth(&auth_str))
}

/// Build a redacted form of an auth string suitable for logging.
///
/// Replaces the password with `****` while preserving the username. If the
/// string contains no `:`, the entire content is replaced with `****`.
pub fn redact_auth(auth: &str) -> String {
    let (user, _) = parse_auth_str(auth);
    if user.is_empty() && auth.is_empty() {
        return String::new();
    }
    if !auth.contains(':') {
        return "****".to_string();
    }
    format!("{user}:****")
}

/// Parse a `user:pass` auth string.
fn parse_auth_str(auth: &str) -> (&str, &str) {
    match auth.find(':') {
        Some(idx) => (&auth[..idx], &auth[idx + 1..]),
        None => (auth, ""),
    }
}

/// Relay data bidirectionally between two TCP streams.
///
/// Takes ownership of both streams and relays until either side closes.
pub async fn relay_bidirectional(
    stream_a: tokio::net::TcpStream,
    stream_b: tokio::net::TcpStream,
) -> Result<(), ProtocolError> {
    relay_bidirectional_with_timeout(stream_a, stream_b, None).await
}

/// Relay data bidirectionally, ending the session when both sides reach
/// end-of-stream. Neither direction is cancelled when the other observes
/// EOF — half-close is preserved so the still-open direction can drain
/// any application bytes the peer already produced.
pub async fn relay_bidirectional_with_timeout(
    stream_a: tokio::net::TcpStream,
    stream_b: tokio::net::TcpStream,
    idle_timeout: Option<Duration>,
) -> Result<(), ProtocolError> {
    let a: eggress_core::BoxStream = Box::new(stream_a);
    let b: eggress_core::BoxStream = Box::new(stream_b);
    relay_bidirectional_boxed(a, b, idle_timeout).await
}

/// Relay between boxed streams (plaintext TCP boxed, or TLS-wrapped).
///
/// Used when the control channel is TLS-protected while the external side
/// remains plaintext TCP. Half-close semantics match
/// [`relay_bidirectional_with_timeout`].
pub async fn relay_bidirectional_boxed(
    stream_a: eggress_core::BoxStream,
    stream_b: eggress_core::BoxStream,
    idle_timeout: Option<Duration>,
) -> Result<(), ProtocolError> {
    let (mut a_read, mut a_write) = tokio::io::split(stream_a);
    let (mut b_read, mut b_write) = tokio::io::split(stream_b);

    let a_to_b = async {
        let mut buf = [0u8; 8192];
        let mut ended = false;
        loop {
            let read_result = match idle_timeout {
                Some(timeout) => match tokio::time::timeout(timeout, a_read.read(&mut buf)).await {
                    Ok(result) => result,
                    Err(_) => {
                        ended = true;
                        break;
                    }
                },
                None => a_read.read(&mut buf).await,
            };
            match read_result {
                Ok(0) => {
                    ended = true;
                    break;
                }
                Ok(n) => {
                    if b_write.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        let _ = b_write.shutdown().await;
        ended
    };

    let b_to_a = async {
        let mut buf = [0u8; 8192];
        let mut ended = false;
        loop {
            let read_result = match idle_timeout {
                Some(timeout) => match tokio::time::timeout(timeout, b_read.read(&mut buf)).await {
                    Ok(result) => result,
                    Err(_) => {
                        ended = true;
                        break;
                    }
                },
                None => b_read.read(&mut buf).await,
            };
            match read_result {
                Ok(0) => {
                    ended = true;
                    break;
                }
                Ok(n) => {
                    if a_write.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        let _ = a_write.shutdown().await;
        ended
    };

    let (a_done, b_done) = tokio::join!(a_to_b, b_to_a);
    let _ = (a_done, b_done);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_auth_str_normal() {
        let (user, pass) = parse_auth_str("user:pass");
        assert_eq!(user, "user");
        assert_eq!(pass, "pass");
    }

    #[test]
    fn parse_auth_str_empty() {
        let (user, pass) = parse_auth_str("");
        assert_eq!(user, "");
        assert_eq!(pass, "");
    }

    #[test]
    fn parse_auth_str_no_colon() {
        let (user, pass) = parse_auth_str("nocolon");
        assert_eq!(user, "nocolon");
        assert_eq!(pass, "");
    }

    #[test]
    fn parse_auth_str_multiple_colons() {
        let (user, pass) = parse_auth_str("user:pass:extra");
        assert_eq!(user, "user");
        assert_eq!(pass, "pass:extra");
    }

    #[test]
    fn redact_auth_basic() {
        assert_eq!(redact_auth("user:pass"), "user:****");
    }

    #[test]
    fn redact_auth_no_colon() {
        assert_eq!(redact_auth("opaque"), "****");
    }

    #[test]
    fn redact_auth_empty() {
        assert_eq!(redact_auth(""), "");
    }

    #[test]
    fn redact_auth_password_contains_colon() {
        // Multiple colons: only the first separates user/pass
        assert_eq!(redact_auth("user:p:a:s:s"), "user:****");
    }

    #[test]
    fn redact_auth_does_not_leak_password() {
        let s = redact_auth("user:supersecret123");
        assert!(!s.contains("supersecret"));
        assert!(!s.contains("secret"));
    }

    #[test]
    fn resolve_auth_requires_both_non_empty_or_neither() {
        assert_eq!(resolve_auth(None, None).unwrap(), None);
        assert_eq!(
            resolve_auth(Some("u"), Some("p")).unwrap(),
            Some(("u", "p"))
        );
        for (username, password) in [
            (Some("u"), None),
            (None, Some("p")),
            (Some(""), Some("p")),
            (Some("u"), Some("")),
            (Some(""), Some("")),
        ] {
            assert!(
                matches!(
                    resolve_auth(username, password),
                    Err(ProtocolError::ConfigInvalid(_))
                ),
                "{username:?}/{password:?}"
            );
        }
    }

    #[tokio::test]
    async fn server_auth_handshake_rejects_partial_or_empty_config_before_accept() {
        for (username, password) in [
            (Some("user"), None),
            (None, Some("pass")),
            (Some(""), Some("pass")),
            (Some("user"), Some("")),
            (Some(""), Some("")),
        ] {
            let (mut server_side, mut client_side) = tokio::io::duplex(64);
            let result = tokio::time::timeout(
                std::time::Duration::from_millis(100),
                server_auth_handshake(&mut server_side, username, password),
            )
            .await
            .expect("invalid config must fail without waiting for client credentials");
            assert!(
                matches!(result, Err(ProtocolError::ConfigInvalid(_))),
                "{username:?}/{password:?}: {result:?}"
            );
            drop(server_side);
            let mut buf = [0u8; 1];
            let read = AsyncReadExt::read(&mut client_side, &mut buf)
                .await
                .unwrap();
            assert_eq!(read, 0, "invalid config must not write an accept byte");
        }
    }

    #[test]
    fn handshake_constants() {
        assert_eq!(HANDSHAKE_ACCEPT, 0x01);
        assert_eq!(HANDSHAKE_REJECT, 0x00);
    }

    #[test]
    fn control_state_variants() {
        let state = ControlState::Disconnected;
        assert_eq!(state, ControlState::Disconnected);

        let state = ControlState::Connecting;
        assert_eq!(state, ControlState::Connecting);

        let state = ControlState::Authenticating;
        assert_eq!(state, ControlState::Authenticating);

        let state = ControlState::Ready;
        assert_eq!(state, ControlState::Ready);

        let state = ControlState::Draining;
        assert_eq!(state, ControlState::Draining);

        let state = ControlState::Closed;
        assert_eq!(state, ControlState::Closed);
    }

    #[tokio::test]
    async fn auth_handshake_success() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let result = server_auth_handshake(&mut stream, Some("user"), Some("pass")).await;
            assert!(result.is_ok());
            // Returned form is redacted to avoid leaking the password
            assert_eq!(result.unwrap(), "user:****");
        });

        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let result = client_auth_handshake(&mut stream, "user", "pass").await;
        assert!(result.is_ok());

        server.await.unwrap();
    }

    #[tokio::test]
    async fn auth_handshake_failure() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let result = server_auth_handshake(&mut stream, Some("user"), Some("pass")).await;
            assert!(result.is_err());
        });

        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let result = client_auth_handshake(&mut stream, "user", "wrong").await;
        assert!(result.is_err());

        server.await.unwrap();
    }

    #[tokio::test]
    async fn auth_no_credentials_configured() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let result = server_auth_handshake(&mut stream, None, None).await;
            assert!(result.is_ok());
        });

        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let result = client_auth_handshake(&mut stream, "", "").await;
        assert!(result.is_ok());

        server.await.unwrap();
    }

    #[tokio::test]
    async fn relay_bidirectional_data() {
        let listener_a = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr_a = listener_a.local_addr().unwrap();
        let listener_b = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr_b = listener_b.local_addr().unwrap();

        // Spawn connector for side A
        let conn_a =
            tokio::spawn(async move { tokio::net::TcpStream::connect(addr_a).await.unwrap() });

        // Spawn connector for side B
        let conn_b =
            tokio::spawn(async move { tokio::net::TcpStream::connect(addr_b).await.unwrap() });

        let (stream_a, _) = listener_a.accept().await.unwrap();
        let (stream_b, _) = listener_b.accept().await.unwrap();

        // Spawn relay
        let relay_handle = tokio::spawn(async move {
            let _ = relay_bidirectional(stream_a, stream_b).await;
        });

        let mut conn_a = conn_a.await.unwrap();
        let mut conn_b = conn_b.await.unwrap();

        // Write from A to B
        tokio::io::AsyncWriteExt::write_all(&mut conn_a, b"hello from A")
            .await
            .unwrap();

        // Read from B
        let mut buf = [0u8; 1024];
        let n = tokio::io::AsyncReadExt::read(&mut conn_b, &mut buf)
            .await
            .unwrap();
        assert_eq!(&buf[..n], b"hello from A");

        // Write from B to A
        tokio::io::AsyncWriteExt::write_all(&mut conn_b, b"hello from B")
            .await
            .unwrap();

        // Read from A
        let n = tokio::io::AsyncReadExt::read(&mut conn_a, &mut buf)
            .await
            .unwrap();
        assert_eq!(&buf[..n], b"hello from B");

        // Clean up
        drop(conn_a);
        drop(conn_b);
        let _ = relay_handle.await;
    }

    #[tokio::test]
    async fn read_handshake_requires_exact_accept_byte() {
        for (byte, expected) in [
            (HANDSHAKE_ACCEPT, Ok(())),
            (HANDSHAKE_REJECT, Err("auth")),
            (0x7f, Err("invalid")),
        ] {
            let (mut reader, mut writer) = tokio::io::duplex(8);
            writer.write_all(&[byte]).await.unwrap();
            match expected {
                Ok(()) => read_handshake(&mut reader).await.unwrap(),
                Err(kind) => {
                    let error = read_handshake(&mut reader).await.unwrap_err();
                    match kind {
                        "auth" => assert!(matches!(error, ProtocolError::AuthFailed)),
                        _ => assert!(matches!(error, ProtocolError::ConfigInvalid(_))),
                    }
                }
            }
        }
    }

    #[tokio::test]
    async fn server_auth_handshake_with_timeout_releases_stalled_peer() {
        let (mut server_side, _client_side) = tokio::io::duplex(64);
        let result = server_auth_handshake_with_timeout(
            &mut server_side,
            Some("user"),
            Some("pass"),
            Some(std::time::Duration::from_millis(20)),
        )
        .await;
        match result {
            Err(ProtocolError::Io(error)) => {
                assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
                assert!(!error.to_string().contains("pass"));
            }
            other => panic!("expected timeout error, got {other:?}"),
        }
    }
}
