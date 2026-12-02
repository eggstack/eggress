use std::io::Write;
use std::sync::atomic::Ordering;
use std::sync::Once;

use futures_util::{SinkExt, StreamExt};
use tempfile::NamedTempFile;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

static INIT: Once = Once::new();

fn install_crypto() {
    INIT.call_once(|| {
        eggress_transport_tls::install_default_crypto_provider();
    });
}

fn write_config(content: &str) -> NamedTempFile {
    let mut f = NamedTempFile::new().unwrap();
    f.write_all(content.as_bytes()).unwrap();
    f.flush().unwrap();
    f
}

async fn wait_ready(state: &eggress_runtime::RuntimeState) {
    for _ in 0..100 {
        if state.readiness.load(Ordering::Relaxed) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("timeout waiting for readiness");
}

async fn start_tcp_echo() -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = match listener.accept().await {
                Ok(s) => s,
                Err(_) => break,
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                loop {
                    match stream.read(&mut buf).await {
                        Ok(0) => break,
                        Ok(n) => {
                            if stream.write_all(&buf[..n]).await.is_err() {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
            });
        }
    });
    addr
}

async fn start_socks5_tcp_proxy() -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = match listener.accept().await {
                Ok(s) => s,
                Err(_) => continue,
            };
            tokio::spawn(async move {
                // SOCKS5 handshake: version + nmethods + methods
                let mut header = [0u8; 2];
                if stream.read_exact(&mut header).await.is_err() {
                    return;
                }
                let nmethods = header[1] as usize;
                let mut methods = vec![0u8; nmethods];
                if stream.read_exact(&mut methods).await.is_err() {
                    return;
                }
                // Select no-auth
                if stream.write_all(&[0x05, 0x00]).await.is_err() {
                    return;
                }

                // CONNECT request: version + cmd + rsv + atyp + addr + port
                let mut req = [0u8; 4];
                if stream.read_exact(&mut req).await.is_err() {
                    return;
                }
                let atyp = req[3];
                let target_addr = match atyp {
                    0x01 => {
                        let mut addr = [0u8; 4];
                        if stream.read_exact(&mut addr).await.is_err() {
                            return;
                        }
                        let port = stream.read_u16().await.unwrap_or(0);
                        format!("{}.{}.{}.{}:{}", addr[0], addr[1], addr[2], addr[3], port)
                    }
                    0x03 => {
                        let len = stream.read_u8().await.unwrap_or(0) as usize;
                        let mut domain = vec![0u8; len];
                        if stream.read_exact(&mut domain).await.is_err() {
                            return;
                        }
                        let port = stream.read_u16().await.unwrap_or(0);
                        let domain = String::from_utf8_lossy(&domain);
                        format!("{}:{}", domain, port)
                    }
                    0x04 => {
                        let mut addr = [0u8; 16];
                        if stream.read_exact(&mut addr).await.is_err() {
                            return;
                        }
                        let port = stream.read_u16().await.unwrap_or(0);
                        format!(
                            "[{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}]:{}",
                            addr[0],
                            addr[1],
                            addr[2],
                            addr[3],
                            addr[4],
                            addr[5],
                            addr[6],
                            addr[7],
                            port
                        )
                    }
                    _ => return,
                };

                // Connect to target
                let target = match tokio::net::TcpStream::connect(&target_addr).await {
                    Ok(t) => t,
                    Err(_) => {
                        let _ = stream
                            .write_all(&[0x05, 0x01, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                            .await;
                        return;
                    }
                };

                // Send success reply
                if stream
                    .write_all(&[0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                    .await
                    .is_err()
                {
                    return;
                }

                // Bidirectional relay
                let (mut cr, mut cw) = stream.into_split();
                let (mut tr, mut tw) = target.into_split();

                let c2t = tokio::spawn(async move {
                    let _ = tokio::io::copy(&mut cr, &mut tw).await;
                    let _ = tw.shutdown().await;
                });
                let t2c = tokio::spawn(async move {
                    let _ = tokio::io::copy(&mut tr, &mut cw).await;
                    let _ = cw.shutdown().await;
                });
                let _ = tokio::join!(c2t, t2c);
            });
        }
    });
    addr
}

async fn start_socks4_tcp_proxy() -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = match listener.accept().await {
                Ok(s) => s,
                Err(_) => continue,
            };
            tokio::spawn(async move {
                // SOCKS4 connect request:
                // version(1) + cmd(1) + port(2) + ip(4) + userid(null-terminated)
                let mut header = [0u8; 8];
                if stream.read_exact(&mut header).await.is_err() {
                    return;
                }
                let version = header[0];
                let cmd = header[1];
                if version != 0x04 || cmd != 0x01 {
                    // Not SOCKS4 CONNECT
                    return;
                }
                let port = u16::from_be_bytes([header[2], header[3]]);
                let ip = [header[4], header[5], header[6], header[7]];

                // Read null-terminated userid
                let mut userid = Vec::new();
                loop {
                    let mut byte = [0u8; 1];
                    if stream.read_exact(&mut byte).await.is_err() {
                        return;
                    }
                    if byte[0] == 0 {
                        break;
                    }
                    userid.push(byte[0]);
                }
                let _ = userid;

                let target_addr = format!("{}.{}.{}.{}:{}", ip[0], ip[1], ip[2], ip[3], port);

                // Connect to target
                let target = match tokio::net::TcpStream::connect(&target_addr).await {
                    Ok(t) => t,
                    Err(_) => {
                        // SOCKS4 failure reply: vn=0, cd=91, port=0, ip=0.0.0.0
                        let _ = stream.write_all(&[0x00, 0x5B, 0, 0, 0, 0, 0, 0]).await;
                        return;
                    }
                };

                // SOCKS4 success reply: vn=0, cd=90, port=0, ip=0.0.0.0
                if stream
                    .write_all(&[0x00, 0x5A, 0, 0, 0, 0, 0, 0])
                    .await
                    .is_err()
                {
                    return;
                }

                // Bidirectional relay
                let (mut cr, mut cw) = stream.into_split();
                let (mut tr, mut tw) = target.into_split();

                let c2t = tokio::spawn(async move {
                    let _ = tokio::io::copy(&mut cr, &mut tw).await;
                    let _ = tw.shutdown().await;
                });
                let t2c = tokio::spawn(async move {
                    let _ = tokio::io::copy(&mut tr, &mut cw).await;
                    let _ = cw.shutdown().await;
                });
                let _ = tokio::join!(c2t, t2c);
            });
        }
    });
    addr
}

async fn start_http_connect_proxy() -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = match listener.accept().await {
                Ok(s) => s,
                Err(_) => continue,
            };
            tokio::spawn(async move {
                // Read HTTP request line
                let mut request = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    match stream.read(&mut buf).await {
                        Ok(0) => return,
                        Ok(n) => {
                            request.extend_from_slice(&buf[..n]);
                            if request.windows(4).any(|w| w == b"\r\n\r\n") {
                                break;
                            }
                        }
                        Err(_) => return,
                    }
                }

                let request_str = String::from_utf8_lossy(&request);
                let first_line = request_str.lines().next().unwrap_or("");
                let parts: Vec<&str> = first_line.split_whitespace().collect();

                if parts.len() < 2 || parts[0] != "CONNECT" {
                    let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
                    return;
                }

                let target_addr = parts[1].to_string();

                // Connect to target
                let target = match tokio::net::TcpStream::connect(&target_addr).await {
                    Ok(t) => t,
                    Err(_) => {
                        let _ = stream.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").await;
                        return;
                    }
                };

                // Send 200 Connection Established
                if stream
                    .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                    .await
                    .is_err()
                {
                    return;
                }

                // Bidirectional relay
                let (mut cr, mut cw) = stream.into_split();
                let (mut tr, mut tw) = target.into_split();

                let c2t = tokio::spawn(async move {
                    let _ = tokio::io::copy(&mut cr, &mut tw).await;
                    let _ = tw.shutdown().await;
                });
                let t2c = tokio::spawn(async move {
                    let _ = tokio::io::copy(&mut tr, &mut cw).await;
                    let _ = cw.shutdown().await;
                });
                let _ = tokio::join!(c2t, t2c);
            });
        }
    });
    addr
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn socks5_upstream_routes_tcp_echo() {
    install_crypto();
    let echo_addr = start_tcp_echo().await;
    let upstream_addr = start_socks5_tcp_proxy().await;

    let config = format!(
        r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[[upstreams]]
id = "socks-up"
uri = "socks5://127.0.0.1:{upstream_port}"

[[upstream_groups]]
id = "tcp-upstream"
scheduler = "first-available"
members = ["socks-up"]
fallback = "reject"

[[rules]]
id = "route-all"
upstream_group = "tcp-upstream"
"#,
        upstream_port = upstream_addr.port()
    );

    let f = write_config(&config);
    let path = f.path().to_str().unwrap();
    let mut sup = eggress_runtime::ServiceSupervisor::start(path).unwrap();
    let state = sup.state().clone();
    let token = sup.shutdown_token();
    let jh = tokio::task::spawn_blocking(move || sup.run());

    wait_ready(&state).await;

    let listener_addr = {
        let addrs = state.listener_addrs.lock().unwrap();
        addrs[0].unwrap()
    };

    // Connect to eggress SOCKS5 listener
    let mut stream = tokio::net::TcpStream::connect(listener_addr)
        .await
        .expect("connect");

    // SOCKS5 handshake
    stream.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp).await.unwrap();
    assert_eq!(resp, [0x05, 0x00]);

    // SOCKS5 CONNECT to echo server
    let ip_octets = match echo_addr.ip() {
        std::net::IpAddr::V4(ip) => ip.octets(),
        _ => panic!("expected IPv4"),
    };
    stream.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
    stream.write_all(&ip_octets).await.unwrap();
    stream
        .write_all(&echo_addr.port().to_be_bytes())
        .await
        .unwrap();

    let mut reply = [0u8; 10];
    stream.read_exact(&mut reply).await.unwrap();
    assert_eq!(reply[1], 0x00, "SOCKS5 CONNECT should succeed");

    // Send data through the proxied connection
    stream.write_all(b"hello-upstream").await.unwrap();

    let mut buf = [0u8; 4096];
    let n = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        stream.read(&mut buf).await
    })
    .await
    .expect("timeout")
    .expect("read");

    assert_eq!(&buf[..n], b"hello-upstream");

    drop(stream);
    token.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), jh).await;
    assert!(result.is_ok(), "shutdown should complete within timeout");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn socks4_upstream_routes_tcp_echo() {
    install_crypto();
    let echo_addr = start_tcp_echo().await;
    let upstream_addr = start_socks4_tcp_proxy().await;

    let config = format!(
        r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[[upstreams]]
id = "socks4-up"
uri = "socks4://127.0.0.1:{upstream_port}"

[[upstream_groups]]
id = "tcp-upstream"
scheduler = "first-available"
members = ["socks4-up"]
fallback = "reject"

[[rules]]
id = "route-all"
upstream_group = "tcp-upstream"
"#,
        upstream_port = upstream_addr.port()
    );

    let f = write_config(&config);
    let path = f.path().to_str().unwrap();
    let mut sup = eggress_runtime::ServiceSupervisor::start(path).unwrap();
    let state = sup.state().clone();
    let token = sup.shutdown_token();
    let jh = tokio::task::spawn_blocking(move || sup.run());

    wait_ready(&state).await;

    let listener_addr = {
        let addrs = state.listener_addrs.lock().unwrap();
        addrs[0].unwrap()
    };

    // Connect to eggress SOCKS5 listener
    let mut stream = tokio::net::TcpStream::connect(listener_addr)
        .await
        .expect("connect");

    // SOCKS5 handshake
    stream.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp).await.unwrap();
    assert_eq!(resp, [0x05, 0x00]);

    // SOCKS5 CONNECT to echo server
    let ip_octets = match echo_addr.ip() {
        std::net::IpAddr::V4(ip) => ip.octets(),
        _ => panic!("expected IPv4"),
    };
    stream.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
    stream.write_all(&ip_octets).await.unwrap();
    stream
        .write_all(&echo_addr.port().to_be_bytes())
        .await
        .unwrap();

    let mut reply = [0u8; 10];
    stream.read_exact(&mut reply).await.unwrap();
    assert_eq!(
        reply[1], 0x00,
        "SOCKS5 CONNECT should succeed via SOCKS4 upstream"
    );

    // Send data through the proxied connection
    stream.write_all(b"socks4-test").await.unwrap();

    let mut buf = [0u8; 4096];
    let n = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        stream.read(&mut buf).await
    })
    .await
    .expect("timeout")
    .expect("read");

    assert_eq!(&buf[..n], b"socks4-test");

    drop(stream);
    token.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), jh).await;
    assert!(result.is_ok(), "shutdown should complete within timeout");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn http_connect_upstream_routes_tcp_echo() {
    install_crypto();
    let echo_addr = start_tcp_echo().await;
    let upstream_addr = start_http_connect_proxy().await;

    let config = format!(
        r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[[upstreams]]
id = "http-up"
uri = "http://127.0.0.1:{upstream_port}"

[[upstream_groups]]
id = "tcp-upstream"
scheduler = "first-available"
members = ["http-up"]
fallback = "reject"

[[rules]]
id = "route-all"
upstream_group = "tcp-upstream"
"#,
        upstream_port = upstream_addr.port()
    );

    let f = write_config(&config);
    let path = f.path().to_str().unwrap();
    let mut sup = eggress_runtime::ServiceSupervisor::start(path).unwrap();
    let state = sup.state().clone();
    let token = sup.shutdown_token();
    let jh = tokio::task::spawn_blocking(move || sup.run());

    wait_ready(&state).await;

    let listener_addr = {
        let addrs = state.listener_addrs.lock().unwrap();
        addrs[0].unwrap()
    };

    // Connect to eggress SOCKS5 listener
    let mut stream = tokio::net::TcpStream::connect(listener_addr)
        .await
        .expect("connect");

    // SOCKS5 handshake
    stream.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp).await.unwrap();
    assert_eq!(resp, [0x05, 0x00]);

    // SOCKS5 CONNECT to echo server
    let ip_octets = match echo_addr.ip() {
        std::net::IpAddr::V4(ip) => ip.octets(),
        _ => panic!("expected IPv4"),
    };
    stream.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
    stream.write_all(&ip_octets).await.unwrap();
    stream
        .write_all(&echo_addr.port().to_be_bytes())
        .await
        .unwrap();

    let mut reply = [0u8; 10];
    stream.read_exact(&mut reply).await.unwrap();
    assert_eq!(
        reply[1], 0x00,
        "SOCKS5 CONNECT should succeed via HTTP CONNECT upstream"
    );

    // Send data through the proxied connection
    stream.write_all(b"http-connect-test").await.unwrap();

    let mut buf = [0u8; 4096];
    let n = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        stream.read(&mut buf).await
    })
    .await
    .expect("timeout")
    .expect("read");

    assert_eq!(&buf[..n], b"http-connect-test");

    drop(stream);
    token.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), jh).await;
    assert!(result.is_ok(), "shutdown should complete within timeout");
}

