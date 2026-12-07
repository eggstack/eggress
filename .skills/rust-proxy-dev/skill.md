---
name: rust-proxy-dev
description: The general protocol, transport, and relay surface: new inbound or outbound protocols, transport wrappers, byte-relay behaviour, and outbound chain composition. Load first for work that spans `eggress-relay`, `eggress-outbound`, or the protocol crates.
---

# Rust Proxy Development

## When to use
Use when implementing new proxy protocols, transport wrappers, or modifying core relay/chain behavior.

## Byte relay ownership
- `eggress-relay` owns the generic single-task bidirectional copy engine
  (explicit `HalfClosePolicy::Drain` default vs `DrainFor`, rich
  `RelayReport`/`RelayFailure`, no spawned tasks, no `Send`/`'static`/`BoxStream`
  bounds). Reuse it directly for raw Tokio duplex streams.
- `eggress-core::relay` is the compatibility facade preserving historical
  server behavior (64 KiB buffers, one-second bounded drain, collapsed
  `TerminationReason::Error`). `eggress-server` stays on the facade; do not
  change the server drain policy inside an engine refactor.
- Deep dive: `architecture/relay.md` (engine) + `architecture/core.md` (facade).

## Key conventions
- Edition 2021, MSRV 1.89, `unsafe_code = "deny"` everywhere
- Async runtime: Tokio. Errors: `thiserror`. CLI: `clap` derive.
- Streams are boxed at protocol/transport boundaries (`BoxStream`) — never propagate generic stream types
- If a listener-free TCP API reports socket metadata, capture `local_addr()` / `peer_addr()` before boxing and pass a small metadata value alongside `BoxStream`. `Some(addr)` must belong to the physical transport carrying the returned stream; pooled hop-zero SSH/H2 may require `None`. Nested SSH/H2 is unpooled and retains first-hop metadata. Do not add metadata-only DNS resolution or make metadata query failures fail a successful connect. Keep non-TCP metadata absent unless its transport already exposes truthful `SocketAddr` values.
- Physical SSH/H2 reuse is allowed at hop 0. Nested SSH/H2 must use the supplied chain stream until a route-prefix-scoped reuse identity exists.
- Pool/cache lifetime is part of physical connection identity. Eggress H2
  pooling uses a bounded TLS client-config identity scope (including trust
  overrides); `H2PoolKey`
  alone is not a complete TLS policy identity. Explicit hop-zero `local_bind`
  disables SSH/H2 reuse, and explicit insecure H2 remains unpooled.
- ALPN adaptation of an existing `Arc<rustls::ClientConfig>` must use
  `eggress_transport_tls::client_config_with_alpn`, which clones the
  underlying `rustls::ClientConfig` via `ClientConfig::clone()` and only
  mutates `alpn_protocols`. Trust roots, custom CA stores, mTLS client
  identity, custom verifier, and every other `rustls::ClientConfig` field
  are preserved by `ClientConfig::clone()` and survive the adaptation. The
  outbound TLS wrapper must never rebuild a fresh system-roots
  `ClientConfig` as a fallback when an override is already present. A
  caller-supplied `tls_override` combined with per-hop `insecure=true` is
  rejected explicitly (no silent substitution).
- No C deps, no OpenSSL, no `build.rs` files

## SSR/legacy Shadowsocks handling

Legacy stream ciphers are an explicit compatibility-only path. The
feature-gated `legacy-crypto` implementation uses maintained RustCrypto
primitives for the supported pproxy 2.7.9 inventory subset, EVP_BytesToKey,
stateful TCP framing, OTA HMAC framing, and PacketCipher-style UDP packets.
It is separate from native Shadowsocks AEAD and rustls TLS:

