# Parity Compat Milestone 006 — Closure Status

Status: closed

Source implementation plan:

- `plans/implementation/parity-compat/006-post-m004-parity-audit-corrective.md`

Source subsystem roadmap:

- `plans/subsystems/parity-compat-roadmap.md` (milestone 6)

Repository baseline reviewed: `92bca06` (workspace 1.0.12)

Implementation commits or pull requests:

- none — the milestone is uncommitted working-tree state on top of `92bca06`.
  It authorizes no version bump, tag, push, or publication.

## 1. Executive finding

All six findings and all four polish items from the post-M004 audit are closed
without changing a single capability tier, status, or evidence level.

The blocker (F1) was a false primary-source claim, not a defect in the
implementation. ADR-0005 asserted that pinned pproxy 2.7.9 packs
`!16s16s32xHxxHxx8xBBxB` into 82 bytes, displacing `af`/`proto`/`direction`
and submitting a malformed ioctl. The format's `struct.calcsize` is 84, with
`sport`@64, `dport`@68, `af`@80, `proto`@81, `proto_variant`@82 zero and
`direction`@83 — the XNU layout, and the size encoded in `DIOCNATLOOK`
(`0xc0544417` → `0x54`). pproxy's request is correctly encoded and eggress's
`make_pf_natlook`/`parse_pf_natlook_bytes` is byte-equivalent to it, so
ADR-0005's decision survived and only its premise was superseded (ADR-0006).
Two downstream conclusions were withdrawn with it: that the `pf` path "cannot
be differential-tested against the oracle at all" (the encoding is checkable;
what is missing is a disposable macOS runner), and any implication that
upstream behaviour had to be corrected for the feature to work.

The should-fix items closed as follows:

- **F2** — `UdpFraming::Pproxy` no longer adopts a standard upstream's RFC 1928
  header as payload. Normalization lives in `UdpFraming::decode_upstream_reply`
  and strips a header only when it names the flow's destination.
- **F3** — the canonical manifest no longer describes the legacy stream
  ciphers as opt-in; a contract guard test prevents the wording from returning.
- **F4** — CI executes `cli_exit_codes` under both the default and `slim`
  graphs.
- **F5** — the recorded oracle UDP reply vector is asserted by a named test.
- **F6** — `docs/INSTALLATION.md` no longer promises the parity feature set for
  the published `v1.0.12` archives.

P1–P4 (mock ATYP awareness, `encode_reply` buffer replacement, the runtime test
port race, the `slim` facade caveat) are also closed.

## 2. Requirement-to-evidence matrix