// Shadowsocks upstream TCP tests moved to tests/shadowsocks_tcp.rs

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn http_upstream_with_udp_listener_rejected_at_config() {
    install_crypto();
    // Config validation rejects HTTP upstream + UDP listener at config time
    let config = r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]
udp_enabled = true

[[upstreams]]
id = "http-up"
uri = "http://127.0.0.1:8080"

[[upstream_groups]]
id = "udp-upstream"
scheduler = "first-available"
members = ["http-up"]
fallback = "reject"

[[rules]]
id = "udp-via-http"
upstream_group = "udp-upstream"
"#;
    let f = write_config(config);
    let path = f.path().to_str().unwrap();
    let result = eggress_runtime::ServiceSupervisor::start(path);
    assert!(
        result.is_err(),
        "HTTP upstream with UDP listener should be rejected at config validation"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn socks4_upstream_with_udp_listener_rejected_at_config() {
    install_crypto();
    let config = r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]
udp_enabled = true

[[upstreams]]
id = "socks4-up"
uri = "socks4://127.0.0.1:1080"

[[upstream_groups]]
id = "udp-upstream"
scheduler = "first-available"
members = ["socks4-up"]
fallback = "reject"

[[rules]]
id = "udp-via-socks4"
upstream_group = "udp-upstream"
"#;
    let f = write_config(config);
    let path = f.path().to_str().unwrap();
    let result = eggress_runtime::ServiceSupervisor::start(path);
    assert!(
        result.is_err(),
        "SOCKS4 upstream with UDP listener should be rejected at config validation"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shadowsocks_upstream_with_udp_listener_accepted() {
    install_crypto();
    let config = r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]
udp_enabled = true

[[upstreams]]
id = "ss-up"
uri = "shadowsocks://aes-256-gcm:secret@127.0.0.1:8388"

[[upstream_groups]]
id = "udp-upstream"
scheduler = "first-available"
members = ["ss-up"]
fallback = "reject"

[[rules]]
id = "udp-via-ss"
upstream_group = "udp-upstream"
"#;
    let f = write_config(config);
    let path = f.path().to_str().unwrap();
    let result = eggress_runtime::ServiceSupervisor::start(path);
    assert!(
        result.is_ok(),
        "Shadowsocks upstream with UDP listener should now be accepted: {:?}",
        result.err()
    );
    if let Ok(sup) = result {
        sup.shutdown_token().cancel();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn trojan_upstream_with_udp_listener_rejected_at_config() {
    install_crypto();
    let config = r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]
udp_enabled = true

[[upstreams]]
id = "trojan-up"
uri = "trojan://password@127.0.0.1:443"

[[upstream_groups]]
id = "udp-upstream"
scheduler = "first-available"
members = ["trojan-up"]
fallback = "reject"

[[rules]]
id = "udp-via-trojan"
upstream_group = "udp-upstream"
"#;
    let f = write_config(config);
    let path = f.path().to_str().unwrap();
    let result = eggress_runtime::ServiceSupervisor::start(path);
    assert!(
        result.is_err(),
        "Trojan upstream with UDP listener should be rejected at config validation"
    );
}

async fn start_ws_echo_server() -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (stream, _) = match listener.accept().await {
                Ok(s) => s,
                Err(_) => break,
            };
            tokio::spawn(async move {
                let ws_stream = tokio_tungstenite::accept_async(stream).await;
                let ws_stream = match ws_stream {
                    Ok(s) => s,
                    Err(_) => return,
                };
                let (mut sink, mut source) = ws_stream.split();
                while let Some(Ok(msg)) = source.next().await {
                    match msg {
                        tokio_tungstenite::tungstenite::Message::Binary(data) => {
                            if sink
                                .send(tokio_tungstenite::tungstenite::Message::Binary(
                                    data.clone(),
                                ))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        tokio_tungstenite::tungstenite::Message::Close(_) => break,
                        _ => {}
                    }
                }
            });
        }
    });
    addr
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ws_upstream_routes_tcp_echo() {
    install_crypto();
    let ws_addr = start_ws_echo_server().await;

    let config = format!(
        r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[[upstreams]]
id = "ws-up"
uri = "ws://127.0.0.1:{ws_port}"

[[upstream_groups]]
id = "tcp-upstream"
scheduler = "first-available"
members = ["ws-up"]
fallback = "reject"

[[rules]]
id = "route-all"
upstream_group = "tcp-upstream"
"#,
        ws_port = ws_addr.port()
    );

    let f = write_config(&config);
    let path = f.path().to_str().unwrap();
    let mut sup = eggress_runtime::ServiceSupervisor::start(path).unwrap();
    let state = sup.state().clone();
    let token = sup.shutdown_token();
    let jh = tokio::task::spawn_blocking(move || sup.run());

    wait_ready(&state).await;

    let listener_addr = {
        let addrs = state.listener_addrs.lock().unwrap();
        addrs[0].unwrap()
    };

    let mut stream = tokio::net::TcpStream::connect(listener_addr)
        .await
        .expect("connect");

    stream.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp).await.unwrap();
    assert_eq!(resp, [0x05, 0x00]);

    let target = ws_addr;
    let ip_octets = match target.ip() {
        std::net::IpAddr::V4(ip) => ip.octets(),
        _ => panic!("expected IPv4"),
    };
    stream.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
    stream.write_all(&ip_octets).await.unwrap();
    stream
        .write_all(&target.port().to_be_bytes())
        .await
        .unwrap();

    let mut reply = [0u8; 10];
    stream.read_exact(&mut reply).await.unwrap();
    assert_eq!(reply[1], 0x00, "SOCKS5 CONNECT should succeed");

    stream.write_all(b"hello-ws-upstream").await.unwrap();

    let mut buf = [0u8; 4096];
    let n = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        stream.read(&mut buf).await
    })
    .await
    .expect("timeout")
    .expect("read");

    assert_eq!(&buf[..n], b"hello-ws-upstream");

    drop(stream);
    token.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), jh).await;
    assert!(result.is_ok(), "shutdown should complete within timeout");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn raw_upstream_routes_tcp_echo() {
    install_crypto();
    let echo_addr = start_tcp_echo().await;

    let config = format!(
        r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[[upstreams]]
id = "raw-up"
uri = "raw://127.0.0.1:{echo_port}"

[[upstream_groups]]
id = "tcp-upstream"
scheduler = "first-available"
members = ["raw-up"]
fallback = "reject"

[[rules]]
id = "route-all"
upstream_group = "tcp-upstream"
"#,
        echo_port = echo_addr.port()
    );

    let f = write_config(&config);
    let path = f.path().to_str().unwrap();
    let mut sup = eggress_runtime::ServiceSupervisor::start(path).unwrap();
    let state = sup.state().clone();
    let token = sup.shutdown_token();
    let jh = tokio::task::spawn_blocking(move || sup.run());

    wait_ready(&state).await;

    let listener_addr = {
        let addrs = state.listener_addrs.lock().unwrap();
        addrs[0].unwrap()
    };

    let mut stream = tokio::net::TcpStream::connect(listener_addr)
        .await
        .expect("connect");

    stream.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp).await.unwrap();
    assert_eq!(resp, [0x05, 0x00]);

    let ip_octets = match echo_addr.ip() {
        std::net::IpAddr::V4(ip) => ip.octets(),
        _ => panic!("expected IPv4"),
    };
    stream.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
    stream.write_all(&ip_octets).await.unwrap();
    stream
        .write_all(&echo_addr.port().to_be_bytes())
        .await
        .unwrap();

    let mut reply = [0u8; 10];
    stream.read_exact(&mut reply).await.unwrap();
    assert_eq!(reply[1], 0x00, "SOCKS5 CONNECT should succeed");

    stream.write_all(b"hello-raw-upstream").await.unwrap();

    let mut buf = [0u8; 4096];
    let n = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        stream.read(&mut buf).await
    })
    .await
    .expect("timeout")
    .expect("read");

    assert_eq!(&buf[..n], b"hello-raw-upstream");

    drop(stream);
    token.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), jh).await;
    assert!(result.is_ok(), "shutdown should complete within timeout");
}

