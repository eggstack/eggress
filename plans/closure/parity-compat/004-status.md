# Parity Compat Milestone 004 — Closure Status

Status: closed

Source implementation plan:

- `plans/implementation/parity-compat/004-default-parity-shipping-and-remaining-gaps.md`

Source subsystem roadmap:

- `plans/subsystems/parity-compat-roadmap.md` §12 milestone status

Repository baseline reviewed: `main` at `782995f` (workspace `1.0.12`)

Implementation commits or pull requests:

- The commit that introduces this record. No tag, version bump or publication
  was created by this milestone.

## 1. Executive finding

At least full functional parity with pinned `pproxy==2.7.9` is now the shipping
default, and the canonical manifest carries **zero** `gap`, zero `unsupported`
and zero `intentional_non_parity` entries across 163 capabilities.

All four tracked capability gaps are resolved, but not in the way the plan
predicted:

- **W4** was real but narrower than recorded. The divergence is in the *reply*
  direction only, so `eggress-udp` gained an explicit two-valued reply framing
  rather than a general framing negotiation.
- **W2** closed with three maintained RustCrypto crates plus one in-tree safe
  port (SEED), so no new `unsafe` and no new ADR were needed.
- **W1** closed with the documented second `unsafe` exception (ADR-0005), and
  deliberately implements the *correct* 84-byte `pfioc_natlook` instead of
  reproducing pproxy's malformed 82-byte packing (a premise now known to be
  wrong; see ADR-0006).
- **W3 was withdrawn as a false gap.** Pinned 2.7.9 has no SSR-over-UDP and no
  external plugin loader, so neither can be a parity gap. The one real
  divergence underneath it — OTA-tagged ATYPs in SSR framing — was fixed.

Two defects were found while closing the gaps and are fixed here: the
documented `standalone_pproxy_udp` listener mode was never started by the
runtime supervisor (it bound nothing), and the pinned oracle's own `pf` ioctl is
malformed. The first made a `matched` claim impossible to support; the second is
recorded as an upstream defect that this implementation does not copy.

## 2. Requirement-to-evidence matrix

| Requirement | Evidence | Result | Notes |
|---|---|---|---|
| Parity is the required target and ships by default | `eggress-cli`/`eggress-embed` `full` include `ssh`, `quic`, `pproxy-legacy`, `legacy-crypto` (CLI: `pproxy-daemon`); `slim` is the opt-out | pass | ADR-0004; `cargo check` on both graphs |
| No manifest entry carries `status = "gap"` | `python3 scripts/validate_pproxy_parity_manifest.py --strict` | pass | 163 capabilities: `drop_in` 91, `compatible_with_warning` 56, `native_equivalent` 16, `intentional_non_parity` 0, `unsupported` 0 |
| No `intentional_non_parity` disposes of an upstream capability | manifest scan | pass | 0 entries |
| W4: pproxy UDP reply framing interoperates in both directions | `codec::tests::framing_modes_encode_replies_and_decode_requests_identically`, `standalone_udp::standalone_udp_rfc1928_reply_keeps_header`, `socks5_upstream::standalone_pproxy_upstream_bare_reply_delivered_as_payload`, `runtime/tests/udp.rs::standalone_pproxy_udp_uses_bare_payload_replies` | pass | Oracle-confirmed reply-only divergence |
| W4: native SOCKS5 UDP ASSOCIATE unchanged | `relay.rs` and `hop.rs` untouched; `crates/eggress-udp/tests/udp_integration.rs` unchanged and green | pass | Strict RFC 1928 both directions |
| W4: `standalone_pproxy_udp` is actually served | `supervisor.rs` binds and spawns `standalone_udp_relay_with_framing`; `standalone_pproxy_udp_uses_bare_payload_replies` asserts the supervisor path | pass | Previously a silent no-op |
| W2: `cast5-cfb`, `idea-cfb`, `rc2-cfb`, `seed-cfb` interoperate | `legacy::tests::new_legacy_cipher_known_answer_vectors` against oracle ciphertexts and raw block vectors; `legacy::tests::stream_vectors_are_fragmentation_invariant` | pass | Key/IV 16/8, 16/8, 16/8, 16/16 |
| W2: no new `unsafe`, no silent substitution | `cast5`/`idea`/`rc2` crates; `SeedCipher` in safe Rust; no `allow(unsafe_code)` added to the crate | pass | Unsupported names still fail closed |
| W1: correct 84-byte `pfioc_natlook` | `std::mem::size_of`/`offset_of!` compile-time asserts; `pf_natlook_request_encodes_ipv4_tuple`, `pf_natlook_result_parses_ipv4_and_ipv6` | pass | Asserts evaluate on Linux too |
| W1: fail-closed capability probe | `platform.rs` opens `/dev/pf` read-write → `Available` / `MissingPrivilege` / `KernelUnsupported` | pass | `macos_pf_real_probe_returns_probe_status` (macOS only) |
| W1: claim is not overstated | manifest `protocol.macos_pf_transparent` = `compatible_with_warning` / `platform_limited`, evidence `unit` | pass | No macOS hardware in CI |
| W3: no SSR-over-UDP or external plugin loader in 2.7.9 | `proto.py:SSR` has only `guess`/`accept`/`connect`; `udp_*` only on `SS(SSR)`; `plugin.py:152` closed `PLUGIN` dict, `get_plugin` indexes it | pass | Entry deleted, not implemented |
| W3: OTA-tagged SSR ATYPs accepted | `compat/ssr.rs` maps `0x11`/`0x13`/`0x14`; `ssr_accept_treats_ota_tagged_address_types_as_plain` | pass | `SSR` carries no OTA HMAC |
| Manifest and matrix change together | `--check-matrix` | pass | 33 cells, 10 chains, 6 constraints |
| `insecure-quic` never in a default build | feature graph review | pass | Test-only |
| No claim that published `v1.0.12` contains the new defaults | docs review | pass | Recorded in plan, roadmap and matrix |

