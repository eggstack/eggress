---
name: testing
description: Which suite to run for a given change, what is opt-in or serial, and how the shared test utilities work. Load when writing tests, choosing a verification command, or diagnosing a test failure.
---

# Testing Conventions

## When to use
Use when writing tests, debugging test failures, or understanding test infrastructure.

## Test layers

### Unit tests
In each crate's `src/` files. Test individual functions and types.

### Integration tests
In `crates/eggress-runtime/tests/`:
- `startup.rs` — listener bind, readiness, negative paths
- `routing.rs` — rule matching, fallback, direct routes
- `retry_fallback.rs` — retry/fallback semantics across upstreams and groups
- `scheduler_runtime.rs` — scheduler behavior under runtime conditions
- `health.rs` — health state machine, probe reconciliation
- `admin.rs` — admin endpoints, route explanation
- `reload.rs` — config reload behavior
- `shutdown.rs` — graceful drain, force-cancel, admin-during-drain
- `pac_static.rs` — PAC generation, static content, reload freshness
- `udp.rs` — association lifecycle, echo, bind conflict
- `udp_upstream.rs` — SOCKS5 upstream relay, shutdown, metrics
- `upstream_protocols.rs` — HTTP CONNECT, SOCKS4, SOCKS5, stream-native WS/Raw/H2 chain tests, and
  unsupported-combo (HTTP/SOCKS4/Shadowsocks/Trojan + UDP) rejection
- Compatibility listener coverage should exercise H2 multiplexing and fixed-target
  WS/WSS locally, plus source-IP auth reuse/expiry and `--sys` rollback with
  `MockCommandRunner`; do not use public-internet fixtures.
- `multihop_tcp.rs` — multi-hop TCP chain scenarios
- `shadowsocks_tcp.rs` / `shadowsocks_udp.rs` — Shadowsocks TCP relay and UDP paths
- `trojan.rs`, `tls.rs`, `transparent.rs`, `unix_socket.rs` — per-listener/transport integration
- `reverse_runtime.rs` / `reverse_interop.rs` / `reverse_soak.rs` — reverse proxy runtime, gated interop, gated soak
- `lifecycle_invariants.rs` — runtime lifecycle invariants
- `observability.rs` — metrics, admin, observability correctness
- `security_invariants.rs` — security constraints and invariants
- `performance_smoke.rs` — automated Tier 1 performance/leak smoke (not ignored)
- `load.rs` — `#[ignore]` load/stress tests (run with `-- --ignored`)

### Property tests (proptest)
Round-trip and invariant tests using `proptest`. Lives in per-crate `tests/` directories:
- `crates/eggress-protocol-socks/tests/codec_properties.rs` — SOCKS codec round-trips
- `crates/eggress-protocol-http/tests/connect_properties.rs` — HTTP CONNECT round-trips
- `crates/eggress-protocol-trojan/tests/request_properties.rs` — Trojan request round-trips
- `crates/eggress-routing/tests/properties.rs` — route match consistency

Property tests generate random inputs and assert invariants hold. Use `proptest!` macro
with `#[proptest]` attribute. Strategies should generate valid-but-random protocol inputs.

### Fuzz testing
Fuzz harnesses live in `fuzz/fuzz_targets/` (standalone workspace, libfuzzer-sys based):
- `uri_parse.rs` — URI parser fuzz target
- `socks5_udp_datagram.rs` — SOCKS5 UDP datagram codec fuzz target
- `socks5_handshake.rs` — SOCKS5 method negotiation + CONNECT / UDP_ASSOCIATE request parsers
- `http_connect_response.rs` — HTTP CONNECT status line, authority, header, basic-auth parsers
- `trojan_request.rs` — Trojan password hash + request encoder
- `trojan_accept.rs` — Trojan server-side accept parser
- `shadowsocks_frame.rs` — Shadowsocks address decoder
- `toml_config.rs` — TOML config parse + compile
- `websocket_handshake.rs` — WebSocket error + tunnel construction
- `h2_connect_authority.rs` — H2 CONNECT authority + header + basic-auth parsers
- `route_match.rs` — Route matcher evaluation with constructed routers and requests