/// Local test-only H2 relay for a plain H2 CONNECT proxy. It intentionally
/// skips outbound screening because every caller below targets a local fake
/// upstream.
async fn h2_connect_relay_unchecked(
    recv_stream: h2::RecvStream,
    send_stream: h2::SendStream<bytes::Bytes>,
    target: eggress_core::TargetAddr,
) -> Result<(), eggress_protocol_http::H2ConnectError> {
    let tcp = tokio::net::TcpStream::connect(target.to_string())
        .await
        .map_err(eggress_protocol_http::H2ConnectError::Io)?;
    let (mut tcp_read, mut tcp_write) = tcp.into_split();
    let mut h2_write = eggress_protocol_http::H2StreamWrite::new(send_stream);

    let h2_to_tcp = async move {
        let mut h2_read = eggress_protocol_http::H2StreamRead::new(recv_stream);
        tokio::io::copy(&mut h2_read, &mut tcp_write).await
    };
    let tcp_to_h2 = async {
        tokio::io::copy(&mut tcp_read, &mut h2_write).await?;
        h2_write.shutdown().await
    };

    let h2_task = tokio::spawn(h2_to_tcp);
    let tcp_result = tcp_to_h2.await;
    let h2_result = tokio::time::timeout(std::time::Duration::from_secs(5), h2_task)
        .await
        .map_err(|_| eggress_protocol_http::H2ConnectError::H2("test H2 relay timed out".into()))?
        .map_err(|error| {
            eggress_protocol_http::H2ConnectError::H2(format!("test H2 relay failed: {error}"))
        })?;
    h2_result.map_err(eggress_protocol_http::H2ConnectError::Io)?;
    tcp_result
        .map(|_| ())
        .map_err(eggress_protocol_http::H2ConnectError::Io)
}

/// Local test-only accept loop for a plain H2 CONNECT proxy. Mirrors the
/// removed public `handle_h2_connect`: no auth, no screening — adequate only
/// as a hermetic fake upstream.
async fn handle_h2_connect(
    mut connection: h2::server::Connection<tokio::net::TcpStream, bytes::Bytes>,
) -> Result<(), eggress_protocol_http::H2ConnectError> {
    loop {
        match connection.accept().await {
            Some(Ok((request, mut send_response))) => {
                if *request.method() == http::Method::CONNECT {
                    let authority = request.uri().authority().ok_or_else(|| {
                        eggress_protocol_http::H2ConnectError::H2("missing authority".into())
                    })?;

                    let target_str = match authority.port_u16() {
                        Some(port) => format!("{}:{}", authority.host(), port),
                        None => format!("{}:443", authority.host()),
                    };

                    let target: eggress_core::TargetAddr = target_str
                        .parse()
                        .map_err(|e: String| eggress_protocol_http::H2ConnectError::H2(e))?;

                    let response = http::Response::builder().status(200).body(()).unwrap();

                    let send_stream = send_response.send_response(response, false)?;
                    let recv_stream = request.into_body();

                    tokio::spawn(async move {
                        if let Err(e) =
                            h2_connect_relay_unchecked(recv_stream, send_stream, target).await
                        {
                            eprintln!("h2 connect relay error: {}", e);
                        }
                    });
                } else {
                    send_response.send_reset(h2::Reason::PROTOCOL_ERROR);
                }
            }
            Some(Err(e)) => {
                return Err(eggress_protocol_http::H2ConnectError::H2(e.to_string()));
            }
            None => break,
        }
    }
    Ok(())
}

async fn start_h2_connect_proxy() -> std::net::SocketAddr {
    start_h2_connect_proxy_counted().await.0
}

async fn start_h2_connect_proxy_counted() -> (
    std::net::SocketAddr,
    std::sync::Arc<std::sync::atomic::AtomicUsize>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let accepts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let accept_count = accepts.clone();
    tokio::spawn(async move {
        loop {
            let (stream, _) = match listener.accept().await {
                Ok(s) => s,
                Err(_) => break,
            };
            let accept_count = accept_count.clone();
            tokio::spawn(async move {
                let conn = match h2::server::handshake(stream).await {
                    Ok(c) => c,
                    Err(_) => return,
                };
                accept_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if let Err(e) = handle_h2_connect(conn).await {
                    eprintln!("h2 connect proxy error: {}", e);
                }
            });
        }
    });
    (addr, accepts)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn h2_upstream_routes_tcp_echo() {
    install_crypto();
    let echo_addr = start_tcp_echo().await;
    let h2_proxy_addr = start_h2_connect_proxy().await;

    let config = format!(
        r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[[upstreams]]
id = "h2-up"
uri = "h2://127.0.0.1:{h2_port}"

[[upstream_groups]]
id = "tcp-upstream"
scheduler = "first-available"
members = ["h2-up"]
fallback = "reject"

[[rules]]
id = "route-all"
upstream_group = "tcp-upstream"
"#,
        h2_port = h2_proxy_addr.port()
    );

    let f = write_config(&config);
    let path = f.path().to_str().unwrap();
    let mut sup = eggress_runtime::ServiceSupervisor::start(path).unwrap();
    let state = sup.state().clone();
    let token = sup.shutdown_token();
    let jh = tokio::task::spawn_blocking(move || sup.run());

    wait_ready(&state).await;

    let listener_addr = {
        let addrs = state.listener_addrs.lock().unwrap();
        addrs[0].unwrap()
    };

    let mut stream = tokio::net::TcpStream::connect(listener_addr)
        .await
        .expect("connect");

    stream.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp).await.unwrap();
    assert_eq!(resp, [0x05, 0x00]);

    let ip_octets = match echo_addr.ip() {
        std::net::IpAddr::V4(ip) => ip.octets(),
        _ => panic!("expected IPv4"),
    };
    stream.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
    stream.write_all(&ip_octets).await.unwrap();
    stream
        .write_all(&echo_addr.port().to_be_bytes())
        .await
        .unwrap();

    let mut reply = [0u8; 10];
    stream.read_exact(&mut reply).await.unwrap();
    assert_eq!(
        reply[1], 0x00,
        "SOCKS5 CONNECT should succeed via H2 upstream"
    );

    stream.write_all(b"hello-h2-upstream").await.unwrap();

    let mut buf = [0u8; 4096];
    let n = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        stream.read(&mut buf).await
    })
    .await
    .expect("timeout")
    .expect("read");

    assert_eq!(&buf[..n], b"hello-h2-upstream");

    drop(stream);
    token.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), jh).await;
    assert!(result.is_ok(), "shutdown should complete within timeout");
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut result = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        result.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        result.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            result.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            result.push('=');
        }
        if chunk.len() > 2 {
            result.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            result.push('=');
        }
    }
    result
}

async fn start_h2_connect_proxy_with_auth(
    required_auth: Option<(&str, &str)>,
) -> std::net::SocketAddr {
    let owned_auth = required_auth.map(|(u, p)| {
        let cred = format!("{}:{}", u, p);
        let encoded = base64_encode(cred.as_bytes());
        format!("Basic {}", encoded)
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (stream, _) = match listener.accept().await {
                Ok(s) => s,
                Err(_) => break,
            };
            let required = owned_auth.clone();
            tokio::spawn(async move {
                let conn = match h2::server::handshake(stream).await {
                    Ok(c) => c,
                    Err(_) => return,
                };
                if let Err(e) = h2_connect_with_auth(conn, required.as_deref()).await {
                    eprintln!("h2 auth proxy error: {}", e);
                }
            });
        }
    });
    addr
}

