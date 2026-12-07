# Repository Quality Milestone 001 — Closure Status

Status: conditionally closed

Source implementation plan:

- `plans/implementation/repository-quality/001-rust-code-consolidation-and-comment-hygiene.md`

Source subsystem roadmap:

- `plans/subsystems/repository-quality-roadmap.md` §6 (RQ-M001)

Repository baseline reviewed: `8c095db` (plan baseline). The workspace gate was
re-pinned at `1b61ea5` before any change: `cargo test --workspace --locked
--no-fail-fast` → 3151 passed, 0 failed, 138 suites.

Implementation commits (all local, none pushed):

- `c1d9614` — WP-C: share the standalone UDP listener scaffold
- `ba1d910` — WP-D: one SOCKS address parser and one hardened basic-auth predicate
- `f0bac35` — WP-E: record why the two insecure verifiers stay separate
- `58657d4` — WP-H: delete dead fields and narrow the blanket lint allows
- `1b5d462` — WP-B: move inline test modules beside the code they test
- `0b886cf` — WP-I (part 1): four repeated blocks behind private helpers
- `0db4cc1` — WP-F (part 1): process residue in comments becomes behaviour
- `87c90b9` — WP-I (part 2): shared HTTP head reader and tabulated translation cases
- `57979ad` — WP-F (part 2): finish the comment sweep in `eggress-protocol-http`
- `c508254` — WP-G (part 1): workspace lint policy and the machine-applicable fixes
- `860c743` — WP-G (part 2): two-arm unwrap-or-bail matches become `let`-`else`
- `7df7fa8` — benches: the same conversion in the fixture accept loops
- `25ef5be` — fuzz: refresh the standalone workspace lockfile
- `d01d556` — architecture: document the two modules this milestone created
- be9ce91 — WP-G (part 3): `match_same_arms` and `items_after_statements`
- 700eee1 — `docs/CI_STATUS.md`: what the lint gate actually enforces

## 1. Executive finding

Every work package except WP-J is implemented, and WP-J is deferred by decision
(2026-12-07) rather than pending. Six of the eight
acceptance criteria are met as written (1, 3, 4 through its own escape hatch, 6,
7 and 8); criterion 2 carries one recorded exception and criterion 5 is partial.
Criterion 7 held: no public item was
hidden, moved, renamed or re-signatured, and `docs/RUST_API.md` is byte-identical
to the baseline.

The measurable outcomes: the two UDP standalone assemblers no longer duplicate
the accept/reap/pump scaffold (1,356 production lines → 322 across the two wire
adapters plus one 844-line shared driver); the four facade `lib.rs` files no
longer contain an inline test module; `crates/` contains no comment that names a
phase, milestone, work package, delivery id or audit outcome; and the workspace
lint policy is explicit and enforced instead of implicit.

The suite grew from 3151 to 3155 passing tests with zero failures: +5 are the
negative auth and limit cases WP-D added, −1 is the duplicate snapshot test WP-I
merged. Every intermediate state of every package was verified before it was
committed, and the workspace suite ran green at each package boundary.

## 2. Requirement-to-evidence matrix

| Acceptance criterion | Evidence | Result |
|---|---|---|
| 1. `cargo test --workspace` and `cargo clippy --workspace --all-targets -- -D warnings` green | 3155 passed / 0 failed / 154 ignored / 138 suites; clippy clean; `cargo fmt --all --check` clean | pass |
| 2. The four facade `lib.rs` files contain no inline test module, production line counts unchanged, test counts unchanged | `egress-config` 153, `-routing` 153, `-admin` 50, `-server` 112 — identical to baseline; each `lib.rs` now ends in `#[cfg(test)] mod tests;` | pass with one note |
| 3. The two UDP standalone files no longer duplicate the accept/reap/pump scaffold | `standalone.rs` 680 → 145 production lines, `standalone_shadowsocks.rs` 676 → 177, shared `standalone_scaffold.rs` 844 | pass |
| 4. One `InsecureVerifier`, or WP-E records why not | `f0bac35`: QUIC does not depend on `eggress-transport-tls`, and the TLS item is gated `any(test, feature = "insecure-tls")`; both definitions stay, each documenting the other | pass (accepted duplication) |
| 5. One address-codec implementation and one basic-auth decoder remain | One SOCKS address parser inside `eggress-protocol-socks`; basic-auth is one *predicate* in four crates rather than one function | **partial** |
| 6. A grep for `Phase [0-9]`, `M00[0-9]`, `WP-`, `Outcome [A-C]`, `NOTE (` over `crates/` returns only keep-list sites | zero hits for all five patterns, plus `ADR-000N` and `(O-0N)` | pass |
| 7. No public item was hidden, moved, renamed, or re-signatured | `git diff --stat 1b61ea5..HEAD -- docs/RUST_API.md` is empty | pass |
| 8. No compatibility tier changed | `git diff --stat 1b61ea5..HEAD -- docs/parity/` is empty | pass |