| Requirement | Evidence | Result | Notes |
|---|---|---|---|
| F1: no file outside the superseded ADR-0005 body asserts a 82-byte buffer or a malformed ioctl | acceptance grep (`82-byte\|82 bytes\|malformed ioctl\|malformed packed\|malformed 82`) | pass | Remaining hits: ADR-0005's superseded body; provenance/correction notes in the two M004 records and the accepted unsafe-boundary ADR, each stating the correction; and the audit/finding descriptions in the M006 plan, this record, and `plans/registry.md` |
| F1: `protocol.macos_pf_transparent` stays `platform_limited` and its `pproxy_behavior` describes pproxy | manifest read + `--strict` validator | pass | Status unchanged; `pproxy_behavior` now records the 84-byte packing and the fields pproxy actually sets and reads |
| F2: a Pproxy listener delivers the same bare payload for pproxy-bare and standard-headered upstreams | `socks5_upstream::standalone_pproxy_upstream_bare_reply_delivered_as_payload`, `socks5_upstream::standalone_pproxy_upstream_standard_headered_reply_delivered_as_payload` | pass | 14 tests in that target |
| F2: a header that does not match the flow target is not adopted | `codec::pproxy_framing_does_not_adopt_mismatched_upstream_header` | pass | Whole datagram is delivered as payload |
| F2: the strict RFC 1928 path did not loosen | `codec::rfc1928_framing_rejects_mismatched_upstream_header`, `standalone_udp::standalone_udp_rfc1928_reply_keeps_header` | pass | `socks5_udp_associate`/`udp_relay_loop` unchanged |
| F3: no manifest field claims an opt-in native build | `canonical_manifest::parity_features_no_stale_opt_in_wording` | pass | Fails on the pre-correction string; see §4 |
| F3: manifest still validates | `validate_pproxy_parity_manifest.py --strict` and `--check-matrix` | pass | 163 capabilities: 91 `drop_in`, 56 `compatible_with_warning`, 16 `native_equivalent`, 0 `gap`/`intentional_non_parity`/`unsupported`; matrix 33 cells, 10 chains, 6 constraints |
| F4: CI executes the exit-code suite under both graphs | `.github/workflows/ci.yml` lean-graph step + local runs of both configurations | pass | Step added to the updater-matrix job, Linux lane; both configurations executed locally |
| F5: the oracle UDP reply vector is asserted by a named test | `codec::pproxy_framing_matches_recorded_oracle_vector` | pass | Literal request/reply bytes; manifest `tests` list references the function |
| F6: published documentation does not promise parity for `v1.0.12` | `docs/INSTALLATION.md` release-boundary section, plus the custom-build passage | pass | `v1.0.12` `full` is byte-identical to today's `slim` (verified from the tag) |
| P1: the bare-response mock is ATYP-aware | `crates/eggress-udp/src/testkit.rs` | pass | IPv4/IPv6/domain header lengths derived from ATYP |
| P2: `encode_reply` replaces `out` | `codec::encode_reply_replaces_existing_buffer_contents` | pass | Both framings clear; the sole caller's redundant clear removed |
| P3: the runtime UDP test has no port race | `crates/eggress-runtime/tests/udp.rs` | pass | Three candidate ports, early-exit detection, 5 s per-attempt bound, loud failure |
| P4: the facade `slim` difference is documented | `docs/architecture/overview.md` feature table | pass | CLI `slim` drops `pproxy-legacy`; embed `slim` keeps it |
| No version bump, tag, push, or publication | `git log`, `crates/*/Cargo.toml` | pass | HEAD still `92bca06`; workspace still 1.0.12 |

## 3. Production implementation evidence

**macOS `pf` record (documentation only).** `plans/adrs/ADR-0006-macos-pf-natlook-layout.md`
(new, accepted) records the corrected arithmetic, the reproduce command, and
the statement that the implementation is byte-equivalent to pproxy.
`plans/adrs/ADR-0005-macos-pf-original-destination.md` changed only its status
line, which now marks the premise superseded and states that the decision
stands; its body is untouched. No Rust behaviour changed: `transparent.rs`
received a comment correction only, and the `#[repr(C)]` struct, its
compile-time size/offset asserts, and the single per-function
`#[allow(unsafe_code)]` are unchanged.

**Pproxy upstream reply (F2).** `UdpFraming::decode_upstream_reply` is now the
single decoder for upstream replies. `Rfc1928` keeps the previous strict
behaviour (decode, require address equivalence, else drop). `Pproxy` strips a
well-formed header only when it names the flow's destination, and otherwise
delivers the whole datagram as the bare payload. `standalone.rs` routes the
SOCKS5-upstream receive task through it; the Shadowsocks receive arm was left
semantically identical (its comparison is now fully qualified because the
helper is no longer imported at module scope). Listener framing is still
selected by the compiled UDP mode: no negotiation, autodetect, or fallback was
added, and no task, channel, or buffer was introduced.

**Manifest contract (F1, F3, F2, F5).** `protocol.macos_pf_transparent` gained a
corrected `pproxy_behavior`, a corrected `implementation` reference
(ADR-0006), and a `notes`/`rationale` pair that withdraws the "upstream defect"
and "cannot be differential-tested" reasoning.
`python.cipher_dependency_policy.eggress_behavior` now separates the two facts:
the native default build compiles the inventory in, while the pure-Python
`eggress.cipher` classes still raise for `idea`/`rc2`/`cast5`/`seed` because no
`cryptography` backend provides them.
`protocol.socks5_udp_pproxy_framing` records the upstream-normalization policy
in `notes` and names five new tests.