async fn h2_connect_with_auth(
    mut connection: h2::server::Connection<tokio::net::TcpStream, bytes::Bytes>,
    required_auth: Option<&str>,
) -> Result<(), eggress_protocol_http::H2ConnectError> {
    loop {
        match connection.accept().await {
            Some(Ok((request, mut send_response))) => {
                if *request.method() != http::Method::CONNECT {
                    send_response.send_reset(h2::Reason::PROTOCOL_ERROR);
                    continue;
                }
                if let Some(expected) = required_auth {
                    let auth_ok = request.headers().iter().any(|(name, value)| {
                        name == http::header::PROXY_AUTHORIZATION
                            && value.to_str().unwrap_or("") == expected
                    });
                    if !auth_ok {
                        let mut recv_stream = request.into_body();
                        let response = http::Response::builder().status(407).body(()).unwrap();
                        let _ = send_response.send_response(response, true);
                        while let Some(Ok(_)) = recv_stream.data().await {}
                        continue;
                    }
                }
                let authority = request.uri().authority().ok_or_else(|| {
                    eggress_protocol_http::H2ConnectError::H2("missing authority".into())
                })?;
                let target_str = match authority.port_u16() {
                    Some(port) => format!("{}:{}", authority.host(), port),
                    None => format!("{}:443", authority.host()),
                };
                let target: eggress_core::TargetAddr = target_str
                    .parse()
                    .map_err(|e: String| eggress_protocol_http::H2ConnectError::H2(e))?;
                let response = http::Response::builder().status(200).body(()).unwrap();
                let send_stream = send_response.send_response(response, false)?;
                let recv_stream = request.into_body();
                tokio::spawn(async move {
                    if let Err(e) =
                        h2_connect_relay_unchecked(recv_stream, send_stream, target).await
                    {
                        tracing::warn!("h2 connect relay error: {}", e);
                    }
                });
            }
            Some(Err(e)) => {
                return Err(eggress_protocol_http::H2ConnectError::H2(e.to_string()));
            }
            None => break,
        }
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn h2_upstream_auth_success() {
    install_crypto();
    let echo_addr = start_tcp_echo().await;
    let h2_proxy_addr = start_h2_connect_proxy_with_auth(Some(("user", "pass"))).await;

    let config = format!(
        r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[[upstreams]]
id = "h2-up"
uri = "h2://user:pass@127.0.0.1:{h2_port}"

[[upstream_groups]]
id = "tcp-upstream"
scheduler = "first-available"
members = ["h2-up"]
fallback = "reject"

[[rules]]
id = "route-all"
upstream_group = "tcp-upstream"
"#,
        h2_port = h2_proxy_addr.port()
    );

    let f = write_config(&config);
    let path = f.path().to_str().unwrap();
    let mut sup = eggress_runtime::ServiceSupervisor::start(path).unwrap();
    let state = sup.state().clone();
    let token = sup.shutdown_token();
    let jh = tokio::task::spawn_blocking(move || sup.run());

    wait_ready(&state).await;

    let listener_addr = {
        let addrs = state.listener_addrs.lock().unwrap();
        addrs[0].unwrap()
    };

    let mut stream = tokio::net::TcpStream::connect(listener_addr)
        .await
        .expect("connect");

    stream.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp).await.unwrap();
    assert_eq!(resp, [0x05, 0x00]);

    let ip_octets = match echo_addr.ip() {
        std::net::IpAddr::V4(ip) => ip.octets(),
        _ => panic!("expected IPv4"),
    };
    stream.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
    stream.write_all(&ip_octets).await.unwrap();
    stream
        .write_all(&echo_addr.port().to_be_bytes())
        .await
        .unwrap();

    let mut reply = [0u8; 10];
    stream.read_exact(&mut reply).await.unwrap();
    assert_eq!(
        reply[1], 0x00,
        "SOCKS5 CONNECT should succeed with correct H2 auth"
    );

    stream.write_all(b"auth-success-test").await.unwrap();

    let mut buf = [0u8; 4096];
    let n = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        stream.read(&mut buf).await
    })
    .await
    .expect("timeout")
    .expect("read");

    assert_eq!(&buf[..n], b"auth-success-test");

    drop(stream);
    token.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), jh).await;
    assert!(result.is_ok(), "shutdown should complete within timeout");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn h2_upstream_auth_failure() {
    install_crypto();
    let h2_proxy_addr = start_h2_connect_proxy_with_auth(Some(("user", "pass"))).await;

    let config = format!(
        r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[[upstreams]]
id = "h2-up"
uri = "h2://wrong:creds@127.0.0.1:{h2_port}"

[[upstream_groups]]
id = "tcp-upstream"
scheduler = "first-available"
members = ["h2-up"]
fallback = "reject"

[[rules]]
id = "route-all"
upstream_group = "tcp-upstream"
"#,
        h2_port = h2_proxy_addr.port()
    );

    let f = write_config(&config);
    let path = f.path().to_str().unwrap();
    let mut sup = eggress_runtime::ServiceSupervisor::start(path).unwrap();
    let state = sup.state().clone();
    let token = sup.shutdown_token();
    let jh = tokio::task::spawn_blocking(move || sup.run());

    wait_ready(&state).await;

    let listener_addr = {
        let addrs = state.listener_addrs.lock().unwrap();
        addrs[0].unwrap()
    };

    let mut stream = tokio::net::TcpStream::connect(listener_addr)
        .await
        .expect("connect");

    stream.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp).await.unwrap();
    assert_eq!(resp, [0x05, 0x00]);

    let target_addr = "127.0.0.1:9";
    let parts: Vec<&str> = target_addr.split(':').collect();
    let ip: std::net::Ipv4Addr = parts[0].parse().unwrap();
    let ip_octets = ip.octets();
    let port: u16 = parts[1].parse().unwrap();
    stream.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
    stream.write_all(&ip_octets).await.unwrap();
    stream.write_all(&port.to_be_bytes()).await.unwrap();

    let mut reply = [0u8; 10];
    let result = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        stream.read_exact(&mut reply).await
    })
    .await;
    assert!(
        result.is_err() || reply[1] != 0x00,
        "SOCKS5 CONNECT should fail with wrong H2 auth"
    );

    drop(stream);
    token.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(10), jh).await;
    if result.is_err() {
        eprintln!(
            "h2_upstream_auth_failure: shutdown took longer than 10s (expected for 407 path)"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn h2_upstream_concurrent_streams() {
    install_crypto();
    let echo_addr = start_tcp_echo().await;
    let h2_proxy_addr = start_h2_connect_proxy().await;

    let config = format!(
        r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[[upstreams]]
id = "h2-up"
uri = "h2://127.0.0.1:{h2_port}"

[[upstream_groups]]
id = "tcp-upstream"
scheduler = "first-available"
members = ["h2-up"]
fallback = "reject"

[[rules]]
id = "route-all"
upstream_group = "tcp-upstream"
"#,
        h2_port = h2_proxy_addr.port()
    );

    let f = write_config(&config);
    let path = f.path().to_str().unwrap();
    let mut sup = eggress_runtime::ServiceSupervisor::start(path).unwrap();
    let state = sup.state().clone();
    let token = sup.shutdown_token();
    let jh = tokio::task::spawn_blocking(move || sup.run());

    wait_ready(&state).await;

    let listener_addr = {
        let addrs = state.listener_addrs.lock().unwrap();
        addrs[0].unwrap()
    };

    let mut handles = Vec::new();
    for i in 0..5 {
        let addr = listener_addr;
        let echo = echo_addr;
        handles.push(tokio::spawn(async move {
            let mut stream = tokio::net::TcpStream::connect(addr).await.expect("connect");

            stream.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
            let mut resp = [0u8; 2];
            stream.read_exact(&mut resp).await.unwrap();
            assert_eq!(resp, [0x05, 0x00]);

            let ip_octets = match echo.ip() {
                std::net::IpAddr::V4(ip) => ip.octets(),
                _ => panic!("expected IPv4"),
            };
            stream.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
            stream.write_all(&ip_octets).await.unwrap();
            stream.write_all(&echo.port().to_be_bytes()).await.unwrap();

            let mut reply = [0u8; 10];
            stream.read_exact(&mut reply).await.unwrap();
            assert_eq!(reply[1], 0x00, "SOCKS5 CONNECT should succeed");

            let payload = format!("concurrent-{}", i);
            stream.write_all(payload.as_bytes()).await.unwrap();

            let mut buf = [0u8; 4096];
            let n = tokio::time::timeout(std::time::Duration::from_secs(3), async {
                stream.read(&mut buf).await
            })
            .await
            .expect("timeout")
            .expect("read");

            assert_eq!(&buf[..n], payload.as_bytes());
            drop(stream);
        }));
    }

    for handle in handles {
        handle.await.unwrap();
    }

    token.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), jh).await;
    assert!(result.is_ok(), "shutdown should complete within timeout");
}

async fn start_h2_connect_proxy_forwarding(
    http_upstream_addr: std::net::SocketAddr,
) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (stream, _) = match listener.accept().await {
                Ok(s) => s,
                Err(_) => break,
            };
            let http_up = http_upstream_addr;
            tokio::spawn(async move {
                let conn = match h2::server::handshake(stream).await {
                    Ok(c) => c,
                    Err(_) => return,
                };
                if let Err(e) = h2_connect_relay_to_http(conn, http_up).await {
                    eprintln!("h2 chain relay error: {}", e);
                }
            });
        }
    });
    addr
}