## 3. Oracle evidence behind the claims

All of the following came from the pinned checkout at
`09d4752f17ed6787e1a073c93980eec019887ee3`, not from names or shapes.

**W3 withdrawal.** `proto.py` defines `class SSR(BaseProtocol)` with only
`guess/accept/connect`; the UDP methods exist solely on `SS(SSR)`.
`plugin.py:152` builds `PLUGIN = {cls.name(): cls for name, cls in globals().items() if name.endswith("_Plugin")}`
and `get_plugin` only indexes that dict. There is no external loader and no SSR
datagram path to emulate.

**W4 framing.** `Socks5.udp_accept` requires `\x00\x00\x00` + ATYP and
`udp_connect` emits `\x00\x00\x00\x03` + length + domain + port — both standard
RFC 1928. `Socks5` overrides neither `udp_pack` nor `udp_unpack`, so
`server.py:106-128 datagram_handler` replies with the bare payload. A live probe
against a patched oracle driver sent `000000017f000001913f68656c6c6f` and
received `4543484f3a68656c6c6f` = `b'ECHO:hello'`, with no RSV/FRAG/ATYP header.
Function-level confirmation: `lproto.udp_pack(...)` returns the bare payload,
`s5.udp_unpack(<standard-framed>)` leaves the header in place, and `SS.udp_pack`
does prepend a header (`0101020304005078`).

Live pproxy UDP on modern CPython needs one patch: `print_server_started`
(`server.py:883-884`) iterates `server.sockets`, which
`_SelectorDatagramTransport` lacks. Only the startup banner was patched; no
protocol behavior was.

**W2 inventory.** `cipherpy.MAP` contains `idea-cfb`, `rc2-cfb` and `seed-cfb`
but not `cast5-cfb`; CAST5 exists only in `cipher.py` through pycryptodome
(`CAST.MODE_CFB`, `segment_size=64`). Key/IV: cast5/idea/rc2 16/8, seed 16/16.
Upstream defect to remember: `RAW.CACHE` in `cipherpy.py` is shared across all
pure-Python block ciphers and keyed only by the derived key, so the first cipher
used poisons later ones in the same process (SEED failed with an RC2 8-byte-block
error until each vector was generated in a fresh process).

**W1 layout.** XNU `bsd/net/pfvar.h` gives `struct pfioc_natlook` as four 16-byte
`pf_addr` (0/16/32/48), four 4-byte `union pf_state_xport` (64/68/72/76), then
`sa_family_t af`@80, `proto`@81, `proto_variant`@82, `direction`@83; total 84 =
`0x54`, matching `DIOCNATLOOK = 0xc0544417`. pproxy packs 82 bytes
(`!16s16s32xHxxHxx8xBBxB`), writing its fields at 78/79/81 while the kernel reads
84, so its own path is malformed. That is why `pf` cannot be differential-tested
against the oracle at all.