- `LegacyMethodUnsupported` error variant — produced when the optional path is
  off, or when a method outside the implemented inventory is requested. The
  inventory is complete for pproxy 2.7.9, including `cast5-cfb`, `idea-cfb`,
  `rc2-cfb` and `seed-cfb` (SEED is an in-tree port, not a crate). Modern AEAD
  coverage is `aes-128-gcm`, `aes-192-gcm`, `aes-256-gcm`, and
  `chacha20-ietf-poly1305`.
- `PproxyPlugin` — closed enum for `plain`, `origin`, `http_simple`, `tls1.2_ticket_auth`, `verify_simple`, and `verify_deflate`.
- `ssr_connect()` / `ssr_accept()` — SOCKS-address framing with optional prefix and ordered plugin adapters.
- `is_legacy_method()` in `eggress-protocol-shadowsocks::method` — detects known legacy methods.

## SSH upstream transport

SSH is an optional upstream transport behind the `ssh`
feature. It uses `eggress-transport-ssh` and `russh` with no C/OpenSSL
dependency; the workspace MSRV is therefore 1.89. Default and `common` builds
must remain SSH-free, and SSH remains upstream-only (listener forms fail with a
structured diagnostic).

The transport implements pproxy 2.7.9's password and `:private-key-path`
credentials, direct TCP and Unix channels, chained SSH hops, cached sessions,
keepalive, and explicit remote TCP forwarding. It uses `russh` (no
C/OpenSSL dependency). SSH remains upstream-only (listener forms fail with a
structured diagnostic).

`SshSessionCache::new()` verifies native callers against known_hosts, while
`new_compatibility()` accepts all server host keys solely for the explicit
pproxy compatibility path. Keep that exception isolated and warning-visible;
never weaken native/TOML embedding because compatibility features are enabled.
Do not add remote commands, SFTP, agent forwarding, or unbounded forwarding.
Redact passwords in errors and diagnostics. Verify against the OpenSSH fixture
with:
`cargo test -p eggress-transport-ssh --test openssh`.

`eggress-outbound::OutboundConnector` (re-exported as
`eggress-embed::outbound::OutboundConnector`) owns the reusable cache: native
`from_toml()`/`from_chain()` uses verified state, and `from_pproxy_uri()`
uses compatibility state only when both `ssh` and `pproxy-compat` are selected.
The facade regression is exercised through a required local OpenSSH fixture:
`EGRESS_REQUIRE_OPENSSH_TESTS=1 cargo test -p eggress-embed --locked
--no-default-features --features ssh,pproxy-compat --test ssh -- --nocapture`.
Only genuinely missing OpenSSH tools may produce an optional local skip; once
the tools are present, fixture setup and readiness failures must fail the test.

## Adding a new protocol

### 1. Protocol detection
Add a `ProtocolDetector` implementation in `eggress-core/src/detect.rs`. Detectors run in order — the first match wins. Mixed-protocol listeners are the norm.

### 2. Server handler
Create the protocol module under `crates/eggress-protocol-<name>/`:
- `src/lib.rs` — module re-exports
- `src/detect.rs` — protocol detection
- `src/server.rs` — server-side handshake (accept inbound connection, produce `AcceptedSession`)
- `src/client.rs` — client-side handshake (connect to upstream, produce `BoxStream`)
- `src/error.rs` — error types

Follow the pattern in `eggress-protocol-socks/` or `eggress-protocol-http/`.

### 3. Chain integration
The generic chain executor in `eggress-core/src/chain.rs` folds over hops with protocol-specific handlers. Concrete hop handlers are registered in `eggress-outbound` (`crates/eggress-outbound/src/hops.rs` + factory in `src/executor.rs`); `eggress-server` consumes that factory. You must:
- Validate chain capabilities (`UdpRelayCapability` for UDP, similar for other protocols)
- Implement the hop handler that takes a stream to the hop and produces a stream to the next target
- Register the handler in the outbound factory in fixed order (do not create a second registry in the server)