**CI (F4).** `.github/workflows/ci.yml` gained a lean-graph step in the
`updater-matrix` job (`if: runner.os == 'Linux'`) that runs
`cargo test -p eggress-cli --locked --no-default-features --features slim --test
cli_exit_codes`. The existing default-feature run of the same target is
unchanged.

**Release wording (F6).** `docs/INSTALLATION.md` now states which feature set
the *published* `v1.0.12` archives carry, that parity archives require a later
release, and that a version string cannot distinguish the two, so the next
release must bump the version. The custom-build passage is qualified the same
way.

## 4. Verification executed

### Commands run

```bash
# F1 arithmetic
python3 -c "import struct; f='!16s16s32xHxxHxx8xBBxB'; b=bytearray(struct.pack(f,b'S'*16,b'D'*16,0x1111,0x2222,0xAA,0xBB,0xCC)); print(len(b), struct.calcsize(f), b.find(b'\x11\x11'), b.find(b'\x22\x22'), b.find(b'\xaa'), b.find(b'\xbb'), b.find(b'\xcc'))"

# F6: which feature set the published tag actually built
git show v1.0.12:crates/eggress-cli/Cargo.toml

# manifest contract
python3 scripts/validate_pproxy_parity_manifest.py --strict docs/parity/pproxy_capability_manifest.toml
python3 scripts/validate_pproxy_parity_manifest.py docs/parity/pproxy_capability_manifest.toml --check-matrix docs/parity/composition_matrix.toml
cargo test -p eggress-testkit --locked --lib

# F2 / F5 / P1 / P2 / P3
cargo test -p eggress-udp --locked --lib
cargo test -p eggress-udp --locked --test socks5_upstream
cargo test -p eggress-udp --locked --test standalone_udp
cargo test -p eggress-runtime --locked --test udp

# F4
cargo test -p eggress-cli --locked --test cli_exit_codes
cargo test -p eggress-cli --locked --no-default-features --features slim --test cli_exit_codes
cargo check -p eggress-cli --locked --no-default-features --features slim --bins

# gate
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked --no-fail-fast
```

### Results

| Command | Result |
|---|---|
| `struct.calcsize` check | `84 84 64 68 80 81 83` — 84-byte struct; sport@64, dport@68, af@80, proto@81, direction@83 |
| `git show v1.0.12:crates/eggress-cli/Cargo.toml` | tag `full` = `common, extended, operations, reverse, pproxy-compat`, byte-identical to today's `slim`; no `ssh`, `quic`, `legacy-crypto`, `pproxy-legacy` or `pproxy-daemon` |
| manifest `--strict` | exit 0, PASS, 163 capabilities |
| manifest `--check-matrix` | exit 0, 33 cells, 10 chains, 6 constraints |
| `cargo test -p eggress-testkit --locked --lib` | exit 0, 326 passed, 2 ignored |
| `cargo test -p eggress-udp --locked --lib` | exit 0, 228 passed |
| `cargo test -p eggress-udp --locked --test socks5_upstream` | exit 0, 14 passed |
| `cargo test -p eggress-udp --locked --test standalone_udp` | exit 0, 18 passed |
| `cargo test -p eggress-runtime --locked --test udp` | exit 0, 27 passed |
| `cargo test -p eggress-cli --locked --test cli_exit_codes` | exit 0, 5 passed — includes `test_exit_code_legacy_cipher_warns_in_parity_build`, excludes `test_exit_code_unsupported_legacy_cipher` |
| `... --no-default-features --features slim --test cli_exit_codes` | exit 0, 5 passed — includes `test_exit_code_unsupported_legacy_cipher` |
| `cargo check -p eggress-cli --locked --no-default-features --features slim --bins` | exit 0 |
| `cargo fmt --all -- --check` | exit 0 |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | exit 0 |
| `cargo test --workspace --locked --no-fail-fast` | exit 0; 138 test targets, 3148 passed, 0 failed, 154 ignored (27 doc-test targets included) |