Note on criterion 2: the plan asked for unchanged production line counts in the
four facade `lib.rs` files. Three are unchanged. `eggress-routing/src/lib.rs`
shrank because WP-H deleted the `#[cfg(test)]` alias shim the plan also required
removing (`plans/.../001` C7), and its one consumer moved to the real path. The
two requirements conflict for that file; the shim removal was the substantive one.

Partial on criterion 5: the address codec converged inside `eggress-protocol-socks`,
but basic-auth is still decoded in four crates — `protocol-http` (public),
`protocol-websocket`, `protocol-h3` and `eggress-server` (crate-private). No
protocol crate depends on another, and the only shared lower crate is
`eggress-core`, whose API this milestone was forbidden to add to. All four now
apply the same accept/reject predicate and cross-reference each other; the
consolidation is behavioural, not physical.

## 3. Production implementation evidence

WP-B. Test bodies moved verbatim to sibling `src/tests.rs` in `eggress-config`
(2,526 lines), `eggress-routing` (1,884), `eggress-admin` (742) and
`eggress-server` (1,003), plus `lean_negative_tests.rs` (202) and
`metrics_lifecycle_tests.rs` (277). Test counts identical. The routing
`#[cfg(test)] pub(crate) use` shim was deleted rather than moved.

WP-C. `standalone_scaffold.rs` holds a private `StandaloneWire` trait and a
`Session` driver that owns the response channel (`RESPONSE_CHANNEL_CAPACITY = 256`),
the flow table, the reaper tick, flow lifecycle and four receive loops. The two
relays keep only their wire layer. Two adjacent findings were fixed while there:
the Shadowsocks IKM is derived once into `Arc<[u8]>` and shared, and the shared
driver's per-flow receive buffers are heap `Vec`s rather than 64 KiB stack arrays.

WP-D. `parse_socks_addr` is the single address codec inside the SOCKS crate,
shared by the CONNECT and generic request parsers after a byte comparison showed
the two arm blocks were identical. The HTTP CONNECT basic-auth decoder gained a
4,096-byte field cap, a 12 KiB encoded cap, `strip_prefix`, `split_once(':')`,
control-byte rejection and zeroization; the H3 mirror gained the missing bounds.
`eggress-protocol-http` went from 159 to 164 tests, all five negative.

WP-E. Both halves recorded as accepted duplication with cross-references, per the
plan's own escape hatch: the QUIC verifier cannot move into the TLS crate without
making a production crate depend on a test-only feature, and the four
`AsyncRead`/`AsyncWrite` delegation blocks were left alone because a shared macro
would have to be exported from `eggress-core` — a new public item.

WP-H. Both `#[allow(clippy::all)]` blankets over test modules are gone and the
three diagnostics they were hiding are fixed. Per-import `#[allow(unused_imports)]`
became `cfg(feature = "operations")`. Removing a struct-level
`#[allow(dead_code)]` surfaced two genuinely dead `udp` config fields, which were
deleted; two more dead items went with them (`h2_connect`'s `created_at`, the
unreachable Trojan domain-length branch). `MetricsRegistry`'s allow was restored
with a reason: the Shadowsocks gauges are read only on the `extended` path, so a
reduced-feature build has no reader.

WP-I. Six duplications resolved: the four reverse-service `select!` blocks, the
four listener presence checks, the two `RouteActionSpec` applications, the
parse-version-validate prefix, the Python lock-take-drop sequence, and one
byte-identical duplicate test. Two larger ones: the shared HTTP request-head
reader (the two paths differ in exactly one comparison, carried by
`HeaderLineBound`), and `pproxy-compat/src/translate/tests.rs` — 74 near-identical
tests became two `macro_rules!` tables that still expand one `#[test]` per case.

