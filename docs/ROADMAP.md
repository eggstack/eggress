# Eggress Roadmap

This document is the canonical roadmap. The active planning control surface is
`plans/registry.md`; the two MUST agree on active work. New milestones follow
the `plans/003-planning-process.md` lifecycle (subsystem roadmap → bounded
implementation plan → registration here and in `plans/registry.md` →
implementation → closure record). Canonical direction also lives in
`plans/000-long-term-specification.md` through `plans/002-long-term-roadmap.md`;
pre-transition phase records are provenance under `plans/archive/phase-records/`.

## Current Status

All core capability milestones are complete. A 2026-11-16 security audit opened
a bounded corrective program (see below); it restores existing security
invariants and is not a new capability phase. The Rust-native CLI and runtime
remain production-ready with broad pproxy 2.7.9 behavioral compatibility. See the
active [compatibility matrix](parity/PPROXY_PRACTICAL_COMPATIBILITY_MATRIX.md)
and [capability manifest](parity/pproxy_capability_manifest.toml).

Shipping posture:
- `eggress-cli` and `eggress-embed` `full` are the parity builds. They include `ssh`, `quic`, `pproxy-legacy`, `legacy-crypto` (plus `pproxy-daemon` for the CLI), matching the canonical release archives; `slim` is the reduced opt-out set.
- SSH listeners remain unsupported because pproxy has no SSH listener either.

Parity gap status: no manifest entry carries `status = "gap"`. The four
capabilities tracked in M004 are closed — macOS `pf://` (`DIOCNATLOOK`,
`platform_limited`), `cast5-cfb`/`idea-cfb`/`rc2-cfb`/`seed-cfb`, pproxy SOCKS5
UDP reply framing, and the withdrawal of the SSR-over-UDP/external-plugin
claim with pinned-source evidence. See
`plans/implementation/parity-compat/004-default-parity-shipping-and-remaining-gaps.md`
and `plans/closure/parity-compat/004-status.md`.

See `docs/parity/README.md` and `crates/eggress-pproxy-compat/src/tier.rs`
for the tier taxonomy (`docs/PPROXY_PARITY_SPEC.md` is historical provenance only).

### 1.0.10 — qualified and published

The 1.0.10 runtime/TLS implementation, package dry-run, and CI were
qualified. The final evidence corrective landed: the two-valid-policy
H2 isolation regression counts successful server-side H2 handshakes
after `h2::server::handshake` (two TLS accepts plus exactly two H2
handshakes), with mutation sensitivity proven by the shared-registry
control.

Qualification record (archive phase-records retain their original
"prepared, unpublished" wording as provenance — they predate the release):

1. [H2 Physical Session Evidence Corrective](../plans/archive/phase-records/H2_PHYSICAL_SESSION_EVIDENCE_CORRECTIVE.md) — **IMPLEMENTED AND QUALIFIED**. Physical H2 isolation proven by handshake counts; supported 28-crate dry-run green; Rust CI `36032622797` success on `c5826b3`.
2. [1.0.10 Closure and Evidence Reconciliation Pass](../plans/archive/phase-records/ONE_ZERO_TEN_CLOSURE_EVIDENCE_PASS.md) — **IMPLEMENTED, QUALIFIED, AND PUBLISHED as v1.0.10**.
3. [H2 TLS Override ALPN Preservation and 1.0.10 Qualification Corrective](../plans/archive/phase-records/H2_TLS_OVERRIDE_ALPN_PRESERVATION_AND_1_0_10_QUALIFICATION_CORRECTIVE.md) — **IMPLEMENTED, QUALIFIED, AND PUBLISHED as v1.0.10**.
4. [Pooled Transport Policy Identity and 1.0.10 Roll-Forward Corrective](../plans/archive/phase-records/POOLED_TRANSPORT_POLICY_IDENTITY_AND_1_0_10_ROLLFORWARD.md) — **IMPLEMENTED, QUALIFIED, AND PUBLISHED as v1.0.10**.

`v1.0.10` was tagged and published 2026-09-24 (PyPI `eggress 1.0.10`,
crates.io, GitHub Release with the five prebuilt CLI archives +
installers).

### 1.0.11 — qualified and published (patch)

Patch rollup of post-1.0.10 work: actionable `bugs.md` findings resolution,
pproxy chain parity restoration after fail-closed validation, Eggup
registry-pair self-update adoption follow-ups (`eggup-core`/`eggup-archive`
0.1.2) with the CLI SSH-threading unwind that unblocked `cargo package`,
plus docs/architecture refresh and planning-convention adoption. No
compatibility-claim changes (manifest plus matrix unchanged).