**Guard failing-before / passing-after (F3).** The canonical manifest's
`python.cipher_dependency_policy.eggress_behavior` was temporarily restored to
the pre-correction string and the guard run:

```text
thread 'canonical_manifest::tests::parity_features_no_stale_opt_in_wording' panicked:
python.cipher_dependency_policy eggress_behavior must not describe a default feature
as opt-in ('opt-in native compatibility build'): eggress[cipher-api] and
eggress-pproxy-compat declare cryptography>=42,<47; legacy stream ciphers remain
rejected by the default Python facade unless an opt-in native compatibility build
is selected.
test result: FAILED. 0 passed; 1 failed; 327 filtered out
```

With the corrected text restored: `test result: ok. 1 passed; 327 filtered out`.

**F1 before and after.** `protocol.macos_pf_transparent.pproxy_behavior` was
`"... The pinned 2.7.9 packing is 82 bytes (`!16s16s32xHxxHxx8xBBxB`) for an
84-byte `struct pfioc_natlook`, so the kernel reads two bytes past the buffer
and the ioctl request is malformed."` It now reads `"... The pinned 2.7.9
packing (`!16s16s32xHxxHxx8xBBxB`) is exactly the 84 bytes of `struct
pfioc_natlook` that DIOCNATLOOK (`0xc0544417`) encodes: sport@64, dport@68,
af@80, proto@81, proto_variant@82 left zero, direction@83. It packs saddr and
its port from the accepted connection's peer, daddr and dport from its local
address, af from the socket family, proto=IPPROTO_TCP and direction=2 (PF_OUT),
then reads the original destination from rdaddr@48 and rdxport.port@76."`

## 5. Invariant review

| Invariant | Evidence |
|---|---|
| `insecure-quic` unreachable from default/release builds; `--all-features` unused | No feature file changed; every command used explicit feature lists |
| Native SOCKS5 UDP ASSOCIATE keeps strict RFC 1928 in both directions | `rfc1928_framing_rejects_mismatched_upstream_header`, `standalone_udp_rfc1928_reply_keeps_header`; `udp_relay_loop`/assoc code untouched |
| Framing follows the compiled listener mode, no negotiation or fallback | `decode_upstream_reply` is called with the compiled `framing`; `UdpFraming::for_mode` unchanged |
| Manifest is authority; `matched` requires oracle/interop evidence | No tier/status/evidence changed; the recorded live-probe evidence is unchanged and is now also asserted by a test |
| Workspace `unsafe_code = "deny"` holds; no new unsafe block | `transparent.rs` diff is comment-only; clippy `-D warnings` clean |
| Python keeps parity defaults | No Python or package-metadata file changed |
| Version stays 1.0.12; no tag, push, or publication | `git log --oneline -1` = `92bca06`; version lines untouched |
| `plans/000`–`003` and `plans/archive/` unedited; accepted ADRs superseded, not rewritten | `git status` lists no such path; ADR-0005 body byte-identical apart from its status line |

## 6. Failure and recovery review

- **Total normalization.** A truncated, malformed, or mismatched-ATYP upstream
  datagram cannot panic: the `Pproxy` arm falls through to "whole datagram is
  the payload", and the `Rfc1928` arm returns `None` so the datagram is dropped
  exactly as before. No partially decoded payload can be produced, because the
  decoder returns either a complete `Socks5UdpRequest` or an error.
- **Accounting unchanged.** The response channel is untouched: `try_send`
  full/closed handling and the existing drop counters still govern.
- **Cancellation.** The normalization is synchronous inside the existing receive
  task; cancellation and target-idle timeout paths are unchanged.
