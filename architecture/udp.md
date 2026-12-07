# eggress-udp

`crates/eggress-udp/src/`

UDP association management, relay, upstream forwarding, and standalone relay modes.

## Module Map

| Module | Role |
|---|---|
| `lib.rs` | Crate root; re-exports `flow::*` and `udp_capability::*`; defines `UdpMode` enum |
| `assoc.rs` | `UdpAssociation` and `UdpAssociationMeta`: ownership, lifecycle, client pinning |
| `registry.rs` | `UdpAssociationRegistry`: bounded global/per-listener association tracking |
| `relay.rs` | `udp_relay_loop`: main SOCKS5-UDP-ASSOCIATE relay path; `RelayCleanupGuard` |
| `standalone_scaffold.rs` | `Session` + `StandaloneWire`: the shared accept/reap/pump driver both standalone relays run on — response channel, flow table, reaper tick, flow lifecycle, and the four receive loops |
| `standalone.rs` | `standalone_udp_relay`: pproxy-compatible standalone UDP relay (wire adapter only) |
| `standalone_shadowsocks.rs` | `shadowsocks_standalone_udp_relay`: standalone AEAD-encrypted UDP relay, wire adapter only (feature-gated) |
| `flow.rs` | `UdpFlowKey`, `UdpFlowKind`, `TargetFlowEntry`, `ClientFlowState`; per-target flow management |
| `direct.rs` | `UdpTargetFlow`: connected UDP socket per target for direct forwarding; `resolve_target` / `select_resolved_addr` apply `allow_private_egress` to the answers of the single lookup |
| `hop.rs` | `UdpHopStack`, `UdpHop`: transport-neutral encode/decode for nested datagrams |
| `composed.rs` | `open_composed_udp_upstream`: multi-hop SOCKS5+Shadowsocks composition |
| `upstream_socks5.rs` | `open_socks5_udp_upstream`: TCP control + SOCKS5 handshake + UDP ASSOCIATE client |
| `udp_capability.rs` | `udp_capability`, `UdpRelayCapability`: chain classification for UDP support |
| `codec.rs` | `decode_packet`: size-gated wrapper around `socks5::udp_codec` |
| `security.rs` | `validate_target`, `validate_standalone_target`, `validate_datagram_size` |
| `limits.rs` | `UdpLimits`: all configurable bounds |
| `metrics.rs` | `UdpMetrics`: atomic counters for relay, standalone, and upstream paths |
| `error.rs` | `UdpError`: structured error enum |
| `testkit.rs` | `start_udp_echo_server`, `Socks5UdpTestServer`: integration test helpers |

## UdpMode Enum (`lib.rs:25-31`)

| Variant | Description |
|---|---|
| `Socks5UdpAssociate` | SOCKS5 UDP ASSOCIATE from inbound SOCKS5 clients (default) |
| `StandalonePproxyUdp` | Standalone pproxy-compatible UDP relay (SOCKS5-framed, no TCP control) |
| `ShadowsocksUdp` | Standalone AEAD-encrypted Shadowsocks UDP relay |
| `Echo` | Explicit UDP echo listener |
| `FixedTarget` | Explicit fixed-target UDP listener |

## Association Lifecycle

### Create

`UdpAssociationRegistry::create_association()` acquires write lock, checks `max_associations_global` then `max_associations_per_listener`, generates monotonic ID via `AtomicU64`, inserts `Arc<UdpAssociation>`, returns clone.

`UdpAssociation` (`assoc.rs`): `id`, `meta` (listener, TCP peer, identity, generation, creation time, `Mutex<Instant>` last_activity, `Mutex<Option<SocketAddr>>` pinned client), `state: AtomicBool`, `cancel: CancellationToken`, `closed_notify: Notify`.

### Relay

`udp_relay_loop` runs as a tracked task in `tokio::select!`:

- `idle_tick`: checks `last_activity().elapsed() >= idle_timeout`; breaks on expiry, records `association_timeouts`.
- `target_cleanup_tick`: `reap_idle_flows()` evicts entries exceeding `target_idle_timeout`, aborts recv tasks, cancels SOCKS5 control connections.
- `relay_socket.recv_from()`: `pin_client_addr()` -> `touch()` -> `handle_client_datagram()`.
- `response_rx.recv()`: `encode_socks5_udp_datagram()` -> `relay_socket.send_to(client_addr)`.
- `cancel.cancelled()`: break.

`handle_client_datagram` per-packet:
1. `decode_packet()` (SOCKS5 UDP codec + size check).
2. `validate_standalone_target()` (literal-target security gate).
3. `routing.route(&RouteRequest { transport: TransportKind::Udp, ... })`.
4. `SelectedRoute::Direct`: create/reuse `UdpTargetFlow` (post-DNS policy applies
   to domain targets here), send.