`v1.0.11` was tagged and published 2026-09-30 (PyPI `eggress 1.0.11`,
crates.io, GitHub Release with the five prebuilt CLI archives +
installers). The workspace is at 1.0.11; the next version bump follows
the lockstep procedure in `docs/release/RELEASE_PROCESS.md`.

### 1.0.12 — qualified and published (patch)

Patch rollup of post-1.0.11 work: `eggress-runtime` SIGHUP reload-test
isolation (process-wide HUP cross-delivery serialized via
`SUPERVISOR_TEST_MUTEX`, same pattern as `admin.rs`), README crates.io
badges retargeted to `eggress-core`, and stale `1.0.11` version strings
refreshed across docs and install examples. No functional changes and no
compatibility-claim changes (manifest plus matrix unchanged).

`v1.0.12` was tagged and published 2026-10-08 (PyPI `eggress 1.0.12`,
crates.io, GitHub Release with the five prebuilt CLI archives +
installers). The workspace has since moved on; see the later release entries below.

### 1.0.13 — qualified and published (2026-12-08)

Rollup of everything since `v1.0.12`: the parity-by-default feature set
(`ssh`, `quic`, `pproxy-legacy`, legacy crypto, and the CLI daemon), the
macOS `pf` layout correction plus the pproxy UDP framing and SSR OTA-tagged
address fixes, the additive relay idle timeout, the Python lifecycle
concurrency fixes, and the free-threaded `cp314-cp314t` wheel with its
GIL-disabled CI lane. It also carries the advisory clearances a release needs —
`serde_json` 1.0.157 for RUSTSEC-2026-0649 and RUSTSEC-2026-0650, and
`pin-project-lite` 0.2.19 after 0.2.17 was yanked — and the repository-quality
work that changes no behaviour: an enforced lint policy, no process vocabulary
left in Rust comments, one architecture tree behind a link guard, and `SKILL.md`
skills. The workspace version is `1.0.13`, and the release is published 2026-12-08:
PyPI (`eggress` 1.0.13, eleven wheels plus the sdist), crates.io (all 28
crates), and the GitHub Release with the five prebuilt CLI archives. The
`v1.0.13` tag is the single source for every channel, per the lockstep
procedure in `docs/release/RELEASE_PROCESS.md`. Release notes:
`CHANGELOG.md`.

### 1.0.14 — qualified and published (2026-12-31)

Rollup of everything since `v1.0.13`: opt-in verified hybrid X25519MLKEM768
TLS 1.3 (`eggnet-tls` 0.2.7) for the Rust TCP TLS, QUIC, HTTP/3 CONNECT and
listener-free outbound composition surfaces, with strict-hybrid policy that
rejects classical-only peers, preserves certificate and hostname verification,
and avoids a process-global provider; required-hybrid outbound constructors
that protect verified TCP TLS proxy hops and fail closed on unsupported or
insecure routes; explicit local provider selection in dual-provider TLS/QUIC
builds; and the P-521/ECDSA/elliptic-curve dependency lock update for
RUSTSEC-2026-0662. Default CLI, Python, TCP and QUIC policy is unchanged, and
the hybrid work makes no CNSA 2.0 qualification claim. The workspace version is
`1.0.14`, and the release is published 2026-12-31: PyPI (`eggress` 1.0.14,
eleven wheels — ten `cp39-abi3` plus the free-threaded `cp314-cp314t` wheel —
and the sdist, tag run `52912373876`), crates.io (all 28 crates), and the
GitHub Release with the five prebuilt CLI archives, checksums and installers
(tag run `52912373888`). The `v1.0.14` tag is the single source for every
channel, per the lockstep procedure in `docs/release/RELEASE_PROCESS.md`.
Frozen-candidate rehearsals against `22484b1` passed before publication:
crates dry-run `52695612481`, Python artifact rehearsal `52695612398`, CLI
artifact rehearsal `52695673120`, and ordinary `CI`/`Python smoke`
`52695424127`/`52695424116` on PR #14. Release notes: `CHANGELOG.md`.

### Closed maintenance — security remediation (2026-11-16 audit)

A 2026-11-16 security audit opened a bounded corrective program at
[`plans/subsystems/security-hardening-roadmap.md`](../plans/subsystems/security-hardening-roadmap.md);
it is implemented and closed as of 2026-11-16. It restored existing security
invariants without adding proxy capabilities or changing pproxy compatibility
tiers.

- **S1/TLS** — bundled roots included a distrusted emSign root and the webpki
  verifier accepted known-compromised intermediates (CVE-2026-111943). rustls,
  rustls-webpki, webpki-roots, rustls-platform-verifier, quinn, and tokio now
  resolve to fixed versions
  ([closure](../plans/closure/transports/004-status.md)).