Run with `cargo fuzz run <target>`. Each parser also has a `fuzz_smoke.rs`
seed-corpus test in its crate's `tests/` (socks, URI, HTTP, Trojan,
WebSocket, Shadowsocks, config) exercising fixed deterministic inputs
without requiring `cargo-fuzz`. Each asserts no panic, exception, or
unbounded allocation.

The reverse handshake (`eggress-protocol-reverse`) has no dedicated fuzz target; coverage comes from the reverse runtime tests in `crates/eggress-runtime/tests/reverse_runtime.rs`.

Fuzz targets can also be smoke-compiled without `cargo-fuzz`:
```bash
cargo check --manifest-path fuzz/Cargo.toml --bins
cargo test --manifest-path fuzz/Cargo.toml --no-run
```

### Benchmarks
Criterion benchmarks live in `benches/`:
- `tcp_relay.rs` — end-to-end TCP relay throughput through the `eggress-relay` engine (1KB/64KB/1MB relay + steady-state + `copy_bidirectional` baseline; informational, not a CI gate)
- `udp_relay.rs` — actual local UDP relay flows
- `route_match.rs` — route matching latency
- `tls_setup.rs` — TLS construction
- `http_connect_upstream.rs` — HTTP CONNECT upstream open latency (no auth, basic auth, 407 rejection)

Run with `cargo bench --workspace`.

### Load tests
`#[ignore]`-annotated tests for stress/load scenarios, additionally gated on
`EGRESS_REQUIRE_LOAD=1`:
- `crates/eggress-runtime/tests/load.rs` — run with `EGRESS_REQUIRE_LOAD=1 cargo test -p eggress-runtime --test load -- --ignored`

### Performance smoke tests
Tier 1 performance and leak detection tests (automated, not `#[ignore]`):
- `crates/eggress-runtime/tests/performance_smoke.rs` — TCP/UDP relay smoke, FD leak check, task cleanup
- `python/tests/test_performance_smoke.py` — Python binding overhead, GIL release

### Reverse soak tests
Tier 2 soak tests gated behind `EGRESS_REQUIRE_SOAK=1`:
- `crates/eggress-runtime/tests/reverse_soak.rs` — 30s sustained load, reconnect churn, auth failure churn

### Performance scripts
- `scripts/perf/run_local_baseline.sh` — Tier 1 runner
- `scripts/perf/run_soak.sh` — Tier 2 soak runner (requires EGRESS_REQUIRE_SOAK=1)
- `scripts/perf/run_pproxy_comparison.sh` — Tier 3 pproxy comparison (requires EGRESS_REQUIRE_PPROXY_PERF=1)

### Protocol-crate tests
Protocol-specific tests live alongside the implementation:
- `crates/eggress-protocol-trojan/src/tcp.rs` — hash, `encode_trojan_request()`
  layout (domain/IPv4/IPv6), domain-length validation (1-255), and a synthetic
  TLS happy-path test that calls `trojan_connect()` directly and asserts the
  server-observed request bytes

### SSH interoperability tests

`crates/eggress-transport-ssh/tests/openssh.rs` uses a temporary local OpenSSH
server and is the required evidence for the `ssh` feature (default-on). It covers
public-key auth, direct TCP echo, concurrent cached channels, chained SSH hops
(`openssh_nested_ssh_consumes_selected_prefix`),
remote Unix sockets, remote TCP forwarding, invalid-password redaction, and
explicit reconnect. Password-success coverage is enabled only when
`EGRESS_SSH_TEST_PASSWORD` is set to the fixture user's password; never commit
or print that value.

```bash
cargo test -p eggress-transport-ssh --test openssh -- --nocapture
```