WP-F. Every `Phase NN`, `M00N`, `O-0N`, `Outcome B` and `ADR-000N` reference in
`crates/` either became the behaviour it guaranteed or was deleted with the
banner that carried it. Ten keep-list comments survive; the CONNECT single-byte
`read` explanation moved with the code into `request_head.rs` and kept every
clause.

WP-G. `[workspace.lints.clippy]` is now an explicit policy: `clippy::all`, six
house-style lints whose fixes the compiler can verify, and three documentation
lints allowed with a reason. Landing the set meant 1,293 machine-applied
`format!` capture and closure-to-method rewrites across 139 files, then 226
hand-checked `match`-to-`let`-`else` conversions across 60 files and 2 benches,
then `match_same_arms` and `items_after_statements`, which merged 258 arm lines
and moved inner items to the top of their blocks across 85 files.

## 4. Verification executed

### Commands run

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked --no-fail-fast
cargo check --manifest-path fuzz/Cargo.toml --bins
cargo check --benches --locked
cargo test -p eggress-config --lib --locked
cargo test -p eggress-routing --lib --locked
cargo test -p eggress-admin --lib --locked
cargo test -p eggress-server --lib --locked
cargo test -p eggress-udp --locked
cargo test -p eggress-protocol-http --locked
cargo test -p eggress-pproxy-compat --locked
cargo test -p eggress-pproxy-compat --locked --features ssh,quic,legacy-crypto,daemon
cargo check -p eggress-runtime --locked --no-default-features --lib
cargo check -p eggress-runtime --locked --no-default-features --features operations --lib
cargo check -p eggress-runtime --locked --no-default-features --features reverse --lib
cargo check -p eggress-cli --locked --no-default-features --features slim --bins
git stash push -u -- <part-2 paths>   # to measure HEAD counts, then git stash pop
```

### Results

- Workspace suite: 3155 passed, 0 failed, 154 ignored, 138 suites, exit 0.
- `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- Fuzz workspace: compiles; its lockfile was stale and is refreshed in `25ef5be`.
- Per-crate counts: config 153, routing 153, admin 50, server 112, udp 228 lib,
  runtime 70 lib (71 minus the merged duplicate), protocol-http 164,
  pproxy-compat 373 at default features and 375 at the parity feature set —
  both measured against HEAD with the changes stashed.
- Reduced-feature runtime slices and the CLI `slim` slice: all exit 0. The
  no-default slice prints one pre-existing `dead_code` warning for
  `ServiceSupervisor::metrics_registry`, whose readers are feature-gated.
- No external oracle, differential or interoperability suite was run: no
  compatibility claim changed and no wire helper's behaviour moved.

## 5. Invariant review

| Invariant | Evidence |
|---|---|
| Redaction before logging | The four basic-auth decoders all zeroize the decoded credential; the redaction test in `eggress-uri` still asserts on `format!` output after the capture rewrite |
| Box at protocol and transport boundaries | Untouched; no signature changed |
| Fail closed on unsupported transports and roles | Untouched |
| Chain metadata describes the first-hop TCP socket | Untouched |
| SSH/H2 reuse scoping, `local_bind` disables hop-zero reuse | Untouched |
| ALPN adaptation through `client_config_with_alpn` | Untouched |
| Listener topology is not hot-reloaded | `classify_listeners` logic is byte-equivalent after the `presence_changed` extraction; the restart-required tests still pass |
| Compat tiers | `docs/parity/` unchanged |
| `unsafe_code` denied, edition 2021, MSRV 1.89 | `[workspace.lints.rust]` unchanged; no `unsafe` added |
| 64 KiB relay buffer in the compatibility facade | Untouched |

## 6. Failure and recovery review

No runtime semantics changed, so no new failure or recovery path exists. The two
places where the plan's warning about a partially-applied extraction could have
bitten — the UDP scaffold and the HTTP head reader — landed atomically per file,
and the workspace suite was the control for each.

