# eggress-outbound — Listener-Free Outbound Execution

The direct listener-free Rust dependency: concrete proxy-hop composition,
chain-executor construction with TLS, typed failure classification, and the
`OutboundConnector` that executes chains in-process without listeners.
`eggress-server` consumes the hop registry, executor factory, and classifier
for its listener-bound sessions; `eggress-embed` re-exports this API as its
full-service facade (`eggress_embed::outbound::*` stays source-compatible).

TCP `OutboundInfo` reports addresses only when Eggress knows they belong to
the physical transport carrying the returned stream. Direct connections and
ordinary TCP-preserving chains report the actual local and peer addresses of
hop 0 without metadata-only DNS lookup. Hop-zero pooled SSH/H2 may discard the
candidate socket, so both addresses are `None`; nested SSH/H2 is unpooled and
preserves the first-hop metadata. Unix and other non-TCP first-hop transports
may also return `None`. Missing metadata is observational and never fails a
successful connection. The additive
`DirectConnector::connect_with_options_and_metadata()` and
`ChainExecutor::execute_with_metadata()` seams preserve existing signatures
and the `BoxStream` boundary.

Physical SSH/H2 reuse is allowed only at hop 0 and within the established
policy scope. Nested hops use the supplied chain stream and are unpooled.
Eggress chain H2 registries are shared by the identity of the TLS client
configuration (bounded to 64 retained policy scopes), so per-connection server
executors preserve reuse for one TLS/trust policy without sharing connections
with another. `H2PoolKey` is not itself a complete TLS policy identity.
Explicit `local_bind` disables hop-zero SSH/H2 reuse, and explicit insecure H2
is unpooled. Pooled SSH/H2 may return `None` metadata; `Some(addr)` continues
to identify the physical transport carrying the stream.

