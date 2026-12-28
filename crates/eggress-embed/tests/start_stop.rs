#[test]
fn blocking_start_and_shutdown() {
    let config = eggress_embed::EggressConfig::from_toml_str(
        r#"
version = 1

[[listeners]]
name = "socks"
bind = "127.0.0.1:0"
protocols = ["socks5"]
"#,
    )
    .unwrap();

    let handle = eggress_embed::EggressService::new(config)
        .start_blocking()
        .unwrap();

    let addrs = handle.bound_addresses();
    assert_eq!(addrs.listeners.len(), 1);
    assert_eq!(addrs.listeners[0].name, "socks");
    assert!(addrs.listeners[0].addr.port() > 0);

    let status = handle.status();
    assert!(status.readiness);
    assert_eq!(status.generation, 0);
    assert_eq!(status.active_connections, 0);

    handle.shutdown_blocking().unwrap();
}

#[tokio::test]
async fn async_start_and_shutdown() {
    let config = eggress_embed::EggressConfig::from_toml_str(
        r#"
version = 1

[[listeners]]
name = "http"
bind = "127.0.0.1:0"
protocols = ["http"]
"#,
    )
    .unwrap();

    let handle = eggress_embed::EggressService::new(config)
        .start()
        .await
        .unwrap();

    let addrs = handle.bound_addresses();
    assert_eq!(addrs.listeners.len(), 1);
    assert_eq!(addrs.listeners[0].name, "http");

    let status = handle.status();
    assert!(status.readiness);

    handle.shutdown().await.unwrap();
}

