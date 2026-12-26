pub mod error;

use std::pin::Pin;
use std::task::{Context, Poll};

use base64::Engine;
use bytes::{Buf, BytesMut};
use eggress_core::BoxStream;
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{Sink, Stream, StreamExt};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;
use zeroize::Zeroizing;

use crate::error::WebSocketError;

const DEFAULT_MAX_MESSAGE_SIZE: usize = 8 * 1024 * 1024;

fn bounded_config(
    config: Option<tokio_tungstenite::tungstenite::protocol::WebSocketConfig>,
    max_message_size: usize,
) -> tokio_tungstenite::tungstenite::protocol::WebSocketConfig {
    let config = config.unwrap_or_default();
    let max_message = config
        .max_message_size
        .map_or(max_message_size, |value| value.min(max_message_size));
    let max_frame = config
        .max_frame_size
        .map_or(max_message_size, |value| value.min(max_message_size));
    config
        .max_message_size(Some(max_message))
        .max_frame_size(Some(max_frame))
}

pub struct WebSocketStreamAdapter<S> {
    read_half: SplitStream<WebSocketStream<S>>,
    write_half: SplitSink<WebSocketStream<S>, Message>,
    read_buf: BytesMut,
    max_message_size: usize,
    write_flush_outstanding: bool,
}

