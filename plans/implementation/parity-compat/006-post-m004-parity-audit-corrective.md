# Parity Compat M006 — Post-M004 parity audit corrective

Status: implemented — closed (see `plans/closure/parity-compat/006-status.md`)

Repository baseline: `main` at `92bca06` (workspace 1.0.12)

Source roadmap:

- `plans/subsystems/parity-compat-roadmap.md` (milestone M006)

Long-term requirements:

- `plans/000-long-term-specification.md` §5 (compat contract)
- `plans/001-terminology-and-domain-model.md` §3–§4 (tier vs status, manifest authority)

Applicable ADRs:

- `plans/adrs/ADR-0004-parity-target-and-default-shipping.md`
- `plans/adrs/ADR-0005-macos-pf-original-destination.md` (premise corrected by
  ADR-0006 created in work package A)

Primary class: invariant / polish

## 1. Objective

Correct what a post-M004 audit found after `026a588` and `92bca06` landed:
one false primary-source claim that an accepted ADR and the canonical manifest
are built on, one UDP composition defect, and four contract/coverage surfaces
that still describe the pre-M004 or pre-release state.

This milestone changes no capability tier. It corrects statements, closes one
receive-path defect, and adds the regression evidence that would have caught
each finding. It does **not** bump the version, tag, push, or publish.

## 2. Why this milestone is ready

- M004 is closed and the manifest validates at 163 capabilities with zero
  `gap`, `intentional_non_parity` and `unsupported` entries, so there is a
  stable baseline to correct against.
- Every finding below is reproducible from the current tree with a command
  recorded in its entry; none requires new architecture.