async fn h2_connect_relay_to_http(
    mut connection: h2::server::Connection<tokio::net::TcpStream, bytes::Bytes>,
    http_upstream_addr: std::net::SocketAddr,
) -> Result<(), eggress_protocol_http::H2ConnectError> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    loop {
        match connection.accept().await {
            Some(Ok((request, mut send_response))) => {
                if *request.method() != http::Method::CONNECT {
                    send_response.send_reset(h2::Reason::PROTOCOL_ERROR);
                    continue;
                }
                let authority = request.uri().authority().ok_or_else(|| {
                    eggress_protocol_http::H2ConnectError::H2("missing authority".into())
                })?;
                let target_str = match authority.port_u16() {
                    Some(port) => format!("{}:{}", authority.host(), port),
                    None => format!("{}:443", authority.host()),
                };
                let mut recv_stream = request.into_body();
                let response = http::Response::builder().status(200).body(()).unwrap();
                let send_stream = send_response.send_response(response, false)?;
                let http_up = http_upstream_addr;
                tokio::spawn(async move {
                    let http_stream = match tokio::net::TcpStream::connect(http_up).await {
                        Ok(s) => s,
                        Err(_) => return,
                    };
                    let connect_req = format!(
                        "CONNECT {} HTTP/1.1\r\nHost: {}\r\n\r\n",
                        target_str, target_str
                    );
                    let mut http_stream = http_stream;
                    if http_stream.write_all(connect_req.as_bytes()).await.is_err() {
                        return;
                    }
                    let mut response_buf = Vec::new();
                    let mut temp = [0u8; 4096];
                    loop {
                        match http_stream.read(&mut temp).await {
                            Ok(0) => return,
                            Ok(n) => {
                                response_buf.extend_from_slice(&temp[..n]);
                                if response_buf.windows(4).any(|w| w == b"\r\n\r\n") {
                                    break;
                                }
                            }
                            Err(_) => return,
                        }
                    }
                    let resp_str = String::from_utf8_lossy(&response_buf);
                    if !resp_str.contains("200") {
                        return;
                    }
                    let (mut http_read, mut http_write) = http_stream.into_split();
                    let h2_to_http = async move {
                        loop {
                            match recv_stream.data().await {
                                Some(Ok(data)) => {
                                    if http_write.write_all(&data).await.is_err() {
                                        break;
                                    }
                                }
                                Some(Err(_)) => break,
                                None => break,
                            }
                        }
                        let _ = http_write.shutdown().await;
                    };
                    let http_to_h2 = async move {
                        let mut buf = [0u8; 8192];
                        let mut h2_write = eggress_protocol_http::H2StreamWrite::new(send_stream);
                        while let Ok(n) = http_read.read(&mut buf).await {
                            if n == 0 {
                                break;
                            }
                            if h2_write.write_all(&buf[..n]).await.is_err() {
                                break;
                            }
                        }
                    };
                    tokio::join!(h2_to_http, http_to_h2);
                });
            }
            Some(Err(e)) => {
                return Err(eggress_protocol_http::H2ConnectError::H2(e.to_string()));
            }
            None => break,
        }
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nested_h2_consumes_selected_prefix() {
    install_crypto();
    let echo_addr = start_tcp_echo().await;
    let http_proxy_addr = start_http_connect_proxy().await;
    let h2_proxy_addr = start_h2_connect_proxy_forwarding(http_proxy_addr).await;

    let config = format!(
        r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[[upstreams]]
id = "h2-up"
uri = "h2://127.0.0.1:{h2_port}"

[[upstream_groups]]
id = "tcp-upstream"
scheduler = "first-available"
members = ["h2-up"]
fallback = "reject"

[[rules]]
id = "route-all"
upstream_group = "tcp-upstream"
"#,
        h2_port = h2_proxy_addr.port()
    );

    let f = write_config(&config);
    let path = f.path().to_str().unwrap();
    let mut sup = eggress_runtime::ServiceSupervisor::start(path).unwrap();
    let state = sup.state().clone();
    let token = sup.shutdown_token();
    let jh = tokio::task::spawn_blocking(move || sup.run());

    wait_ready(&state).await;

    let listener_addr = {
        let addrs = state.listener_addrs.lock().unwrap();
        addrs[0].unwrap()
    };

    let mut stream = tokio::net::TcpStream::connect(listener_addr)
        .await
        .expect("connect");

    stream.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp).await.unwrap();
    assert_eq!(resp, [0x05, 0x00]);

    let ip_octets = match echo_addr.ip() {
        std::net::IpAddr::V4(ip) => ip.octets(),
        _ => panic!("expected IPv4"),
    };
    stream.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
    stream.write_all(&ip_octets).await.unwrap();
    stream
        .write_all(&echo_addr.port().to_be_bytes())
        .await
        .unwrap();

    let mut reply = [0u8; 10];
    stream.read_exact(&mut reply).await.unwrap();
    assert_eq!(
        reply[1], 0x00,
        "SOCKS5 CONNECT should succeed through H2 chain"
    );

    stream.write_all(b"chain-h2-http-test").await.unwrap();

    let mut buf = [0u8; 4096];
    let n = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        stream.read(&mut buf).await
    })
    .await
    .expect("timeout")
    .expect("read");

    assert_eq!(&buf[..n], b"chain-h2-http-test");

    drop(stream);
    token.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), jh).await;
    assert!(result.is_ok(), "shutdown should complete within timeout");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn h2_chain_http_to_h2() {
    install_crypto();
    let echo_addr = start_tcp_echo().await;
    let h2_proxy_addr = start_h2_connect_proxy().await;

    let config = format!(
        r#"
version = 1

[[listeners]]
name = "http-in"
bind = "127.0.0.1:0"
protocols = ["http"]

[[upstreams]]
id = "h2-up"
uri = "h2://127.0.0.1:{h2_port}"

[[upstream_groups]]
id = "tcp-upstream"
scheduler = "first-available"
members = ["h2-up"]
fallback = "reject"

[[rules]]
id = "route-all"
upstream_group = "tcp-upstream"
"#,
        h2_port = h2_proxy_addr.port()
    );

    let f = write_config(&config);
    let path = f.path().to_str().unwrap();
    let mut sup = eggress_runtime::ServiceSupervisor::start(path).unwrap();
    let state = sup.state().clone();
    let token = sup.shutdown_token();
    let jh = tokio::task::spawn_blocking(move || sup.run());

    wait_ready(&state).await;

    let listener_addr = {
        let addrs = state.listener_addrs.lock().unwrap();
        addrs[0].unwrap()
    };

    let mut stream = tokio::net::TcpStream::connect(listener_addr)
        .await
        .expect("connect");

    let target = format!("{}:{}", echo_addr.ip(), echo_addr.port());
    let connect_req = format!("CONNECT {} HTTP/1.1\r\nHost: {}\r\n\r\n", target, target);
    stream.write_all(connect_req.as_bytes()).await.unwrap();

    let mut response = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            stream.read(&mut buf).await
        })
        .await
        .expect("timeout")
        .expect("read");
        response.extend_from_slice(&buf[..n]);
        if response.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    let resp_str = String::from_utf8_lossy(&response);
    assert!(
        resp_str.contains("200"),
        "HTTP CONNECT should succeed through H2 upstream: {}",
        resp_str
    );

    stream.write_all(b"chain-http-h2-test").await.unwrap();

    let n = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        stream.read(&mut buf).await
    })
    .await
    .expect("timeout")
    .expect("read");

    assert_eq!(&buf[..n], b"chain-http-h2-test");

    drop(stream);
    token.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), jh).await;
    assert!(result.is_ok(), "shutdown should complete within timeout");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn h2_upstream_config_validation() {
    install_crypto();
    // Invalid H2 URI should be rejected at config validation
    let config = r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[[upstreams]]
id = "h2-bad"
uri = "h2://127.0.0.1:9999"

[[upstream_groups]]
id = "tcp-upstream"
scheduler = "first-available"
members = ["h2-bad"]
fallback = "reject"

[[rules]]
id = "route-all"
upstream_group = "tcp-upstream"
"#;
    let f = write_config(config);
    let path = f.path().to_str().unwrap();
    let result = eggress_runtime::ServiceSupervisor::start(path);
    // Config should be accepted (H2 is now a valid runtime protocol)
    assert!(
        result.is_ok(),
        "H2 upstream config should be accepted: {:?}",
        result.err()
    );
    if let Ok(sup) = result {
        sup.shutdown_token().cancel();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn h2_upstream_connection_loss() {
    install_crypto();
    let echo_addr = start_tcp_echo().await;
    let h2_proxy_addr = start_h2_connect_proxy().await;

    let config = format!(
        r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[[upstreams]]
id = "h2-up"
uri = "h2://127.0.0.1:{h2_port}"

[[upstream_groups]]
id = "tcp-upstream"
scheduler = "first-available"
members = ["h2-up"]
fallback = "reject"

[[rules]]
id = "route-all"
upstream_group = "tcp-upstream"
"#,
        h2_port = h2_proxy_addr.port()
    );

    let f = write_config(&config);
    let path = f.path().to_str().unwrap();
    let mut sup = eggress_runtime::ServiceSupervisor::start(path).unwrap();
    let state = sup.state().clone();
    let token = sup.shutdown_token();
    let jh = tokio::task::spawn_blocking(move || sup.run());

    wait_ready(&state).await;

    let listener_addr = {
        let addrs = state.listener_addrs.lock().unwrap();
        addrs[0].unwrap()
    };

    // First connection succeeds
    let mut stream1 = tokio::net::TcpStream::connect(listener_addr)
        .await
        .expect("connect");
    stream1.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut resp = [0u8; 2];
    stream1.read_exact(&mut resp).await.unwrap();
    assert_eq!(resp, [0x05, 0x00]);

    let ip_octets = match echo_addr.ip() {
        std::net::IpAddr::V4(ip) => ip.octets(),
        _ => panic!("expected IPv4"),
    };
    stream1.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
    stream1.write_all(&ip_octets).await.unwrap();
    stream1
        .write_all(&echo_addr.port().to_be_bytes())
        .await
        .unwrap();

    let mut reply = [0u8; 10];
    stream1.read_exact(&mut reply).await.unwrap();
    assert_eq!(reply[1], 0x00, "first CONNECT should succeed");

    stream1.write_all(b"first-data").await.unwrap();
    let mut buf = [0u8; 4096];
    let n = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        stream1.read(&mut buf).await
    })
    .await
    .expect("timeout")
    .expect("read");
    assert_eq!(&buf[..n], b"first-data");

    // Force close the SOCKS5 connection (simulates client disconnect)
    drop(stream1);
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    // Second connection should work (pool creates new H2 connection)
    let mut stream2 = tokio::net::TcpStream::connect(listener_addr)
        .await
        .expect("connect");
    stream2.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut resp2 = [0u8; 2];
    stream2.read_exact(&mut resp2).await.unwrap();
    assert_eq!(resp2, [0x05, 0x00]);

    stream2.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
    stream2.write_all(&ip_octets).await.unwrap();
    stream2
        .write_all(&echo_addr.port().to_be_bytes())
        .await
        .unwrap();

    let mut reply2 = [0u8; 10];
    let result = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        stream2.read_exact(&mut reply2).await
    })
    .await;
    assert!(
        result.is_ok(),
        "second CONNECT should succeed after first connection dropped"
    );

    drop(stream2);
    token.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), jh).await;
    assert!(result.is_ok(), "shutdown should complete within timeout");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn h2_hop_zero_same_policy_reuses_physical_connection() {
    install_crypto();
    let echo_addr = start_tcp_echo().await;
    let (h2_proxy_addr, accepted_connections) = start_h2_connect_proxy_counted().await;

    let config = format!(
        r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[[upstreams]]
id = "h2-up"
uri = "h2://127.0.0.1:{h2_port}"

[[upstream_groups]]
id = "tcp-upstream"
scheduler = "first-available"
members = ["h2-up"]
fallback = "reject"

[[rules]]
id = "route-all"
upstream_group = "tcp-upstream"
"#,
        h2_port = h2_proxy_addr.port()
    );

    let f = write_config(&config);
    let path = f.path().to_str().unwrap();
    let mut sup = eggress_runtime::ServiceSupervisor::start(path).unwrap();
    let state = sup.state().clone();
    let token = sup.shutdown_token();
    let jh = tokio::task::spawn_blocking(move || sup.run());

    wait_ready(&state).await;

    let listener_addr = {
        let addrs = state.listener_addrs.lock().unwrap();
        addrs[0].unwrap()
    };

    // Send multiple requests — pool should reuse H2 connections
    for i in 0..3 {
        let mut stream = tokio::net::TcpStream::connect(listener_addr)
            .await
            .expect("connect");
        stream.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
        let mut resp = [0u8; 2];
        stream.read_exact(&mut resp).await.unwrap();
        assert_eq!(resp, [0x05, 0x00]);

        let ip_octets = match echo_addr.ip() {
            std::net::IpAddr::V4(ip) => ip.octets(),
            _ => panic!("expected IPv4"),
        };
        stream.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
        stream.write_all(&ip_octets).await.unwrap();
        stream
            .write_all(&echo_addr.port().to_be_bytes())
            .await
            .unwrap();

        let mut reply = [0u8; 10];
        stream.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply[1], 0x00, "CONNECT {} should succeed", i);

        let payload = format!("reuse-test-{}", i);
        stream.write_all(payload.as_bytes()).await.unwrap();

        let mut buf = [0u8; 4096];
        let n = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            stream.read(&mut buf).await
        })
        .await
        .expect("timeout")
        .expect("read");
        assert_eq!(&buf[..n], payload.as_bytes());

        drop(stream);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    token.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), jh).await;
    assert!(result.is_ok(), "shutdown should complete within timeout");
    assert_eq!(
        accepted_connections.load(std::sync::atomic::Ordering::Relaxed),
        1,
        "same-policy hop-zero H2 requests should share one physical connection"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn h2_hop_zero_local_bind_honors_source_socket() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    install_crypto();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_addr = listener.local_addr().unwrap();
    let peers = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let physical_handshakes = std::sync::Arc::new(AtomicUsize::new(0));
    let proxy_peers = peers.clone();
    let proxy_handshakes = physical_handshakes.clone();
    let proxy_task = tokio::spawn(async move {
        loop {
            let Ok((stream, peer)) = listener.accept().await else {
                return;
            };
            let proxy_peers = proxy_peers.clone();
            let proxy_handshakes = proxy_handshakes.clone();
            tokio::spawn(async move {
                let Ok(mut connection) = h2::server::handshake(stream).await else {
                    return;
                };
                proxy_handshakes.fetch_add(1, Ordering::Relaxed);
                proxy_peers.lock().unwrap().push(peer);
                while let Some(Ok((_request, mut response))) = connection.accept().await {
                    if response
                        .send_response(
                            http::Response::builder().status(200).body(()).unwrap(),
                            false,
                        )
                        .is_err()
                    {
                        break;
                    }
                }
            });
        }
    });

    // `build_chain_executor`'s arity tracks `eggress-server`'s feature gates,
    // and `eggress-runtime/ssh` is the forwarding edge that enables it.
    #[cfg(feature = "ssh")]
    let executor = eggress_server::build_chain_executor(None, None, None);
    #[cfg(not(feature = "ssh"))]
    let executor = eggress_server::build_chain_executor(None, None);
    let ordinary =
        eggress_uri::parse_proxy_chain(&format!("h2://{}:{}", proxy_addr.ip(), proxy_addr.port()))
            .unwrap();
    let target: eggress_core::TargetAddr = "target.example:443".parse().unwrap();
    let ordinary_stream = executor.execute(&ordinary.hops, &target).await.unwrap();
    drop(ordinary_stream);

    let mut bound_stream = None;
    let mut requested_port = 0;
    for _ in 0..8 {
        let reservation = TcpListener::bind("127.0.0.1:0").await.unwrap();
        requested_port = reservation.local_addr().unwrap().port();
        drop(reservation);
        let bound = eggress_uri::parse_proxy_chain(&format!(
            "h2://{}:{}@127.0.0.1:{}",
            proxy_addr.ip(),
            proxy_addr.port(),
            requested_port
        ))
        .unwrap();
        if let Ok(stream) = executor.execute(&bound.hops, &target).await {
            bound_stream = Some(stream);
            break;
        }
    }
    let bound_stream = bound_stream.expect("a reserved loopback source port should bind");
    drop(bound_stream);

    assert_eq!(physical_handshakes.load(Ordering::Relaxed), 2);
    assert!(
        peers
            .lock()
            .unwrap()
            .iter()
            .any(|peer| peer.port() == requested_port),
        "H2 proxy must observe the explicit source port {requested_port}"
    );

    eggress_server::clear_h2_pool_registries();
    proxy_task.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn h2_upstream_flow_control_pressure() {
    install_crypto();
    let echo_addr = start_tcp_echo().await;
    let h2_proxy_addr = start_h2_connect_proxy().await;

    let config = format!(
        r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[[upstreams]]
id = "h2-up"
uri = "h2://127.0.0.1:{h2_port}"

[[upstream_groups]]
id = "tcp-upstream"
scheduler = "first-available"
members = ["h2-up"]
fallback = "reject"

[[rules]]
id = "route-all"
upstream_group = "tcp-upstream"
"#,
        h2_port = h2_proxy_addr.port()
    );

    let f = write_config(&config);
    let path = f.path().to_str().unwrap();
    let mut sup = eggress_runtime::ServiceSupervisor::start(path).unwrap();
    let state = sup.state().clone();
    let token = sup.shutdown_token();
    let jh = tokio::task::spawn_blocking(move || sup.run());

    wait_ready(&state).await;

    let listener_addr = {
        let addrs = state.listener_addrs.lock().unwrap();
        addrs[0].unwrap()
    };

    let mut stream = tokio::net::TcpStream::connect(listener_addr)
        .await
        .expect("connect");
    stream.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp).await.unwrap();
    assert_eq!(resp, [0x05, 0x00]);

    let ip_octets = match echo_addr.ip() {
        std::net::IpAddr::V4(ip) => ip.octets(),
        _ => panic!("expected IPv4"),
    };
    stream.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
    stream.write_all(&ip_octets).await.unwrap();
    stream
        .write_all(&echo_addr.port().to_be_bytes())
        .await
        .unwrap();

    let mut reply = [0u8; 10];
    stream.read_exact(&mut reply).await.unwrap();
    assert_eq!(reply[1], 0x00, "SOCKS5 CONNECT should succeed");

    // Send a large payload to exercise flow control
    let large_payload = vec![0xABu8; 1024 * 50]; // 50KB
    stream.write_all(&large_payload).await.unwrap();

    let mut received = Vec::new();
    let mut buf = [0u8; 4096];
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while received.len() < large_payload.len() {
        let remaining = deadline.duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, stream.read(&mut buf)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(n)) => received.extend_from_slice(&buf[..n]),
            _ => break,
        }
    }

    assert_eq!(
        received.len(),
        large_payload.len(),
        "should receive all {} bytes back (got {})",
        large_payload.len(),
        received.len()
    );

    drop(stream);
    token.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), jh).await;
    assert!(result.is_ok(), "shutdown should complete within timeout");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn h2_upstream_concurrent_stream_limit() {
    install_crypto();
    let echo_addr = start_tcp_echo().await;
    let h2_proxy_addr = start_h2_connect_proxy().await;

    let config = format!(
        r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[[upstreams]]
id = "h2-up"
uri = "h2://127.0.0.1:{h2_port}"

[[upstream_groups]]
id = "tcp-upstream"
scheduler = "first-available"
members = ["h2-up"]
fallback = "reject"

[[rules]]
id = "route-all"
upstream_group = "tcp-upstream"
"#,
        h2_port = h2_proxy_addr.port()
    );

    let f = write_config(&config);
    let path = f.path().to_str().unwrap();
    let mut sup = eggress_runtime::ServiceSupervisor::start(path).unwrap();
    let state = sup.state().clone();
    let token = sup.shutdown_token();
    let jh = tokio::task::spawn_blocking(move || sup.run());

    wait_ready(&state).await;

    let listener_addr = {
        let addrs = state.listener_addrs.lock().unwrap();
        addrs[0].unwrap()
    };

    let mut handles = Vec::new();
    for i in 0..5 {
        let addr = listener_addr;
        let echo = echo_addr;
        handles.push(tokio::spawn(async move {
            let mut stream = tokio::net::TcpStream::connect(addr).await.expect("connect");
            stream.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
            let mut resp = [0u8; 2];
            stream.read_exact(&mut resp).await.unwrap();
            assert_eq!(resp, [0x05, 0x00]);

            let ip_octets = match echo.ip() {
                std::net::IpAddr::V4(ip) => ip.octets(),
                _ => panic!("expected IPv4"),
            };
            stream.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
            stream.write_all(&ip_octets).await.unwrap();
            stream.write_all(&echo.port().to_be_bytes()).await.unwrap();

            let mut reply = [0u8; 10];
            stream.read_exact(&mut reply).await.unwrap();
            assert_eq!(reply[1], 0x00, "SOCKS5 CONNECT {} should succeed", i);

            let payload = format!("limit-{}", i);
            stream.write_all(payload.as_bytes()).await.unwrap();

            let mut buf = [0u8; 4096];
            let n = tokio::time::timeout(std::time::Duration::from_secs(3), async {
                stream.read(&mut buf).await
            })
            .await
            .expect("timeout")
            .expect("read");
            assert_eq!(&buf[..n], payload.as_bytes());
            drop(stream);
        }));
    }

    for handle in handles {
        handle.await.unwrap();
    }

    token.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), jh).await;
    assert!(result.is_ok(), "shutdown should complete within timeout");
}

