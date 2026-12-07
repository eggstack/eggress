---
name: testing
description: Which suite to run for a given change, what is opt-in or serial, and how the shared test utilities work. Load when writing tests, choosing a verification command, or diagnosing a test failure.
---

# Testing Conventions

## When to use
Use when writing tests, debugging test failures, or choosing which suite a change needs.
The command-level inventory lives in `docs/TESTING.md`; the policy that decides what must
run is `docs/CI_STATUS.md`. This file is the map of what exists and the rules that are easy
to get wrong.

## The gate

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
```

While iterating, run the narrowest test that covers the change. Never substitute
`--all-features`: it compiles the test-only `insecure-quic` feature and changes what is
under test.

## What is opt-in, and what is serial

| Suite | Gate |
|---|---|
| Differential vs pproxy | `EGRESS_REQUIRE_EXTERNAL_INTEROP=1` |
| Shadowsocks interop | `EGRESS_REQUIRE_SHADOWSOCKS_INTEROP=1` |
| Differential harness | `EGRESS_RUN_PPROXY_DIFFERENTIAL=1` |
| Oracle scenarios | `EGRESS_PPROXY_CERTIFY=1` |
| Load | `EGRESS_REQUIRE_LOAD=1` + `-- --ignored` |
| Reverse soak | `EGRESS_REQUIRE_SOAK=1` |
| Embed OpenSSH regression | `EGRESS_REQUIRE_OPENSSH_TESTS=1` + the `ssh,pproxy-compat` slice |
| pproxy performance | `EGRESS_REQUIRE_PPROXY_PERF=1` |

- External suites install and launch outside implementations. Run them only when the claim
  changed, and run them serially: `-- --test-threads=1`. A skipped optional test is not
  evidence of a pass.
- The oracle is resolved from `$EGRESS_ORACLE_PYTHON`, then `$EGRESS_PYTHON_BIN`, then
  discovery. `.venv-oracle` and `.venv-pproxy-279` already exist at the repository root.
- `EGRESS_SSH_TEST_PASSWORD` enables password-success coverage in the SSH fixture. Never
  commit or print that value.
- Benchmarks are informational, never a CI threshold. Record host, toolchain and profile
  for any before/after comparison.

## Test layers and where they live

### Runtime integration (`crates/eggress-runtime/tests/`)

`startup`, `routing`, `retry_fallback`, `scheduler_runtime`, `health`, `admin`, `reload`,
`shutdown`, `pac_static`, `udp`, `udp_upstream`, `upstream_protocols`, `multihop_tcp`,
`shadowsocks_tcp`, `shadowsocks_udp`, `trojan`, `tls`, `transparent`, `unix_socket`,
`reverse_runtime`, `reverse_interop`, `reverse_soak`, `lifecycle_invariants`,
`observability`, `security_invariants`, `performance_smoke`, `load`.

Compatibility-listener coverage exercises H2 multiplexing and fixed-target WS/WSS locally,
plus source-IP auth reuse and expiry and `--sys` rollback with `MockCommandRunner`. Never
use public-internet fixtures.

### Property tests (proptest)

`eggress-protocol-socks/tests/codec_properties.rs`,
`eggress-protocol-http/tests/connect_properties.rs`,
`eggress-protocol-trojan/tests/request_properties.rs`,
`eggress-routing/tests/properties.rs`. Strategies generate valid-but-random protocol input;
assertions are round-trip or invariant properties, never fixed expectations.

### Fuzz targets (`fuzz/fuzz_targets/`)

`uri_parse`, `socks5_udp_datagram`, `socks5_handshake`, `http_connect_response`,
`trojan_request`, `trojan_accept`, `shadowsocks_frame`, `toml_config`,
`websocket_handshake`, `h2_connect_authority`, `route_match`.

`fuzz/` is a standalone workspace. Each covered parser also has a deterministic `fuzz_smoke`
seed-corpus test in its crate, which needs no `cargo-fuzz`. The reverse handshake has no
fuzz target; its coverage comes from `reverse_runtime`. Smoke-compile with
`cargo check --manifest-path fuzz/Cargo.toml --bins`.

### Benchmarks (`benches/`)

`tcp_relay`, `udp_relay`, `route_match`, `tls_setup`, `http_connect_upstream`.

### Load, soak and performance smoke

- `eggress-runtime/tests/load.rs` — `#[ignore]`, plus `EGRESS_REQUIRE_LOAD=1`.
- `eggress-runtime/tests/performance_smoke.rs` — Tier 1, not ignored: relay smoke, FD leak,
  task cleanup. `python/tests/test_performance_smoke.py` covers binding overhead and GIL.