The public embed boundary has an additional regression fixture in
`crates/eggress-embed/tests/ssh.rs`. It proves pproxy SSH transports bytes
through `OutboundConnector`, invalid credentials remain fail-closed and
redacted, and native TOML rejects an untrusted host key:

```bash
EGRESS_REQUIRE_OPENSSH_TESTS=1 cargo test -p eggress-embed --locked \
  --no-default-features --features ssh,pproxy-compat \
  --test ssh -- --nocapture
```

CI installs `openssh-server` before this gate. Without the required-mode
environment variable, a machine genuinely lacking `sshd` or `ssh-keygen` may
skip the fixture; any later setup or readiness failure remains fatal.

The H2 route fixture in `crates/eggress-runtime/tests/upstream_protocols.rs`
includes `nested_h2_consumes_selected_prefix` and
`h2_hop_zero_same_policy_reuses_physical_connection`. Executor unit tests in
`crates/eggress-outbound/src/hops.rs` count successful H2 handshakes for
`h2_hop_zero_local_bind_is_not_pooled`,
`h2_hop_zero_insecure_is_not_pooled`, and
`nested_h2_does_not_cross_reuse_prefixes`; run them with
`cargo test -p eggress-outbound --lib`.

### UDP-specific tests
- `crates/eggress-udp/tests/socks5_upstream.rs` — upstream relay scenarios
- `crates/eggress-udp/tests/standalone_udp.rs` — standalone relay modes
- `crates/eggress-udp/tests/udp_integration.rs` — association lifecycle integration
- `crates/eggress-runtime/tests/udp_upstream.rs` — runtime UDP upstream

### Interoperability tests
- `crates/eggress-cli/tests/interoperability_curl.rs` — curl-based
- `crates/eggress-cli/tests/interoperability_pproxy.rs` — gated pproxy 2.7.9 TCP and PacketCipher UDP checks across all four modern AEAD methods
- `crates/eggress-cli/tests/interoperability_trojan.rs` — trojan interop
- `crates/eggress-cli/tests/advanced_transport_interop.rs` — advanced transport interop

### Differential tests
- `crates/eggress-cli/tests/differential_pproxy.rs` — gated differential tests against pproxy (`EGRESS_REQUIRE_EXTERNAL_INTEROP=1`)
- `crates/eggress-cli/tests/pproxy_differential.rs` — optional reusable differential parity harness (`EGRESS_RUN_PPROXY_DIFFERENTIAL=1`)
- `crates/eggress-cli/tests/interoperability_shadowsocks.rs` — gated Shadowsocks interop tests against maintained `ssserver`/`sslocal`; cover standard TCP/UDP framing and method-specific salts
- `crates/eggress-cli/tests/oracle.rs` — scenario-driven oracle harness (31 scenarios, `EGRESS_PPROXY_CERTIFY=1`)

Gated tests require environment variables and external tools. See `docs/DIFFERENTIAL_TESTING.md` for prerequisites, environment variables, and running instructions.

### Differential test harness

The reusable harness lives in `eggress_testkit::differential` (protocol-agnostic) and provides:
- `differential_gate_enabled()` / `require_differential_gate()` — Gate check via `EGGRESS_RUN_PPROXY_DIFFERENTIAL=1`
- `find_python_binary()` — Auto-detects Python with pproxy (3.11/3.12/3.13)
- `start_pproxy_server()` / `start_pproxy_server_with_auth()` / `start_pproxy_with_args()` — pproxy process management
- `ProcessGuard` — RAII cleanup for child processes
- `wait_for_port()` / `assert_port_ready()` — Readiness checks
- `read_with_timeout()` — Timeout-based TCP read (avoids half-close issues)
- `start_udp_echo()` — UDP echo server
- `build_socks5_udp_packet()` / `extract_udp_payload()` / `recv_udp_response()` — UDP helpers
- `compare_tcp_echo()` / `compare_udp_echo()` / `assert_coarse_failure_equivalence()` — Comparison primitives