### 4. Registration
- Add the protocol variant to `ProtocolId` enum in `eggress-core/src/lib.rs`
  (runtime dispatch) and map syntax via `ProtocolId::from_protocol_spec()`
  (exhaustive; `HttpOnly`→`Http`, `Unix`→`Raw`, `Ssh` upstream-only errors,
  `Echo`/`Reverse` are runtime-only with no syntax counterpart)
- Register the detector in the appropriate listener setup
- Add URI scheme handling in `eggress-uri/` via the canonical
  `ProtocolSpec::canonical_name()` / `ProtocolSpec::parse_name()` path
  (`FromStr`/`Display` delegate; `all_variants()` for exhaustive tests).
  Reuse `eggress-uri::syntax` lexical primitives
  (`split_chain_hops`, `split_once_outside_brackets`,
  `find_userinfo_separator`, `parse_host_port`, `split_userinfo`,
  `format_host`) — do not reimplement bracket-aware splitting or `@`
  scanning. Compatibility-only tokens (`bind`, `listen`, `backward`,
  `rebind`, `https`, `direct`, `redir`, `echo`, `in`, fixed targets,
  plugins) stay in `eggress-pproxy-compat`, never in the native AST.

### 5. Advanced transport considerations
For H2, WebSocket, or raw tunnel transports, see `.skills/advanced-transports/skill.md` for specialized guidance. All intermediate-hop handlers (WS, Raw, H2) are stream-consuming — they perform handshake over the prior-hop stream provided by the chain executor. Chain entries (socks5→ws, http→ws, socks5→raw, http→raw, socks5→h2, http→h2) are classified as `drop_in`.

## Listener types

### Standard TCP listener
Binds to a TCP socket. Configured via `[[listeners]]` with `bind = "host:port"`.

### Transparent TCP listener (Linux)
Intercepts connections redirected by iptables/nftables. Extracts original destination via `SO_ORIGINAL_DST`.
- Config: `[listeners.transparent]` with `enabled = true`, `protocol = "redir"`
- Platform: Linux only, requires `CAP_NET_ADMIN` or root
- Source: `crates/eggress-server/src/listener/transparent.rs`
- Platform capability model: `crates/eggress-runtime/src/platform.rs`

### Unix domain socket listener
Listens on a filesystem socket path for local-only deployments.
- Config: `[listeners.unix]` with `path`, `unlink_existing`, `mode`
- Platform: Unix only (Linux, macOS, BSDs)
- Source: `crates/eggress-server/src/listener/unix.rs`

## Testing
- Unit tests in the protocol crate
- Integration tests in `crates/eggress-runtime/tests/`
- Interoperability tests in `crates/eggress-cli/tests/`
- Oracle scenario schema: TOML files under `crates/eggress-testkit/tests/oracle/scenarios/` define declarative test scenarios with `client_actions` (e.g., Socks5TcpConnect, HttpConnect), `expected_observations`, and `composition_id` mapping to A2 composition matrix entries. Schema version 1, validated by `cargo test -p eggress-testkit --test oracle_scenario_files`
- Always run: `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --all -- --check`

## Exit codes, diagnostics, and ops surface

See `.skills/cli-ops/skill.md` for the ten stable exit codes
(`eggress-pproxy-compat::exit_codes`), `DiagnosticCode` /
`StructuredDiagnostic`, `PproxyCheckOutput`, the native subcommands
(`route`, `upstream test`, `pproxy translate|check|run`,
`system-proxy inspect`), admin endpoints, metrics, and system-proxy rules.

