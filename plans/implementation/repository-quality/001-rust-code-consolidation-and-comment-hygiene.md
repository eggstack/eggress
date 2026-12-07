# Repository Quality Milestone 001 — Rust code consolidation, idiom, and comment hygiene

Status: proposed — not authorized for handoff.

Repository baseline: `8c095db` (`main`, clean working tree, workspace version 1.0.13,
untagged and unpublished).

Source roadmap:

- `plans/subsystems/repository-quality-roadmap.md` §6 (RQ-M001)

Long-term requirements:

- `plans/000-long-term-specification.md` — error-handling and invariant constraints
- `plans/001-terminology-and-domain-model.md` — module and type vocabulary

Applicable ADRs:

- `plans/adrs/ADR-0001-planning-conventions.md`
- `plans/adrs/ADR-0005-macos-pf-original-destination.md` and
  `plans/adrs/ADR-0006-macos-pf-natlook-layout.md` (the transparent-listener `unsafe`
  boundary that must not be disturbed)
- `plans/adrs/ADR-0004-parity-target-and-default-shipping.md` (compat tiers are unchanged)

Primary class: polish.

## 1. Objective

Reduce duplicate and over-verbose production code, remove process residue from Rust
comments, and bring the code to a consistent idiomatic baseline — without changing
observable behaviour, public API, protocol wire output, or compatibility tiers.

Explicit non-goals: no behaviour change, no new dependencies, no crate merges, no edition or
MSRV change, no parity-claim change, no release action.

## 2. Why this milestone is ready

- The duplicate and over-verbose regions are measured, not assumed (see §3 and §6).
- Every proposed extraction is internal: no item in `docs/RUST_API.md` changes shape,
  except C9 which is explicitly gated.
- The workspace gate is currently green, so the existing suite is a usable characterization
  control for every extraction.
- Test-moving work (C2) is mechanical and independent of the extraction work.

## 3. Findings ledger

Severity: (B) blocking for the milestone, (S) should fix, (P) polish. All were measured at
baseline `8c095db`. Where a subagent reported a claim, the claim was re-read in source before
being recorded here.

### C1 (S) — the two UDP standalone assemblers are largely the same file

`crates/eggress-udp/src/standalone.rs` (680 production / 692 test lines) and
`crates/eggress-udp/src/standalone_shadowsocks.rs` (676 / 723) share 842 lines under a
sorted-line comparison. In the production halves they differ by 271 lines out of ~680, so roughly 400
production lines are duplicated: response channel setup, `RESPONSE_CHANNEL_CAPACITY`, client
`HashMap`, reaper tick, flow lifecycle, and the response pump.

The wire layers genuinely differ (AEAD salt/IKM versus `UdpFraming` reply encoding), so a
full merge is wrong. The duplicated portion is the accept/reap/pump scaffold around them.

### C2 (S) — facade `lib.rs` files are dominated by inline test modules

Workspace-wide, 43,821 of 121,623 `src/` lines (36%) are inline test modules. The outliers
are facade shells whose test module dwarfs the code it tests:

| File | Production lines | Inline test lines | Ratio |
|---|---|---|---|
| `crates/eggress-config/src/lib.rs` | 76 | 2,529 | 33x |
| `crates/eggress-routing/src/lib.rs` | 26 | 1,904 | 73x |
| `crates/eggress-admin/src/lib.rs` | 26 | 747 | 29x |
| `crates/eggress-server/src/lib.rs` | 230 | 1,505 | 6.5x |

`egress-config/src/lib.rs` production content is five `pub mod` declarations, four re-exports,
and four small functions; `eggress-routing/src/lib.rs` is eleven module declarations plus
re-exports. Reading either file to understand the crate is not practical at these ratios.

The repository already has the target convention: `crates/eggress-config/src/validate/tests.rs`
and `crates/eggress-pproxy-compat/src/translate/tests.rs` are sibling `tests.rs` modules.

### C3 (S) — planning artifacts in shipped source comments

51 comment references to process history across 8 crates, for example:

- `crates/eggress-cli/src/lib.rs:555` — `/// Maintenance Phase 3: freeze the shared ...`
- `crates/eggress-cli/src/update/install.rs:11` — `//! Delivery M003 deleted that generic machinery`
- `crates/eggress-protocol-http/src/forward/server.rs:268` — `Only "chunked" transfer coding is supported in Phase 1`
- `crates/eggress-protocol-http/src/connect/client.rs:280-281` — `(Phase 5 / Outcome B)`
- `crates/eggress-protocol-http/src/connect/server.rs:82` — `NOTE (O-02)`
- `crates/eggress-runtime/src/supervisor.rs:479`, `:1050`, `:1443`, `:1443`, `:1463` — `// Phase 1: ... ownership`
- `crates/eggress-server/src/listener/transparent.rs:255` — `(ADR-0006)` inside a packing explanation

Plus 117 `// ===== ... =====` section banners across Rust files (80 under `crates/*/tests/`,
37 under `src/`), e.g.
`crates/eggress-cli/tests/differential_pproxy.rs:3851`
`// ===== Phase 19 Gap Closure: Additional HTTP CONNECT Cases =====`.

These describe the process that produced the code, not the code. They rot as soon as the
phase closes and they tell a reader nothing about behaviour.

### C4 (S) — duplicated hardening between two basic-auth decoders

`crates/eggress-protocol-http/src/connect/server.rs:259` `parse_basic_auth` uses `find(':')`
plus index slicing with no length cap. The WebSocket copy at
`crates/eggress-protocol-websocket/src/lib.rs:361` caps the field at 4096 bytes, bounds the
Base64 input at 12,288, zeroizes, and uses `split_once`. One concept, two hardening levels.

The HTTP path is bounded overall by `MAX_HEAD_SIZE`, so this is divergence rather than a live
overflow; it should still converge on the stricter implementation.

### C5 (S) — ATYP address codec implemented three times

The same `0x01`/`0x03`/`0x04` address framing is implemented in
`crates/eggress-protocol-socks/src/socks5/server.rs`, `crates/eggress-protocol-shadowsocks/src/address.rs:5`,
and `crates/eggress-protocol-trojan/src/tcp.rs:138`. Inside SOCKS the sync `parse_connect_request`
(`:140`) and `parse_socks5_request` (`:200`) duplicate their address arms as well.

Parsers were checked for boundedness and are sound: every length prefix is a single byte
(<=255), HTTP heads are capped by `MAX_HEAD_SIZE`/`MAX_HEADER_LINES`, and no
attacker-controlled `Vec::with_capacity(n)` exists in the protocol crates.

### C6 (S) — the same dangerous certificate verifier exists twice

`InsecureVerifier` is implemented independently at `crates/eggress-transport-quic/src/lib.rs:462`
(gated on `insecure-quic`, a test-only feature) and
`crates/eggress-transport-tls/src/client.rs:313` (gated on `any(test, feature = "insecure-tls")`).
Two copies of a cert-accepting verifier can diverge silently under a rustls upgrade.

### C7 (P) — dead and vestigial items

- `#[allow(dead_code)]` in production source at `crates/eggress-metrics/src/registry.rs:30`,
  `crates/eggress-runtime/src/supervisor.rs:46`, `:349`,
  `crates/eggress-runtime/src/supervisor/listeners.rs:40`, `:57`,
  `crates/eggress-runtime/src/supervisor/connection.rs:17`,
  `crates/eggress-protocol-http/src/h2_connect.rs:501`.
- `#[allow(clippy::all)]` over whole modules at
  `crates/eggress-testkit/src/strict_manifest.rs:1053` and
  `crates/eggress-testkit/src/canonical_manifest.rs:594` — this hides every lint in those
  blocks, including future correctness ones.
- `#[allow(unused_imports)]` repeated per import at
  `crates/eggress-runtime/src/supervisor/services.rs:8`, `:11`, `:13`, `:16`, `:18`.