> **Correction (M006, 2026-12-03; ADR-0006).** `struct.calcsize` for
> `!16s16s32xHxxHxx8xBBxB` is 84, with `sport`/`dport` at 64/68 and
> `af`/`proto`/`direction` at 80/81/83 (`proto_variant`@82 is zero); pproxy's
> reads of `rdaddr`@48 and `rdxport.port`@76 are correct. The request is
> byte-equivalent to Eggress's. Encoding is differential-checkable; runtime
> verification needs a disposable macOS runner.

## 4. Verification executed

### Commands run

```bash
cargo fmt --all
cargo fmt --all -- --check
cargo check -p eggress-udp -p eggress-runtime -p eggress-server --all-targets
cargo test --locked -p eggress-protocol-shadowsocks --features legacy-crypto,pproxy-legacy
cargo test --locked -p eggress-udp
cargo test --locked -p eggress-udp --test standalone_udp
cargo test --locked -p eggress-udp --test socks5_upstream
cargo test --locked -p eggress-udp codec::tests
cargo test --locked -p eggress-server listener
cargo test --locked -p eggress-server pf_natlook
cargo test --locked -p eggress-runtime platform
cargo test --locked -p eggress-runtime --test udp
cargo test --locked -p eggress-runtime --test transparent
python3 scripts/validate_pproxy_parity_manifest.py --strict docs/parity/pproxy_capability_manifest.toml
python3 scripts/validate_pproxy_parity_manifest.py docs/parity/pproxy_capability_manifest.toml --check-matrix docs/parity/composition_matrix.toml
cargo check -p eggress-cli -p eggress-server --locked --all-targets
cargo check -p eggress-cli --locked --no-default-features --features slim --bins
cargo check -p eggress-embed --locked
cargo check -p eggress-embed --locked --no-default-features --features slim
cargo check -p eggress-embed --locked --no-default-features --features ssh
cargo check -p eggress-embed --locked --no-default-features --features pproxy-compat
cargo check -p eggress-embed --locked --no-default-features --features ssh,pproxy-compat
cargo check -p eggress-python --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked --no-fail-fast
```

### Results

- `cargo fmt --all` then `-- --check` — clean.
- `cargo check -p eggress-udp -p eggress-runtime -p eggress-server --all-targets`
  — pass, no warnings (one `dead_code` warning on the macOS-only
  `parse_pf_natlook_result` was fixed by gating it to `target_os = "macos"`).
- `cargo test -p eggress-protocol-shadowsocks --features legacy-crypto,pproxy-legacy`
  — pass: 117 lib tests including `new_legacy_cipher_known_answer_vectors`,
  `pproxy_279_known_answer_vectors` and
  `stream_vectors_are_fragmentation_invariant`; 1 ignored (pre-existing).
- `cargo test -p eggress-udp --test standalone_udp` — pass: 18/18, including
  `standalone_udp_rfc1928_reply_keeps_header`.
- `cargo test -p eggress-udp --test socks5_upstream` — pass: 13/13, including
  `standalone_pproxy_upstream_bare_reply_delivered_as_payload`.
- `cargo test -p eggress-udp codec::tests` — pass: 7/7, including
  `framing_maps_only_the_socks5_modes` and
  `framing_modes_encode_replies_and_decode_requests_identically`.
- `cargo test -p eggress-server pf_natlook` — pass: 2/2
  (`pf_natlook_request_encodes_ipv4_tuple`,
  `pf_natlook_result_parses_ipv4_and_ipv6`).
- `cargo test -p eggress-runtime --test udp` — pass: 27/27, including
  `standalone_pproxy_udp_uses_bare_payload_replies` (supervisor path).
- `cargo test -p eggress-runtime --test transparent` — pass: 8/8, including
  `test_transparent_pf_protocol_accepted`.
- Manifest `--strict` — PASS, 163 capabilities, `unsupported` 0,
  `intentional_non_parity` 0.
- Manifest `--check-matrix` — valid: 33 cells, 10 chains, 6 constraints.
- `cargo check -p eggress-cli -p eggress-server --all-targets` — pass.
- `cargo clippy --workspace --all-targets --locked -- -D warnings` — clean
  (exit 0). Reaching it required the gate fallouts listed below.