5. `SelectedRoute::Upstream`: classify via `udp_capability(&chain)`:
   - `SupportedSocks5`: create/reuse `Socks5UdpTargetFlow`.
   - `SupportedShadowsocks` (feature-gated): create/reuse `ShadowsocksUdpTargetFlow`.
   - `SupportedComposed`: create/reuse `ComposedUdpTargetFlow`.
   - `UnsupportedProtocol` / `UnsupportedMultiHop`: drop + `record_dropped()`.
6. `RouteError::Rejected`: drop + `record_dropped()`.

Activity touch points: valid client datagrams, occupied flow entry reuse. Rejected packets do NOT touch.

### Close / Every Removal Path

1. **Normal exit** (idle timeout or cancel): loop breaks -> abort recv tasks -> cancel SOCKS5 controls -> `association.close()` -> `cleanup_guard.disarm()` -> `registry.remove(id).await`.
2. **Abort/panic**: `RelayCleanupGuard` `Drop` fires: `record_association_closed()`, `association.close()`, spawns async `registry.remove()` or falls back to `try_remove_now()`.
3. **TCP control close**: stream EOF -> cancel token -> breaks relay loop.
4. **Runtime shutdown**: `registry.close_all()` drains all, `udp_tasks.close()` prevents spawns, grace timeout waits.

Every path removes from registry, ensuring `active_count()` returns to zero.

## Datagram Path Walkthrough

### Direct

```
Client -> recv_from() -> pin/touch -> decode_packet() -> validate_standalone_target()
  -> routing.route() -> SelectedRoute::Direct
  -> UdpTargetFlow::new(target, "127.0.0.1:0") [bind+connect+DNS]
  -> flow.send(payload) [socket.send()]
  -> recv task: socket.recv() -> try_send(ResponseMsg)
  -> response_rx -> encode_socks5_udp_datagram() -> send_to(client_addr)
```

Standalone UDP owners maintain an exact `total_target_flows` aggregate beside
the client map. Admission reads that `usize` in O(1); successful insertion,
idle reaping, client removal, and shutdown each adjust it exactly once. The
aggregate is local to the owner task (including the feature-gated Shadowsocks
standalone owner), so it does not introduce an eventually consistent atomic or
global buffer/state pool.

### Upstream SOCKS5 Single-Hop

```
-> udp_capability(&chain) == SupportedSocks5
-> open_socks5_udp_upstream() [upstream_socks5.rs]:
     TCP connect -> SOCKS5 method+auth -> UDP ASSOCIATE cmd
     -> bind UDP (requested `udp_bind`, family-corrected to the relay
        via `effective_udp_bind`; IPv6 relays use `[::]:0`)
     -> spawn control keepalive (300s read timeout)
-> Socks5UdpTargetFlow::send():
     encode_socks5_udp_datagram(target, payload) -> udp_socket.send_to(relay_addr)
-> recv task: decode_socks5_udp_datagram() -> verify target -> try_send()
```

### Composed Multi-Hop

```
open_composed_udp_upstream() [composed.rs:33-124]:
  UdpHopStack::from_chain() -> validate all hops SOCKS5/Shadowsocks
  for each hop (last to first):
    SOCKS5: open_socks5_udp_upstream() -> relay_addr, control_task
    Shadowsocks: resolve endpoint -> bind UDP (outermost only)
  return ComposedUdpTargetFlow { socket, stack, relay_targets, outer_relay_addr }

Encoding (destination inward, hop.rs:135-154):
  hop[N-1].encode(target, payload) -> hop[N-2].encode(relay, frame) -> ... -> hop[0].encode(relay, frame)

Decoding (outer first, hop.rs:158-171):
  hop[0].decode(packet) -> hop[1].decode(inner) -> ... -> (target, payload)
```

## Routing Integration

Every datagram routed via `RouteService::route()` (full selection, not just `decide()`):
- `SelectedRoute::Direct { reason: Normal/DirectFallback }` -- forward direct.
- `SelectedRoute::Upstream { upstream, chain, pending_lease }` -- classify and forward or reject.
- `RouteError::Rejected` -- drop.
- Route rules match `transport = "udp"` (`MatchExpr::Transport(TransportKind::Udp)`).
- Reload: existing flows keep selected upstream until idle; new flows use latest snapshot; rule changes take effect next datagram.

## Security Model

### Client Pinning