- `eggress-runtime/src/platform.rs` `format_capability_report` (`:275`),
  `missing_capabilities` (`:284`), `platform_info_with_overrides` (`:113`) and
  `eggress-runtime/src/reverse.rs:64` `target()` have no production caller in the workspace.
- `crates/eggress-protocol-trojan/src/tcp.rs:15` `MAX_TROJAN_DOMAIN_LEN` is `u8::MAX as usize`
  compared against a `u8 as usize`, so the `:164` branch is unreachable.
- `crates/eggress-testkit/src/strict_manifest.rs:79` hardcodes `CURRENT_MILESTONE = "C"` with
  a pass-specific comment, so advancing it requires editing source.
- `crates/eggress-routing/src/lib.rs:16-20` exports a `#[cfg(test)]` alias block described as
  "Crate-internal shortcuts for pre-split `crate::…` paths" — a test-only compatibility shim
  for a refactor that already landed.

### C8 (P) — duplicated boilerplate and repeated arms

- `crates/eggress-runtime/src/supervisor/services.rs:122`, `:181`, `:235`, `:287` — the same
  `select!{ run() / cancelled }` plus `tracing::error!` block four times.
- `crates/eggress-runtime/src/supervisor/reload.rs:218`, `:241`, `:262`, `:283` — the same
  `(Some(_), None) | (None, Some(_)) => restart` presence arm four times.
- `crates/eggress-routing/src/router.rs:51` and `:66` — the same three-arm
  `RouteActionSpec` match, differing only in the rule-id source.
- `crates/eggress-runtime/src/snapshot.rs:200` and `:285` — two tests asserting the same
  `Arc::ptr_eq` invariant over the same config.
- `crates/eggress-config/src/lib.rs:21` and `:51` — `validate_and_compile_toml` and
  `validate_and_compile_toml_with_warnings` repeat the parse, version check, and
  validate-to-error mapping.
- `crates/eggress-python/src/service.rs:79` and `:118` — the same detach/lock/take/drop
  sequence.
- `crates/eggress-protocol-http/src/connect/server.rs` and `.../forward/server.rs` share the
  byte-at-a-time head-reading loop (`let mut head_buf = Vec::with_capacity(1024)` and the
  `header_count`/`saw_request_line` state machine).
- `poll_read`/`poll_write`/`poll_flush`/`poll_shutdown` delegation is written out in
  `crates/eggress-core/src/listener.rs:77`, `crates/eggress-outbound/src/hops.rs:703`,
  `crates/eggress-transport-quic/src/lib.rs` and `crates/eggress-transport-ssh/src/lib.rs`.
- `crates/eggress-pproxy-compat/src/translate/tests.rs` (1,376 lines) is 74 near-identical
  parse-translate-`contains` tests, several with `eprintln!` dumps of generated TOML.

### C9 (B, gated) — `FromStr for ProtocolSpec` discards the crate's own error type

`crates/eggress-uri/src/lib.rs:146` sets `type Err = String`, while
`UriParseError::UnsupportedProtocol(String)` at `:205` already renders the identical message
`"unsupported protocol: {0}"`. Callers therefore face two error vocabularies for one parse.

This is the only finding here that changes a published signature: `FromStr::Err` is part of
the public API of a published crate. It must not be bundled into a cleanup pass. Doing it
requires an explicit release decision; see WP-J in §6 and §9.

### C10 (P) — the lint baseline is undefined

`Cargo.toml:184-185` configures only `[workspace.lints.clippy] all = { level = "warn", priority = -1 }`.
At baseline the gate (`-D warnings`) passes, but `clippy::pedantic` reports 3,602 diagnostics,
of which the most frequent are mechanical and house-style-relevant: uninlined `format!` args
(643), `missing_errors_doc` (358), `must_use_candidate` (281 plus 116), redundant closures
(161), `manual_let_else` (130 plus 52), `format!` appended to `String` (114), identical match
arms (107), `items_after_statements` (101), `to_string()` on `&&str` (62), `usize as u8`
truncating casts (58), redundant `continue` (35).

Enabling pedantic wholesale would bury the signal. A curated subset is the right instrument.