- `cargo check` feature slices — every one exit 0: `eggress-cli` default and
  `--no-default-features --features slim --bins`; `eggress-embed` default,
  `slim`, and the no-default `ssh`, `pproxy-compat`, `ssh,pproxy-compat`
  slices; `eggress-python`.
- `cargo test --workspace --locked --no-fail-fast` — 138 test targets; 137
  green. The remaining one is the `eggress` bin target, green under
  `--test-threads=1` (49/49) and failing only on pre-existing concurrency
  flakes that predate this milestone: the `PATH` race described below (fixed
  here) and an `ETXTBSY` "Text file busy" race between tests that write an
  executable script and tests that fork, which hit three different
  `update::*` tests across runs. None of them touch code this milestone
  changed.

### Gate fallouts fixed

Making parity the default changed which code the compiler and linter reach.
Five pre-existing problems surfaced only in the new feature graph and were
fixed rather than suppressed:

1. `ConnectionConfig::ssh_sessions` (cfg `ssh`) became mandatory for ten test
   initializers — six in `eggress-cli` tests (`interoperability_curl.rs`,
   `interoperability_pproxy.rs` ×2, `pproxy_differential.rs`,
   `differential_pproxy.rs` ×2) and four in `eggress-server/src/lib.rs`. Each
   now sets `#[cfg(feature = "ssh")] ssh_sessions: None`, matching the existing
   `commands/run.rs` idiom.
2. `build_chain_executor` arity tracks `ssh`, so `benches/tls_setup.rs` now
   uses the feature-agnostic `build_chain_executor_with_options`, and
   `eggress-runtime/tests/upstream_protocols.rs` uses the same cfg dual-arm as
   `eggress-cli/src/lib.rs`.
3. `eggress-embed/tests/ssh.rs` held a `std::sync::MutexGuard` across
   `sessions.shutdown().await`, which only escaped linting while `ssh` sat
   outside the default graph; the guard is now scoped to a block.
4. `crates/eggress-config/composition_matrix.toml` and
   `docs/parity/composition_matrix.toml` had diverged, and the canonical copy
   still called legacy ciphers "explicitly opt-in". Both now say the whole
   2.7.9 inventory is compiled into the default build.
5. `ci.yml` still ran `cargo check -p eggress-cli --no-default-features
   --features full,ssh,quic,pproxy-legacy,legacy-crypto,pproxy-daemon`, which now
   describes the default build. That step checks `--features slim` instead, and
   a scoped `eggress-runtime` test step keeps the two lean-graph rejection tests
   running despite workspace feature unification.

Two runtime tests also encoded the lean default as a premise: both asserted
that `rc4-md5` is rejected, which stopped being true once `legacy-crypto`
entered the default graph. `shadowsocks_upstream_unsupported_method_rejected`
and `shadowsocks_udp_unsupported_method_rejected` are now gated to
`not(feature = "legacy-crypto")`, and the TCP one also bounds its SOCKS5 reply
read — previously the same regression became a 954-second hang instead of a
failure.

### Not verified, and why

- **macOS `pf` runtime behavior.** No macOS runner exists here, so the ioctl has
  never executed. Only the layout asserts and the pure request/response
  encode/parse paths are verified, which is why the claim is `platform_limited`
  and not `matched`. Darwin cross-compilation was also attempted and fails in
  `ring`'s C build because the host Linux `cc` rejects Apple-specific flags;
  that is a toolchain limitation, not a code finding.
- **Live differential coverage of pproxy UDP framing.** Impossible on current
  CPython without patching the oracle's startup banner, as described in §3. The
  framing claim rests on captured wire bytes from a patched-banner run plus the
  oracle's own function-level behavior.
- **pf differential testing.** Impossible by construction: the oracle's request
  is malformed.

## 5. Invariant review

| Source-plan invariant (§5) | Evidence | Status |
|---|---|---|
| `insecure-quic` never in a default or release build | feature graph unchanged by this pass | holds |
| Legacy ciphers unauthenticated, warning-bearing, unselected unless configured | `legacy-crypto` warning path untouched; only inventory dispatch added | holds |
| `slim`/`common` stay free of russh, quinn and legacy crypto | `slim` reproduces the previous reduced set | holds |
| Oracle pin stays `2.7.9` at `09d4752f` | no oracle or manifest pin change | holds |
| Manifest and matrix change together | both edited; `--check-matrix` pass | holds |
| Native SOCKS5 UDP ASSOCIATE keeps strict RFC 1928 | `relay.rs`, `hop.rs` and `udp_integration.rs` untouched | holds |
| No claim that `v1.0.12` contains the new defaults | plan §5, roadmap and matrix all say so | holds |
| `unsafe_code` stays denied except documented per-function exceptions | 4 allowances in `transparent.rs`: 3 pre-existing Linux, 1 new macOS, each with `// SAFETY:` and ADR coverage | holds |