- `eggress-runtime/tests/reverse_soak.rs` — Tier 2, `EGRESS_REQUIRE_SOAK=1`.
- `scripts/perf/run_local_baseline.sh`, `run_soak.sh`, `run_pproxy_comparison.sh`.

### Per-crate suites worth knowing

- UDP: `eggress-udp/tests/{socks5_upstream,standalone_udp,udp_integration}.rs` and
  `eggress-runtime/tests/udp_upstream.rs`.
- CLI: `cli_tests`, `cli_exit_codes`, `pproxy_run_process`, `pproxy_translation_golden`,
  `reply_order`, `pproxy_cli`, `pproxy_binary`, `integration`, `feature_boundary_negative`,
  `version`, `release_contract`. For strict pproxy CLI changes keep a compact table-driven
  matrix over every frozen flag: arity, repetition and default behaviour, parse category,
  and whether startup was reached. Exercise standalone `pproxy`, `eggress pproxy run` and
  `python -m pproxy` for `--help` and `--version`; assert remotes are checked in declaration
  order and that no listener is bound.
- Interoperability: `interoperability_curl`, `interoperability_pproxy`,
  `interoperability_trojan`, `advanced_transport_interop`.
- Embed: `start_stop`, `proxy_traffic`, `reload`, `reload_convergence`, `metrics_status`,
  `error_redaction`, `public_api`, `outbound_detailed`, and `ssh` (OpenSSH-backed
  `OutboundConnector` regression). Listener-free unit coverage lives in `eggress-outbound`:
  `cargo test -p eggress-outbound --no-default-features --features udp,pproxy-compat,toml`.
- SSH: `eggress-transport-ssh/tests/openssh.rs` is the required evidence for the `ssh`
  feature — public-key auth, echo, concurrent cached channels, chained hops, remote Unix
  sockets and TCP forwarding, redaction, reconnect. CI installs `openssh-server`; a machine
  genuinely without `sshd` or `ssh-keygen` may skip, but a later setup failure stays fatal.
- H2 reuse: `upstream_protocols` carries `nested_h2_consumes_selected_prefix` and
  `h2_hop_zero_same_policy_reuses_physical_connection`; `eggress-outbound/src/hops.rs` unit
  tests count handshakes for `h2_hop_zero_local_bind_is_not_pooled`,
  `h2_hop_zero_insecure_is_not_pooled` and `nested_h2_does_not_cross_reuse_prefixes`.

## Test utilities (`eggress-testkit`)

Echo and half-close servers, temporary port allocation, UDP echo and SOCKS5 UDP servers
(`testkit` in `eggress-udp`), pproxy oracle runner (`pproxy_oracle`), eggress runner
(`eggress_runner`, from TOML or CLI args), fixture servers (`fixtures`: TCP/UDP echo, HTTP
origin, HTTP CONNECT upstream, SOCKS4/5 upstream, TLS echo), differential case model
(`case_model`), and the optional parity report generator (`report` — generated reports are
never current public claims).

The differential harness in `eggress_testkit::differential` provides gate checks
(`differential_gate_enabled`, `require_differential_gate`), Python discovery
(`find_python_binary`), pproxy process management (`start_pproxy_server*`,
`start_pproxy_with_args`, `ProcessGuard`), readiness helpers (`wait_for_port`,
`assert_port_ready`), `read_with_timeout`, UDP helpers (`start_udp_echo`,
`build_socks5_udp_packet`, `extract_udp_payload`, `recv_udp_response`) and comparison
primitives (`compare_tcp_echo`, `compare_udp_echo`, `assert_coarse_failure_equivalence`).
Protocol-specific client helpers stay in the test file because they depend on
`eggress-core` types.

### Oracle infrastructure (`eggress-testkit/src/oracle/`)

`mod.rs` (gates, timeouts), `scenario.rs` (hardcoded scenarios), `schema.rs` (TOML v1 schema,
loader, validator, composition-matrix mapping), `observations.rs` (`ProxyObservation` and
`compare_observations`), `probes.rs` (protocol client probes returning `ProbeResult`),
`supervisor.rs` (`SupervisedProcess`, process groups, bounded capture, `ReadinessProbe`),
`profile.rs` (Differential and Platform profiles) and `report.rs`. Scenario files live in
`eggress-testkit/tests/oracle/scenarios/`; schema validation runs without pproxy.

## Writing new tests

