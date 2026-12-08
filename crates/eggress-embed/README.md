# eggress-embed

> Part of [eggress](https://github.com/eggstack/eggress) — a Rust-native, embeddable, multi-protocol proxy framework, and a self-contained alternative to Python `pproxy`.

Stable Rust embed API for embedding eggress in another Rust application. This is the public surface most downstream Rust users should depend on.

## When to use this crate

Use `eggress-embed` when you want to start, stop, reload, and inspect an eggress proxy from within your own Rust application. This crate provides the `EggressService` and `EggressConfig` types that manage the full proxy lifecycle.

## Feature flags

- `full` (default) — The complete build: `common`, `extended`, `operations`, `reverse`, `pproxy-compat`, `pproxy-legacy`, `ssh`, `quic`, and `legacy-crypto`.
- `slim` — Reduced build: `common`, `extended`, `operations`, `reverse`, `pproxy-compat`, and `pproxy-legacy`.
- `common` — Base protocol set (HTTP, SOCKS4/4a, SOCKS5, raw).
- `extended` — Adds Shadowsocks, Trojan, WebSocket, and Shadowsocks UDP relay.
- `operations` — Enable admin server and system-proxy integration.
- `reverse` — Enable reverse/backward proxy protocol.
- `pproxy-compat` — Enable pproxy URI and CLI flag translation, including
  `OutboundConnector::from_pproxy_uri()`.
- `pproxy-legacy` — Enable pproxy-compatible Shadowsocks compression.
- `legacy-crypto` — Enable legacy Shadowsocks stream ciphers.
- `quic` — Enable QUIC/H3 transport and protocol.
- `ssh` — Enable native/TOML SSH upstream transport. This feature does not
  activate `pproxy-compat`.

## Quick example

```rust
use eggress_embed::{EggressService, EggressConfig};

let config = EggressConfig::from_toml_str(r#"
    version = 1

    [[listeners]]
    name = "proxy"
    bind = "127.0.0.1:0"
    protocols = ["socks5"]
"#)?;

let handle = EggressService::new(config).start().await?;
println!("Listening on {:?}", handle.bound_addresses());
handle.shutdown().await?;
```

## Native outbound connector (no listener)

`OutboundConnector` (implementation authority in `eggress-outbound`,
re-exported here as `eggress_embed::outbound::*`) executes a configured
upstream chain in-process via `ChainExecutor`, without starting a listener.
`from_chain()` takes a compiled native chain directly; `from_toml()`
supports native TOML chains, including SSH when `ssh` is enabled.
`from_pproxy_uri()` accepts canonical `__` multi-hop chains, preserves hop
order, and fails closed on unsupported chain members instead of dropping
them:

```rust
let connector = OutboundConnector::from_pproxy_uri(
    "socks5://127.0.0.1:1080__http://127.0.0.1:8080"
)?;

let (stream, info) = connector.connect_tcp("api.example.com", 443).await?;
assert_eq!(info.hop_count, 2);
```

Requires the `pproxy-compat` feature. Protocol availability remains
feature-gated, and malformed chained input returns credential-redacted
errors. Pproxy-style SSH requires both `ssh` and `pproxy-compat`; selecting
`ssh` alone does not enable the compatibility crate. The connector owns the
reusable SSH session cache internally: native TOML uses verified known-hosts
behavior, while the explicitly compatibility-oriented constructor retains
pproxy's compatibility host-key policy.

Ordinary `connect_tcp()` / `connect_tcp_timeout()` remain the simple
compatibility API (`OutboundError::Runtime`). Detailed
`connect_tcp_detailed()` / `connect_tcp_timeout_detailed()` share the same
single execution and return `OutboundConnectError` with stable
`kind()` / `stage()` / `hop_index()` / `protocol()` facts for
embedding/routing policy:

```rust
match connector.connect_tcp_detailed("example.invalid", 443).await {
    Err(error) if error.kind() == OutboundConnectErrorKind::Dns => { /* route policy */ }
    Err(error) => { /* generic failure */ }
    Ok(_) => { /* connected */ }
}
```

Kind, stage, hop, and protocol are diagnostic facts, not retry
recommendations; callers own retry/backoff policy and no direct fallback
occurs on proxy failure. `HopConnect` vs `HopHandshake` distinguishes proxy
transport failure from proxy-reported destination failure. Display/Debug are
bounded and credential-safe.

## Documentation

- [Workspace README](https://github.com/eggstack/eggress/blob/main/README.md)
- [Embed API](https://github.com/eggstack/eggress/blob/main/docs/EMBED_API.md)
- [Architecture](https://github.com/eggstack/eggress/blob/main/architecture/overview.md)
- [Release process](https://github.com/eggstack/eggress/blob/main/docs/release/RELEASE_PROCESS.md)

## License

MIT OR Apache-2.0