Protocol-specific helpers (SOCKS5/HTTP/SOCKS4 client helpers, eggress server helpers) live in the test file since they depend on `eggress-core` types.

Black-box probe tests document pproxy behavior for ambiguous scenarios (refused replies, auth success shape, chained failure, UDP relay lifetime).

### CLI tests
- `crates/eggress-cli/tests/cli_tests.rs` — argument parsing
- `crates/eggress-cli/tests/cli_exit_codes.rs` — structured exit code verification
- `crates/eggress-cli/tests/pproxy_run_process.rs` — pproxy run subprocess lifecycle
- `crates/eggress-cli/tests/pproxy_translation_golden.rs` — pproxy URI → TOML golden tests
- `crates/eggress-cli/tests/reply_order.rs` — deferred success reply ordering
- `crates/eggress-cli/tests/pproxy_cli.rs` — compat CLI surface
- `crates/eggress-cli/tests/pproxy_binary.rs` — standalone binary behavior
- `crates/eggress-cli/tests/integration.rs` — end-to-end CLI integration
- `crates/eggress-cli/tests/feature_boundary_negative.rs` — feature-gate negative paths
- `crates/eggress-cli/tests/version.rs` / `release_contract.rs` — version output and release archive/checksum contract (covers the `update` path)

For strict pproxy CLI changes, keep a compact table-driven matrix for every
frozen flag covering arity, repetition/default behavior, parse category, and
whether startup was reached. Exercise standalone `pproxy`, `eggress pproxy
run`, and `python -m pproxy` for shared action flags (`--help`, `--version`)
and value-taking options. Use local fixtures for `--test`; assert remotes are
checked in declaration order and no listener is bound.

## Test utilities (`eggress-testkit`)
- Echo server, half-close server
- Temporary port allocator
- UDP echo server and SOCKS5 UDP test server (`testkit` module in `eggress-udp`)
- pproxy oracle runner (`pproxy_oracle` module) — start/supervise real pproxy processes
- eggress runner (`eggress_runner` module) — start eggress from TOML or CLI args
- Fixture servers (`fixtures` module) — TCP/UDP echo, HTTP origin, HTTP CONNECT upstream, SOCKS4/5 upstream, TLS echo
- Differential case model (`case_model` module) — `PproxyCase`, `CaseOutcome`, comparison helpers
- Optional parity report generator (`report` module) — diagnostic JSON and markdown from manifest + test results; generated reports are not current public claims
- Oracle harness (`oracle` module) — scenario registry, JSON report generation, gate functions (`EGRESS_PPROXY_CERTIFY`)

### Oracle infrastructure

The oracle harness under `eggress-testkit/src/oracle/` provides:

- **`mod.rs`** — Module root, gate checks (`EGRESS_PPROXY_CERTIFY`), timeout constants
- **`scenario.rs`** — hardcoded oracle scenarios (backward compatibility; no TOML files needed)
- **`schema.rs`** — TOML scenario schema (version 1), loader, validator. Maps scenarios to composition-matrix IDs
- **`observations.rs`** — `ProxyObservation` semantic capture model: bound addresses, exit codes, connection results, protocol replies, bytes transferred, auth results, timing, cleanup status. `compare_observations()` produces structured comparison results
- **`probes.rs`** — Reusable protocol client probes: `socks5_tcp_connect`, `socks5_tcp_connect_auth`, `socks5_connect_refused`, `socks5_auth_failure`, `http_connect`, `http_connect_refused`, `http_forward_get`, `http_forward_post`, `socks4_connect`, `socks4a_connect`. Each returns `ProbeResult`
- **`supervisor.rs`** — `SupervisedProcess` with process-group ownership (Unix), bounded stdout/stderr capture, artifact retention (logs saved on drop), `ReadinessProbe` enum (TcpPort, StdoutPattern, FixedDelay, FileExists), structured `ProcessExit`
- **`profile.rs`**: 2-profile scenario filtering: Differential (requires pproxy), Platform (OS-specific or privileged). Structural scenarios are unprofiled. Gate env vars: `EGRESS_PPROXY_CERTIFY`, `EGRESS_PPROXY_PLATFORM`
- **`report.rs`** — JSON and Markdown report generation with manifest consistency checks and profile filtering