That control fired once. The `match_same_arms` pass in
`pproxy-compat/src/translate/intermediates.rs` folded the empty `"unix" => {}`
upstream arm into a neighbouring empty-body arm that did not list `unix`, so
`unix://` upstreams started reporting `unknown scheme 'unix' in upstream URI`.
`tests::test_unix_upstream_supported` and `tests::test_unix_upstream_unsupported`
failed on the next workspace run, the arm was restored in place, and the suite went
green. A follow-up audit of all 258 removed arm lines across the 85 changed files
found every remaining merge folds into an identical body — `BadGateway`,
`UnexpectedStatus`, `ConnectionFailed`, `socks4_bind_unsupported` and the empty
`quic`/`h3`/`ftp` corpus arms all reach a `_` arm returning the same value — so no
other behaviour was lost. Test detection is why this record cites the suite rather
than review as the evidence for behaviour preservation.

## 7. Migration and compatibility review

None. No configuration, wire, data, or tier migration, and
`docs/parity/pproxy_capability_manifest.toml` is untouched. Two observable
differences are recorded under §10 rather than being claimed as no-ops.

## 8. Security review

The basic-auth decoders are the security-relevant surface this milestone touched.
`ba1d910` added the missing bounds to the H3 mirror, so all four now reject an
over-long field, an over-long encoded body, a non-Base64 body, a missing colon
and a control byte, and all four zeroize. The five new tests in
`eggress-protocol-http` are the negatives for exactly those cases. No check was
weakened; the one direction of change is lenient (H3 now tolerates surrounding
whitespace, which cannot bypass authentication because the decoded credential is
still compared in constant time).

## 9. Documentation and operations

- `architecture/udp.md` and `architecture/protocols-http.md` — the two new modules documented, stale duplicate-helper note corrected.
- `docs/CI_STATUS.md` — the curated clippy set and the excluded lints with reasons.
- `docs/RUST_API.md` — unchanged, which is the point.

## 10. Unresolved findings

| Severity | Finding | Impact | Required action |
|---|---|---|---|
| medium | Acceptance criterion 5 is partial: four basic-auth decoders remain | A future hardening change must be applied four times | Add one `pub fn` to `eggress-core` (a public API addition this milestone forbids) and have all four delegate |
| low | WP-J (`FromStr::Err` for `ProtocolSpec`) not implemented — **deferred by decision on 2026-12-07** | `FromStr` still reports `String` where `UriParseError` exists | None now. The options were to land it with a CHANGELOG entry, add a separate fallible method, or leave it; the decision was to leave it. Revisit only as part of a release prepared to accept a semver-visible `FromStr` error change. |
| low | The two UDP standalone modules' `tracing` events keep their message, level and fields but not their module target | A log filter that targets `eggress_udp::standalone` no longer matches events now emitted from the shared driver | Recorded in `c1d9614`; reintroduce an explicit `target:` at the call sites if a consumer depends on the old path |
| low | The H3 basic-auth decoder now trims surrounding whitespace | Accepts inputs it previously rejected; cannot bypass authentication | None required; noted for symmetry |
| low | Three `pub` helpers with no production caller were retained (`platform::{format_capability_report, missing_capabilities, platform_info_with_overrides}`, `reverse::RouteTarget::target`) | Dead public surface in a published crate | Release-gated: removing them is a semver-visible change |
| low | `socks_to_target_addr` and friends still exist twice inside `eggress-udp` (`flow.rs` public, `relay.rs` private) | Small internal duplication | Follow-up; recorded in `architecture/udp.md` |

## 11. Roadmap disposition

Milestone conditionally closed, now on one count. Criterion 5's physical
consolidation needs a public API addition the milestone forbids, so the four
basic-auth decoders stay separate and behavioural. WP-J, the other open item, was
decided on 2026-12-07: `FromStr::Err` for `ProtocolSpec` stays as it is and the
semver-visible change is deferred rather than scheduled. Nothing else is
outstanding.

## 12. Registry updates

- `plans/registry.md` RQ-M001 row: `proposed (not authorized)` → `conditionally closed` with this record as the evidence pointer.
- `plans/registry.md` repository-quality subsystem row: M001 conditionally closed with WP-J deferred.
- `plans/subsystems/repository-quality-roadmap.md`: RQ-M001 status line and exit-condition status.
- `docs/ROADMAP.md`: the RQ-M001 bullet records the landed packages, WP-J deferred by decision, and the partial criterion.