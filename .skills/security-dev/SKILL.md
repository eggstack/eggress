---
name: security-dev
description: Security invariants and hardening: DNS-rebinding protection, credential redaction, bounded protocol parsing, and the security test suites. Load when touching an attack surface, reviewing a trust boundary, or writing a security regression test.
---

# Security and Robustness

## When to use
Use when working on security features, writing security tests, hardening attack surfaces, or reviewing security invariants.

## DNS rebinding protection

`DirectConnector` in `crates/eggress-core/src/connector.rs` rejects DNS resolutions that resolve to private/reserved IP ranges:

- Loopback (127.0.0.0/8, ::1)
- Link-local (169.254.0.0/16, fe80::/10)
- Private ranges (10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16)
- Unique-local IPv6 (fc00::/7)

This prevents DNS rebinding attacks where a malicious DNS response points to an internal service. The check applies to domain resolution only — explicit IP targets in URIs bypass DNS and are not affected.

Error variant: `ConnectError::ReservedTarget`.

## Auth failure metrics

`eggress_auth_failures_total` counter registered in `crates/eggress-metrics/src/registry.rs` tracks all inbound authentication failures. The `SessionMetrics` trait is owned by `eggress-server` (`crates/eggress-server/src/lib.rs`, includes `record_auth_failure()`); `eggress-metrics` implements it for `MetricsRegistry` in `crates/eggress-metrics/src/session.rs` (session-only; runtime/reload/platform metrics live on `eggress_metrics::RuntimeMetrics`).

Incremented at:
- SOCKS5 username/password auth failure
- HTTP Proxy-Authorization failure
- Reverse proxy auth failure

This enables monitoring for brute-force attempts and auth misconfigurations.

## SSH compatibility boundary

The `ssh` feature (compiled into the default parity build) uses
`eggress-transport-ssh` to match pproxy 2.7.9.
Because pproxy passes `known_hosts=None`, the compatibility client accepts any
server key and emits a warning on new sessions. Keep this behavior isolated from
native APIs and never describe it as secure host authentication. Test and review
that:

- passwords never occur in `Debug`, errors, diagnostics, or evidence output;
- private-key paths are not echoed by authentication failures;
- only direct TCP, remote Unix-socket, and explicitly requested remote TCP
  forwarding are exposed;
- remote command, SFTP, agent forwarding, and implicit listener exposure remain
  unavailable;
- cached sessions are scoped to one service lifetime and cleared during
  shutdown.

The OpenSSH regression suite is:
`cargo test -p eggress-transport-ssh --test openssh -- --nocapture`.

## Standalone UDP security

`validate_standalone_target()` in `crates/eggress-udp/src/security.rs` validates UDP relay targets against private/reserved IP ranges (same ranges as DNS rebinding protection). Called from standalone UDP relay paths instead of the weaker `validate_target()`.

Uses `allow_private_egress = true` (pproxy compat default) to allow private targets when explicitly configured.

## Legacy Shadowsocks boundary

The `legacy-crypto` feature is compatibility-only. It is compiled into the
default `full` build but never selected unless configured. Its stream ciphers
are unauthenticated; OTA HMAC is verified incrementally and wrong or truncated
tags must fail closed. Keep the warning visible, bound OTA chunk sizes,
preserve monotonic per-direction sequence numbers, and never reuse this
implementation for native secure defaults. The whole 2.7.9 inventory must have
oracle vectors, fragmented TCP/UDP tests, feature-off rejection, and
wrong-HMAC coverage. CAST5, IDEA and RC2 use maintained RustCrypto block
ciphers; SEED is an in-tree safe-Rust port of pproxy's pure-Python SEED, so a
change to it needs pproxy ciphertext evidence, and any further cipher needs
either a maintained primitive or the same oracle-derived justification.

## Security testing patterns

### Credential leak tests
`crates/eggress-embed/tests/error_redaction.rs` — verifies no credentials appear in error messages, Display impls, or logging.

### Security invariant tests
`crates/eggress-runtime/tests/security_invariants.rs` — runtime security constraints and invariants.