## 6. Failure and recovery review

- Idempotency: `UdpFraming` is a pure `Copy` enum; no state or cache was added.
- Cancellation races: the standalone relay inherits the existing
  `CancellationToken` plumbing and its `closes_on_cancel` test still passes.
- Supervisor restart: the relay is spawned on the same `TaskTracker` as the other
  relay kinds, so shutdown ordering is unchanged.
- Partial persistence: not applicable; nothing is persisted.
- Resource release: the standalone relay owns one socket plus per-client flows,
  bounded by the same `UdpLimits` as before.
- Malformed input: request decoding is unchanged in both framings, so the
  existing bounded-parser tests still gate it.
- macOS `/dev/pf` failure: mapped to `PrivilegeRequired`,
  `UnsupportedPlatform`, or `NoOriginalDestination`, never a silent fallback.

## 7. Migration and compatibility review

- Config migration: none. `mode = "standalone_pproxy_udp"` previously parsed but
  served nothing; it now serves. That is a behavior fix, not a breaking change,
  because the documented contract already promised the behavior.
- Wire compatibility: pproxy UDP peers now interoperate on the pproxy paths.
  RFC 1928 clients on `socks5_udp_associate` are unaffected. A pproxy-shaped
  reply is only ever produced where a pproxy-shaped listener mode was
  configured, so no existing native deployment changes behavior.
- Rollback: revert the `eggress-udp`, `eggress-runtime`, `eggress-server` and
  `eggress-protocol-shadowsocks` files listed above plus the manifest and doc
  edits. No persistent state, schema or version change exists to roll back.

## 8. Security review

- New dependencies: `cast5` 0.12, `idea` 0.6, `rc2` 0.9 — all RustCrypto, all
  optional behind `legacy-crypto`, none requiring C or build scripts. They are
  only reachable when an operator configures one of the four names.
- No new `unsafe`. SEED is a safe-Rust port; the only new FFI is the documented
  macOS ioctl, which is gated, per-function allowed, and carries a `// SAFETY:`
  justification pinned by compile-time layout asserts.
- The four exotic ciphers are unauthenticated, exactly like the rest of the
  legacy inventory. They do not weaken AEAD defaults and are never selected
  implicitly.
- The `pf` path opens `/dev/pf` per lookup and never retains the descriptor; a
  permission failure is reported, not swallowed.
- No credential or secret-bearing material was added to any log or diagnostic.

## 9. Documentation and operations

Updated to the closed state: `README.md`, `docs/CAPABILITIES.md`,
`docs/ROADMAP.md`, `docs/PPROXY_MIGRATION.md`, `docs/CONFIG_REFERENCE.md`,
`docs/protocols/SHADOWSOCKS.md`, `docs/protocols/SHADOWSOCKS_LEGACY.md`,
`docs/protocols/SHADOWSOCKSR.md`, `docs/architecture/protocols-shadowsocks.md`,
`docs/architecture/pproxy-compat.md`, `docs/SECURITY_REVIEW.md`,
`docs/COMPATIBILITY_EVIDENCE.md`, `docs/release/MIGRATION_FROM_PPROXY_FINAL.md`,
`docs/release/PLATFORM_SUPPORT_MATRIX.md`, `docs/parity/README.md`,
`docs/parity/PPROXY_PRACTICAL_COMPATIBILITY_MATRIX.md`,
`docs/parity/PPROXY_CLOSURE_SCENARIOS.md`, `docs/parity/composition_matrix.toml`,
`docs/python/PPROXY_API_INVENTORY.md`, `tests/compat/fixtures/pproxy_ssr_behavior.md`,
and the `rust-proxy-dev`, `security-dev` and `testing` skills.

New records: `plans/adrs/ADR-0005-macos-pf-original-destination.md` (accepted),
`plans/implementation/parity-compat/005-httpadmin-boundary.md`, this closure
record. `docs/adr/ADR_macos_pf_transparent_proxy.md` and
`docs/adr/ADR_quic_h3_pproxy_parity.md` style conventions were followed: the pf
ADR carries a superseded banner and its body is not rewritten.