## 4. Invariants that must not regress

- `BoxStream` at protocol and transport boundaries; no generic stream types leak upward.
- TCP socket metadata is captured from the established `TcpStream` before boxing and carried
  beside it. Never re-resolve a hostname to report metadata.
- ALPN adaptation goes through `eggress_transport_tls::client_config_with_alpn`. Note that
  `eggress-transport-quic/src/lib.rs:245-246` clones the caller config and mutates only
  `alpn_protocols`, which is behaviourally equivalent; C5-adjacent work may route it through
  the helper, but must not change the resulting configuration.
- `tls_override` combined with per-hop `insecure = true` is rejected explicitly; never
  substituted with a default insecure verifier.
- SSH/H2 reuse stays within its policy scope; an explicit `local_bind` still disables
  hop-zero reuse.
- Listener topology is not hot-reloaded; shutdown order stays readiness false, listener stop,
  UDP drain, connection drain, admin last.
- Credentials and secret-bearing URIs stay redacted in every diagnostic.
- `unsafe_code = "deny"` and the four narrow allows in `transparent.rs` are untouched.
- Parity tiers in `docs/parity/pproxy_capability_manifest.toml` are unchanged.

## 5. Scope

### In scope

- Moving inline test modules into sibling `tests.rs` files where the ratio is extreme.
- Behaviour-preserving extraction of duplicated production code (C1, C4, C5, C6, C8).
- Comment rewrites that remove process vocabulary and keep behavioural meaning (C3).
- Removing dead items and narrowing lint allows (C7).
- Adopting a curated lint set and fixing what it flags (C10).

### Explicitly out of scope

- Any user-visible behaviour, message text, exit code, metric name, or wire byte.
- Public API shape, except C9 which is gated and separate.
- Crate boundaries and module ownership of anything not listed in §3.
- `plans/000`–`003`, `plans/archive/`, `docs/parity/`, version pins, and release state.
- Python, documentation, and skill files — those belong to RQ-M002.

## 6. Required production changes

Work packages below are independently landable. Where two packages touch disjoint files they
may be handed to different agents in parallel; C1, C2 and C5 each own whole files and must
not run concurrently with each other.

### Work package A — Pin the characterization control

Intent: make the extraction provably behaviour-preserving before touching parity-sensitive
code.

Required changes: none to production code.

Acceptance evidence: record the baseline test counts for
`cargo test -p eggress-udp --locked` and `cargo test -p eggress-protocol-shadowsocks --locked`
in the closure record, so a post-extraction count can be compared. Add characterization tests
only where C1 or C5 will extract a function that no test exercises directly; do not add tests
that merely restate the implementation.

### Work package B — Move inline test modules out of facade files (C2)

Intent: a facade `lib.rs` should be readable in one screen.

Required changes: for `eggress-config`, `eggress-routing`, `eggress-admin` and
`eggress-server` `lib.rs`, move the `#[cfg(test)] mod tests` body into a sibling
`src/tests.rs` declared as `#[cfg(test)] mod tests;`. Follow the existing
`validate/tests.rs` pattern. Move the `#[cfg(test)]` alias block in
`eggress-routing/src/lib.rs:16-20` into the moved test module and delete the explanatory
comment. Do not change a single assertion.

Acceptance evidence: `cargo test -p eggress-config --locked`, `-p eggress-routing`,
`-p eggress-admin`, `-p eggress-server` produce the same test counts as WP-A; none of the four
`lib.rs` files contains an inline test module afterwards, and their production line counts are
**unchanged** (config 76, routing 26, admin 26, server 230 at baseline, as in §3). Do not cut production
code to hit a line target.

### Work package C — Consolidate the UDP standalone scaffold (C1)

Intent: one accept/reap/pump implementation, two wire adapters.

Required changes: extract the shared loop from `standalone.rs` and
`standalone_shadowsocks.rs` into a helper parameterised by encode/decode closures (or a small
trait), leaving each file responsible only for its wire layer.