First valid packet pins `SocketAddr`; mismatches return `ClientAddressMismatch`. Rejected packets do NOT touch (do not extend lifetime). Controlled by `client_pin` (default: `true`).

### Target Validation (`security.rs`)

`validate_standalone_target(target, allow_private_egress)` rejects: multicast,
broadcast, unspecified, and port zero always, and loopback plus any
private/reserved address when `!allow_private_egress`. Classification is the
shared `eggress_core::connector::is_reserved_or_private_ip` (RFC 1918, link-local,
CGNAT, documentation/benchmarking, IPv4-mapped forms, unique-local IPv6, NAT64,
6to4, Teredo, ORCHID, and the other special-purpose ranges listed there), so the
UDP gate cannot drift from the TCP DNS-rebinding gate.

A domain target carries no address at validation time, so the policy is enforced
post-DNS by `direct::resolve_target(target, allow_private_egress)`:

1. one `tokio::net::lookup_host` call collects **all** answers (no second
   lookup);
2. with `allow_private_egress` the first answer is used unchanged (pproxy
   compatibility);
3. otherwise every answer is filtered through `is_reserved_or_private_ip` and
   the first permitted address is connected;
4. if no answer is permitted, `UdpError::PrivateEgressBlocked` is returned before
   a socket is connected, and the call site records the dropped/rejected metric.

`UdpTargetFlow::new` takes the same `allow_private_egress` flag; the standalone
SOCKS5, SOCKS5 UDP ASSOCIATE, and standalone Shadowsocks relays all pass their
configured value, so a private-resolving domain can no longer bypass the
literal-target check.

`validate_datagram_size(size, max_size)` is a standalone helper; `decode_packet()` enforces size limit at codec level.

### Bounds

| Limit | Default |
|---|---|
| `max_associations_global` | 1024 |
| `max_associations_per_listener` | 256 |
| `max_targets_per_association` | 64 |
| `max_datagram_size` | 65535 |
| `idle_timeout` | 60s |
| `target_idle_timeout` | 30s |
| `max_standalone_flows` | 0 (falls back to `max_associations_global`) |

## Listener-free outbound UDP (`eggress-embed::outbound`)

Fixed-target associations without a listener, built directly over the same
primitives (no hidden SOCKS listener):

- Direct: wildcard `UdpSocket` (`0.0.0.0:0` / `[::]:0` selected from the
  resolved destination family) connected to the resolved target. IPv4 and
  IPv6 loopback both work where the host provides IPv6.
- Single-hop SOCKS5: `open_socks5_udp_upstream()` + per-datagram
  `encode_socks5_udp_datagram` / `decode_socks5_udp_datagram`. The
  effective local bind is family-corrected against the negotiated relay
  (`effective_udp_bind` / `wildcard_udp_bind_for_relay` in
  `upstream_socks5.rs`); IPv6 relays bind `[::]:0`.
- Validation: `validate_standalone_target(allow_private_egress=true)` +
  `validate_datagram_size(65535)`; DNS failures surface as `Runtime(dns ...)`.
- Unsupported (HTTP, multi-hop, composed, Shadowsocks in this surface):
  `UnsupportedFeature`, never silent fallback.
- Lifecycle: `send/recv/send_timeout/recv_timeout/close/wait_closed`,
  idempotent close, drop decrements `OutboundConnector::active_udp_associations()`
  and aborts the SOCKS5 control keepalive. See `architecture/embed.md`.

## Unsupported Chains Policy

`udp_capability()`: 

| Chain | Result |
|---|---|
| Empty hops | `UnsupportedProtocol { "direct" }` |
| Single SOCKS5 | `SupportedSocks5` |
| Single Shadowsocks (with creds) | `SupportedShadowsocks { method, password }` (missing creds → `UnsupportedProtocol { "Shadowsocks (missing credentials)" }`; SSR → `UnsupportedProtocol { "ShadowsocksR" }`) |
| Single non-UDP protocol | `UnsupportedProtocol { name }` |
| Multi-hop all SOCKS5/Shadowsocks-with-creds | `SupportedComposed` |
| Multi-hop any non-UDP | `UnsupportedMultiHop` |

Unsupported chains are explicitly rejected with metrics. No silent fallback to direct -- fallback is routing-engine policy. `udp_capability_from_chain()` is the `classify_upstream_chain`-backed alias of `udp_capability()`.

## Metrics Bridge

`UdpMetrics` (`metrics.rs:4-38`) atomic counters:

| Group | Key Counters |
|---|---|
| Association | `associations_active/total`, `association_timeouts`, `association_failures` |
| Datagram | `packets_up/down`, `bytes_up/down` |
| Drop | `dropped_packets`, `dropped_encode_errors`, `dropped_send_errors`, `dropped_response_channel_full` |
| Target flow | `target_flows_active/total`, `decode_errors` |
| Upstream | `upstream_associations_active/total`, `upstream_packets_up/down`, `upstream_failures`, `unsupported_upstream_total` |
| Standalone | `standalone_flows_active/total`, `standalone_packets_in/out`, `standalone_malformed/rejected_datagrams`, `standalone_flow_reaps` |

Bridged via `MetricsRegistry::set_udp_metrics()` (`eggress-metrics/src/udp.rs`); `/-/udp` admin endpoint exposes active/flow gauges.

## Test Coverage

### Unit Tests (210, `cargo test -p eggress-udp --lib`)

`assoc.rs`: create, close, idempotency, touch, pin. `registry.rs`: create/get/remove, limits, close_all, slot reuse. `relay.rs`: echo, pin reject, route reject, metrics, cancel, idle timeout, flow create/reuse/eviction, registry cleanup, double-close, composed/Shadowsocks upstream, private-domain drop and permissive allow for the direct path. `standalone.rs`+`standalone_shadowsocks.rs`: echo, reject, metrics, flow reuse, limits, timeout, malformed, decode error, wrong password, private-domain drop with `allow_private_egress = false`. `flow.rs`: address equivalence (IPv4/v6/domain/mapped), endpoint resolution. `direct.rs`: echo, metrics, encode format, post-DNS filtering (`select_resolved_addr` mixed/invalid answers, private-domain drop, permissive allow, public resolution under a restrictive policy). `hop.rs`: nested encode/decode, non-UDP rejection. `codec.rs`: size limits. `security.rs`: all validation paths including CGNAT/NAT64/6to4/Teredo literals. `udp_capability.rs`: all chain combinations. `upstream_socks5.rs`: wire format, credential limits, error labels. `metrics.rs`: all counters.

### Crate Integration Tests (`crates/eggress-udp/tests/`)

`udp_integration.rs`, `socks5_upstream.rs`, `standalone_udp.rs` (including
private-domain drop with `allow_private_egress = false` and the permissive
default).

### Runtime Tests (`crates/eggress-runtime/tests/`)

`udp.rs` (26 tests): full runtime SOCKS5 UDP ASSOCIATE lifecycle, standalone modes, registry cleanup, metrics, advertise IP. `udp_upstream.rs` (9 tests): upstream SOCKS5 flow, shutdown drain, composed chain, target idle timeout.

## Reviewer Gotchas

1. **`validate_target` vs `validate_standalone_target`**: `validate_target` is stricter (always rejects loopback). Relay/standalone paths use `validate_standalone_target` which respects `allow_private_egress`.
2. **Duplicate helpers**: `socks_to_target_addr`, `target_to_socks_addr`, `socks_addr_equivalent` still exist twice, as public functions in `flow.rs` and as private copies in `relay.rs`. The standalone relays share the `flow.rs` versions.
3. **`RelayCleanupGuard`** prevents permanent slot exhaustion from aborted/panicked relay tasks.
4. **Response channel bounded at 256**: overflow drops silently with `record_dropped_response_channel_full()`.
5. **Standalone has no client pinning**: any client address can send to any target.
6. **Flow key includes upstream_id**: different upstreams for same target get separate flows.
7. **SOCKS5 control keepalive** reads 1 byte with 300s timeout; upstream close tears down flow.
8. **Domain targets are enforced post-DNS**: `validate_standalone_target` can only judge literal shapes, so the private-egress decision for a domain happens in `direct::resolve_target` from the answers of the one `lookup_host` call. Do not add a second resolution or filter only the first answer.
8. **`max_standalone_flows = 0`** falls back to `max_associations_global`.
9. **Feature-gated Shadowsocks**: `standalone_shadowsocks.rs`, `UdpHop::Shadowsocks`, `ShadowsocksUdpTargetFlow` behind `#[cfg(feature = "shadowsocks")]`.
10. **`touch()` after pin check**: decode error or security reject after successful pin does NOT extend lifetime.

## See Also

- [overview.md](overview.md) -- system context
- [routing.md](routing.md) -- `RouteService`, `TransportKind::Udp`
- [runtime.md](runtime.md) -- supervisor lifecycle, task tracking
- [protocols-socks.md](protocols-socks.md) -- SOCKS5 UDP datagram codec
- [protocols-shadowsocks.md](protocols-shadowsocks.md) -- Shadowsocks AEAD UDP
- [metrics.md](metrics.md) -- Prometheus bridge
- [admin.md](admin.md) -- `/-/udp` endpoint