- **S2/SSH** — optional `ssh` moved to `russh 0.65.2`, clearing
  RUSTSEC-2026-0492/-0495 and the `crypto-bigint`/`ctutils` path with known-hosts
  policy and OpenSSH regression intact
  ([closure](../plans/closure/transports/005-status.md)).
- **S3/SOCKS4+UDP** — SOCKS4 enforces the full pproxy `user:pass` user ID and
  no longer seeds the reuse cache on a username-only match; UDP applies
  `allow_private_egress` after DNS on every locally resolving path; CGNAT,
  NAT64, 6to4, Teredo, and selected IETF special-purpose ranges are classified;
  non-loopback auth without TLS warns
  ([closure](../plans/closure/protocols-edge/003-status.md)).
- **S4/CIDR+admin** — IPv4-mapped IPv6 is canonicalized before CIDR matching,
  the literal-IP-only CIDR contract is documented and warned about, and admin
  validates `Host`/`Origin`/JSON `Content-Type` with a non-loopback plaintext
  warning
  ([closure](../plans/closure/routing-health-observability/003-status.md)).
- **S5/updater+gate** — release builds ignore `EGRESS_UPDATE_BASE_URL` and
  reject `file://`, SHA-256 is computed in-process, `curl` resolves only from
  fixed system locations, staging is private/create-new with a closed
  verify/extract window, `system-proxy inspect --json` is redacted, and
  `cargo deny --workspace check` runs in CI and release preflight
  ([closure](../plans/closure/delivery/004-status.md)).
- **S6/compat** — the pproxy `--auth` reuse contract is documented and warned
  about, and UDP remote errors, `translate --annotate`, and the reverse compat
  IR redact credentials
  ([closure](../plans/closure/parity-compat/003-status.md)).

The workspace `fmt`/`clippy`/`test` gate, the documented feature slices, the
embed OpenSSH regression, and `cargo deny --workspace check` all pass. The
remaining audit items are the seven `zip 6.0.0` advisories in the updater graph
and the unmaintained `chrono` transitive through `russh-util` on the optional
`ssh` path, both tracked as narrow, commented `deny.toml` exceptions with owners
and a 2027-05-01 review date pending an upstream `eggup-archive` release with
`zip >= 9.0.0` and a `russh`/`russh-util` update. At that point no version
bump, tag, or publication was authorized; `v1.0.12` remained the current
published release.

### Active maintenance — Eggup archive/pair self-update convergence

Delivery M003 is registered at
[`plans/implementation/delivery/003-eggup-archive-pair-self-update-adoption.md`](../plans/implementation/delivery/003-eggup-archive-pair-self-update-adoption.md).
The goal is deliberately narrow: preserve Eggress-owned GitHub release discovery,
target/asset naming, checksum-sidecar policy, exact staged-version verification,
CLI exit behavior, and no-fallback/no-elevation policy while replacing generic
shell archive extraction plus the bespoke two-binary backup/rollback transaction
with Eggup's qualified archive extraction and multi-artifact transaction.

The plan is **LANDED AND CLOSED** (`plans/closure/delivery/003-status.md`; the M003 work shipped in the published `v1.0.10`).
Eggup Archive M001d is runtime-qualified (`eggstack/eggup@18d83de`, hosted
run `36335233644`), and its post-M001d `eggup-core` API and `eggup-archive`
shipped as a compatible versioned registry package pair on 2026-09-28
(`eggup-core 0.1.2` + `eggup-archive 0.1.2`, Eggup M009 closure,
`eggstack/eggup@v0.1.2`) and were adopted with hosted Linux/macOS/Windows
updater evidence on 2026-09-29. A permanent git/path dependency never entered
the publishable Eggress workspace. This milestone does not change pproxy compatibility claims.

### Active maintenance — bounded WebSocket downstream composition

Transports M003 is dependency-ready at
[`plans/implementation/transports/003-downstream-safe-bounded-websocket-composition-api.md`](../plans/implementation/transports/003-downstream-safe-bounded-websocket-composition-api.md).

The scope is deliberately small and additive: `eggress-protocol-websocket`
already owns the WebSocket tunnel adapter, but callers that need explicit
underlying message/frame ceilings currently have to pass a concrete
`tokio_tungstenite::WebSocketConfig`. M003 adds an Eggress-owned finite
limits/options seam for client and server over-stream composition, preserving
existing methods, defaults, Ping/Pong/close/backpressure behavior and
compatibility claims. Eggtunnel is the first identified downstream consumer;
its M019 remains blocked until the new API is published in a normal
maintainer-authorized Eggress release.