While in this area, address two adjacent findings from the audit: the per-flow 64 KiB stack
buffer at `standalone_shadowsocks.rs:431` should become a heap buffer, and the Shadowsocks
IKM is derived three times per relay (`:68`, `:110`, `:423`) and should be derived once and
shared behind an `Arc<[u8]>`.

Acceptance evidence: `cargo test -p eggress-udp --locked` count unchanged; the combined
production line count of the two files drops materially; no public item changes.

### Work package D — Consolidate protocol parsing (C4, C5)

Intent: one address codec, one hardened basic-auth decoder.

Required changes: unify the two basic-auth decoders on the WebSocket predicate (trim,
`strip_prefix("Basic ")`, length cap, `split_once(':')`, control-byte rejection, zeroize)
and have both call sites use it. Within SOCKS, make the CONNECT and generic request parsers
share one `parse_socks_addr` core. Extract the ATYP frame grammar into a single internal
helper and wrap it per protocol so each crate keeps its own error type.

Note: `crates/eggress-protocol-h3` mirrors some of this; keep it in sync rather than adding a
fourth variant.

Acceptance evidence: `cargo test -p eggress-protocol-socks --locked`, `-p eggress-protocol-shadowsocks`,
`-p eggress-protocol-trojan`, `-p eggress-protocol-http`, `-p eggress-protocol-websocket` all
unchanged in count and green; plus the interop suite if any wire helper moved:
`EGRESS_REQUIRE_SHADOWSOCKS_INTEROP=1 cargo test -p eggress-cli --test interoperability_shadowsocks -- --ignored --test-threads=1`.

### Work package E — Consolidate transport boilerplate (C6, C8)

Intent: one delegation shim, one insecure verifier.

Required changes: replace the four hand-written `AsyncRead`/`AsyncWrite` delegation blocks
with one shared implementation (a small wrapper type in `eggress-core` or a
`macro_rules!` in a shared internal module — choose whichever reads better in situ). Move
`InsecureVerifier` to a single definition in `eggress-transport-tls` and have the QUIC crate
reference it; note that `insecure-quic` is deliberately test-only, so the shared definition
must be reachable under both `insecure-tls` and test builds without making QUIC depend on a
production insecure feature. If that cannot be done without widening a feature boundary,
record the duplication as accepted with a cross-reference comment instead of forcing it.

Acceptance evidence: `cargo test -p eggress-transport-tls --locked`, `-p eggress-transport-ssh`,
`-p eggress-transport-quic`, `-p eggress-core`, `-p eggress-outbound` green; feature-boundary
compile slices from `docs/CI_STATUS.md` re-run for any crate whose features moved.

### Work package F — Comment hygiene (C3)

Intent: comments explain behaviour, never process.

Required changes: rewrite every C3 site so it states a behavioural contract, and delete the
`===== Phase NN =====` banners from test files (the tests remain; only the banner goes).
Replace ADR ids with the behaviour they guarantee; the ADR remains reachable from
`plans/adrs/`.

**Keep-list — these comments are load-bearing and must survive:**

- `crates/eggress-protocol-trojan/src/tcp.rs:106-111` — uniform `AuthFailed` on bad CRLF
  (oracle resistance).
- `crates/eggress-protocol-trojan/src/tcp.rs:30-62` — always-ATYP-`0x03` pproxy compatibility.
- `crates/eggress-protocol-socks/src/socks5/server.rs:522-528` — `REP=0x07` acknowledgment.
- `crates/eggress-protocol-http/src/connect/server.rs:82` — the single-byte `read` and
  `BufReader` note (the `NOTE (O-02)` tag goes, the explanation stays).
- `crates/eggress-protocol-http/src/connect/client.rs:280-288` — WS-versus-eggfetch ownership.
- `crates/eggress-udp/src/codec.rs:10-13` — pproxy bare-payload reply quirk.
- `crates/eggress-udp/src/assoc.rs:18-19` — never-hold-the-guard rule.
- `crates/eggress-udp/src/relay.rs:643-646` — abort-safe guard rationale.
- `crates/eggress-transport-quic/src/lib.rs:64-66` — override never rebuilt from platform roots.
- `crates/eggress-runtime/src/supervisor/shutdown.rs` — ordered-shutdown block.