impl<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static>
    WebSocketStreamAdapter<S>
{
    pub fn new(ws: WebSocketStream<S>, max_message_size: usize) -> Self {
        let (write_half, read_half) = ws.split();
        Self {
            read_half,
            write_half,
            read_buf: BytesMut::new(),
            max_message_size,
            write_flush_outstanding: false,
        }
    }

    pub fn into_boxed(self) -> BoxStream {
        Box::new(self)
    }

    fn poll_next_message(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Message, WebSocketError>>> {
        match Pin::new(&mut self.read_half).poll_next(cx) {
            Poll::Ready(Some(Ok(msg))) => Poll::Ready(Some(Ok(msg))),
            Poll::Ready(Some(Err(e))) => {
                Poll::Ready(Some(Err(WebSocketError::Protocol(e.to_string()))))
            }
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

impl<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static> AsyncRead
    for WebSocketStreamAdapter<S>
{
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if !self.read_buf.is_empty() {
            let to_copy = std::cmp::min(self.read_buf.len(), buf.remaining());
            buf.put_slice(&self.read_buf[..to_copy]);
            self.read_buf.advance(to_copy);
            return Poll::Ready(Ok(()));
        }

        loop {
            match self.as_mut().poll_next_message(cx) {
                Poll::Ready(Some(Ok(Message::Binary(data)))) => {
                    if data.len() > self.max_message_size {
                        return Poll::Ready(Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            WebSocketError::MessageTooLarge {
                                size: data.len(),
                                max: self.max_message_size,
                            },
                        )));
                    }
                    if data.len() <= buf.remaining() {
                        buf.put_slice(&data);
                    } else {
                        let to_copy = buf.remaining();
                        buf.put_slice(&data[..to_copy]);
                        self.read_buf.extend_from_slice(&data[to_copy..]);
                    }
                    return Poll::Ready(Ok(()));
                }
                Poll::Ready(Some(Ok(Message::Close(_)))) | Poll::Ready(None) => {
                    return Poll::Ready(Ok(()));
                }
                Poll::Ready(Some(Ok(Message::Ping(payload)))) => {
                    // RFC 6455 §5.5.3: a Ping must elicit a Pong. The adapter
                    // owns the split write half, so reply explicitly here
                    // rather than relying on tungstenite auto-pong (which is
                    // not guaranteed after `split()`). An extra Pong is
                    // harmless if the peer ignores it; failures are surfaced
                    // on the next read/write.
                    let _ = Pin::new(&mut self.write_half).start_send(Message::Pong(payload));
                    continue;
                }
                Poll::Ready(Some(Ok(Message::Pong(_))))
                | Poll::Ready(Some(Ok(Message::Frame(_)))) => {
                    continue;
                }
                Poll::Ready(Some(Ok(Message::Text(_)))) => {
                    tracing::warn!("received text frame on WebSocket tunnel, skipping");
                    continue;
                }
                Poll::Ready(Some(Err(e))) => {
                    return Poll::Ready(Err(std::io::Error::other(e)));
                }
                Poll::Pending => {
                    return Poll::Pending;
                }
            }
        }
    }
}

impl<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static> AsyncWrite
    for WebSocketStreamAdapter<S>
{
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        if self.write_flush_outstanding {
            match Pin::new(&mut self.write_half).poll_flush(cx) {
                Poll::Ready(Ok(())) => self.write_flush_outstanding = false,
                Poll::Ready(Err(e)) => {
                    return Poll::Ready(Err(std::io::Error::other(WebSocketError::Protocol(
                        e.to_string(),
                    ))));
                }
                Poll::Pending => return Poll::Pending,
            }
        }

        match Pin::new(&mut self.write_half)
            .start_send(Message::Binary(bytes::Bytes::copy_from_slice(buf)))
        {
            Ok(()) => {}
            Err(e) => {
                return Poll::Ready(Err(std::io::Error::other(WebSocketError::Protocol(
                    e.to_string(),
                ))));
            }
        }
        self.write_flush_outstanding = true;

        match Pin::new(&mut self.write_half).poll_flush(cx) {
            Poll::Ready(Ok(())) => {
                self.write_flush_outstanding = false;
                Poll::Ready(Ok(buf.len()))
            }
            Poll::Ready(Err(e)) => Poll::Ready(Err(std::io::Error::other(
                WebSocketError::Protocol(e.to_string()),
            ))),
            // Deliberate backpressure design, with one caveat: when the
            // flush pends, the frame is already queued in the sink and this
            // call still reports `Ok(buf.len())` even though those bytes
            // have only reached tungstenite's internal buffer, not the wire.
            // Reporting `Pending` instead would be incorrect (the input was
            // consumed; a retry would duplicate the frame). The next
            // `poll_write` gates on the outstanding flush before queueing
            // more data, `poll_flush` completes it, and `poll_shutdown`
            // (`poll_close`) drains everything queued — so data is never
            // stranded as long as callers close or flush before dropping.
            Poll::Pending => Poll::Ready(Ok(buf.len())),
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match Pin::new(&mut self.write_half).poll_flush(cx) {
            Poll::Ready(Ok(())) => {
                self.write_flush_outstanding = false;
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(e)) => Poll::Ready(Err(std::io::Error::other(
                WebSocketError::Protocol(e.to_string()),
            ))),
            Poll::Pending => Poll::Pending,
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match Pin::new(&mut self.write_half).poll_close(cx) {
            Poll::Ready(Ok(())) => {
                self.write_flush_outstanding = false;
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(e)) => Poll::Ready(Err(std::io::Error::other(
                WebSocketError::Protocol(e.to_string()),
            ))),
            Poll::Pending => Poll::Pending,
        }
    }
}

pub struct WebSocketTunnelServer {
    max_message_size: usize,
}

impl WebSocketTunnelServer {
    pub fn new(max_message_size: usize) -> Self {
        Self { max_message_size }
    }

    pub fn with_default_config() -> Self {
        Self {
            max_message_size: DEFAULT_MAX_MESSAGE_SIZE,
        }
    }

    /// Accept a WebSocket tunnel upgrade.
    ///
    /// # Security
    ///
    /// The handshake does not validate the `Origin` header. This is correct
    /// for non-browser proxy tunnel usage; do not expose these endpoints to
    /// web browsers, where ignoring `Origin` permits cross-site WebSocket
    /// hijacking.
    pub async fn accept_upgrade(
        &self,
        stream: tokio::net::TcpStream,
    ) -> Result<BoxStream, WebSocketError> {
        self.accept_upgrade_over_stream(stream).await
    }

    pub async fn accept_upgrade_over_stream<S>(
        &self,
        stream: S,
    ) -> Result<BoxStream, WebSocketError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let ws_stream = tokio_tungstenite::accept_async_with_config(
            stream,
            Some(bounded_config(None, self.max_message_size)),
        )
        .await
        .map_err(|e| WebSocketError::Handshake(e.to_string()))?;

        Ok(WebSocketStreamAdapter::new(ws_stream, self.max_message_size).into_boxed())
    }

    pub async fn accept_upgrade_with_config(
        &self,
        stream: tokio::net::TcpStream,
        config: tokio_tungstenite::tungstenite::protocol::WebSocketConfig,
    ) -> Result<BoxStream, WebSocketError> {
        self.accept_upgrade_with_config_over_stream(stream, config)
            .await
    }

    pub async fn accept_upgrade_with_config_over_stream<S>(
        &self,
        stream: S,
        config: tokio_tungstenite::tungstenite::protocol::WebSocketConfig,
    ) -> Result<BoxStream, WebSocketError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let ws_stream = tokio_tungstenite::accept_async_with_config(
            stream,
            Some(bounded_config(Some(config), self.max_message_size)),
        )
        .await
        .map_err(|e| WebSocketError::Handshake(e.to_string()))?;

        Ok(WebSocketStreamAdapter::new(ws_stream, self.max_message_size).into_boxed())
    }
}