#[tokio::test]
async fn dropping_async_start_future_releases_listener() {
    use std::future::Future;
    use std::task::{Context, Waker};

    for iteration in 0..3 {
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = probe.local_addr().unwrap();
        drop(probe);

        let config = eggress_embed::EggressConfig::from_toml_str(&format!(
            r#"
version = 1

[[listeners]]
name = "http"
bind = "{addr}"
protocols = ["http"]
"#
        ))
        .unwrap();

        let mut start = Box::pin(eggress_embed::EggressService::new(config).start());
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        assert!(
            start.as_mut().poll(&mut cx).is_pending(),
            "start must be pending immediately after first poll"
        );

        let ready_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(50))
                .is_ok()
            {
                break;
            }
            assert!(
                tokio::time::Instant::now() < ready_deadline,
                "iteration {iteration}: listener did not start"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        // Let the blocking thread complete its readiness send so the old
        // implementation's token lands in the dropped oneshot message.
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        drop(start);

        let release_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            if std::net::TcpListener::bind(addr).is_ok() {
                break;
            }
            assert!(
                tokio::time::Instant::now() < release_deadline,
                "iteration {iteration}: listener {addr} was not released after dropping start()"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }
}

#[test]
fn multiple_listeners() {
    let config = eggress_embed::EggressConfig::from_toml_str(
        r#"
version = 1

[[listeners]]
name = "http-in"
bind = "127.0.0.1:0"
protocols = ["http"]

[[listeners]]
name = "socks-in"
bind = "127.0.0.1:0"
protocols = ["socks5"]
"#,
    )
    .unwrap();

    let handle = eggress_embed::EggressService::new(config)
        .start_blocking()
        .unwrap();

    let addrs = handle.bound_addresses();
    assert_eq!(addrs.listeners.len(), 2);

    let http_addr = addrs.listener("http-in").expect("http-in listener");
    let socks_addr = addrs.listener("socks-in").expect("socks-in listener");
    assert!(http_addr.port() > 0);
    assert!(socks_addr.port() > 0);
    assert_ne!(http_addr, socks_addr);

    handle.shutdown_blocking().unwrap();
}

#[test]
fn invalid_config_rejected() {
    let result = eggress_embed::EggressConfig::from_toml_str("not valid toml {{{");
    assert!(result.is_err());
    match result.err().unwrap() {
        eggress_embed::EggressError::Config(_) => {}
        other => panic!("expected Config error, got: {other}"),
    }
}

#[test]
fn empty_config_is_valid() {
    // An empty TOML config is valid because all fields are optional.
    // It simply results in a service with no listeners.
    let result = eggress_embed::EggressConfig::from_toml_str("");
    assert!(result.is_ok());
}

#[test]
fn unsupported_version_rejected() {
    let result = eggress_embed::EggressConfig::from_toml_str("version = 2");
    assert!(result.is_err());
    let err_msg = result.err().unwrap().to_string();
    assert!(err_msg.contains("version"));
}

// Idempotent shutdown — dropping the handle without calling shutdown must
// not panic or leak resources.
#[test]
fn drop_handle_without_explicit_shutdown_does_not_panic() {
    let config = eggress_embed::EggressConfig::from_toml_str(
        r#"
version = 1

[[listeners]]
name = "socks"
bind = "127.0.0.1:0"
protocols = ["socks5"]
"#,
    )
    .unwrap();

    let handle = eggress_embed::EggressService::new(config)
        .start_blocking()
        .unwrap();

    assert!(handle.status().readiness);

    // Drop without calling shutdown_blocking — should not panic
    drop(handle);
}

// Shutdown idempotency — calling shutdown twice must not panic.
#[test]
fn double_shutdown_does_not_panic() {
    let config = eggress_embed::EggressConfig::from_toml_str(
        r#"
version = 1

[[listeners]]
name = "socks"
bind = "127.0.0.1:0"
protocols = ["socks5"]
"#,
    )
    .unwrap();

    let handle = eggress_embed::EggressService::new(config)
        .start_blocking()
        .unwrap();

    handle.shutdown_blocking().unwrap();

    // Note: shutdown_blocking takes self by value, so a second call is
    // prevented by the type system. This test documents that invariant.
    // The Drop impl handles cleanup if shutdown wasn't called explicitly.
}

// Reload followed by shutdown completes cleanly.
#[test]
fn reload_then_shutdown_completes() {
    let config = r#"
version = 1

[[listeners]]
name = "socks"
bind = "127.0.0.1:0"
protocols = ["socks5"]
"#;

    let eggress_config = eggress_embed::EggressConfig::from_toml_str(config).unwrap();
    let handle = eggress_embed::EggressService::new(eggress_config)
        .start_blocking()
        .unwrap();

    // Reload with same config
    let result = handle.reload_toml_str(config);
    assert!(result.is_ok());
    match result.unwrap() {
        eggress_embed::ReloadOutcome::Applied { generation, .. } => {
            assert_eq!(generation, 1);
        }
    }

    // Shutdown after reload should complete cleanly
    handle.shutdown_blocking().unwrap();
}

#[tokio::test]
async fn drop_async_handle_without_shutdown_inside_runtime_does_not_panic() {
    let config = eggress_embed::EggressConfig::from_toml_str(
        r#"
version = 1

[[listeners]]
name = "socks"
bind = "127.0.0.1:0"
protocols = ["socks5"]
"#,
    )
    .unwrap();

    let handle = eggress_embed::EggressService::new(config)
        .start()
        .await
        .unwrap();
    assert!(handle.status().readiness);
    drop(handle);
}

#[tokio::test]
async fn shutdown_blocking_inside_tokio_runtime_does_not_panic() {
    let config = eggress_embed::EggressConfig::from_toml_str(
        r#"
version = 1

[[listeners]]
name = "http"
bind = "127.0.0.1:0"
protocols = ["http"]
"#,
    )
    .unwrap();

    let handle = eggress_embed::EggressService::new(config)
        .start()
        .await
        .unwrap();
    handle.shutdown_blocking().unwrap();
}

#[tokio::test]
async fn async_start_surfaces_real_bind_error() {
    let occupied = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = occupied.local_addr().unwrap();
    let config = eggress_embed::EggressConfig::from_toml_str(&format!(
        "version = 1\n\n[[listeners]]\nname = \"socks\"\nbind = \"{addr}\"\nprotocols = [\"socks5\"]\n"
    ))
    .unwrap();

    let error = match eggress_embed::EggressService::new(config).start().await {
        Ok(handle) => {
            drop(occupied);
            handle.shutdown().await.unwrap();
            panic!("occupied listener port must fail startup");
        }
        Err(error) => error,
    };
    let message = error.to_string();
    assert!(message.contains("listener bind error"), "{message}");
    assert!(!message.contains("startup channel dropped"), "{message}");
    drop(occupied);
}