Source implementation/closure does not itself authorize a version bump or tag.

### Active maintenance — parity-default shipping and remaining capability gaps

Parity Compat M004 is registered at
[`plans/implementation/parity-compat/004-default-parity-shipping-and-remaining-gaps.md`](../plans/implementation/parity-compat/004-default-parity-shipping-and-remaining-gaps.md)
under [ADR-0004](../plans/adrs/ADR-0004-parity-target-and-default-shipping.md).

The required target is now at least full functional parity with `pproxy==2.7.9`,
including the exotic protocols, and that functionality ships in the default
build. `eggress-cli` and `eggress-embed` `full` compile in `ssh`, `quic`,
`pproxy-legacy` and `legacy-crypto` (plus `pproxy-daemon` for the CLI), matching
the release archives; `slim` is the reduced opt-out set.
`intentional_non_parity` no longer disposes of an upstream capability, so every
unclosed capability was recorded as a manifest `gap` instead of being explained
away.

The M004 work packages are closed and the manifest carries no `gap` entry:
pproxy SOCKS5 UDP reply framing, the four previously missing legacy cipher
names, macOS `pf://` recovery (ADR-0005, `platform_limited`), and the
withdrawal of the claimed SSR-over-UDP/external-plugin gap with pinned-source
evidence. Closure evidence: `plans/closure/parity-compat/004-status.md`. The post-2.7.9 `httpadmin://` follow-up is recorded as a boundary in
`plans/implementation/parity-compat/005-httpadmin-boundary.md`; it is outside
the 2.7.9 contract rather than a tracked capability gap.

This milestone does not authorize a version bump or tag: published `v1.0.12`
artifacts predate the default change.

### Closed maintenance — post-M004 parity audit corrective

A post-M004 audit of `026a588` and `92bca06` was registered as
[Parity Compat M006](../plans/implementation/parity-compat/006-post-m004-parity-audit-corrective.md)
and is closed in [its status record](../plans/closure/parity-compat/006-status.md).

It corrected one blocker and five should-fix findings without changing a
capability tier. The findings were:

- the ADR-0005 macOS `pf` premise is arithmetically false — pproxy 2.7.9 packs
  `!16s16s32xHxxHxx8xBBxB` into 84 bytes with `af`/`proto`/`direction` at
  80/81/83, matching `DIOCNATLOOK`'s encoded size, so its ioctl is correct and
  the eggress implementation is byte-equivalent to it;
- `UdpFraming::Pproxy` adopted a standard upstream's RFC 1928 header as payload;
- the canonical manifest still described the legacy ciphers as opt-in;
- CI no longer executed the lean-graph exit-code test;
- the oracle UDP reply vector was recorded in prose only;
- `docs/INSTALLATION.md` promised the parity build for the published `v1.0.12`
  assets.

The `platform_limited` status for `protocol.macos_pf_transparent` is unchanged:
macOS runtime verification still needs a disposable runner, and ADR-0006
supersedes ADR-0005's premise only — its implementation decision stands. No
version bump, tag, or publication occurred.

### Conditionally closed maintenance — optional relay no-progress timeout