/// Complete a server-side WebSocket upgrade and validate an optional proxy
/// Basic-Auth header. The returned username is present only when credentials
/// were supplied and validated on this connection.
///
/// Uses the default maximum message size; see
/// [`accept_upgrade_with_auth_and_limit`] to combine authentication with a
/// custom limit.
#[allow(clippy::result_large_err)]
pub async fn accept_upgrade_with_auth<S>(
    stream: S,
    credentials: Option<(&str, &str)>,
) -> Result<(BoxStream, Option<String>), WebSocketError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    accept_upgrade_with_auth_and_limit(stream, credentials, DEFAULT_MAX_MESSAGE_SIZE).await
}

/// Like [`accept_upgrade_with_auth`], but enforces a caller-supplied maximum
/// WebSocket message size on the tunnel.
#[allow(clippy::result_large_err)]
pub async fn accept_upgrade_with_auth_and_limit<S>(
    stream: S,
    credentials: Option<(&str, &str)>,
    max_message_size: usize,
) -> Result<(BoxStream, Option<String>), WebSocketError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let expected =
        credentials.map(|(user, pass)| (user.to_string(), Zeroizing::new(pass.to_string())));
    let accepted_user = std::sync::Arc::new(std::sync::Mutex::new(None::<String>));
    let accepted_user_for_callback = accepted_user.clone();
    let ws_stream = tokio_tungstenite::accept_hdr_async_with_config(
        stream,
        move |request: &Request, response: Response| {
            let Some((expected_user, expected_password)) = expected.as_ref() else {
                return Ok(response);
            };
            let Some(header) = request
                .headers()
                .get("proxy-authorization")
                .and_then(|value| value.to_str().ok())
            else {
                return Err(ErrorResponse::new(None));
            };
            let Some((user, password)) = parse_basic_auth(header) else {
                return Err(ErrorResponse::new(None));
            };
            if (user.as_bytes().ct_eq(expected_user.as_bytes())
                & password.as_bytes().ct_eq(expected_password.as_bytes()))
            .unwrap_u8()
                != 1
            {
                return Err(ErrorResponse::new(None));
            }
            *accepted_user_for_callback
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(user);
            Ok(response)
        },
        Some(bounded_config(None, max_message_size)),
    )
    .await
    .map_err(|e| WebSocketError::Handshake(e.to_string()))?;

    let user = accepted_user
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    Ok((
        WebSocketStreamAdapter::new(ws_stream, max_message_size).into_boxed(),
        user,
    ))
}