- `#[tokio::test]` for async; `tempfile` for config files; testkit fixtures for servers.
- Prefer an integration test over a unit test for behavioural coverage, and cover the
  negative path — bind conflict, invalid config, oversized identity — not just the success.
- Property test: `proptest!` with strategies for valid input, asserting round-trip or
  invariance.
- Fuzz target: add seed input to the crate's `fuzz_smoke` test so CI covers it without
  `cargo-fuzz`.
- Load test: annotate `#[ignore]`, document the scenario, and gate it on its environment
  variable.
- Assert on observable behaviour, not on the shape of the implementation; a test that
  mirrors the code fails when the code is refactored and catches nothing.

## pproxy compatibility evidence

Evidence is tracked in `docs/parity/pproxy_capability_manifest.toml` and summarised in
`docs/parity/PPROXY_PRACTICAL_COMPATIBILITY_MATRIX.md`. Status vocabulary: `matched`,
`supported_difference`, `platform_limited`, `intentional_non_parity`, `gap`. Evidence is
structural, paired differential, or external interop; an eggress-to-egress roundtrip is
regression evidence only. The older strict manifest is historical provenance.

```bash
python3 scripts/validate_pproxy_parity_manifest.py --strict docs/parity/pproxy_capability_manifest.toml
python3 scripts/validate_pproxy_parity_manifest.py docs/parity/pproxy_capability_manifest.toml \
  --check-matrix docs/parity/composition_matrix.toml
cargo test -p eggress-testkit --lib canonical_manifest
```

Unit coverage: `eggress-pproxy-compat/src/tests.rs` (aliases, diagnostics, redaction),
`src/uri.rs` (chain parsing: `__` separators, semicolon and comma rejection, per-hop
validation), `src/translate/` (multi-hop TOML generation, unsupported-protocol diagnostics).
Fixtures: `tests/compat/fixtures/pproxy_uri_corpus.toml` and
`tests/compat/fixtures/pproxy_cli_cases/*.toml`. Subprocess tests spawn a child and assert
on exit code, stdout and stderr, cleaning up through a `Drop` guard.

## Python tests

`python/tests/` covers the bindings and the compat layer: `test_pproxy_dropin`,
`test_pproxy_phase4_contract`, `test_pproxy_differential` (gated), `test_pproxy_compat`,
`test_pproxy_redaction`, `test_pproxy_concurrency`, `test_performance_smoke`,
`test_wheel_import_smoke`, `test_proxy_connection`, `test_connection`,
`test_connection_behavioral`, `test_server_lifecycle`, `test_protocol_cipher`,
`test_asyncio_semantic`, `test_asyncio_bridge_convergence`.

Always run pytest from the repository root: `pytest.ini` forces
`--import-mode=importlib` so `python/eggress` cannot shadow the built `_eggress` extension.
`pytest-asyncio` is required for the async tests.

The pproxy API contract is a machine-readable inventory of every public symbol in pproxy
2.7.9: `python/compat/pproxy_api_contract.json` (105 symbols), `classification.json`,
`behavioral_probe_results.json`, with `extract_api.py`, `behavioral_probes.py` and
`classification.py` regenerating them, validated by
`tests/compat/test_pproxy_api_contract.py`. Regeneration needs pproxy 2.7.9; `.venv-pproxy-279`
already has it. Tiers: `exact_target`, `adapted_target`, `unsupported_release_blocker`,
`intentional_non_parity`, `internal_observed`.

## Convergence tests

- `eggress-embed/tests/reload_convergence.rs` — file, string and native reload equivalence
  through `apply_compiled_config`: routing, upstream/H2, health, listener reject, malformed,
  metrics, admin status.
- `eggress-pproxy-compat/tests/native_equivalence.rs` — native versus rendered TOML
  reparse, identical warnings, outbound chain match, credential redaction.
- `eggress-pproxy-compat/tests/uri_syntax_equivalence.rs` — shared lexical corpus versus
  intentional grammar differences. Shared lexing lives in `eggress-uri::syntax`; the
  grammars stay separate.
- `python/tests/test_asyncio_bridge_convergence.py` — shared `AsyncBridge`/`CloseWaiter`
  contracts, with no direct `run_in_executor` outside the bridge.

## Pointers

- `docs/TESTING.md` — command-level inventory and the test-selection rule.
- `docs/CI_STATUS.md` — what is required, optional, and gated.
- `docs/DIFFERENTIAL_TESTING.md` — differential prerequisites and environment.
- `docs/parity/` — the compatibility contract.