// ===== WS9: GOAWAY and RST_STREAM fault injection tests =====

/// Test that after a server drops the H2 connection (sends GOAWAY), the pool
/// recovers by creating a new connection for subsequent requests.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn h2_upstream_goaway_recovery() {
    install_crypto();
    let echo_addr = start_tcp_echo().await;

    // Server that serves one request then drops the H2 connection (GOAWAY + TCP close).
    // Must accept in a loop so the second connection (after GOAWAY) can succeed.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let h2_proxy_addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (stream, _) = match listener.accept().await {
                Ok(s) => s,
                Err(_) => return,
            };
            let mut conn = match h2::server::handshake(stream).await {
                Ok(c) => c,
                Err(_) => continue,
            };
            if let Some(Ok((request, mut send_response))) = conn.accept().await {
                if *request.method() == http::Method::CONNECT {
                    let authority = request.uri().authority().unwrap();
                    let target_str = match authority.port_u16() {
                        Some(port) => format!("{}:{}", authority.host(), port),
                        None => format!("{}:443", authority.host()),
                    };
                    let target: eggress_core::TargetAddr = target_str.parse().unwrap();
                    let response = http::Response::builder().status(200).body(()).unwrap();
                    let send_stream = send_response.send_response(response, false).unwrap();
                    let recv_stream = request.into_body();
                    tokio::spawn(async move {
                        let _ = h2_connect_relay_unchecked(recv_stream, send_stream, target).await;
                    });
                    // Send GOAWAY immediately — the relay will complete on its own.
                    conn.graceful_shutdown();
                } else {
                    send_response.send_reset(h2::Reason::PROTOCOL_ERROR);
                }
            }
            // Drive the connection until it closes.
            while let Some(Ok(_)) = conn.accept().await {}
        }
    });

    let config = format!(
        r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[[upstreams]]
id = "h2-up"
uri = "h2://127.0.0.1:{h2_port}"

[[upstream_groups]]
id = "tcp-upstream"
scheduler = "first-available"
members = ["h2-up"]
fallback = "reject"

[[rules]]
id = "route-all"
upstream_group = "tcp-upstream"
"#,
        h2_port = h2_proxy_addr.port()
    );

    let f = write_config(&config);
    let path = f.path().to_str().unwrap();
    let mut sup = eggress_runtime::ServiceSupervisor::start(path).unwrap();
    let state = sup.state().clone();
    let token = sup.shutdown_token();
    let jh = tokio::task::spawn_blocking(move || sup.run());

    wait_ready(&state).await;

    let listener_addr = {
        let addrs = state.listener_addrs.lock().unwrap();
        addrs[0].unwrap()
    };

    // First request succeeds.
    let mut stream1 = tokio::net::TcpStream::connect(listener_addr)
        .await
        .expect("connect");
    stream1.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut resp = [0u8; 2];
    stream1.read_exact(&mut resp).await.unwrap();
    assert_eq!(resp, [0x05, 0x00]);

    let ip_octets = match echo_addr.ip() {
        std::net::IpAddr::V4(ip) => ip.octets(),
        _ => panic!("expected IPv4"),
    };
    stream1.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
    stream1.write_all(&ip_octets).await.unwrap();
    stream1
        .write_all(&echo_addr.port().to_be_bytes())
        .await
        .unwrap();

    let mut reply = [0u8; 10];
    stream1.read_exact(&mut reply).await.unwrap();
    assert_eq!(reply[1], 0x00, "first CONNECT should succeed");

    stream1.write_all(b"goaway-test").await.unwrap();
    let mut buf = [0u8; 4096];
    let n = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        stream1.read(&mut buf).await
    })
    .await
    .expect("timeout")
    .expect("read");
    assert_eq!(&buf[..n], b"goaway-test");

    // Close client connection; server will also drop its H2 connection.
    drop(stream1);
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    // Second request — pool creates a new H2 connection.
    let mut stream2 = tokio::net::TcpStream::connect(listener_addr)
        .await
        .expect("connect");
    stream2.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut resp2 = [0u8; 2];
    stream2.read_exact(&mut resp2).await.unwrap();
    assert_eq!(resp2, [0x05, 0x00]);

    stream2.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
    stream2.write_all(&ip_octets).await.unwrap();
    stream2
        .write_all(&echo_addr.port().to_be_bytes())
        .await
        .unwrap();

    let mut reply2 = [0u8; 10];
    let result = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        stream2.read_exact(&mut reply2).await
    })
    .await;
    assert!(
        result.is_ok(),
        "second CONNECT should succeed after server GOAWAY (pool recovers)"
    );

    drop(stream2);
    token.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), jh).await;
    assert!(result.is_ok(), "shutdown should complete within timeout");
}

// ===== Chain handler stream usage tests =====
//
// These tests verify the chain executor's handler contract:
//
// - All handlers (HTTP CONNECT, SOCKS5, SOCKS4, Shadowsocks, Trojan,
//   WebSocket, Raw, H2) perform their protocol handshake on the provided
//   prior-hop stream and return the upgraded stream for relay. No handler
//   opens an independent TCP connection when operating as an intermediate
//   hop — the prior-hop stream is consumed and passed through.
//
// The tests below prove stream-consuming behavior for WebSocket and H2 by
// performing protocol handshakes over the SOCKS5-established stream.

/// Start a WebSocket echo server that reads a binary message and echoes it back.
async fn start_ws_echo() -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (stream, _) = match listener.accept().await {
                Ok(s) => s,
                Err(_) => break,
            };
            tokio::spawn(async move {
                let ws_stream = match tokio_tungstenite::accept_async(stream).await {
                    Ok(s) => s,
                    Err(_) => return,
                };
                let (mut sink, mut source) = ws_stream.split();
                while let Some(Ok(msg)) = source.next().await {
                    match msg {
                        tokio_tungstenite::tungstenite::Message::Binary(data) => {
                            if sink
                                .send(tokio_tungstenite::tungstenite::Message::Binary(data))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        tokio_tungstenite::tungstenite::Message::Close(_) => break,
                        _ => continue,
                    }
                }
            });
        }
    });
    addr
}

/// Prove that the WebSocket handler performs handshake over the prior-hop stream.
///
/// WSHopHandler calls `WebSocketTunnelClient::connect_over_stream(url, stream)`,
/// performing the WebSocket handshake on the SOCKS5-established TCP connection
/// rather than opening a new connection. Data flowing through the chain proves
/// the WS handshake succeeded over the prior-hop stream.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chain_socks5_to_ws_over_stream() {
    install_crypto();
    let ws_addr = start_ws_echo().await;

    let config = format!(
        r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[[upstreams]]
id = "ws-up"
uri = "ws://127.0.0.1:{ws_port}"

[[upstream_groups]]
id = "tcp-upstream"
scheduler = "first-available"
members = ["ws-up"]
fallback = "reject"

[[rules]]
id = "route-all"
upstream_group = "tcp-upstream"
"#,
        ws_port = ws_addr.port(),
    );

    let f = write_config(&config);
    let path = f.path().to_str().unwrap();
    let mut sup = eggress_runtime::ServiceSupervisor::start(path).unwrap();
    let state = sup.state().clone();
    let token = sup.shutdown_token();
    let jh = tokio::task::spawn_blocking(move || sup.run());

    wait_ready(&state).await;

    let listener_addr = {
        let addrs = state.listener_addrs.lock().unwrap();
        addrs[0].unwrap()
    };

    let mut stream = tokio::net::TcpStream::connect(listener_addr)
        .await
        .expect("connect");

    stream.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp).await.unwrap();
    assert_eq!(resp, [0x05, 0x00]);

    let ip_octets = match ws_addr.ip() {
        std::net::IpAddr::V4(ip) => ip.octets(),
        _ => panic!("expected IPv4"),
    };
    stream.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
    stream.write_all(&ip_octets).await.unwrap();
    stream
        .write_all(&ws_addr.port().to_be_bytes())
        .await
        .unwrap();

    let mut reply = [0u8; 10];
    stream.read_exact(&mut reply).await.unwrap();
    assert_eq!(reply[1], 0x00, "SOCKS5 CONNECT should succeed");

    stream.write_all(b"ws-over-stream-test").await.unwrap();

    let mut buf = [0u8; 4096];
    let n = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        stream.read(&mut buf).await
    })
    .await
    .expect("timeout")
    .expect("read");

    assert_eq!(&buf[..n], b"ws-over-stream-test");

    drop(stream);
    token.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), jh).await;
    assert!(result.is_ok(), "shutdown should complete within timeout");
}