- The single architectural question (F2's normalization policy) is bounded to
  one receive path and is decided in that work package rather than deferred.

## 3. Findings ledger

Severity: **B** = blocker for contract trust, **S** = should-fix before the
next release, **P** = polish.

### F1 (B) — the macOS `pf` "malformed upstream" premise is arithmetically false

ADR-0005 asserts that pproxy 2.7.9 packs
`!16s16s32xHxxHxx8xBBxB` into **82** bytes, placing `af`/`proto`/`direction`
at 78/79/81, so "the kernel reads two bytes past the buffer and the ioctl
request is malformed".

Reproduce:

```bash
python3 - <<'PY'
import struct
fmt = '!16s16s32xHxxHxx8xBBxB'
buf = bytearray(struct.pack(fmt, b'S'*16, b'D'*16, 0x1111, 0x2222, 0xAA, 0xBB, 0xCC))
print('len', len(buf), 'calcsize', struct.calcsize(fmt))
print('sport', buf.find(b'\x11\x11'), 'dport', buf.find(b'\x22\x22'))
print('af', buf.find(b'\xaa'), 'proto', buf.find(b'\xbb'), 'direction', buf.find(b'\xcc'))
PY
```

Observed: `len 84`, `calcsize 84`, sport 64, dport 68, af 80, proto 81,
direction 83, with `proto_variant` (82) left zero. That is exactly the XNU
layout the ADR itself calls correct, and 84 is exactly the size encoded in
`DIOCNATLOOK` (`0xc0544417` → `0x54`). pproxy reads `rdaddr`@48 and port@76 —
the same offsets the ADR already concedes are correct and the same offsets
`parse_pf_natlook_bytes` uses.

Conclusion: pproxy's ioctl is correctly encoded. `make_pf_natlook` plus
`parse_pf_natlook_bytes` is byte-equivalent to it, so the implementation
decision in ADR-0005 stands; only its justification is wrong.

The false claim appears in six places:

| Location | Text |
|---|---|
| `docs/parity/pproxy_capability_manifest.toml:2483` | `pproxy_behavior` — "82 bytes … ioctl request is malformed" |
| `docs/parity/pproxy_capability_manifest.toml:2500` | `notes` — "Deliberately does not reproduce the upstream 82-byte packing defect" |
| `docs/parity/pproxy_capability_manifest.toml:2501` | `rationale` — "byte-for-byte reproduction of the upstream malformed ioctl" |
| `plans/adrs/ADR-0005-macos-pf-original-destination.md:52-56`, `:110` | the defect analysis and the rejected option |
| `plans/closure/parity-compat/004-status.md:36`, `:105` | "malformed 82-byte packing"; "so its own path is malformed" |
| `plans/implementation/parity-compat/004-default-parity-shipping-and-remaining-gaps.md:137` | "Pinned pproxy 2.7.9 packs 82 bytes" |
| `crates/eggress-server/src/listener/transparent.rs:254-255` | "Do not copy pproxy 2.7.9's malformed packed request" |

Two downstream conclusions must be withdrawn with it:

- `004-status.md:106-108` argues `pf` "cannot be differential-tested against
  the oracle at all". That argument loses its premise. Runtime verification is
  still impossible here (no macOS hardware), but the reason is the absent
  runner, not an upstream defect.
- The manifest tier does **not** change. `platform_limited` remains the honest
  status because end-to-end recovery has never executed on macOS.

### F2 (S) — `UdpFraming::Pproxy` forwards a standard upstream's header as payload

`crates/eggress-udp/src/standalone.rs:294-300` takes a Pproxy-mode upstream
reply verbatim:

```rust
UdpFraming::Pproxy => Some((flow_target.clone(), recv_buf[..n].to_vec())),
```

`Socks5UdpTargetFlow::send` (`flow.rs:81-90`) always emits RFC 1928 upstream,
which is correct for both peer types. But a *standard* SOCKS5 UDP relay replies
`header+payload`, and that header is then forwarded to a client that was
promised a bare reply. The only upstream test uses the bare mock, so this
composition is uncovered.

This is a receive-path robustness question, not listener negotiation: pproxy
has no negotiation, so the compiled listener mode must keep selecting framing.

### F3 (S) — canonical manifest still claims the legacy ciphers are opt-in

`docs/parity/pproxy_capability_manifest.toml:3513`
(`python.cipher_dependency_policy.eggress_behavior`) says legacy stream
ciphers "remain rejected by the default Python facade unless an opt-in native
compatibility build is selected". There is no opt-in native build after M004;
the native default compiles `legacy-crypto` in, and `protocol.shadowsocks_legacy_crypto`
in the same file already says so.

The `92bca06` sweep missed it because the validator's stale-wording guards are
capability-specific (`cli.test`, `cli.sys` only).

### F4 (S) — CI no longer executes the lean-graph exit-code test

`crates/eggress-cli/tests/cli_exit_codes.rs:42` gates
`test_exit_code_unsupported_legacy_cipher` on
`#[cfg(not(feature = "legacy-crypto"))]`. `.github/workflows/ci.yml:126` runs
that target with **default** features, and `ci.yml:38-39` only *compiles*
`slim`. Before the default flip this test ran; now it runs nowhere in CI.

`test_exit_code_legacy_cipher_warns_in_parity_build` does run and is a real
exit-code assertion, so the parity arm is covered; the lean arm is not.

### F5 (S) — the oracle UDP framing vector exists only in prose

`docs/parity/pproxy_capability_manifest.toml:2360` records
`000000017f000001913f68656c6c6f` → `4543484f3a68656c6c6f` (`ECHO:hello`).
No test encodes those bytes; `grep` over `crates/` for `913f68656c6c6f`
returns nothing, and none of the five tests listed for
`protocol.socks5_udp_pproxy_framing` asserts a literal expected sequence.

The claim itself is true — a live probe against the installed `pproxy 2.7.9`
returned `4543484f3a68656c6c6f` for an RFC 1928 request — so this is an
evidence-link gap, not a false claim. `codec.rs:103` is a symmetry test and
cannot substitute for it.

### F6 (S) — `docs/INSTALLATION.md` promises a build the published assets are not

`docs/INSTALLATION.md:121-125` now states the prebuilt binaries "accept every
protocol family pproxy 2.7.9 exposes" and that `ssh`, `quic`, legacy crypto,
`pproxy-legacy` and `pproxy-daemon` "are compiled in". That is true of archives
built from this tree and false of the published `v1.0.12` assets a reader can
download today.

This is the documentation face of the same-version hazard the M004 closure
already records: a version string cannot distinguish the published reduced
`v1.0.12` archive from a future parity archive at the same version. The next
tag must be a version bump and must not reuse `v1.0.12`.

### Polish items

| Id | Location | Item |
|---|---|---|
| P1 | `crates/eggress-udp/src/testkit.rs:314-318` | `EchoBareResponse` hardcodes a 10-byte IPv4 header, so IPv6/domain requests slice mid-address |
| P2 | `crates/eggress-udp/src/codec.rs:50-56` | `Pproxy::encode_reply` extends `out` without clearing; only the sole caller clears |
| P3 | `crates/eggress-runtime/tests/udp.rs:57-60` | bind-`0`-then-drop-then-rebind port race |
| P4 | `docs/architecture/overview.md:298` | `slim` row omits the embed `pproxy-legacy` caveat disclosed elsewhere |

## 4. Invariants that must not regress

- `insecure-quic` remains unreachable from any default or release
  configuration; `--all-features` stays banned.
- Native SOCKS5 UDP ASSOCIATE keeps strict RFC 1928 framing in **both**
  directions; no Pproxy framing may leak into `socks5_udp_associate` or the
  shared relay.
- Framing follows the compiled listener mode. No negotiation, autodetect, or
  silent fallback between `Rfc1928` and `Pproxy`.
- The manifest is the authority; reports follow it. `matched` still requires
  an oracle comparison or direct interoperability.
- Workspace `unsafe_code = "deny"` holds. No new unsafe block is authorized by
  this milestone; the existing `pf` exception keeps its per-function
  `#[allow(unsafe_code)]` and `// SAFETY:` justification.
- Python keeps the parity defaults; no test or doc may pin the wheel back to a
  reduced feature set.
- Version stays `1.0.12`. No tag, push, or publication.
- `plans/000`–`003` and `plans/archive/` are not edited. Accepted ADRs are
  superseded, not rewritten.

## 5. Scope

### In scope

- The six findings and polish items above.
- A new ADR correcting the `pf` premise, and the supersession note on ADR-0005.
- One narrow validator guard following the existing
  `cli_test_no_stale_subprocess_wording` precedent.
- Registration updates in `plans/registry.md`, this roadmap, and
  `docs/ROADMAP.md`.

### Explicitly out of scope

- Any change to a capability tier, status, or `evidence` level. F1 does not
  promote `protocol.macos_pf_transparent`; F2 does not demote
  `protocol.socks5_udp_pproxy_framing`.
- macOS runtime execution. No macOS hardware exists here and Darwin
  cross-compilation fails in `ring`'s C build.
- The pre-existing weak-evidence entries noted in the audit
  (`uri.default_ports`, `uri.query_fragments`, `cli.version`, `cli.help`,
  `uri.scheme_shadowsocks` and five others carrying `matched` on `unit`
  evidence with a generic `cli_tests` reference). Re-qualifying them is a
  separate evidence decision, not a corrective.
- Renaming the `translator_scope_gap` `caveat_class`
  (`manifest:2665`, `:2714`, `:2742`, `:2789`). It is a caveat label, not a
  `status`, and renaming it would break the schema vocabulary for a cosmetic
  gain.
- Any version bump, release, tag, or downstream issue.

## 6. Required production changes

### Protocols/transports/chain

- F2: normalize the Pproxy receive path in `standalone.rs`. A reply that
  parses as a well-formed RFC 1928 datagram whose ATYP address is
  `socks_addr_equivalent` to the flow target yields its payload; anything else
  is treated as already-bare. The listener mode still selects framing; this is
  response normalization only.
  - Alternative considered and rejected unless WP-B finds a reason: reproduce
    pproxy bug-for-bug (leave the header in place) and document "a Pproxy
    listener requires a pproxy-bare upstream". That keeps the code smaller but
    leaves a documented composition that silently corrupts payloads.
  - Whichever is chosen must be recorded in
    `protocol.socks5_udp_pproxy_framing.notes`, because it changes what the
    capability promises for a standard upstream.
- F1: replace the `transparent.rs:254-255` comment with the corrected fact.

### Compat translation and manifest

- F1: correct `pproxy_behavior`, `notes` and `rationale` for
  `protocol.macos_pf_transparent`. `pproxy_behavior` must describe what pproxy
  actually does; it is not a place for our own design commentary.
- F3: correct `python.cipher_dependency_policy.eggress_behavior` to separate
  the two facts honestly: the native default build compiles the inventory in,
  while the pure-Python `eggress.cipher` convenience classes still raise for
  the four exotic names because no `cryptography` backend provides them.
- Add the guard test in `crates/eggress-testkit/src/canonical_manifest.rs`
  that fails if `python.cipher_dependency_policy` or
  `protocol.shadowsocks_legacy_crypto` reintroduces opt-in/rejected wording.

### Delivery (CLI/embed/Python/release)

- F6: qualify `docs/INSTALLATION.md` by release boundary — the default feature
  set of the tree versus the published `v1.0.12` assets.

### Documentation and static guards

- F1: `plans/adrs/ADR-0006` (new, accepted in WP-A) plus a status-line
  supersession note on ADR-0005 that names the corrected premise and states
  that the implementation decision is unchanged.
- F1: add a provenance note to `plans/closure/parity-compat/004-status.md` §W1
  and to `plans/implementation/parity-compat/004-*.md` §4 W1. Do not rewrite
  their narrative; these are historical records of what was believed at the
  time. The note states which sentence was later shown wrong and points at
  ADR-0006.
- P4: add the embed caveat to the `docs/architecture/overview.md` `slim` row.

### CI

- F4: add a lean-graph `cli_exit_codes` run.

## 7. Ordered work packages

### Work package A — Correct the macOS `pf` record (F1)

Intent: make the `pf` contract describe pproxy correctly without changing any
tier or reopening the unsafe decision.

Required changes:

1. Write `plans/adrs/ADR-0006-macos-pf-natlook-layout.md` from the ADR
   template: corrected struct arithmetic, the reproduce command, an explicit
   statement that the implementation is byte-equivalent to pproxy, and
   `Supersession: ADR-0005 (premise only; the decision stands)`.
2. Mark ADR-0005 superseded at its status line, leaving its body intact as
   provenance.
3. Correct the three manifest fields and the `transparent.rs` comment.
4. Add the provenance notes to the two M004 records.
5. Withdraw the "cannot be differential-tested at all" reasoning, replacing it
   with "runtime verification needs a disposable macOS runner".

Acceptance evidence: a reader of the manifest's `pproxy_behavior` learns what
pproxy does; no file in the tree asserts a 82-byte buffer or a malformed
request; `grep -rn '82-byte\|82 bytes\|malformed ioctl\|malformed packed'`
returns only the superseded ADR-0005 body and the provenance notes that quote
it as corrected.

### Work package B — Normalize the Pproxy upstream reply (F2)

Intent: a `standalone_pproxy_udp` listener must deliver bare payloads when its
upstream is a standard RFC 1928 SOCKS5 UDP relay, not only when it is pproxy.

Required changes:

1. Implement the normalization described in §6 and keep the listener-mode
   selection untouched.
2. Extend `crates/eggress-udp/tests/socks5_upstream.rs` with a standard
   (headered) upstream mock and assert the client receives the bare payload.
3. Keep the existing bare-upstream test passing unchanged.
4. Update `protocol.socks5_udp_pproxy_framing.notes` with the chosen policy.

Acceptance evidence: both a bare and a headered upstream yield the same client
payload; a header that does not match the flow target is not silently adopted.

### Work package C — Contract-surface correctness (F3)

Intent: nothing in the canonical manifest claims a feature is opt-in when the
default build compiles it in.

Required changes: the text correction plus the guard test.

Acceptance evidence: the guard fails on the pre-correction text (verify by
temporarily reverting the string) and passes after; `--strict` still PASSes at
163 capabilities.

### Work package D — Lean-graph verification coverage (F4)

Intent: the exit code that a reduced build returns for a legacy cipher stays
executed in CI.

Required changes: add a `--no-default-features --features slim` run of
`cli_exit_codes` to `ci.yml`, keeping the default run. Prefer the existing
updater-matrix job so the lean arm runs where the contract suites already run.

Acceptance evidence: the job list shows both feature configurations; the lean
run executes `test_exit_code_unsupported_legacy_cipher` (assert 1 test where
the default run asserts 0 of that name).

### Work package E — Lock the oracle UDP vector (F5)

Intent: the recorded pproxy reply framing becomes a checked regression.

Required changes: a unit test asserting the literal bytes
`000000017f000001913f68656c6c6f` → `4543484f3a68656c6c6f` for the Pproxy
framing, and a manifest `tests` entry naming it.

Acceptance evidence: the test fails if `Pproxy::encode_reply` starts emitting a
header; the manifest's `tests` list references an existing function.

### Work package F — Release-boundary wording (F6)

Intent: no published documentation promises a capability the published archive
does not have.

Required changes: qualify the two `docs/INSTALLATION.md` passages by release
boundary and cross-reference the same-version hazard in the M004 closure.

Acceptance evidence: a reader downloading `v1.0.12` learns which features that
archive has; the text still tells a source builder what the default compiles in.

### Work package G — Optional polish (P1–P4)

Intent: clean up the low-risk items if WP-A–F land without pressure.

Required changes: make the bare-response mock ATYP-aware; clear `out` inside
the Pproxy reply arm; remove the port-reservation race; add the embed caveat to
the architecture table.

Acceptance criteria: each item is independently reversible and none changes a
tier.

## 8. Failure, cancellation, restart, and contention semantics

- F2 normalization must be total: a truncated, malformed, or mismatched-ATYP
  upstream datagram must still resolve to a defined outcome (treat as bare, or
  drop with the existing trace), never a panic, and never a partially decoded
  payload.
- No new task, channel, or buffer is introduced; the existing response channel
  `try_send` drop accounting stays authoritative.
- WP-A is documentation-only and has no runtime semantics.

## 9. Compatibility and migration

- No wire-format change on the native path. F2 only narrows what a Pproxy-mode
  listener accepts from its upstream.
- No manifest tier, status, or evidence change, so no oracle/differential rerun
  is required by this milestone. The previously recorded live probe remains the
  evidence for `protocol.socks5_udp_pproxy_framing`; WP-E makes it repeatable.
- Config files, feature names and defaults are untouched.

## 10. Required tests

### Focused unit tests

- `codec.rs`: the literal oracle vector (WP-E).
- `canonical_manifest.rs`: the stale-opt-in guard (WP-C).

### Integration tests

- `socks5_upstream.rs`: headered standard upstream → bare client payload
  (WP-B), alongside the existing bare-upstream case.

### Restart and recovery tests

Not applicable; no lifecycle change.

### Contention and cancellation tests

Not applicable beyond the existing flow-accounting tests, which must keep
passing.

### Security and negative tests

- WP-B: an upstream datagram with a valid header for a *different* target must
  not be adopted as payload.
- `cargo clippy --workspace --all-targets -- -D warnings` must stay clean; no
  new `unsafe` is expected anywhere in this milestone.

### Migration and compatibility tests

- WP-D lean-graph exit-code test.
- Existing `pproxy_translation_golden` default and slim runs must stay green.

## 11. Required verification commands

```bash
# F1: prove the arithmetic correction (documentation claim)
python3 - <<'PY'
import struct
fmt='!16s16s32xHxxHxx8xBBxB'
b=bytearray(struct.pack(fmt,b'S'*16,b'D'*16,0x1111,0x2222,0xAA,0xBB,0xCC))
print(len(b), b.find(b'\xaa'), b.find(b'\xbb'), b.find(b'\xcc'))
PY

# F2 / F5
cargo test -p eggress-udp --locked --lib
cargo test -p eggress-udp --locked --test socks5_upstream
cargo test -p eggress-udp --locked --test standalone_udp
cargo test -p eggress-runtime --locked --test udp

# F3
cargo test -p eggress-testkit --locked --lib
python3 scripts/validate_pproxy_parity_manifest.py --strict docs/parity/pproxy_capability_manifest.toml
python3 scripts/validate_pproxy_parity_manifest.py docs/parity/pproxy_capability_manifest.toml \
  --check-matrix docs/parity/composition_matrix.toml

# F4
cargo test -p eggress-cli --locked --test cli_exit_codes
cargo test -p eggress-cli --locked --no-default-features --features slim --test cli_exit_codes
cargo check -p eggress-cli --locked --no-default-features --features slim --bins

# gate
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
```

Do not claim commands in the closure record that were not actually run.

## 12. Documentation updates

- `plans/adrs/ADR-0006-macos-pf-natlook-layout.md` (new) and the ADR-0005
  supersession note.
- `docs/parity/pproxy_capability_manifest.toml` (`protocol.macos_pf_transparent`,
  `python.cipher_dependency_policy`, `protocol.socks5_udp_pproxy_framing.notes`).
- `crates/eggress-server/src/listener/transparent.rs` comment.
- `plans/closure/parity-compat/004-status.md` and
  `plans/implementation/parity-compat/004-*.md` provenance notes.
- `docs/INSTALLATION.md`.
- `docs/architecture/overview.md` (`slim` row, WP-G only).

## 13. Acceptance criteria

1. No file outside the superseded ADR-0005 body asserts that pproxy's
   `pfioc_natlook` packing is 82 bytes or that its ioctl is malformed.
2. `protocol.macos_pf_transparent` still has status `platform_limited` and its
   `pproxy_behavior` describes pproxy correctly.
3. A `standalone_pproxy_udp` listener delivers the same bare payload whether
   its SOCKS5 UDP upstream is pproxy-bare or standard-headered; the
   `socks5_udp_associate` path is unchanged.
4. `python.cipher_dependency_policy` no longer claims an opt-in native build,
   and a guard test prevents the regression.
5. CI executes `cli_exit_codes` under both the default and `slim` graphs.
6. The oracle UDP reply vector is asserted by a named test.
7. `docs/INSTALLATION.md` does not promise parity features for the published
   `v1.0.12` assets.
8. `cargo fmt`, workspace `clippy -D warnings`, the manifest `--strict` and
   `--check-matrix` passes, and the focused suites above are green.

## 14. Stop conditions

Stop and report rather than improvise when:

- WP-A evidence does not reproduce (the `calcsize` result differs), which would
  mean the audit finding itself is wrong and the whole premise needs rework;
- WP-B normalization cannot be made total without changing listener-mode
  selection, which would violate an invariant;
- a proposed manifest text change would require a tier, status, or evidence
  change — that is a new claim and needs its own oracle evidence;
- the fix would touch `plans/000`–`003`, `plans/archive/`, or rewrite rather
  than supersede ADR-0005;
- scope drifts into re-qualifying the pre-existing `matched`/`unit` entries.

## 15. Closure evidence required

A `plans/closure/parity-compat/006-status.md` containing:

- the `calcsize` output and the corrected manifest text, before and after;
- the exact files touched by WP-A, with a statement that ADR-0005's decision
  survived and only its premise was superseded;
- for WP-B, both upstream-mock tests and the negative mismatched-ATYP case;
- the guard test failing-before/passing-after demonstration;
- the CI job listing both `cli_exit_codes` configurations and the test counts;
- the WG-E literal vector assertion;
- the actual commands run and their results, per §11;
- an explicit statement that no version, tag, or publication occurred, and that
  published `v1.0.12` artifacts still lack the M004 defaults.

## 16. Handoff notes

- The oracle is installed for the current user, not in a repo venv:
  `python3 -m pip show pproxy` reports `2.7.9`, sources under
  `~/.local/lib/python3.12/site-packages/pproxy`. `.venv-pproxy-279` and
  `.venv-oracle` do **not** exist; earlier records that reference them are
  stale.
- `pycryptodome` is absent, so `pproxy.cipher` cannot construct `CAST5`; the
  pure-Python `pproxy.cipherpy` serves `idea`/`rc2`/`seed` but not `cast5`.
  Cross-check `cast5-cfb` with `openssl enc -cast5-cfb -provider legacy`
  instead (verified to agree: `00ec43a5c23f5ccff76e` for password
  `password`, IV `0001020304050607`, plaintext `legacy-kat`).
- Generate cipher vectors in a **fresh process per cipher**. Reusing one
  interpreter reuses generator state and silently returns the previous
  cipher's keystream; this produced a false `rc2-cfb` mismatch during the audit
  and is noted in `004-status.md` for the same reason.
- Re-running the live pproxy UDP probe needs nothing beyond the installed
  oracle: bind a UDP echo target, start
  `pproxy -l http://127.0.0.1:<p> -ul socks5://127.0.0.1:<q> -ur direct`, and
  send `00000001` + IPv4 + port + payload to `q`.
- `cargo test -p eggress-testkit corpus` matches no tests; the validators live
  in `--lib`.
- Piping cargo through `tail` masks exit codes; redirect and echo the status.