Acceptance evidence: a grep for the C3 vocabulary over `crates/` returns only the keep-list
sites; no test is deleted or renamed by this package.

### Work package G — Curated lint baseline (C10)

Intent: make house style enforceable instead of aspirational.

Required changes: add a deliberate, commented `[workspace.lints.clippy]` set covering the
mechanical house-style lints only — candidates: `uninlined_format_args`,
`redundant_closure_for_method_calls`, `manual_let_else`, `match_same_arms`,
`items_after_statements`, `redundant_continue`, `ptr_arg`, `needless_pass_by_value` (review),
`format_push_string`. Explicitly `allow` the noisy-by-design pedantic lints
(`missing_errors_doc`, `must_use_candidate`, `missing_panics_doc`) with a one-line reason,
rather than leaving the choice implicit. Then fix what the new set flags.

Do not enable `clippy::pedantic` wholesale. Do not add `#[allow]` to silence the new lints at
call sites; if a lint is wrong for this codebase, remove it from the set with a reason.

Acceptance evidence: `cargo clippy --workspace --all-targets --locked -- -D warnings` green;
the chosen set documented in `docs/CI_STATUS.md`.

### Work package H — Dead code and narrow allows (C7)

Required changes: delete or `pub(crate)` the uncalled `platform.rs`/`reverse.rs` helpers after
confirming with a whole-workspace grep; remove the unreachable Trojan bound check; replace
the two `#[allow(clippy::all)]` module-level blankets with the specific lints they actually
need; convert the per-import `#[allow(unused_imports)]` block into cfg-gated imports; delete
the routing test-alias shim; keep `CURRENT_MILESTONE` but drop its pass-specific comment, and
note in `docs/parity/` guidance that advancing it is a manifest edit.

Do not delete an item that appears in `docs/RUST_API.md` against AP1/AP2 classification
without a release decision.

Acceptance evidence: `cargo clippy --workspace --all-targets --locked -- -D warnings` green
after removing the allows; `docs/RUST_API.md` unchanged.

### Work package I — Repetition cleanup (C8 remainder)

Required changes: the four-way `select!` helper in `services.rs`; the presence-change helper
in `reload.rs`; the shared `RouteActionSpec` application in `router.rs`; the duplicated
snapshot test; the parse-version-validate helper in `eggress-config/src/lib.rs`; the Python
`take_service` helper; the shared HTTP head-parsing state machine; and the `translate/tests.rs`
table conversion (one row per URI vector, `eprintln!` dumps removed).

Acceptance evidence: affected crate tests unchanged in count and green.

### Work package J — Gated public-API correction (C9)

Do not implement in the ordinary cleanup pass. Record the finding, and land it only if a
release decision accepts the `FromStr::Err` change. If landed: set
`type Err = UriParseError`, map through `UriParseError::UnsupportedProtocol`, and note the
change in `CHANGELOG.md` under the release that carries it.

## 7. Ordered work packages

The work-package definitions are in §6, in execution order. Ordering constraints:

| Package | Depends on | May run in parallel with |
|---|---|---|
| A — Pin the characterization control | — | — |
| B — Move inline test modules out of facade files | A | C, D, E, F, H |
| C — Consolidate the UDP standalone scaffold | A | B, E, F, G, H |
| D — Consolidate protocol parsing | A | B, E, F, G, H |
| E — Consolidate transport boilerplate | A | B, C, D, F, G, H |
| F — Comment hygiene | — | all |
| G — Curated lint baseline | B–F | — |
| H — Dead code and narrow allows | A | B, C, D, E, F |
| I — Repetition cleanup | A | B, F |
| J — Gated public-API correction | release decision | — |

C, D and E each own whole files and must not run concurrently with one another. G runs last
among the code packages because it converts previously tolerated patterns into gate failures.
J is excluded from ordinary execution.

## 8. Failure, cancellation, restart, and contention semantics