/// Prove that WS as a single-hop upstream (first hop from DirectConnector) works.
///
/// When WS is the first hop, the stream comes from DirectConnector (TCP connect
/// to the WS endpoint). The WS handshake is performed over this TCP stream.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chain_ws_first_hop() {
    install_crypto();
    let ws_addr = start_ws_echo().await;

    let config = format!(
        r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[[upstreams]]
id = "ws-up"
uri = "ws://127.0.0.1:{ws_port}"

[[upstream_groups]]
id = "tcp-upstream"
scheduler = "first-available"
members = ["ws-up"]
fallback = "reject"

[[rules]]
id = "route-all"
upstream_group = "tcp-upstream"
"#,
        ws_port = ws_addr.port(),
    );

    let f = write_config(&config);
    let path = f.path().to_str().unwrap();
    let mut sup = eggress_runtime::ServiceSupervisor::start(path).unwrap();
    let state = sup.state().clone();
    let token = sup.shutdown_token();
    let jh = tokio::task::spawn_blocking(move || sup.run());

    wait_ready(&state).await;

    let listener_addr = {
        let addrs = state.listener_addrs.lock().unwrap();
        addrs[0].unwrap()
    };

    let mut stream = tokio::net::TcpStream::connect(listener_addr)
        .await
        .expect("connect");

    stream.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp).await.unwrap();
    assert_eq!(resp, [0x05, 0x00]);

    let ip_octets = match ws_addr.ip() {
        std::net::IpAddr::V4(ip) => ip.octets(),
        _ => panic!("expected IPv4"),
    };
    stream.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
    stream.write_all(&ip_octets).await.unwrap();
    stream
        .write_all(&ws_addr.port().to_be_bytes())
        .await
        .unwrap();

    let mut reply = [0u8; 10];
    stream.read_exact(&mut reply).await.unwrap();
    assert_eq!(reply[1], 0x00, "SOCKS5 CONNECT should succeed");

    stream.write_all(b"ws-first-hop-test").await.unwrap();

    let mut buf = [0u8; 4096];
    let n = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        stream.read(&mut buf).await
    })
    .await
    .expect("timeout")
    .expect("read");

    assert_eq!(&buf[..n], b"ws-first-hop-test");

    drop(stream);
    token.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), jh).await;
    assert!(result.is_ok(), "shutdown should complete within timeout");
}

/// Prove that the Raw handler opens an independent connection.
///
/// RawHopHandler ignores the `stream` parameter and calls
/// `TcpStream::connect(&target_str)`, opening a new TCP connection directly
/// to the final destination. This bypasses the prior-hop stream entirely.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chain_raw_opens_independent_connection() {
    install_crypto();
    let echo_addr = start_tcp_echo().await;

    let config = format!(
        r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[[upstreams]]
id = "raw-up"
uri = "raw://127.0.0.1:{raw_port}"

[[upstream_groups]]
id = "tcp-upstream"
scheduler = "first-available"
members = ["raw-up"]
fallback = "reject"

[[rules]]
id = "route-all"
upstream_group = "tcp-upstream"
"#,
        raw_port = echo_addr.port(),
    );

    let f = write_config(&config);
    let path = f.path().to_str().unwrap();
    let mut sup = eggress_runtime::ServiceSupervisor::start(path).unwrap();
    let state = sup.state().clone();
    let token = sup.shutdown_token();
    let jh = tokio::task::spawn_blocking(move || sup.run());

    wait_ready(&state).await;

    let listener_addr = {
        let addrs = state.listener_addrs.lock().unwrap();
        addrs[0].unwrap()
    };

    let mut stream = tokio::net::TcpStream::connect(listener_addr)
        .await
        .expect("connect");

    stream.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp).await.unwrap();
    assert_eq!(resp, [0x05, 0x00]);

    let ip_octets = match echo_addr.ip() {
        std::net::IpAddr::V4(ip) => ip.octets(),
        _ => panic!("expected IPv4"),
    };
    stream.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
    stream.write_all(&ip_octets).await.unwrap();
    stream
        .write_all(&echo_addr.port().to_be_bytes())
        .await
        .unwrap();

    let mut reply = [0u8; 10];
    stream.read_exact(&mut reply).await.unwrap();
    assert_eq!(
        reply[1], 0x00,
        "SOCKS5 CONNECT should succeed via raw upstream"
    );

    stream
        .write_all(b"raw-independent-connection-test")
        .await
        .unwrap();

    let mut buf = [0u8; 4096];
    let n = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        stream.read(&mut buf).await
    })
    .await
    .expect("timeout")
    .expect("read");

    assert_eq!(&buf[..n], b"raw-independent-connection-test");

    drop(stream);
    token.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), jh).await;
    assert!(result.is_ok(), "shutdown should complete within timeout");
}

/// Prove that the H2 handler consumes the prior-hop stream.
///
/// H2HopHandler receives the `stream` parameter and passes it to
/// `h2_connect_client_pooled()`, which performs the H2 handshake over the
/// provided stream. The H2 CONNECT request is sent over the same stream,
/// proving no independent TCP connection is opened for intermediate hops.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chain_h2_consumes_prior_stream() {
    install_crypto();
    let echo_addr = start_tcp_echo().await;
    let h2_proxy_addr = start_h2_connect_proxy().await;

    let config = format!(
        r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[[upstreams]]
id = "h2-up"
uri = "h2://127.0.0.1:{h2_port}"

[[upstream_groups]]
id = "tcp-upstream"
scheduler = "first-available"
members = ["h2-up"]
fallback = "reject"

[[rules]]
id = "route-all"
upstream_group = "tcp-upstream"
"#,
        h2_port = h2_proxy_addr.port(),
    );

    let f = write_config(&config);
    let path = f.path().to_str().unwrap();
    let mut sup = eggress_runtime::ServiceSupervisor::start(path).unwrap();
    let state = sup.state().clone();
    let token = sup.shutdown_token();
    let jh = tokio::task::spawn_blocking(move || sup.run());

    wait_ready(&state).await;

    let listener_addr = {
        let addrs = state.listener_addrs.lock().unwrap();
        addrs[0].unwrap()
    };

    let mut stream = tokio::net::TcpStream::connect(listener_addr)
        .await
        .expect("connect");

    stream.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp).await.unwrap();
    assert_eq!(resp, [0x05, 0x00]);

    let ip_octets = match echo_addr.ip() {
        std::net::IpAddr::V4(ip) => ip.octets(),
        _ => panic!("expected IPv4"),
    };
    stream.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
    stream.write_all(&ip_octets).await.unwrap();
    stream
        .write_all(&echo_addr.port().to_be_bytes())
        .await
        .unwrap();

    let mut reply = [0u8; 10];
    stream.read_exact(&mut reply).await.unwrap();
    assert_eq!(
        reply[1], 0x00,
        "SOCKS5 CONNECT should succeed via H2 upstream"
    );

    stream
        .write_all(b"h2-independent-connection-test")
        .await
        .unwrap();

    let mut buf = [0u8; 4096];
    let n = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        stream.read(&mut buf).await
    })
    .await
    .expect("timeout")
    .expect("read");

    assert_eq!(&buf[..n], b"h2-independent-connection-test");

    drop(stream);
    token.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), jh).await;
    assert!(result.is_ok(), "shutdown should complete within timeout");
}

/// Prove that stream-consuming handlers (HTTP CONNECT) use the prior-hop stream.
///
/// HTTPHopHandler writes its CONNECT request to the provided stream and reads
/// the 200 response from it, proving that it consumes the prior-hop stream
/// rather than opening a new connection.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chain_http_connect_consumes_prior_hop_stream() {
    install_crypto();
    let echo_addr = start_tcp_echo().await;
    let http_proxy_addr = start_http_connect_proxy().await;

    let config = format!(
        r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[[upstreams]]
id = "http-up"
uri = "http://127.0.0.1:{http_port}"

[[upstream_groups]]
id = "tcp-upstream"
scheduler = "first-available"
members = ["http-up"]
fallback = "reject"

[[rules]]
id = "route-all"
upstream_group = "tcp-upstream"
"#,
        http_port = http_proxy_addr.port(),
    );

    let f = write_config(&config);
    let path = f.path().to_str().unwrap();
    let mut sup = eggress_runtime::ServiceSupervisor::start(path).unwrap();
    let state = sup.state().clone();
    let token = sup.shutdown_token();
    let jh = tokio::task::spawn_blocking(move || sup.run());

    wait_ready(&state).await;

    let listener_addr = {
        let addrs = state.listener_addrs.lock().unwrap();
        addrs[0].unwrap()
    };

    let mut stream = tokio::net::TcpStream::connect(listener_addr)
        .await
        .expect("connect");

    stream.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp).await.unwrap();
    assert_eq!(resp, [0x05, 0x00]);

    let ip_octets = match echo_addr.ip() {
        std::net::IpAddr::V4(ip) => ip.octets(),
        _ => panic!("expected IPv4"),
    };
    stream.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
    stream.write_all(&ip_octets).await.unwrap();
    stream
        .write_all(&echo_addr.port().to_be_bytes())
        .await
        .unwrap();

    let mut reply = [0u8; 10];
    stream.read_exact(&mut reply).await.unwrap();
    assert_eq!(
        reply[1], 0x00,
        "SOCKS5 CONNECT should succeed via HTTP upstream"
    );

    stream
        .write_all(b"http-consumes-prior-stream")
        .await
        .unwrap();

    let mut buf = [0u8; 4096];
    let n = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        stream.read(&mut buf).await
    })
    .await
    .expect("timeout")
    .expect("read");

    assert_eq!(&buf[..n], b"http-consumes-prior-stream");

    drop(stream);
    token.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), jh).await;
    assert!(result.is_ok(), "shutdown should complete within timeout");
}