TOML scenario files live under `crates/eggress-testkit/tests/oracle/scenarios/`. Schema validation tests run without pproxy:

```bash
cargo test -p eggress-testkit --test oracle_scenario_files
cargo test -p eggress-testkit --lib oracle
```

## Running tests
```bash
# Full suite
cargo test --workspace

# Specific subsystem
cargo test -p eggress-runtime udp
cargo test -p eggress-udp socks5_upstream

# Property tests
cargo test -p eggress-protocol-socks --test codec_properties
cargo test -p eggress-routing --test properties

# Fuzz smoke tests
cargo test -p eggress-protocol-socks --test fuzz_smoke

# Benchmarks
cargo bench --workspace

# Load tests (ignored by default, requires the gate env var)
EGRESS_REQUIRE_LOAD=1 cargo test -p eggress-runtime --test load -- --ignored

# SSR/legacy compatibility tests
cargo test -p eggress-protocol-shadowsocks legacy
cargo test -p eggress-protocol-shadowsocks --features legacy-crypto legacy
cargo test -p eggress-pproxy-compat --features legacy-crypto,daemon
cargo test -p eggress-protocol-shadowsocks --features pproxy-legacy compat
cargo test -p eggress-pproxy-compat ssr

# Gated differential/interop tests (requires external tools)
EGRESS_REQUIRE_EXTERNAL_INTEROP=1 cargo test -p eggress-cli --test differential_pproxy -- --ignored
EGRESS_REQUIRE_SHADOWSOCKS_INTEROP=1 cargo test -p eggress-cli --test interoperability_shadowsocks -- --ignored
EGRESS_RUN_PPROXY_DIFFERENTIAL=1 cargo test -p eggress-cli --test pproxy_differential -- --ignored

# Scenario-driven oracle harness (gated, requires pproxy==2.7.9)
EGRESS_PPROXY_CERTIFY=1 cargo test -p eggress-cli --test oracle -- --ignored

# Python tests (repo-root venv; pytest.ini forces --import-mode=importlib)
.venv/bin/python -m pytest python/tests/test_pproxy_phase4_contract.py -v
.venv/bin/python -m pytest python/tests/test_pproxy_dropin.py -v
.venv/bin/python -m pytest python/tests/test_pproxy_differential.py -v
.venv/bin/python -m pytest python/tests/test_pproxy_compat.py -v
.venv/bin/python -m pytest python/tests/test_pproxy_redaction.py -v
.venv/bin/python -m pytest python/tests/test_pproxy_concurrency.py -v
.venv/bin/python -m pytest python/tests/test_performance_smoke.py -v
.venv/bin/python -m pytest python/tests/test_protocol_cipher.py -v
.venv/bin/python -m pytest python/tests tests/compat -q  # all Python tests

# Clean-wheel top-level namespace smoke (requires the opt-in compat
# distribution installed in the same environment: pip install --no-deps ./python-pproxy-compat)
python -c 'import pproxy, pproxy.server, pproxy.proto, pproxy.cipher, pproxy.plugin'
python -c 'import pproxy.__doc__, pproxy.__main__, pproxy.cipherpy, pproxy.sysproxy, pproxy.verbose'
python -m pproxy --version

# Optional pproxy oracle tests (requires pproxy==2.7.9)
cargo test -p eggress-testkit pproxy_oracle -- --ignored

# Final pproxy parity manifest validation
python3 scripts/validate_pproxy_parity_manifest.py \
  docs/parity/pproxy_capability_manifest.toml
python3 scripts/validate_pproxy_parity_manifest.py --strict docs/parity/pproxy_capability_manifest.toml

# Composition matrix validation
python3 scripts/validate_pproxy_parity_manifest.py \
  docs/parity/pproxy_capability_manifest.toml \
  --check-matrix docs/parity/composition_matrix.toml

# Fuzz targets (requires cargo-fuzz)
cargo fuzz run uri_parse
cargo fuzz run socks5_udp_datagram
cargo fuzz run socks5_handshake
cargo fuzz run http_connect_response
cargo fuzz run trojan_request
cargo fuzz run route_match

# With output
cargo test --workspace -- --nocapture
```