ALPN adaptation of a caller-supplied `Arc<rustls::ClientConfig>` (e.g. when a
hop's `h2` protocol adds the H2 ALPN list to a configured override) clones the
existing `ClientConfig` and only mutates `alpn_protocols`. The
`eggress_transport_tls::client_config_with_alpn` helper is the single
authority for that adaptation: trust roots, custom CA stores, mTLS client
identity, custom verifier, and every other `rustls::ClientConfig` field are
preserved by `ClientConfig::clone()`. The outbound TLS wrapper never
rebuilds a fresh system-roots `ClientConfig` for an existing override, so
custom TLS policies survive H2 ALPN adaptation. A caller-supplied
 `tls_override` combined with a per-hop `insecure=true` request is rejected
 explicitly (no silent substitution of Eggress's default insecure verifier);
 callers that intentionally own an insecure `ClientConfig` must pass that
 config as `tls_override` without also requesting the Eggress per-hop
 insecure mode, otherwise remove `tls_override` and use Eggress's
 feature-gated insecure policy. There is no separate insecure-override field.

## Module map

| File | Role |
|---|---|
| `src/lib.rs` | Crate root; stable public facade (`OutboundConnector`, `OutboundInfo`, typed errors, `UdpAssociation`, `OUTBOUND_MAX_DATAGRAM_SIZE`, executor/helpers) |
| `src/hops.rs` | One `HopHandler` per upstream protocol + `target_to_socks_addr` (`#[doc(hidden)]` shared seam) |
| `src/executor.rs` | `OutboundExecutorOptions`, `build_chain_executor()` / `build_chain_executor_with_options()` |
| `src/classify.rs` | Single typed classifier (`ClassifiedKind`, `classify_io_kind` / `classify_connect_error` / `classify_handshake_source`, `#[doc(hidden)]`) |
| `src/connector.rs` | `OutboundConnector`, `OutboundInfo`, `OutboundRoute`, TOML/pproxy/native constructors, TCP execution (`connect_tcp*`), `associate_udp` orchestration; inline tests retained for locality |
| `src/connect_error.rs` | Typed TCP failure surface: `OutboundConnectError`/`Kind`/`Stage`, `ClassifiedFailure`, classifier adaptation, protocol-label normalization (redacted Display) |
| `src/udp.rs` | Listener-free UDP lifecycle: `UdpAssociation`, direct/SOCKS5 send/recv, resolution/conversion/accounting (`udp` feature; frozen capability, no pooling) |
| `src/compat.rs` | pproxy boundary: constructor adaptation, credential-term extraction, redaction/scrubbing (over-redaction, bracket-aware), compat error mapping (`pproxy-compat` feature) |
| `src/error.rs` | `OutboundError` (Config/Runtime/UnsupportedFeature/Internal, redacted) |

## Public API surface

### Executor (`src/executor.rs`)

```rust
// Signatures are cfg-gated per feature; see src/executor.rs:98-108 verbatim:
pub struct OutboundExecutorOptions {
    pub tls_override: Option<Arc<rustls::ClientConfig>>,
    #[cfg(feature = "extended")]
    pub shadowsocks_metrics: Option<Arc<ShadowsocksMetrics>>,
    #[cfg(feature = "ssh")]
    pub ssh_sessions: Option<Arc<SshSessionCache>>,
}

pub fn build_chain_executor(
    tls_override: Option<&Arc<rustls::ClientConfig>>,
    shadowsocks_metrics: Option<Arc<ShadowsocksMetrics>>, // Option<()> without `extended`
    ssh_sessions: Option<Arc<SshSessionCache>>,           // gated on `ssh`
) -> ChainExecutor;
pub fn build_chain_executor_with_options(options: OutboundExecutorOptions) -> ChainExecutor;
```

Handlers in fixed order: Http, HttpOnly, Socks5, Socks4,
[Shadowsocks, Trojan, WebSocket] (extended), [ShadowsocksR]
(pproxy-legacy), Raw, Unix, [Ssh] (ssh, only when a session cache is
supplied), H2, [Quic, H3] (quic). The executor also installs a TLS wrapper
using system root CAs or the `tls_client_config` override, with
ALPN-specific cached configs and per-hop insecure behavior under the
`insecure-tls` gate.

Protocol/transport-owned TLS is not wrapped twice: Trojan (`extended`) and
QUIC/H3 (hop 0) perform their own TLS handshake. `+tls` on those hops is
accepted without adding a second wrapper, and `?insecure` applies to the
owned handshake instead of the generic wrapper. A missing insecure config or
a caller-supplied `tls_override` combined with `?insecure` fails closed. All
other hops with `hop.tls` use the generic wrapper.

### OutboundConnector (`src/connector.rs`)

| Method | Description |
|---|---|
| `from_chain(chain)` | General native constructor from a compiled `ProxyChainSpec`; no TOML, no pproxy, no server/runtime types; rejects empty chains |
| `direct()` | Explicit direct connector with no proxy hops |
| `from_toml(config_toml)` (feature `toml`) | Delegate parse/version/validate/compile to `eggress-config`, then extract the first upstream's chain, record the upstream count, and drop the service config |
| `from_pproxy_uri(uri)` (feature `pproxy-compat`) | Full pproxy `__` chain → `compile_chain_to_native` (no TOML) → stored chain (fail-closed, redacted errors) |
| `connect_tcp(host, port)` | Compatibility surface: failures stay `OutboundError::Runtime` |
| `connect_tcp_detailed(host, port)` | Opt-in typed surface returning `OutboundConnectError` (`kind`/`stage`/`hop_index`/`protocol`) |
| `connect_tcp_timeout(host, port, timeout)` | Compatibility timeout: outer deadline stays `Runtime("connection timed out")` |
| `connect_tcp_timeout_detailed(host, port, timeout)` | Typed timeout: outer deadline is `Timeout`/`Deadline` |
| `associate_udp(host, port)` (feature `udp`) | Listener-free fixed-target UDP: direct or single-hop SOCKS5 |
| `associate_udp_timeout(host, port, timeout)` (feature `udp`) | Same with establishment timeout |
| `active_udp_associations()` | Live listener-free UDP count |
| `upstream_count()` / `hop_count()` | Configured upstream count / chain hop count (0 for direct) |
| `validate_outbound_config(toml)` (feature `toml`, `#[cfg(feature = "toml")]`) | Static validation, returns hop count |

`from_pproxy_uri()` preserves every `__` hop in source order. Only a single
`direct` hop takes the direct fast path; multi-hop `direct`, backward
(`+in`), or unsupported roles fail closed with redacted errors. The
connector owns the executor's SSH session state for its full lifetime:
native/TOML/`from_chain` construction uses the verified
`SshSessionCache::new()` policy, while `from_pproxy_uri()` uses
`new_compatibility()` only when both `ssh` and `pproxy-compat` are enabled.
Direct mode does not allocate SSH state.

### Strict hybrid TCP TLS (`*_with_required_hybrid`, feature `pqc`)

`from_toml_with_required_hybrid`, `from_chain_with_required_hybrid` and
`from_pproxy_uri_with_required_hybrid` require verified hybrid TLS 1.3 on
each TCP TLS proxy hop (including bare Trojan hops whose protocol owns TLS).
The supplied builder selects roots and optional client identity; existing hop
hostname and ALPN selection still apply, and a builder with no trust anchors
is rejected with the structured TLS error preserved in the `Config` message.
Only TCP TLS hops are upgraded: non-TLS hops are unchanged and plaintext hops
remain plaintext; destination/origin TLS is caller-owned. Direct routes,
chains without a TCP TLS hop, and insecure, WebSocket or QUIC/H3 hops are
rejected rather than silently ignoring the requested policy.

`from_pproxy_uri_with_required_hybrid()` is pproxy-compatibility
construction too, so its SSH hops retain the compatibility host-key policy
(unverified) while the hybrid requirement upgrades only TCP TLS hops.
Native/TOML/`from_chain` hybrid construction keeps verified known-hosts SSH
policy.

### Typed outbound errors (`OutboundConnectError`)

Same contract as the former embed surface: kinds `Timeout`, `Dns`,
`ConnectionRefused`, `NetworkUnreachable`, `HostUnreachable`,
`Authentication`, `Tls`, `Protocol`, `Policy`, `Other`; stages
`DirectConnect`, `HopConnect`, `HopHandshake`, `Deadline`.
`HopConnect` vs `HopHandshake` distinguishes proxy transport failure from
proxy-reported destination failure without string parsing. Kind/stage/hop/
protocol are diagnostic facts, not retry recommendations; callers own
retry/backoff policy and no direct fallback occurs. `Display`/`Debug` carry
only kind/stage/hop/protocol facts, never credentials, URIs, or config
snippets.

### Outbound UDP (`associate_udp`, feature `udp`)

Fixed-target connected semantics over existing UDP primitives, no hidden
listener: direct uses a family-aware wildcard bind (`0.0.0.0:0` for IPv4,
`[::]:0` for IPv6) + `connect(resolved target)`; single-hop SOCKS5 uses
`open_socks5_udp_upstream()` with per-send/recv datagram encode/decode.
Target validation via `validate_standalone_target(allow_private_egress=true)`
plus `validate_datagram_size(65535)`. Unsupported chains (HTTP, multi-hop,
composed, Shadowsocks UDP in this surface) fail with `UnsupportedFeature`,
never silent direct fallback.

## Configuration / features

| Feature | Description |
|---|---|
| `toml` | TOML construction (`eggress-config` boundary) |
| `pproxy-compat` | pproxy URI construction (`from_pproxy_uri`) |
| `udp` | Listener-free UDP (`dep:eggress-udp` only; SS/composed fail `UnsupportedFeature` in this surface) |
| `extended` | Shadowsocks, Trojan, WebSocket hops |
| `pproxy-legacy` | ShadowsocksR (`extended` + SSR framing) |
| `legacy-crypto` | Legacy Shadowsocks ciphers |
| `ssh` | SSH upstream transport; does not activate `pproxy-compat` |
| `quic` | QUIC/H3 transport and protocol |
| `insecure-tls` | Per-hop `?insecure` verifier (test-gated; never default) |

`pproxy-compat` never implies `ssh` and `ssh` never implies
`pproxy-compat`. `udp` is independent of TCP; `toml` is independent of
pproxy syntax.

## Security notes

- Outbound error paths parse hops via `eggress_pproxy_compat` and fall back
  to a scheme-agnostic last-`@`-outside-brackets scrubber that additionally
  masks `#` auth fragments; over-redaction is preferred to leakage.
- `OutboundError`/`OutboundConnectError` Display/Debug are bounded and
  redacted; no public `source()` chain.
- Verified native SSH host-key policy; compatibility policy only through the
  explicit compatibility constructors (`from_pproxy_uri` and
  `from_pproxy_uri_with_required_hybrid`) with both features enabled. Strict
  hybrid TLS covers TCP TLS hops only and does not upgrade SSH host-key
  verification.
- No proxy failure falls back to direct; private/reserved-target rules are
  enforced by the core connector; HTTP-only buffering (64 KiB) and UDP
  payloads (65535) stay bounded.

## Test coverage

| Area | Location |
|---|---|
| Classifier unit tests | `src/classify.rs` (`mod tests`) |
| HttpOnly rewrite + stream | `src/hops.rs` (`mod tests`, moved from server) |
| `from_chain` / `direct` / TOML / pproxy construction + redaction | `src/connector.rs` (`mod tests`) |
| UDP echo/relay/lifecycle | `src/connector.rs` (`mod tests`, features `udp,pproxy-compat`) |
| H2 policy scoping + custom-CA trust-boundary regressions | `src/executor.rs` (`mod tests`): `h2_pool_is_scoped_to_executor_tls_policy`, `h2_distinct_tls_policy_scopes_use_distinct_physical_connections`, `custom_ca_tls_override_survives_h2_alpn_adaptation`, `h2_pool_does_not_cross_tls_trust_policy` (fail-closed trust boundary only; pool separation is proved by `h2_pool_does_not_cross_distinct_tls_config_instances`), `h2_pool_does_not_cross_distinct_tls_config_instances`, `mtls_identity_survives_h2_alpn_adaptation`, `tls_override_plus_insecure_fails_closed` (+ `tls_override_plus_insecure_fails_closed_with_insecure_tls_feature` gated on `insecure-tls`) |
| ALPN adapter structural regressions | `eggress-transport-tls/src/client.rs` (`mod tests`): `client_config_with_alpn_returns_same_arc_when_alpn_unchanged`, `client_config_with_alpn_clones_when_alpn_differs`, `client_config_with_alpn_preserves_trust_policy`, `client_config_with_alpn_preserves_mtls_identity` |
| TLS ownership + strict-hybrid validation | `src/executor.rs` (`trojan_and_trojan_tls_hops_perform_a_single_tls_handshake`, `trojan_insecure_hop_uses_insecure_verifier_without_tls_flag`, `trojan_insecure_request_fails_closed_without_insecure_tls_feature`), `src/hops.rs` (`trojan_insecure_without_config_fails_closed`, `trojan_insecure_with_tls_override_fails_closed`), `src/connector.rs` (`required_hybrid_preserves_builder_error_cause`) |
| Typed `connect_tcp_detailed` matrix, legacy compat | `eggress-embed/tests/outbound_detailed.rs` (via re-export facade) |
| SSH session reuse/host-key/OpenSSH fixture | `eggress-embed/tests/ssh.rs` (via re-export facade) |

Run: `cargo test -p eggress-outbound`,
`cargo test -p eggress-outbound --no-default-features --features udp,pproxy-compat,toml`,
plus the required OpenSSH regression
(`EGRESS_REQUIRE_OPENSSH_TESTS=1 cargo test -p eggress-embed --locked
--no-default-features --features ssh,pproxy-compat --test ssh`).

## Reviewer gotchas

- `OutboundConnector` holds an `OutboundRoute` (direct vs `Arc<ProxyChainSpec>`
  + upstream count), never a full `RuntimeConfig`.
- `eggress-server` consumes `build_chain_executor`, `classify`, and
  `target_to_socks_addr` from here; `eggress-embed::outbound` is a pure
  `pub use eggress_outbound::*` facade.
- `eggress-udp` is absent unless the `udp` feature is selected;
  a direct `eggress-config` edge exists only under `toml`
  (`pproxy-compat` pulls `eggress-config` transitively through
  `eggress-pproxy-compat` translation ownership, intentionally retained —
  the connector still stores an `OutboundRoute`, never a `RuntimeConfig`).

## See also

- [core.md](core.md) — generic `ChainExecutor`/`HopHandler`, BoxStream, direct connector
- [server.md](server.md) — listener-bound sessions consuming this crate
- [embed.md](embed.md) — full-service facade re-exporting this API
- [transports-ssh-quic-h3.md](transports-ssh-quic-h3.md) — SSH/QUIC/H3 transport features
- [udp.md](udp.md) — UDP association lifecycle