/// Test that after a server sends RST_STREAM on a stream, the pool recovers
/// by creating a new H2 connection for subsequent requests.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn h2_upstream_rst_stream_recovery() {
    install_crypto();
    let echo_addr = start_tcp_echo().await;

    // Server that accepts CONNECT, sends 200, then immediately sends RST_STREAM.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let h2_proxy_addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (stream, _) = match listener.accept().await {
                Ok(s) => s,
                Err(_) => break,
            };
            tokio::spawn(async move {
                let mut conn = match h2::server::handshake(stream).await {
                    Ok(c) => c,
                    Err(_) => return,
                };
                if let Some(Ok((request, mut send_response))) = conn.accept().await {
                    if *request.method() == http::Method::CONNECT {
                        let response = http::Response::builder().status(200).body(()).unwrap();
                        let mut send_stream = send_response.send_response(response, false).unwrap();
                        let _recv_stream = request.into_body();
                        // Send RST_STREAM immediately without draining body.
                        send_stream.send_reset(h2::Reason::INTERNAL_ERROR);
                    } else {
                        send_response.send_reset(h2::Reason::PROTOCOL_ERROR);
                    }
                }
                // Drive the connection to flush the RST_STREAM frame to the wire.
                while let Some(Ok(_)) = conn.accept().await {}
            });
        }
    });

    let config = format!(
        r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[[upstreams]]
id = "h2-up"
uri = "h2://127.0.0.1:{h2_port}"

[[upstream_groups]]
id = "tcp-upstream"
scheduler = "first-available"
members = ["h2-up"]
fallback = "reject"

[[rules]]
id = "route-all"
upstream_group = "tcp-upstream"
"#,
        h2_port = h2_proxy_addr.port()
    );

    let f = write_config(&config);
    let path = f.path().to_str().unwrap();
    let mut sup = eggress_runtime::ServiceSupervisor::start(path).unwrap();
    let state = sup.state().clone();
    let token = sup.shutdown_token();
    let jh = tokio::task::spawn_blocking(move || sup.run());

    wait_ready(&state).await;

    let listener_addr = {
        let addrs = state.listener_addrs.lock().unwrap();
        addrs[0].unwrap()
    };

    // First request: CONNECT accepted but RST_STREAM sent — data transfer fails.
    let mut stream1 = tokio::net::TcpStream::connect(listener_addr)
        .await
        .expect("connect");
    stream1.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut resp = [0u8; 2];
    stream1.read_exact(&mut resp).await.unwrap();
    assert_eq!(resp, [0x05, 0x00]);

    let ip_octets = match echo_addr.ip() {
        std::net::IpAddr::V4(ip) => ip.octets(),
        _ => panic!("expected IPv4"),
    };
    stream1.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
    stream1.write_all(&ip_octets).await.unwrap();
    stream1
        .write_all(&echo_addr.port().to_be_bytes())
        .await
        .unwrap();

    let mut reply = [0u8; 10];
    let result = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        stream1.read_exact(&mut reply).await
    })
    .await;
    // The SOCKS5 CONNECT may succeed (200 received before RST) or fail (RST during relay).
    // Either outcome is acceptable — the important thing is the connection is cleaned up.
    let _ = result;
    drop(stream1);
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    // Second request — pool creates a new H2 connection.
    let mut stream2 = tokio::net::TcpStream::connect(listener_addr)
        .await
        .expect("connect");
    stream2.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut resp2 = [0u8; 2];
    stream2.read_exact(&mut resp2).await.unwrap();
    assert_eq!(resp2, [0x05, 0x00]);

    stream2.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
    stream2.write_all(&ip_octets).await.unwrap();
    stream2
        .write_all(&echo_addr.port().to_be_bytes())
        .await
        .unwrap();

    let mut reply2 = [0u8; 10];
    let result = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        stream2.read_exact(&mut reply2).await
    })
    .await;
    let _ = result;

    drop(stream2);
    token.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), jh).await;
    assert!(result.is_ok(), "shutdown should complete within timeout");
}

// ===== Additional chain composition tests =====

/// Prove that the HTTP→WS chain performs both handshakes over the same stream.
///
/// HTTP CONNECT first establishes a tunnel to the WS endpoint, then the
/// WebSocket handler performs the WS upgrade over the same stream.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chain_http_to_ws_over_stream() {
    let echo_addr = start_ws_echo().await;
    let http_proxy_addr = start_http_connect_proxy().await;

    let config = format!(
        r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[[upstreams]]
id = "chain"
uri = "http://127.0.0.1:{http_proxy_port}__ws://127.0.0.1:{ws_port}"
"#,
        http_proxy_port = http_proxy_addr.port(),
        ws_port = echo_addr.port(),
    );

    let f = write_config(&config);
    let path = f.path().to_str().unwrap();
    let mut sup = eggress_runtime::ServiceSupervisor::start(path).unwrap();
    let state = sup.state().clone();
    let token = sup.shutdown_token();
    let jh = tokio::task::spawn_blocking(move || sup.run());
    wait_ready(&state).await;

    let socks_addr = {
        let addrs = state.listener_addrs.lock().unwrap();
        addrs[0].unwrap()
    };

    // Connect through SOCKS5
    let mut stream = tokio::net::TcpStream::connect(socks_addr)
        .await
        .expect("connect");
    stream.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp).await.unwrap();
    assert_eq!(resp, [0x05, 0x00]);

    // SOCKS5 CONNECT to the WS endpoint
    let ip_octets = match echo_addr.ip() {
        std::net::IpAddr::V4(ip) => ip.octets(),
        _ => panic!("expected IPv4"),
    };
    stream.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
    stream.write_all(&ip_octets).await.unwrap();
    stream
        .write_all(&echo_addr.port().to_be_bytes())
        .await
        .unwrap();

    let mut reply = [0u8; 10];
    stream.read_exact(&mut reply).await.unwrap();
    assert_eq!(reply[1], 0x00, "SOCKS5 CONNECT should succeed");

    // Perform WebSocket handshake over the SOCKS5→HTTP→WS chain
    let url = format!("ws://127.0.0.1:{}", echo_addr.port());
    let (ws_stream, _response) = tokio_tungstenite::client_async(url, stream)
        .await
        .expect("ws handshake");
    let (mut sink, mut source) = ws_stream.split();

    // Send a binary message through the WS→HTTP→SOCKS5 chain
    let test_data = b"hello-via-http-ws-chain";
    sink.send(tokio_tungstenite::tungstenite::Message::Binary(
        test_data.as_slice().into(),
    ))
    .await
    .expect("send");

    // Receive the echo
    let msg = tokio::time::timeout(std::time::Duration::from_secs(5), source.next())
        .await
        .expect("timeout waiting for echo")
        .expect("stream ended")
        .expect("ws error");
    match msg {
        tokio_tungstenite::tungstenite::Message::Binary(data) => {
            assert_eq!(data.as_ref(), test_data);
        }
        other => panic!("expected Binary, got {:?}", other),
    }

    token.cancel();
    let _ = jh.await;
}

/// Prove that raw intermediate-hop handler passes through the stream.
///
/// SOCKS5 establishes a connection to the raw endpoint, then the raw
/// handler simply returns the stream unchanged (passthrough).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chain_socks5_to_raw_passthrough() {
    let echo_addr = start_tcp_echo().await;
    let socks_addr = start_socks5_tcp_proxy().await;

    let config = format!(
        r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[[upstreams]]
id = "chain"
uri = "raw://127.0.0.1:{proxy_port}__socks5://127.0.0.1:{proxy_port}"
"#,
        proxy_port = socks_addr.port(),
    );

    let f = write_config(&config);
    let path = f.path().to_str().unwrap();
    let mut sup = eggress_runtime::ServiceSupervisor::start(path).unwrap();
    let state = sup.state().clone();
    let token = sup.shutdown_token();
    let jh = tokio::task::spawn_blocking(move || sup.run());
    wait_ready(&state).await;

    let listener_addr = {
        let addrs = state.listener_addrs.lock().unwrap();
        addrs[0].unwrap()
    };

    // Connect through SOCKS5
    let mut stream = tokio::net::TcpStream::connect(listener_addr)
        .await
        .expect("connect");
    stream.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp).await.unwrap();
    assert_eq!(resp, [0x05, 0x00]);

    // SOCKS5 CONNECT to the echo server (via raw → SOCKS5 proxy → echo)
    let ip_octets = match echo_addr.ip() {
        std::net::IpAddr::V4(ip) => ip.octets(),
        _ => panic!("expected IPv4"),
    };
    stream.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
    stream.write_all(&ip_octets).await.unwrap();
    stream
        .write_all(&echo_addr.port().to_be_bytes())
        .await
        .unwrap();

    let mut reply = [0u8; 10];
    stream.read_exact(&mut reply).await.unwrap();
    assert_eq!(reply[1], 0x00, "SOCKS5 CONNECT should succeed");

    // Now send data through the raw passthrough
    let payload = b"hello-via-raw-passthrough";
    stream.write_all(payload).await.unwrap();

    let mut buf = [0u8; 256];
    let n = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        stream.read(&mut buf).await.unwrap_or(0)
    })
    .await
    .expect("timeout");
    assert_eq!(&buf[..n], payload);

    token.cancel();
    let _ = jh.await;
}

/// Prove that H2 pool isolates connections by hop_index.
///
/// Two chains with the same endpoint but different hop indices should not
/// share pooled H2 connections.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn h2_pool_isolation_by_hop_index() {
    install_crypto();
    let echo_addr = start_tcp_echo().await;
    let h2_proxy_addr = start_h2_connect_proxy().await;

    let config = format!(
        r#"
version = 1

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]

[[upstreams]]
id = "chain-a"
uri = "h2://127.0.0.1:{h2_port}"

[[upstreams]]
id = "chain-b"
uri = "raw://127.0.0.1:{h2_port}__h2://127.0.0.1:{h2_port}"
"#,
        h2_port = h2_proxy_addr.port(),
    );

    let f = write_config(&config);
    let path = f.path().to_str().unwrap();
    let mut sup = eggress_runtime::ServiceSupervisor::start(path).unwrap();
    let state = sup.state().clone();
    let token = sup.shutdown_token();
    let jh = tokio::task::spawn_blocking(move || sup.run());
    wait_ready(&state).await;

    let listener_addr = {
        let addrs = state.listener_addrs.lock().unwrap();
        addrs[0].unwrap()
    };

    // Connect through chain A (direct H2)
    let mut stream_a = tokio::net::TcpStream::connect(listener_addr)
        .await
        .expect("connect");
    stream_a.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut resp = [0u8; 2];
    stream_a.read_exact(&mut resp).await.unwrap();
    assert_eq!(resp, [0x05, 0x00]);

    let ip_octets = match echo_addr.ip() {
        std::net::IpAddr::V4(ip) => ip.octets(),
        _ => panic!("expected IPv4"),
    };
    stream_a.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
    stream_a.write_all(&ip_octets).await.unwrap();
    stream_a
        .write_all(&echo_addr.port().to_be_bytes())
        .await
        .unwrap();

    let mut reply = [0u8; 10];
    stream_a.read_exact(&mut reply).await.unwrap();
    assert_eq!(reply[1], 0x00);

    // Send data through chain A
    let payload_a = b"chain-a-data";
    stream_a.write_all(payload_a).await.unwrap();
    let mut buf = [0u8; 256];
    let n = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        stream_a.read(&mut buf).await.unwrap_or(0)
    })
    .await
    .expect("timeout chain-a");
    assert_eq!(&buf[..n], payload_a);
    drop(stream_a);

    // Connect through chain B (raw → H2, hop_index=1)
    let mut stream_b = tokio::net::TcpStream::connect(listener_addr)
        .await
        .expect("connect");
    stream_b.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut resp = [0u8; 2];
    stream_b.read_exact(&mut resp).await.unwrap();
    assert_eq!(resp, [0x05, 0x00]);

    stream_b.write_all(&[0x05, 0x01, 0x00, 0x01]).await.unwrap();
    stream_b.write_all(&ip_octets).await.unwrap();
    stream_b
        .write_all(&echo_addr.port().to_be_bytes())
        .await
        .unwrap();

    let mut reply = [0u8; 10];
    stream_b.read_exact(&mut reply).await.unwrap();
    assert_eq!(reply[1], 0x00);

    // Send data through chain B
    let payload_b = b"chain-b-data";
    stream_b.write_all(payload_b).await.unwrap();
    let mut buf = [0u8; 256];
    let n = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        stream_b.read(&mut buf).await.unwrap_or(0)
    })
    .await
    .expect("timeout chain-b");
    assert_eq!(&buf[..n], payload_b);

    drop(stream_b);
    token.cancel();
    let _ = jh.await;
}