For HTTP forward-proxy changes, also run `cargo test -p
eggress-protocol-http` and `cargo test -p eggress-server`. The focused safety
coverage rejects `Expect`, forwards bounded informational responses, rejects
`101`, and bounds body upload. For an installed Python artifact, run
`python scripts/release_artifact_smoke.py` from a clean environment; it must
exercise both the `eggress` and top-level `pproxy` imports and a port-0
start/readiness/shutdown cycle.

## Writing new tests
- Use `#[tokio::test]` for async tests
- Use the testkit for server/client fixtures
- Use `tempfile` for config files
- Prefer integration tests over unit tests for behavioral coverage
- Test both success and failure paths
- Test negative paths (bind conflict, invalid config, oversized identity)
- For property tests: use `proptest!` macro, define strategies for valid inputs,
  assert round-trip or invariant properties
- For fuzz targets: add seed inputs to `fuzz_smoke.rs` tests for CI coverage
- For load tests: annotate with `#[ignore]` and document the scenario

## Embed API tests

The `eggress-embed` crate has integration tests in `crates/eggress-embed/tests/`:

- `start_stop.rs` — blocking/async start and shutdown, multiple listeners, config errors
- `proxy_traffic.rs` — SOCKS5 TCP echo through embed API, port-0 discovery
- `reload.rs` — reload generation increment, invalid config, bind change rejection
- `reload_convergence.rs` — file/string/native reload equivalence via canonical `apply_compiled_config`
- `metrics_status.rs` — Prometheus counters, status fields, metrics after session
- `error_redaction.rs` — no credentials in error messages, error categories
- `public_api.rs` — public API surface stability
- `ssh.rs` — OpenSSH-backed `OutboundConnector` regression (requires `EGRESS_REQUIRE_OPENSSH_TESTS=1` with `ssh,pproxy-compat`)
- `outbound_detailed.rs` — typed `connect_tcp_detailed` matrix via the
  `eggress_embed::outbound` facade (no string
  parsing for categories; credential-safe Display/Debug/source)

Run: `cargo test -p eggress-embed`

Listener-free outbound unit coverage (construction, classifier, HttpOnly
rewrite, UDP lifecycle) lives in `eggress-outbound`:
`cargo test -p eggress-outbound --no-default-features --features udp,pproxy-compat,toml`.

Tests use local TCP echo servers (no public internet required).

## Python tests

Python tests exercise the PyO3 bindings and pproxy compatibility layer:

- `python/tests/test_pproxy_dropin.py` — PPProxyService, CompatibilityReport, start_pproxy tests
- `python/tests/test_pproxy_phase4_contract.py` — phase-4 API contract coverage
- `python/tests/test_pproxy_differential.py` — optional differential parity structural tests (gated)
- `python/tests/test_pproxy_compat.py` — pproxy translation helpers
- `python/tests/test_pproxy_redaction.py` — credential redaction in repr/diagnostics
- `python/tests/test_pproxy_concurrency.py` — concurrent start/shutdown safety
- `python/tests/test_performance_smoke.py` — Python binding overhead, GIL release
- `python/tests/test_wheel_import_smoke.py` — wheel import verification
- `python/tests/test_proxy_connection.py` — native sync/async outbound stream behavior and no temporary listener regression
- `python/tests/test_connection.py` — Connection contract and lifecycle tests (signatures, attributes, state machine, close semantics, resource ownership, context manager, GIL release)
- `python/tests/test_connection_behavioral.py` — Connection behavioral tests (SOCKS5 proxy echo, multiple protocols, failure scenarios, concurrent lifecycle, resource cleanup, GIL release)
- `python/tests/test_server_lifecycle.py` — Server lifecycle tests covering construction, start/stop, async, context managers, observability, reload, error tracking, resource management, concurrent sessions, thread safety, multi-server coexistence, TLS, auth, chains, UDP, IPv6, loop affinity, GIL release, FD leak detection, and pproxy examples
- `python/tests/test_protocol_cipher.py` — protocol objects, cipher objects, and plugin bridge tests
- `python/tests/test_asyncio_semantic.py` — asyncio semantic compatibility covering loop affinity, bridge lifecycle, cancellation, close ordering, contextvars, exception chaining, debug mode, interpreter safety, version compatibility, stress/race behavior, representative pproxy async patterns, and manifest/doc agreement

The development dependency set includes `pytest-asyncio`; install it before
running the async plugin and asyncio-semantic tests.

Run:
```bash
.venv/bin/python -m pytest python/tests -v
```

For installed-wheel verification, use `--import-mode=importlib` and a clean
environment so source-tree imports cannot mask missing native extension or
packaging errors:

```bash
.venv/bin/python -m pytest --import-mode=importlib python/tests -q
.venv/bin/python -m pytest --import-mode=importlib python/tests/test_proxy_connection.py python/tests/test_wheel_import_smoke.py -q
```

## pproxy compatibility harness

Compatibility evidence is tracked in `docs/parity/pproxy_capability_manifest.toml`
and summarized in `docs/parity/PPROXY_PRACTICAL_COMPATIBILITY_MATRIX.md`. The
active manifest status vocabulary is `matched`, `supported_difference`,
`platform_limited`, `intentional_non_parity`, and `gap`. Evidence is classified
as source/oracle structural, paired pproxy differential, or external
interoperability; an Eggress-to-Eggress roundtrip is regression evidence only.
The older strict manifest is historical provenance, not an active claim.

### pproxy compat unit tests
- `crates/eggress-pproxy-compat/src/tests.rs` — protocol aliases, diagnostics, credential redaction
- `crates/eggress-pproxy-compat/src/uri.rs` — URI chain parsing (`__` separators, semicolon/comma rejection, per-hop validation; native tokens delegate to `ProtocolSpec::parse_name`, compat-only table stays explicit)
- `crates/eggress-pproxy-compat/src/translate/` — chain translation (multi-hop TOML generation, unsupported protocol diagnostics; `entry`/`intermediates`/`native`/`toml_render` renderers)
- `crates/eggress-pproxy-compat/tests/uri_syntax_equivalence.rs` — cross-parser shared-syntax corpus and intentional grammar differences
- Diagnostics tests: `cargo test -p eggress-pproxy-compat diagnostics`
- Exit codes tests: `cargo test -p eggress-pproxy-compat exit_codes`

### Fixtures
- `tests/compat/fixtures/pproxy_uri_corpus.toml` — canonical pproxy URI input corpus
- `tests/compat/fixtures/pproxy_cli_cases/*.toml` — per-case CLI translation golden files

### Subprocess testing patterns
- `pproxy_run_process.rs` spawns eggress as a child process via `Command::new("cargo")` with `run --bin eggress`
- Use `assert_cmd` or raw `std::process::Command` with timeout-based assertions
- Capture stdout/stderr for exit code and output validation
- Clean up child processes via `Drop` guards or explicit `kill()`

### Active manifest validation

The validator enforces the frozen 2.7.9 source contract, required fields,
status/tier vocabulary, evidence strength, diagnostics for warning-bearing
entries, and explicit rationale for intentional non-parity. It also checks
that the composition matrix remains valid. The active status vocabulary is
`matched`, `supported_difference`, `platform_limited`,
`intentional_non_parity`, and `gap`.