- **Test-race removal (P3).** The runtime test now treats an early supervisor
  exit as a retryable bind failure and re-tries with a fresh candidate port,
  cancelling and joining the failed supervisor first, up to three attempts. It
  never weakens the readiness assertion, and a healthy but slow start is not
  mistaken for a taken port (5 s bound, early-exit detection).
- **Documentation work package.** No runtime semantics.

## 7. Migration and compatibility review

- No wire-format change on the native path. F2 only narrows what a
  `standalone_pproxy_udp` listener accepts from its upstream: a header is now
  stripped where it was previously forwarded. A pproxy-bare upstream behaves
  exactly as before.
- No configuration, feature name, or default changed; no migration is required.
- No manifest tier, status, or evidence change, so no oracle or differential
  rerun is required by this milestone. The live probe recorded for
  `protocol.socks5_udp_pproxy_framing` remains the evidence and is now
  repeatable as a unit test.
- `docs/INSTALLATION.md` narrows a claim rather than changing behaviour: the
  published `v1.0.12` archives are unchanged and still lack the parity set.

## 8. Security review

- No new attack surface: no new task, socket, channel, buffer, or unsafe block.
- The upstream normalization is fail-closed in the sense that matters for
  integrity: it never invents a target. A header is adopted only when it names
  the flow's destination, and a mismatched header is delivered as opaque
  payload rather than retargeted.
- The macOS `pf` unsafe boundary is unchanged: one function, one
  `#[allow(unsafe_code)]`, one `// SAFETY:` contract, compile-time size and
  offset asserts evaluated on every host.
- No credential or secret handling was touched; no new log line was added.

## 9. Documentation and operations

Updated: `plans/adrs/ADR-0006-macos-pf-natlook-layout.md` (new),
`plans/adrs/ADR-0005-macos-pf-original-destination.md` (status line),
`docs/parity/PPROXY_PRACTICAL_COMPATIBILITY_MATRIX.md`,
`docs/release/PLATFORM_SUPPORT_MATRIX.md`,
`docs/adr/ADR_transparent_proxy_unsafe_boundary.md` (inline correction),
`docs/INSTALLATION.md`, `docs/architecture/overview.md`,
`docs/parity/pproxy_capability_manifest.toml`, plus provenance notes in
`plans/closure/parity-compat/004-status.md` and
`plans/implementation/parity-compat/004-default-parity-shipping-and-remaining-gaps.md`.

New static guard: `parity_features_no_stale_opt_in_wording` in
`crates/eggress-testkit/src/canonical_manifest.rs`.

## 10. Unresolved findings

| Severity | Finding | Impact | Required action |
|---|---|---|---|
| low | macOS `pf` runtime recovery has never executed | `platform_limited` is the strongest honest claim | Run the transparent-listener test on a disposable macOS runner; promote only with that evidence |
| low | Ten pre-existing entries carry `matched` on `unit` evidence with a generic `cli_tests` reference | Evidence provenance is weaker than the tier implies | Separate evidence decision; out of scope for a corrective milestone |
| low | `docs/ROADMAP.md` describes `full` as "matching the canonical release archives" | Could be read as a claim about published `v1.0.12` assets; the same document records that they predate the default | Left as-is; the M004 and M006 sections state the release boundary explicitly |
| low | Pre-existing `ETXTBSY` flake in the `eggress` bin test target under parallel execution | Intermittent workspace-suite noise, unrelated to this milestone | Track separately; `--test-threads=1` is green |

## 11. Roadmap disposition

Milestone closed. No capability tier moved, no release is authorized, and the
next parity milestone (M005 `httpadmin://`) remains a recorded boundary outside
the pinned 2.7.9 contract.

## 12. Registry updates

- `plans/registry.md`: M006 row → `closed` with this record; parity subsystem
  status → `closed`.
- `plans/subsystems/parity-compat-roadmap.md`: status line and milestone-6 row →
  `closed`.
- `docs/ROADMAP.md`: the post-M004 corrective block links this record and states
  the outcome.