## Verification checklist
- [ ] `cargo check --workspace` passes
- [ ] `cargo test --workspace` passes
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` clean
- [ ] `cargo fmt --all -- --check` clean
- [ ] No new `unsafe` code
- [ ] Credentials never logged (use redacted Display)
- [ ] Bounded parsers/handshake timeouts
- [ ] Capability classifier reflects actual wire compatibility (not just internal code existence)
- [ ] Active capability manifest status/evidence and the practical matrix are
      updated together when a compatibility claim changes

## Embed API (eggress-embed)

For embedding eggress in another Rust process, use the `eggress-embed` crate.
Full lifecycle plus listener-free `OutboundConnector` guidance lives in
`.skills/embed-outbound/skill.md` (authority: `eggress-outbound`, facade:
`eggress-embed::outbound`); the summary below is a pointer only.

- `EggressConfig::from_toml_str()` / `from_toml_file()` — parse and validate config
- `eggress-config::validate_and_compile_toml` is the canonical TOML
  parse/version/validate/compile authority. `EggressConfig::from_toml_str`
  adapts its errors and stores compiled `RuntimeConfig` (canonical) + source
  TOML (ancillary); outbound performs only outbound-specific post-compilation
  checks.
- `EggressService::new(config).start_blocking()` — in-memory blocking start (no temp file, `_config_path=None`), returns `EggressHandle`
- `EggressService::new(config).start().await` — async start within a Tokio runtime
- `handle.bound_addresses()` — discover listener ports (supports port-0)
- `handle.status()` — generation, readiness, uptime, active connections
- `handle.metrics_text()` — Prometheus metrics without HTTP
- `handle.reload_toml_str()` — hot-reload routing/upstreams
- `handle.shutdown()` / `shutdown_blocking()` — graceful shutdown
- `OutboundConnector::from_chain()` — compiled native `ProxyChainSpec`
  directly (no TOML, no pproxy, no server/runtime types; rejects empty
  chains); `direct()` is the explicit no-hop alternative
- `OutboundConnector::from_pproxy_uri()` — one pproxy remote expression via
  direct native `compile_chain_to_native()` (typed `PproxyChain` →
  `ProxyChainSpec`, no TOML string; `__` order preserved, no listener,
  fail-closed, redacted errors; `pproxy-compat` feature)
- `OutboundConnector::connect_tcp()` / `connect_tcp_timeout()` — compatibility
  surfaces (`OutboundError::Runtime`); execute the compiled chain in-process
  via `ChainExecutor` through one shared `connect_tcp_inner()`
- `OutboundConnector::connect_tcp_detailed()` /
  `connect_tcp_timeout_detailed()` — opt-in typed `OutboundConnectError`
  (`kind()`/`stage()`/`hop_index()`/`protocol()`, credential-safe
  Display/Debug, no `source()` chain); same single execution as legacy.
  Classify via `eggress-outbound::classify` (type-downcast only, never message
  strings); `HopConnect` vs `HopHandshake` distinguishes transport from
  proxy-reported failures; outer deadline is `Timeout`/`Deadline`.
  Implementation authority is `eggress-outbound`; `eggress-embed::outbound`
  is a `pub use` facade.

See `docs/EMBED_API.md` for full reference.

### pproxy-style binary

- `pproxy` binary target in `eggress-cli` — pproxy-style translator and runtime wrapper; the frozen executable surface is strictly gated before startup
- Source: `crates/eggress-cli/src/pproxy_main.rs` — raw arg parsing (not clap), delegates to `PproxyArgs::parse()` → `translate_pproxy_args()`
- Strict executable flags: `-l`, `-r`, `-ul`, `-ur`, `-b`, `-a`, `-s`, `-d`, `-v`, `--ssl`, `--pac <path>`, `--test <target>`, `--sys`, `--daemon`, `--reuse`, `--get <path,file>`, `--auth <seconds>`, `--version`, `-h/--help`. `-d` and `-v` are repeatable count actions, including clustered forms.
- Positional URIs, `--listen`/`--remote` aliases, `--log`, and `--rulefile` are not pproxy 2.7.9 executable options and must fail before startup. Migration-only translation helpers may retain separate extension handling.
- `--help` prints comprehensive flag reference; `--version` prints `eggress-pproxy-compat {VERSION}`
- The compatibility URI AST preserves combined protocol tokens, modifiers,
  fragment auth, local binding, fixed targets, plugins, raw rules, and the
  original URI. Translation must diagnose fields that are parsed but not
  runtime-supported, and must redact credentials in all diagnostics.
- `--pac`, `--test`, and `--get` consume exactly one value. Their values remain
  owned by the option. PAC and valid `PATH,FILE` GET values use the admin
  server; TEST passes its exact URL-shaped target to the native upstream test
  from both compatibility execution entry points and never starts listeners.
- PAC and `-v/-vv/-vvv` are supported with compatibility warnings: PAC maps to
  the admin route, while verbosity selects Rust tracing defaults (`debug` for
  one or two occurrences, `trace` for three or more) unless `RUST_LOG` is set.
- `-d` selects a debug-level default tracing filter via the shared
  `PproxyArgs::default_log_level` helper. It is independent of `-v` and
  `--daemon`; Python traceback bytes are not reproduced and no per-session
  failure presentation lives in runtime (generic `connection completed` log
  only). Explicit `RUST_LOG` remains authoritative.
- `--sys` is supported in pproxy compatibility mode through the existing
  system-proxy backend. It applies after listener bind, prefers a local
  SOCKS5 listener over HTTP, and restores captured settings on shutdown or
  failed startup. Native `eggress system-proxy` commands retain their own
  explicit semantics.
- `--daemon` is fatal unless the optional `pproxy-daemon` feature is enabled;
  that feature uses a Linux safe re-exec after validation, with the child
  owning runtime signals and system-proxy rollback. Do not add unsafe daemon
  forks or a second lifecycle manager.
- `--auth <seconds>` enables bounded, process-local source-IP authentication
  reuse when listener credentials are configured. Native mode never enables
  this cache implicitly.
- `-v/-vv/-vvv` maps to RUST_LOG defaults: 0→info, 1-2→debug, 3+→trace
  (saturating). No per-session connection-event or traffic-stat presentation
  path exists; the contract is log-level translation only (supported
  difference, locked by `default_log_level` unit tests plus standalone/nested
  process tests on deterministic debug/trace markers).
- Both the standalone `pproxy` binary and `eggress pproxy run` apply the
  same fail-closed policy through the shared gate. Unknown, unsupported,
  and non-equivalent options cannot start a partial service from either
  entry point.
- `python -m pproxy` and the installed console script use the same native
  parser/action contract: `--auth`/`--sys` reach the supervisor as typed
  `CompatibilityRuntimeHooks`, while `-d`/`-v` are resolved as facade logging
  via `default_log_level()` before startup and never enter the supervisor.
  Do not reimplement those semantics in Python.
- Startup banner prints version, listeners, remotes, UDP, TLS, PAC to stderr
  from typed `PproxyArgs` fields (`udp_listen`, `ssl`, `pac`, ...), never by
  scanning the legacy `known_unsupported` string bucket (kept populated for
  back-compat only).
- Tests: `cargo test -p eggress-cli --test pproxy_binary` and
  `cargo test -p eggress-cli --test pproxy_run_process`

Compatibility runtime notes:
- `httponly` is an upstream HTTP request adapter, not a listener protocol.
- `echo` is an explicit TCP/UDP listener mode and is not enabled by unrelated
  native listener defaults.
- Brace-delimited raw/tunnel fixed targets are bounded listener/upstream forms;
  they do not imply general multi-hop UDP support.
- Unix upstreams are TCP-only and compile to a stable unsupported-platform error
  on Windows. Local source binds are per-connection socket options.

## Python bindings (eggress-python)

For Python embedding (PyO3 bindings, the `python/eggress` package, the
`eggress.pproxy` migration helpers, packaging, and namespace rules), see
`.skills/python-bindings/skill.md`. The `eggress` wheel ships only the
`eggress` package; top-level `import pproxy` belongs to the separate
`eggress-pproxy-compat` distribution.