[Issue #10](https://github.com/eggstack/eggress/issues/10) requests an opt-in no-progress timeout at the generic relay API. The source implementation is complete under accepted [ADR-0003](../plans/adrs/ADR-0003-relay-idle-timeout-semantics.md); see the [subsystem roadmap](../plans/subsystems/proxy-core-relay-roadmap.md), [implementation plan](../plans/implementation/proxy-core-relay/003-optional-relay-idle-timeout.md), and [closure record](../plans/closure/proxy-core-relay/003-status.md).

The additive API is implemented and existing relay calls remain disabled and source-compatible. Closure remains conditional pending a separately authorized compatible release and the downstream adoption handoff; the workspace verification gate passes on the reconciled tree (2026-11-28). No release or downstream issue was created. After a compatible API release is separately authorized and published, the plan calls for linked Eggchaos config-adoption and Eggtunnel exact-pin/adoption issues (with its existing `relay_drain` kept separate).

### Proposed maintenance — repository quality (2026-12-07 audit)

A repository-wide legibility audit at `8c095db` measured cross-cutting debt that no existing
subsystem owns: production duplication in the UDP standalone assemblers, inline test modules
that dwarf the facade files they test (36% of all `src/` lines are tests), 51 planning-artifact
comments plus 117 phase banners in Rust source, three generations of architecture prose with
stale verification stamps, 25 broken relative links, and 12 skills that no standard loader can
discover because they carry no YAML frontmatter.

Both milestones have landed their work packages:

- [RQ-M001](../plans/implementation/repository-quality/001-rust-code-consolidation-and-comment-hygiene.md) —
  code consolidation, idiom, and comment hygiene
  ([closure record](../plans/closure/repository-quality/001-status.md)). Behaviour-preserving only, and
  **conditionally closed**: nine of ten work packages landed, acceptance criterion 5 stays partial
  because physical basic-auth consolidation needs a public API addition the milestone forbids, and
  WP-J (`FromStr::Err` for `ProtocolSpec`) is deferred by decision.
- [RQ-M002](../plans/implementation/repository-quality/002-documentation-skill-and-agent-artifact-truth.md) —
  documentation, skill, and agent-artifact truth
  ([closure record](../plans/closure/repository-quality/002-status.md)). No `crates/` change, and
  **closed**: seven of seven work packages landed, including the rename of all twelve skill files
  to `SKILL.md`.

Both are independent of each other and of the 1.0.13 publication gate, and neither authorizes a
version bump, tag, or publication. The roadmap is
[`plans/subsystems/repository-quality-roadmap.md`](../plans/subsystems/repository-quality-roadmap.md).

## Completed Milestones

### Phase 1: Core TCP proxy foundation

- [x] 1.1: Repository and compatibility skeleton
- [x] 1.2: URI grammar and validation
- [x] 1.3: Core stream and relay
- [x] 1.4: Replay stream and protocol dispatch
- [x] 1.5: SOCKS4/SOCKS4a
- [x] 1.6: SOCKS5 CONNECT
- [x] 1.7: HTTP CONNECT
- [x] 1.8: Ordinary HTTP forwarding
- [x] 1.9: Chain executor
- [x] 1.10: CLI integration
- [x] 1.11: Corrective closure — session model, deferred replies, body framing, header filtering, external interop

### Phase 2: Routing, health, and operations — complete

- [x] 2.1: Routing rule engine (matchers, first-match-wins, route explanation)
- [x] 2.2: Upstream groups and schedulers (first-available, round-robin, random, least-connections)
- [x] 2.3: Server routing integration (RouteService trait, protocol-correct rejects, connect timeout)
- [x] 2.4: Health management (state machine, TCP probes, hysteresis, eligibility)
- [x] 2.5: TOML configuration (validation, secret sources, CLI compatibility)
- [x] 2.6: Metrics and JSON logging (Prometheus registry, bounded cardinality)
- [x] 2.7: Admin API, PAC, and static content (health, status, metrics, PAC serving)
- [x] 2.8: Reload and graceful shutdown (ArcSwap, SIGHUP, drain timeout)
- [x] 2.9: Route explanation and upstream test command (human/JSON output, reachability testing)
- [x] 2.10: Phase closure (README, ARCHITECTURE, AGENTS.md updates)
- [x] 2.11–2.20: Corrective integration and end-to-end tests

### Phase 3: UDP foundation — complete

- [x] 3.1–3.9: SOCKS5 UDP ASSOCIATE, datagram codec, association registry, direct forwarding, metrics, security, shutdown, corrective closure

### Phase 4: UDP upstream relay — complete

- [x] 4.1–4.8: Capability model, SOCKS5 upstream client, flow model, relay integration, metrics, codec rename, synthetic tests, integration tests

### Phase 5: Upstream protocol parity — complete

- [x] 5.1–5.9: Capability matrix, HTTP/SOCKS4/SOCKS5 polish, Shadowsocks TCP/UDP foundation, Trojan TCP, URI/config integration, chain executor integration, protocol documentation

### Phase 7: pproxy parity specification — complete

- [x] 7.1–7.6: Parity spec, tier taxonomy, expanded matrix, differential harness primitives, probe tests, intentional non-parity documentation

### Phase 8: pproxy-compatible CLI and URI translation — complete

- [x] 8.1–8.7: `eggress-pproxy-compat` crate, CLI subcommands, flag translation, credential redaction, migration guide, integration tests

### Phase 13: Rust embed API stabilization — complete

- [x] 13.1–13.7: `eggress-embed` crate, config constructors, async/blocking start/handle API, metrics/reload, integration tests, documentation

### Phase 14: Python bindings — complete

- [x] 14.1–14.7: PyO3 native module, Python classes, exception hierarchy, GIL release, context manager, tests, documentation

### Phase 15: PyPI/wheel release pipeline — complete

- [x] 15.1–15.4: Wheel build infrastructure, testing, PyPI docs, supply chain checks

### Phase 16: Python pproxy library helpers — complete

- [x] 16.1–16.4: Translation helpers, convenience APIs, async lifecycle, compat/redaction/concurrency tests

### Phase 17: True pproxy parity release candidate audit — complete

- [x] 17.1–17.8: Final parity matrix audit, runtime/package release audit, differential/interop evidence audit, security/redaction audit, packaging audit, documentation consistency, release candidate document

### Phase 18: pproxy oracle and evidence harness — complete

- [x] Oracle process runner for real pproxy differential testing

### Phase 19: HTTP/SOCKS baseline closure — complete

- [x] Persistent HTTP forwarding, expanded differential tests for HTTP CONNECT, SOCKS4/4a, SOCKS5

### Phases 20–24: Standalone UDP, evidence cleanup, hardening — complete

- [x] Standalone UDP relay, manifest validation, evidence taxonomy, shadowsocks standardization

### Phases 25–28: Hardening and advanced transports — complete

- [x] Transparent proxy, Unix domain sockets, reverse proxy supervisor integration, H2/WS/Raw runtime and bounded compatibility listener roles, QUIC/H3 rejection, CLI native-equivalent closure

### Phase 29–32: Python API parity and hardening — complete

- [x] Python API parity inventory (114 entries), Python hardening (GIL release, tier normalization, evidence reclassification), Python packaging (py.typed, version metadata, capability introspection)

### Phase 36: Final parity release audit — complete

- [x] Frozen targets, manifest completeness audit, manifest corrections, docs consistency audit, final parity report (historical Phase 51 snapshot)

### Phase 37: Parity capability manifest and validator — complete

- [x] `docs/parity/pproxy_capability_manifest.toml` — per-capability inventory with status, evidence, and diagnostics (counts live in the manifest itself)
- [x] `docs/parity/README.md` — tiers, layers, evidence, validation rules
- [x] Parity report — generated from the manifest via `scripts/validate_pproxy_parity_manifest.py --write-report` (generated artifact, not a committed claim)
- [x] `scripts/validate_pproxy_parity_manifest.py` — manifest validator with strict mode

### Phase 38: pproxy CLI native-equivalent closure — complete

- [x] `--ssl` generates TLS TOML config (Phase 42: applies to all compatible listeners)
- [x] `-b` generates `[[rules]] reject` entries
- [x] `--rulefile` translates pproxy rulefiles to `[[rules]]` with diagnostics
- [x] `-a N` generates `[health] interval = "Ns"`
- [x] `--pac` generates `[admin.pac] enabled = true`
- [x] `--test` translates and runs `eggress upstream test`, then exits
- [x] Compatibility `--sys` applies the selected bound listener through the existing system-proxy backend and restores prior settings; native inspection remains read-only.
- [x] `--log`, `--get` emit structured diagnostics

### Phase 39: pproxy URI grammar and chain semantics — complete

- [x] `__` chain separator
- [x] Modifiers (`+ssl`, `+tls`, `+in`)
- [x] `backward://`, `bind://`, `listen://` schemes
- [x] Default port inference (`default_port_for_scheme()`)
- [x] `parse_endpoint` relaxed for bare hosts

### Phase 40: Python pproxy-shaped migration API — historical complete

This phase delivered the bundled helper API, not strict pproxy drop-in parity.
Current acceptance is governed by the practical parity roadmap and manifest.

- [x] `PPProxyService` class — `from_args`, `from_uri`, `from_toml`, `from_file`, `start`, context manager
- [x] `CompatibilityReport` dataclass — tier, ok, warnings, unsupported, diagnostics, features, toml, parsed_uris, raw_args
- [x] `FeatureInfo` dataclass — feature_id, tier, supported
- [x] `check_pproxy_args()` returns `CompatibilityReport`
- [x] Updated `start_pproxy` — multiple input modes (args, local/remote, config, config_path)
- [x] `PPProxyHandle` type alias for `EggressHandle`
- [x] `.pyi` type stubs for all public modules
- [x] Credential redaction in repr and TOML output
- [x] Comprehensive test suite (296 lines)

### Phase 41: Differential parity harness — complete

- [x] Reusable harness in `eggress-testkit::differential` (455 lines)
- [x] Primary differential suite — 27 scenarios against pproxy 2.7.9 (2938+ lines)
- [x] Extended differential suite — 11 scenarios using reusable harness (1254 lines)
- [x] Python differential tests — 3 structural tests (126 lines)
- [x] Two-gate strategy: `EGRESS_REQUIRE_EXTERNAL_INTEROP` and `EGRESS_RUN_PPROXY_DIFFERENTIAL`
- [x] Parity manifest updated with differential evidence entries

### Phase 42: pproxy parity corrective consistency pass — complete

- [x] `CompatibilityReport.tier` uses the five-tier manifest vocabulary
- [x] `PPProxyService.from_args` preserves the full pproxy argument vector through `translate_pproxy_args`
- [x] Manifest validator gains Rule 12 (stale "not recognized"/"unknown-flag" wording) and Rule 13 (`config = not_applicable` justification)
- [x] Manifest stale wording fixed for `cli.alive`, `cli.ssl_listener`, `cli.block`, `cli.rulefile`, `cli.reuse`, `cli.get`, `cli.pac`, `cli.test`, `cli.sys`
- [x] `--ssl` applies TLS to all compatible listeners (matches pproxy, which loads the cert chain into every ssl context); new unit test
- [x] Parity report is now generated from the manifest (`--write-report`) and CI verifies consistency (`--check-report`)
- [x] Stale tier/notes fields harmonized in `docs/parity/PPROXY_PRACTICAL_COMPATIBILITY_MATRIX.md`, `README.md`, `AGENTS.md`, `.skills/testing/skill.md`, `docs/parity/README.md`

## Remaining Work

Post-milestone work covers advanced transport hardening, Python async API
refinements, and release automation. These are ongoing improvements rather than
blocking milestones.

The API-boundary/interoperability implementation phases have landed and the
narrow post-implementation corrective closure is complete (native write
contract restored behind a private async submit path, connection exception
identity converged, preview hop count corrected, startup-forwarding and Rust
API evidence added). Details remain in
[`plans/archive/phase-records/API_BOUNDARY_CORRECTIVE_CLOSURE.md`](../plans/archive/phase-records/API_BOUNDARY_CORRECTIVE_CLOSURE.md)
under the parent
[`plans/archive/phase-records/API_BOUNDARY_AND_INTEROP_MAINTENANCE_ROADMAP.md`](../plans/archive/phase-records/API_BOUNDARY_AND_INTEROP_MAINTENANCE_ROADMAP.md).
Existing API surface and capability remain fixed constraints.
The final evidence-state polish pass (acceptance-checkbox reconciliation plus a deterministic native-write semantic proof) is complete in [`plans/archive/phase-records/API_BOUNDARY_EVIDENCE_STATE_POLISH.md`](../plans/archive/phase-records/API_BOUNDARY_EVIDENCE_STATE_POLISH.md); it did not reopen runtime/API scope.

### Completed maintenance — Eggfetch 0.2 HTTP CONNECT consolidation

The narrow dependency/conformance migration from
[`plans/archive/phase-records/EGGFETCH_0_2_HTTP_CONNECT_CONSOLIDATION.md`](../plans/archive/phase-records/EGGFETCH_0_2_HTTP_CONNECT_CONSOLIDATION.md)
has landed with response-parser Outcome B:

- Workspace MSRV is now 1.89 (`rust-toolchain.toml` pins 1.89.0) and
  direct Base64 usage is aligned to 0.23 (byte-identical auth behavior).
- `eggfetch-http-connect 0.2.0` (crates.io; no `eggfetch-core`, no
  git/path) owns outbound HTTP/1 CONNECT authority rendering
  (`ConnectTarget`) and request framing (`encode_connect_request()`);
  Eggress keeps its validation adapter, `validate_credentials()`,
  `HttpConnectLimits`, status-to-`HttpError` policy, and redaction, with
  no public-surface changes and no Eggfetch types leaked.
- Response parsing intentionally remains local: the public
  total-head limit accounting and shape-tolerant header counting cannot
  be reproduced exactly by the upstream 0.2.0 response limits.
- Full workspace suite, Clippy, `cargo fmt --check`, fuzz compile,
  exact-floor `cargo +1.89.0 check`, `cargo deny check`, and `cargo audit`
  pass; same-toolchain release binaries are within 0.1% of baseline and
  the CONNECT benchmark shows no material change.

Compatibility claims remain governed by the active [compatibility
matrix](parity/PPROXY_PRACTICAL_COMPATIBILITY_MATRIX.md) and [capability
manifest](parity/pproxy_capability_manifest.toml); this pass changed no
claims.

### Completed maintenance — Eggfetch 0.2 closure

Post-implementation review found three narrow residuals: the shared request
serializer had been given a new 64 KiB request-head cap that did not exist in
the pre-migration Eggress contract; the Rust-1.85-era
`RUSTSEC-2026-0009`/`time` exception was removable under MSRV 1.89; and
`plans/README.md` retained stale active-parent bookkeeping.

The bounded corrective has landed as **IMPLEMENTED** in
[`plans/archive/phase-records/EGGFETCH_0_2_CORRECTIVE_CLOSURE.md`](../plans/archive/phase-records/EGGFETCH_0_2_CORRECTIVE_CLOSURE.md).
It preserved the implemented Outcome B ownership split without reopening
protocol/API/capability scope. The Eggfetch runtime/dependency line is closed.

### Completed maintenance — Eggfetch 0.2 evidence/documentation cleanup

The final documentation-only consistency pass has landed as **IMPLEMENTED** in
[`plans/archive/phase-records/EGGFETCH_0_2_EVIDENCE_DOCUMENTATION_CLEANUP.md`](../plans/archive/phase-records/EGGFETCH_0_2_EVIDENCE_DOCUMENTATION_CLEANUP.md).

It reconciled the implemented corrective plan's acceptance checkboxes with real
repository/CI/command evidence and removed stale live `RUSTSEC-2025-0134`
cargo-audit ignores now that `rustls-pemfile` is absent from the lockfile. The
separate `RUSTSEC-2023-0071` RSA exception remains outside this cleanup.
Runtime, dependency, API, capability, parity, and compatibility behavior were
fixed constraints. The Eggfetch runtime/dependency line remains closed.

## Next Phase

The bounded distribution/release-maintenance campaign in
[`plans/archive/phase-records/DISTRIBUTION_AND_RELEASE_MAINTENANCE_ROADMAP.md`](../plans/archive/phase-records/DISTRIBUTION_AND_RELEASE_MAINTENANCE_ROADMAP.md)
is implemented and closed:

1. [`plans/archive/phase-records/PYPI_WHEEL_MATRIX_EXPANSION.md`](../plans/archive/phase-records/PYPI_WHEEL_MATRIX_EXPANSION.md) — **IMPLEMENTED**. Tier A ten-family `cp39-abi3` matrix plus sdist, matrix-driven validation, native ARM smokes, musl/ARMv7 execution smokes, ordinary CPython 3.9–3.15 qualification (3.15 RC-qualified). Tier B deferred per sequencing; physical SBC qualification documented as a pending one-time procedure.
2. [`plans/archive/phase-records/MANUAL_CRATES_IO_PUBLISHING_SIMPLIFICATION.md`](../plans/archive/phase-records/MANUAL_CRATES_IO_PUBLISHING_SIMPLIFICATION.md) — **IMPLEMENTED**. Graph-derived resumable local helper (`scripts/publish-crates.py`); crates.io publication stays local/manual. Native workspace publication is nightly-only on stable 1.89, hence Outcome B.

This campaign was release-engineering only. Existing Rust/Python/CLI/configuration/protocol behavior and pproxy compatibility claims remain fixed constraints. Free-threaded Python and automated crates.io publication were out of scope for that campaign; free-threaded Python now carries a separately registered workstream under an accepted boundary decision (below).

### Python free-threading workstream (authorized 2026-12-03)

A post-release audit of the Python bindings measured three facts: PyO3 already
attests thread-safety (`Py_MOD_GIL_NOT_USED`) on every `import eggress`; the
published `cp39-abi3` wheel cannot be installed on a free-threaded interpreter;
and two concurrency defects reproduce against the current build (`RuntimeError:
Already borrowed` from overlapping lifecycle calls, and a `close()`/`read()`
lock inversion that freezes the interpreter in the GIL build). `ADR-0007` was
**accepted** on 2026-12-03, which amends the delivery non-goal and authorizes the
two milestones. `Delivery M005` is **closed** ([status record](../plans/closure/delivery/005-status.md));
`Delivery M006` is **closed** ([status record](../plans/closure/delivery/006-status.md)):
the free-threaded wheel family, the exact-artifact validator, and the GIL-disabled
hosted lane are done, and the release-path jobs executed green in the
`v1.0.13` release run on 2026-12-08. Neither milestone authorizes a version bump, tag, or publication. A separate maintainer decision bumped the workspace to `1.0.13`, which was published on 2026-12-08:

- [`ADR-0007`](../plans/adrs/ADR-0007-python-free-threaded-support-boundary.md) —
  accepted: amends the delivery non-goal and fixes the artifact boundary.
- [`Delivery M005`](../plans/implementation/delivery/005-python-binding-concurrency-correctness.md) —
  closed: concurrency correctness; lifecycle calls are idempotent and `close()`
  interrupts a pending read.
- [`Delivery M006`](../plans/implementation/delivery/006-free-threaded-wheel-distribution.md) —
  closed: free-threaded `cp314-cp314t` wheel for `linux-x86_64-gnu`,
  exact artifact validation, GIL-disabled CI lane; the release-path execution of
  those publish jobs discharged the named condition on 2026-12-08.

Compatibility claims remain governed by the active [compatibility matrix](parity/PPROXY_PRACTICAL_COMPATIBILITY_MATRIX.md)
and [capability manifest](parity/pproxy_capability_manifest.toml).