Run the manifest validation suite:
```bash
python3 scripts/validate_pproxy_parity_manifest.py --strict \
  docs/parity/pproxy_capability_manifest.toml
python3 scripts/validate_pproxy_parity_manifest.py \
  docs/parity/pproxy_capability_manifest.toml \
  --check-matrix docs/parity/composition_matrix.toml
cargo test -p eggress-testkit --lib canonical_manifest
```

The maintained public matrix is reviewed manually; no aggregate report is a
current compatibility claim. Final closure references are maintained in
`docs/parity/PPROXY_PRACTICAL_COMPATIBILITY_MATRIX.md` and
`docs/parity/PPROXY_CLOSURE_SCENARIOS.md`. The external pproxy oracle is
optional and is not a hosted-CI gate.

## Python API contract tests

The pproxy API contract is a machine-readable inventory of every public symbol
in pproxy 2.7.9, with signatures, class hierarchies, async classifications,
and behavioral probes.

### Contract files

| File | Purpose |
|------|---------|
| `python/compat/pproxy_api_contract.json` | Generated API contract (105 symbols) |
| `python/compat/classification.json` | Tier classification for each symbol |
| `python/compat/behavioral_probe_results.json` | Dynamic behavior probe results |
| `python/compat/extract_api.py` | Contract extractor script |
| `python/compat/behavioral_probes.py` | Behavioral probe runner |
| `python/compat/classification.py` | Classification mapper |
| `tests/compat/test_pproxy_api_contract.py` | 59 contract validation tests |

### Running

```bash
# Regenerate contract (requires pproxy==2.7.9; the prebuilt
# .venv-pproxy-279 at repo root already has it)
.venv-pproxy-279/bin/python python/compat/extract_api.py

# Run behavioral probes
.venv-pproxy-279/bin/python python/compat/behavioral_probes.py

# Run classification
.venv-pproxy-279/bin/python python/compat/classification.py

# Run contract validation tests
.venv/bin/python -m pytest tests/compat/test_pproxy_api_contract.py -v
```

### Classification tiers

- `exact_target`: must match directly
- `adapted_target`: same use case via compatibility wrapper
- `unsupported_release_blocker`: required for drop-in parity
- `intentional_non_parity`: with explicit rationale
- `internal_observed`: publicly reachable but not stable API

## Compatibility closure

Compatibility is governed by the active manifest and practical matrix,
with the compact paired scenarios in `docs/parity/PPROXY_CLOSURE_SCENARIOS.md`.
The legacy strict-manifest/comparator modules remain in the testkit only as
historical diagnostic tooling; they are not active release claims or required
for routine CI.

When compatibility evidence changes, run the active manifest and matrix
validators, the canonical-manifest test, and the relevant paired pproxy or
external interoperability suite. Skipped optional or external tests are not
evidence of a pass.

## Convergence tests

- `crates/eggress-embed/tests/reload_convergence.rs` — file/string/native
  reload equivalence via canonical `apply_compiled_config` (routing accept,
  upstream/H2, health, listener reject, malformed, metrics, admin/status).
- `crates/eggress-pproxy-compat/tests/native_equivalence.rs` — direct native
  vs TOML-render/reparse equivalence + identical warnings/unsupported +
  outbound chain match + credential redaction.
- `crates/eggress-pproxy-compat/tests/uri_syntax_equivalence.rs` — shared
  URI lexical corpus vs intentional grammar differences (empty hosts,
  default ports, percent-decoding, compat-only `+in`/reverse/plugin/fragment/
  fixed-target forms). Shared lexing lives in `eggress-uri::syntax`;
  grammars stay separate.
- `python/tests/test_asyncio_bridge_convergence.py` — shared
  AsyncBridge/CloseWaiter contracts across AsyncConnection/outbound
  (no direct `run_in_executor` outside bridge + documented plugin exception).