fn parse_basic_auth(value: &str) -> Option<(String, Zeroizing<String>)> {
    // Shared predicate: keep in lockstep with `parse_basic_auth` in
    // crates/eggress-protocol-http/src/connect/server.rs (same accept/reject rules).
    let trimmed = value.trim();
    let (scheme, rest) = trimmed
        .split_once([' ', '\t'])
        .map_or((trimmed, ""), |(scheme, rest)| (scheme, rest));
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let encoded = rest.trim();
    // Bound the Base64 decode allocation: 4096-char fields encode to at
    // most ~11 KiB, so anything larger cannot be valid.
    if encoded.is_empty() || encoded.len() > 12_288 {
        return None;
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()?;
    let decoded = Zeroizing::new(String::from_utf8(decoded).ok()?);
    let (user, password) = decoded.split_once(':')?;
    if user.contains(['\r', '\n', '\0', '\x7f']) || password.contains(['\r', '\n', '\0', '\x7f']) {
        return None;
    }
    if user.len() > 4096 || password.len() > 4096 {
        return None;
    }
    Some((user.to_string(), Zeroizing::new(password.to_string())))
}

pub struct WebSocketTunnelClient {
    max_message_size: usize,
}

impl WebSocketTunnelClient {
    pub fn new(max_message_size: usize) -> Self {
        Self { max_message_size }
    }

    pub fn with_default_config() -> Self {
        Self {
            max_message_size: DEFAULT_MAX_MESSAGE_SIZE,
        }
    }

    pub async fn connect(&self, url: &str) -> Result<BoxStream, WebSocketError> {
        let (ws_stream, _) = tokio_tungstenite::connect_async_with_config(
            url,
            Some(bounded_config(None, self.max_message_size)),
            false,
        )
        .await
        .map_err(|e| WebSocketError::Connect(e.to_string()))?;

        Ok(WebSocketStreamAdapter::new(ws_stream, self.max_message_size).into_boxed())
    }

    pub async fn connect_with_config(
        &self,
        url: &str,
        config: tokio_tungstenite::tungstenite::protocol::WebSocketConfig,
    ) -> Result<BoxStream, WebSocketError> {
        let (ws_stream, _) = tokio_tungstenite::connect_async_with_config(
            url,
            Some(bounded_config(Some(config), self.max_message_size)),
            false,
        )
        .await
        .map_err(|e| WebSocketError::Connect(e.to_string()))?;

        Ok(WebSocketStreamAdapter::new(ws_stream, self.max_message_size).into_boxed())
    }

    pub async fn connect_over_stream<S>(
        &self,
        url: &str,
        stream: S,
    ) -> Result<BoxStream, WebSocketError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let (ws_stream, _) = tokio_tungstenite::client_async_with_config(
            url,
            stream,
            Some(bounded_config(None, self.max_message_size)),
        )
        .await
        .map_err(|e| WebSocketError::Connect(e.to_string()))?;

        Ok(WebSocketStreamAdapter::new(ws_stream, self.max_message_size).into_boxed())
    }

    pub async fn connect_over_stream_with_config<S>(
        &self,
        url: &str,
        stream: S,
        config: tokio_tungstenite::tungstenite::protocol::WebSocketConfig,
    ) -> Result<BoxStream, WebSocketError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let (ws_stream, _) = tokio_tungstenite::client_async_with_config(
            url,
            stream,
            Some(bounded_config(Some(config), self.max_message_size)),
        )
        .await
        .map_err(|e| WebSocketError::Connect(e.to_string()))?;

        Ok(WebSocketStreamAdapter::new(ws_stream, self.max_message_size).into_boxed())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::SinkExt;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn test_websocket_echo() {
        let server_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server_listener.local_addr().unwrap();

        let server_handle = tokio::spawn(async move {
            let (stream, _) = server_listener.accept().await.unwrap();
            let server = WebSocketTunnelServer::with_default_config();
            let mut bs = server.accept_upgrade(stream).await.unwrap();
            let mut buf = [0u8; 15];
            bs.read_exact(&mut buf).await.unwrap();
            bs.write_all(&buf).await.unwrap();
            bs.shutdown().await.unwrap();
        });

        let (ws_stream, _) = tokio_tungstenite::connect_async(format!("ws://{server_addr}"))
            .await
            .unwrap();
        let (mut sink, mut stream) = ws_stream.split();

        sink.send(Message::Binary(b"hello websocket".to_vec().into()))
            .await
            .unwrap();

        let msg = stream.next().await.unwrap().unwrap();
        match msg {
            Message::Binary(data) => assert_eq!(&*data, b"hello websocket"),
            _ => panic!("expected binary frame"),
        }

        sink.send(Message::Close(None)).await.unwrap();
        server_handle.await.unwrap();
    }

    #[tokio::test]
    async fn test_max_message_size_enforced() {
        let server_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server_listener.local_addr().unwrap();

        let server_handle = tokio::spawn(async move {
            let (stream, _) = server_listener.accept().await.unwrap();
            let server = WebSocketTunnelServer::new(1024);
            let mut bs = server.accept_upgrade(stream).await.unwrap();
            let mut buf = [0u8; 2048];
            let result = bs.read_exact(&mut buf).await;
            assert!(result.is_err());
        });

        let (ws_stream, _) = tokio_tungstenite::connect_async(format!("ws://{server_addr}"))
            .await
            .unwrap();
        let (mut sink, _stream) = ws_stream.split();

        let large_msg = vec![0u8; 2048];
        sink.send(Message::Binary(large_msg.into())).await.unwrap();

        server_handle.await.unwrap();
    }

    #[tokio::test]
    async fn test_close_frame_yields_eof() {
        let server_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server_listener.local_addr().unwrap();

        let server_handle = tokio::spawn(async move {
            let (stream, _) = server_listener.accept().await.unwrap();
            let server = WebSocketTunnelServer::with_default_config();
            let mut bs = server.accept_upgrade(stream).await.unwrap();
            let mut buf = [0u8; 1];
            let result = bs.read_exact(&mut buf).await;
            assert!(result.is_err());
        });

        let (ws_stream, _) = tokio_tungstenite::connect_async(format!("ws://{server_addr}"))
            .await
            .unwrap();
        let (mut sink, _stream) = ws_stream.split();

        sink.send(Message::Close(None)).await.unwrap();

        server_handle.await.unwrap();
    }

    #[tokio::test]
    async fn test_ping_pong_skipped() {
        let server_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server_listener.local_addr().unwrap();

        let server_handle = tokio::spawn(async move {
            let (stream, _) = server_listener.accept().await.unwrap();
            let server = WebSocketTunnelServer::with_default_config();
            let mut bs = server.accept_upgrade(stream).await.unwrap();
            let mut buf = [0u8; 10];
            bs.read_exact(&mut buf).await.unwrap();
            assert_eq!(&buf, b"after-ping");
        });

        let (ws_stream, _) = tokio_tungstenite::connect_async(format!("ws://{server_addr}"))
            .await
            .unwrap();
        let (mut sink, mut stream) = ws_stream.split();

        sink.send(Message::Ping(b"ping-data".to_vec().into()))
            .await
            .unwrap();
        // The tunnel must answer Ping with a Pong carrying the same payload.
        let pong = tokio::time::timeout(std::time::Duration::from_secs(3), stream.next())
            .await
            .expect("timed out waiting for Pong")
            .expect("stream ended")
            .expect("pong read failed");
        assert!(
            matches!(&pong, Message::Pong(payload) if payload.as_ref() == b"ping-data"),
            "expected Pong(ping-data), got: {pong:?}"
        );
        sink.send(Message::Pong(b"pong-data".to_vec().into()))
            .await
            .unwrap();
        sink.send(Message::Binary(b"after-ping".to_vec().into()))
            .await
            .unwrap();
        sink.send(Message::Close(None)).await.unwrap();

        server_handle.await.unwrap();
    }

    #[tokio::test]
    async fn test_text_frame_skipped() {
        let server_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server_listener.local_addr().unwrap();

        let server_handle = tokio::spawn(async move {
            let (stream, _) = server_listener.accept().await.unwrap();
            let server = WebSocketTunnelServer::with_default_config();
            let mut bs = server.accept_upgrade(stream).await.unwrap();
            let mut buf = [0u8; 4];
            bs.read_exact(&mut buf).await.unwrap();
            assert_eq!(&buf, b"data");
        });

        let (ws_stream, _) = tokio_tungstenite::connect_async(format!("ws://{server_addr}"))
            .await
            .unwrap();
        let (mut sink, _stream) = ws_stream.split();

        sink.send(Message::Text("skipped-text".into()))
            .await
            .unwrap();
        sink.send(Message::Binary(b"data".to_vec().into()))
            .await
            .unwrap();
        sink.send(Message::Close(None)).await.unwrap();

        server_handle.await.unwrap();
    }

    #[tokio::test]
    async fn test_partial_read_buffering() {
        let server_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server_listener.local_addr().unwrap();

        let server_handle = tokio::spawn(async move {
            let (stream, _) = server_listener.accept().await.unwrap();
            let server = WebSocketTunnelServer::with_default_config();
            let mut bs = server.accept_upgrade(stream).await.unwrap();

            let mut buf1 = [0u8; 5];
            bs.read_exact(&mut buf1).await.unwrap();
            assert_eq!(&buf1, b"hello");

            let mut buf2 = [0u8; 5];
            bs.read_exact(&mut buf2).await.unwrap();
            assert_eq!(&buf2, b"world");

            let mut buf3 = [0u8; 4];
            bs.read_exact(&mut buf3).await.unwrap();
            assert_eq!(&buf3, b"done");
        });

        let (ws_stream, _) = tokio_tungstenite::connect_async(format!("ws://{server_addr}"))
            .await
            .unwrap();
        let (mut sink, _stream) = ws_stream.split();

        sink.send(Message::Binary(b"helloworld".to_vec().into()))
            .await
            .unwrap();
        sink.send(Message::Binary(b"done".to_vec().into()))
            .await
            .unwrap();
        sink.send(Message::Close(None)).await.unwrap();

        server_handle.await.unwrap();
    }

    #[tokio::test]
    async fn test_accept_upgrade_with_config() {
        let server_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server_listener.local_addr().unwrap();

        let server_handle = tokio::spawn(async move {
            let (stream, _) = server_listener.accept().await.unwrap();
            let server = WebSocketTunnelServer::with_default_config();
            let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
                .max_message_size(Some(8192));
            let mut bs = server
                .accept_upgrade_with_config(stream, config)
                .await
                .unwrap();
            let mut buf = [0u8; 6];
            bs.read_exact(&mut buf).await.unwrap();
            assert_eq!(&buf, b"config");
        });

        let (ws_stream, _) = tokio_tungstenite::connect_async(format!("ws://{server_addr}"))
            .await
            .unwrap();
        let (mut sink, _stream) = ws_stream.split();

        sink.send(Message::Binary(b"config".to_vec().into()))
            .await
            .unwrap();
        sink.send(Message::Close(None)).await.unwrap();

        server_handle.await.unwrap();
    }

    #[tokio::test]
    async fn test_bidirectional_large_payload() {
        let server_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server_listener.local_addr().unwrap();

        let server_handle = tokio::spawn(async move {
            let (stream, _) = server_listener.accept().await.unwrap();
            let server = WebSocketTunnelServer::with_default_config();
            let mut bs = server.accept_upgrade(stream).await.unwrap();

            let mut buf = [0u8; 65536];
            bs.read_exact(&mut buf).await.unwrap();

            bs.write_all(&buf).await.unwrap();
            bs.shutdown().await.unwrap();
        });

        let (ws_stream, _) = tokio_tungstenite::connect_async(format!("ws://{server_addr}"))
            .await
            .unwrap();
        let (mut sink, mut stream) = ws_stream.split();

        let payload: Vec<u8> = (0..65536).map(|i| (i % 256) as u8).collect();
        sink.send(Message::Binary(payload.clone().into()))
            .await
            .unwrap();

        let mut received = Vec::new();
        while let Some(Ok(Message::Binary(data))) = stream.next().await {
            received.extend_from_slice(&data);
            if received.len() >= 65536 {
                break;
            }
        }
        assert_eq!(&received, &payload);

        sink.send(Message::Close(None)).await.unwrap();
        server_handle.await.unwrap();
    }

    #[tokio::test]
    async fn test_websocket_error_display() {
        let err = WebSocketError::Handshake("test handshake".into());
        assert!(err.to_string().contains("test handshake"));

        let err = WebSocketError::Connect("test connect".into());
        assert!(err.to_string().contains("test connect"));

        let err = WebSocketError::Protocol("test protocol".into());
        assert!(err.to_string().contains("test protocol"));

        let err = WebSocketError::MessageTooLarge {
            size: 2048,
            max: 1024,
        };
        assert!(err.to_string().contains("2048"));
        assert!(err.to_string().contains("1024"));
    }

    #[tokio::test]
    async fn test_websocket_client_new() {
        let client = WebSocketTunnelClient::new(4096);
        assert_eq!(client.max_message_size, 4096);

        let client = WebSocketTunnelClient::with_default_config();
        assert_eq!(client.max_message_size, DEFAULT_MAX_MESSAGE_SIZE);
    }

    #[tokio::test]
    async fn test_websocket_client_connect() {
        let server_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server_listener.local_addr().unwrap();

        let server_handle = tokio::spawn(async move {
            let (stream, _) = server_listener.accept().await.unwrap();
            let server = WebSocketTunnelServer::with_default_config();
            let mut bs = server.accept_upgrade(stream).await.unwrap();
            let mut buf = [0u8; 5];
            bs.read_exact(&mut buf).await.unwrap();
            bs.write_all(b"reply").await.unwrap();
            bs.shutdown().await.unwrap();
        });

        let client = WebSocketTunnelClient::with_default_config();
        let mut bs = client
            .connect(&format!("ws://{server_addr}"))
            .await
            .unwrap();
        bs.write_all(b"hello").await.unwrap();
        let mut reply = [0u8; 5];
        bs.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply, b"reply");

        server_handle.await.unwrap();
    }

    #[tokio::test]
    async fn test_connect_over_stream() {
        let server_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server_listener.local_addr().unwrap();

        let server_handle = tokio::spawn(async move {
            let (stream, _) = server_listener.accept().await.unwrap();
            let server = WebSocketTunnelServer::with_default_config();
            let mut bs = server.accept_upgrade(stream).await.unwrap();
            let mut buf = [0u8; 12];
            bs.read_exact(&mut buf).await.unwrap();
            bs.write_all(b"over-stream!").await.unwrap();
            bs.shutdown().await.unwrap();
        });

        let tcp_stream = tokio::net::TcpStream::connect(server_addr).await.unwrap();

        let client = WebSocketTunnelClient::with_default_config();
        let mut bs = client
            .connect_over_stream(&format!("ws://{server_addr}"), tcp_stream)
            .await
            .unwrap();
        bs.write_all(b"hello stream").await.unwrap();
        let mut reply = [0u8; 12];
        bs.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply, b"over-stream!");

        server_handle.await.unwrap();
    }

    #[test]
    fn test_bounded_config_clamps_limit() {
        let defaulted = bounded_config(None, 1024);
        assert_eq!(defaulted.max_message_size, Some(1024));
        assert_eq!(defaulted.max_frame_size, Some(1024));

        let smaller = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
            .max_message_size(Some(100))
            .max_frame_size(Some(200));
        let preserved = bounded_config(Some(smaller), 1024);
        assert_eq!(preserved.max_message_size, Some(100));
        assert_eq!(preserved.max_frame_size, Some(200));

        let expansive = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
            .max_message_size(Some(64 * 1024 * 1024))
            .max_frame_size(Some(64 * 1024 * 1024));
        let clamped = bounded_config(Some(expansive), 1024);
        assert_eq!(clamped.max_message_size, Some(1024));
        assert_eq!(clamped.max_frame_size, Some(1024));
    }

    #[tokio::test]
    async fn test_accept_upgrade_with_config_respects_adapter_limit() {
        let server_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server_listener.local_addr().unwrap();

        let server_handle = tokio::spawn(async move {
            let (stream, _) = server_listener.accept().await.unwrap();
            let server = WebSocketTunnelServer::new(1024);
            let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
                .max_message_size(Some(64 * 1024 * 1024))
                .max_frame_size(Some(64 * 1024 * 1024));
            let mut bs = server
                .accept_upgrade_with_config(stream, config)
                .await
                .unwrap();
            let mut buf = [0u8; 2048];
            assert!(bs.read_exact(&mut buf).await.is_err());
        });

        let (ws_stream, _) = tokio_tungstenite::connect_async(format!("ws://{server_addr}"))
            .await
            .unwrap();
        let (mut sink, _stream) = ws_stream.split();
        sink.send(Message::Binary(vec![0u8; 2048].into()))
            .await
            .unwrap();
        server_handle.await.unwrap();
    }

    #[test]
    fn test_parse_basic_auth_scheme_is_case_insensitive() {
        let encoded = base64::engine::general_purpose::STANDARD.encode("alice:s3cret");
        for header in [
            format!("Basic {encoded}"),
            format!("basic {encoded}"),
            format!("BASIC\t{encoded}"),
        ] {
            let (user, pass) = parse_basic_auth(&header).unwrap();
            assert_eq!(user, "alice");
            assert_eq!(&*pass, "s3cret");
        }
        assert!(parse_basic_auth(&format!("Bearer {encoded}")).is_none());
        assert!(parse_basic_auth("Basic !!!").is_none());
    }
}