No runtime semantics change, so there is no new failure or cancellation behaviour. The one
real hazard is a partially-applied extraction: if a work package leaves both the old and new
implementation reachable, the build will warn about dead code and the tests will cover the
wrong path. Each package must land atomically per file, and the workspace gate must run
before the package is called done.

## 9. Compatibility and migration

- No configuration, wire, or data migration.
- No compatibility-tier change; `docs/parity/pproxy_capability_manifest.toml` is untouched.
- C9 is the sole API-affecting change and is gated.
- The compatibility facade's 64 KiB relay buffer is unchanged.

## 10. Required tests

### Focused unit tests

Existing unit tests are the control. Add a test only where an extracted function has no
direct coverage (WP-A), and prefer an assertion on observable behaviour over one that mirrors
the new internal shape.

### Integration and protocol tests

`cargo test -p eggress-udp --locked`, the four protocol crates named in WP-D, and
`cargo test -p eggress-runtime --locked` for WP-I.

### Negative and security tests

For WP-D, confirm the unified basic-auth decoder still rejects an over-long field, a
non-Base64 body, and a missing colon. For WP-E, confirm the consolidated insecure verifier is
only reachable under its existing feature gates.

## 11. Required verification commands

```bash
# narrow first, per work package
cargo test -p eggress-udp --locked
cargo test -p eggress-config --locked
cargo test -p eggress-routing --locked
cargo test -p eggress-protocol-socks --locked
cargo test -p eggress-transport-tls --locked

# static guards
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings

# broad gate before merging substantial changes
cargo test --workspace --locked
```

Do not claim a command in the closure record that was not actually run.

## 12. Documentation updates

- `docs/CI_STATUS.md` — record the curated lint set from WP-G.
- `docs/RUST_API.md` — only if C9 lands.
- `architecture/` — only if a module moves to a new file (WP-B, WP-C).

## 13. Acceptance criteria

1. `cargo test --workspace --locked` and `cargo clippy --workspace --all-targets --locked -- -D warnings` are green.
2. The four facade `lib.rs` files named in C2 contain no inline test module, their production line counts are unchanged, and their test counts are unchanged.
3. `crates/eggress-udp/src/standalone.rs` and `standalone_shadowsocks.rs` no longer duplicate the accept/reap/pump scaffold.
4. A single `InsecureVerifier` definition exists, or WP-E records why it cannot be consolidated.
5. One address-codec implementation and one basic-auth decoder remain.
6. A grep for `Phase [0-9]`, `M00[0-9]`, `WP-`, `Outcome [A-C]` and `NOTE (` over `crates/` returns only keep-list sites.
7. No public item was hidden, moved, renamed, or re-signatured.
8. No compatibility tier changed.

## 14. Stop conditions

Stop and report rather than improvise when:

- an extraction cannot be made behaviour-preserving and the difference is observably reachable;
- consolidating `InsecureVerifier` would widen a production feature boundary;
- a dead-code candidate turns out to be reachable from a published API;
- a lint from the curated set flags code whose current form is deliberate;
- work would need to touch a file owned by another subsystem's active milestone.

## 15. Closure evidence required

- Per work package: files touched, before/after line counts for the affected files, and the
  exact commands run with their outcomes.
- Test-count comparison against the WP-A baseline.
- The keep-list grep result for WP-F, listed site by site.
- The final `[workspace.lints.clippy]` content.
- A statement that no public API, behaviour, or tier changed, with the `docs/RUST_API.md`
  diff if C9 landed.

## 16. Handoff notes

- `cargo test --workspace --locked` is slow; use per-crate tests while iterating.
- `eggress-cli` and `eggress-embed` default to `full`. Never substitute `--all-features`: it
  drags in the test-only `insecure-quic` feature and changes what is compiled.
- WP-C and WP-D touch parity-sensitive code. If a test fails, treat it as a real behavioural
  difference and stop; do not adjust the test to fit the refactor.
- Do not run the external oracle/interop suites for work packages that do not change a
  protocol helper.