Operator-visible changes: a `standalone_pproxy_udp` listener now actually binds
and serves; four previously-refused cipher names now work.

## 10. Unresolved findings

| Severity | Finding | Impact | Required action |
|---|---|---|---|
| medium | macOS `pf` original-destination recovery has never executed. No macOS runner is in CI, and Darwin cross-compilation fails in `ring`'s C build under a Linux host `cc`. | A defect in the ioctl path would only appear on real macOS hardware. | Add a macOS CI job or a disposable macOS runner before promoting `protocol.macos_pf_transparent` beyond `platform_limited`. |
| medium | pproxy UDP framing has no live differential test because pproxy 2.7.9 `-ul` cannot start on modern CPython without patching its startup banner. | The `matched` claim rests on captured wire bytes plus function-level oracle behavior rather than a repeatable suite. | Keep the patched-banner driver as a documented, gated harness if this needs continuous coverage. |
| low | SEED is an in-tree port with no upstream security feed. | A future SEED-related primitive flaw would be found by us, not upstream. | Accepted for compatibility; it is opt-in per listener and unauthenticated anyway. |
| low | The Python `eggress.cipher` convenience classes still raise for `cast5-cfb`, `idea-cfb`, `rc2-cfb` and `seed-cfb`, while the Rust proxy now speaks them. | A user calling the Python cipher objects directly cannot construct these four. | Recorded as `python = "partial"` on `protocol.shadowsocks_legacy_exotic_methods`; implement only if the Python mirror is expected to match the wire inventory. |
| low | `docs/PPROXY_PARITY_SPEC.md` still describes the pre-closure state. | It is explicitly marked historical/provenance-only at the top of the file. | Left unchanged by design; do not treat it as current. |
| low | `docs/PYTHON_BINDINGS.md` still lists `cast5-cfb` among Python-side legacy ciphers that raise. | Accurate for the Python module, inconsistent-looking beside the Rust claim. | Same disposition as the previous row: Python scope, recorded as `partial`. |
| low | No runtime test drives a legacy-cipher Shadowsocks upstream end to end in the parity build; the two tests that asserted the lean-build rejection are now gated to `not(feature = "legacy-crypto")`. | The legacy cipher path is covered by protocol-crate known-answer vectors plus stream and UDP roundtrips, not by a runtime chain. | Add a legacy-Shadowsocks server fixture if runtime coverage of the default cipher inventory is required. The gated rejection tests themselves still run in CI: `ci.yml` gained a scoped `cargo test -p eggress-runtime --test shadowsocks_tcp --test shadowsocks_udp` step, because `--workspace` feature unification compiles them out. |
| low | The `eggress` bin test target carried two pre-existing concurrency flakes: a deterministic `PATH` race (the offline fixture could not resolve `gzip` while `path_tools_are_not_trusted` held a rewritten process-global `PATH`) and a rarer `ETXTBSY` ("Text file busy") in `update::eggup::tests::wrong_candidate_version_leaves_install_untouched`. | Either can turn the workspace gate red with no product change behind it. | The `PATH` race is fixed here with a shared `ENV_LOCK` mutex serializing the `PATH`-mutating test against the child-process fixture tests. The `ETXTBSY` flake remains open; it is unrelated to this milestone and needs an exec/side fix. |

## 11. Roadmap disposition

Milestone closed. The parity-default feature graph, the contract inversion, all
four capability closures (one by withdrawal), the W5 boundary record, the
manifest, the matrix and the documentation are complete and validated.

`platform_limited` is a valid strict status, so the macOS `pf` claim closes this
milestone without being overstated as `matched`. The outstanding macOS
verification in §10 is a hardware/CI limitation tracked against that claim, not
a closure condition for M004.

No release, tag, version bump or publish action is part of this milestone, and
published `v1.0.12` artifacts do not contain the new defaults.

## 12. Registry updates

Applied by this pass in `plans/registry.md` and
`plans/subsystems/parity-compat-roadmap.md`:

- Parity Compat M004 marked closed, pointing at this record;
- Parity Compat M005 registered as a recorded boundary, not a capability gap;
- the subsystem row now states that the manifest has zero `gap` and zero
  `intentional_non_parity` entries, and that no release is authorized.

The manifest, matrix and generated reports are consistent with this record.