### Fuzz targets (11 total)
All in `fuzz/fuzz_targets/`:
- `uri_parse` — URI parser
- `socks5_handshake` — SOCKS5 method negotiation + CONNECT/UDP_ASSOCIATE
- `socks5_udp_datagram` — SOCKS5 UDP datagram codec
- `http_connect_response` — HTTP CONNECT status/headers
- `trojan_request` — Trojan password + request
- `trojan_accept` — Trojan server-side accept parser
- `route_match` — Route matcher evaluation
- `shadowsocks_frame` — Shadowsocks frame parser
- `toml_config` — TOML config parser
- `websocket_handshake` — WebSocket handshake parser
- `h2_connect_authority` — H2 CONNECT authority parser

### Soak tests (all `#[ignore]`)
In `crates/eggress-runtime/tests/load.rs`:
- `load_test_slowloris_handshake` — slow connection attacks
- `load_test_auth_failure_burst` — auth brute-force simulation
- `load_test_udp_association_churn` — UDP association churn stress

### Security invariants test
`crates/eggress-runtime/tests/security_invariants.rs` — runtime security constraints.

## Running security tests

```bash
# Security invariant tests
cargo test -p eggress-runtime --test security_invariants

# Load/soak tests (ignored by default)
cargo test -p eggress-runtime --test load -- --ignored

# Fuzz smoke tests (no cargo-fuzz needed)
cargo test -p eggress-protocol-socks --test fuzz_smoke
cargo test -p eggress-uri --test fuzz_smoke

# Fuzz targets (requires cargo-fuzz)
cargo fuzz run shadowsocks_frame -- -runs=1000
cargo fuzz run toml_config -- -runs=1000
cargo fuzz run uri_parse -- -runs=1000
cargo fuzz run socks5_handshake -- -runs=1000
cargo fuzz run socks5_udp_datagram -- -runs=1000
cargo fuzz run http_connect_response -- -runs=1000
cargo fuzz run trojan_request -- -runs=1000
cargo fuzz run route_match -- -runs=1000

# Fuzz target compilation check (no cargo-fuzz needed)
cargo check --manifest-path fuzz/Cargo.toml --bins
cargo test --manifest-path fuzz/Cargo.toml --no-run

# Error redaction tests
cargo test -p eggress-embed --test error_redaction

# Full workspace security surface
cargo clippy --workspace --all-targets -- -D warnings
cargo deny --workspace check
cargo audit --ignore RUSTSEC-2023-0071
```

## Closure audit

Run the optional representative pproxy differential checks when a security
change affects the compatibility surface:

```bash
EGRESS_RUN_PPROXY_DIFFERENTIAL=1 cargo test -p eggress-cli --test pproxy_differential -- --ignored --test-threads=1
```

## Security documentation

- `SECURITY.md` — vulnerability disclosure process
- `docs/security/SECURE_CONFIGURATION.md` — secure deployment guide
- `docs/security/PPROXY_COMPAT_SECURITY_DIFFERENCES.md` — security differences vs pproxy
- `docs/security/THREAT_MODEL.md` — full threat model
- `docs/security/REDACTION_POLICY.md` — credential redaction policy
- `docs/security/HARDENING_GUIDE.md` — hardening checklist
- `docs/security/OPEN_PROXY_PREVENTION.md` — open-proxy prevention
- `docs/security/REVERSE_SECURITY.md` — reverse channel security
- `docs/SECURITY_REVIEW.md` — security review and residual risks

## Cipher regression notes

Two past cipher defects are covered by regression tests in
`python/tests/test_protocol_cipher.py` — keep this coverage green when
touching cipher code:

- `AEADCipher.setup_iv` previously set `self._iv` but did not update `self._current_nonce`, so `encrypt()` after `setup_iv()` would use a stale random nonce. Fix: added an `AEADCipher.setup_iv` override that delegates to `setup_nonce`.
- `BaseCipher.__copy__` re-ran `__init__`, which re-initialized the AEAD nonce. Fix: added `AEADCipher.__copy__` that does a proper shallow `__dict__` copy via `__new__`.

For new AEAD cipher work, also add a known-answer vector test against NIST SP 800-38D or RFC 8439 to `TestAEADKnownAnswerVectors`.
