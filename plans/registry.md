# Eggress Active Planning Registry

This file is the compact control surface for active interim planning. Detailed requirements and completed history remain in source roadmaps, implementation plans, `plans/closure/`, `plans/archive/phase-records/`, and Git history.

Canonical direction remains in:

- `plans/000-long-term-specification.md`
- `plans/001-terminology-and-domain-model.md`
- `plans/002-long-term-roadmap.md`
- `plans/003-planning-process.md`

Complementary authority: `docs/ROADMAP.md` (canonical roadmap), `docs/parity/pproxy_capability_manifest.toml` + `docs/parity/PPROXY_PRACTICAL_COMPATIBILITY_MATRIX.md` (compat contract), `docs/CI_STATUS.md` (verification policy), `docs/TESTING.md` (suite inventory).

## Status vocabulary

- **proposed** — roadmap or plan exists but is not approved for execution.
- **ready** — dependencies and interfaces are satisfied; plan may be handed off.
- **active** — implementation or closure work is in progress.
- **blocked** — a named dependency or evidence requirement prevents progress.
- **closing** — implementation landed and closure evidence is being gathered.
- **closed** — closure record accepted.
- **conditionally closed** — substantial work landed, but a named correctness or operational evidence condition remains.
- **superseded** — replaced by another document.
- **archived** — no longer active and retained for traceability.

## Active subsystem roadmaps

| Subsystem | Status | Roadmap | Current milestone | Dependencies or blockers |
|---|---|---|---|---|
| Proxy core and relay | conditionally closed | `plans/subsystems/proxy-core-relay-roadmap.md` | M001–M002 closed; M003 source implementation landed | Post-publication downstream handoff remains; workspace verification passes. See `plans/closure/proxy-core-relay/003-status.md`. |
| Server, runtime lifecycle, and configuration | closed | `plans/subsystems/server-runtime-config-roadmap.md` | All milestones closed | None. |
| Routing, health, metrics, and admin | closed | `plans/subsystems/routing-health-observability-roadmap.md` | All milestones closed; M003 CIDR/admin exposure qualified | None. |
| Edge protocols | closed | `plans/subsystems/protocols-edge-roadmap.md` | All milestones closed; M003 SOCKS4/UDP/auth-transport qualified | None. |
| Transports | active | `plans/subsystems/transports-roadmap.md` | M003 downstream-safe WebSocket API | M004/M005 closed 2026-11-16; M003 remains ready (additive, no hard blocker). |
| Outbound chains and connectors | closed | `plans/subsystems/outbound-chains-roadmap.md` | All milestones closed; pooled-transport/H2/ALPN correctives qualified | None. |
| Parity contract and compatibility translation | closed | `plans/subsystems/parity-compat-roadmap.md` | M003, M004 and M006 closed; M005 recorded as a boundary | M004 closed (`plans/closure/parity-compat/004-status.md`): parity-default `full` feature graph under ADR-0004, macOS `pf` implemented as `platform_limited` under ADR-0005, the exotic legacy ciphers implemented, pproxy SOCKS5 UDP reply framing matched, and SSR-over-UDP/external plugins withdrawn as a false gap with pinned-source evidence. Manifest has zero `gap` and zero `intentional_non_parity` entries. M005 records `httpadmin://` as a post-2.7.9 boundary. A post-M004 audit found the ADR-0005 `pf` premise (82-byte packing / malformed ioctl) arithmetically false and one Pproxy UDP receive-path defect; M006 corrected both, plus four contract/coverage surfaces, without changing any tier (`plans/closure/parity-compat/006-status.md`). No release authorized; published `v1.0.12` does not contain the new defaults. |
| Delivery (CLI, embed, Python, release) | closed | `plans/subsystems/delivery-roadmap.md` | M001–M005 closed; M006 closed 2026-12-08 | M003 closed 2026-09-29 (`plans/closure/delivery/003-status.md`); M004 closed 2026-11-16 (`plans/closure/delivery/004-status.md`) with seven `zip` advisories tracked in `deny.toml` (owner/review date recorded); `v1.0.12` published 2026-10-08; `v1.0.13` published 2026-12-08 (PyPI, crates.io, GitHub Release with the five CLI archives). M006 closed (`plans/closure/delivery/006-status.md`): the free-threaded family was built, validated, and green in a GIL-disabled hosted lane, and the release-only `build-free-threaded-wheel`, `free-threaded-smoke`, and `publish-pypi` jobs executed green in the `v1.0.13` release run. `v1.0.14` published 2026-12-31 (PyPI `eggress` 1.0.14, crates.io all 28 crates, GitHub Release with the five CLI archives and installers). |
| Security hardening (cross-cutting corrective) | closed (2026-11-16) | `plans/subsystems/security-hardening-roadmap.md` | S1–S6 implemented and verified | Seven `zip 6.0.0` advisories plus the unmaintained `chrono` transitive (`russh-util`) remain as narrow, commented `deny.toml` exceptions with owner and review date; no release authorized. |
| Repository quality (cross-cutting polish) | conditionally closed | `plans/subsystems/repository-quality-roadmap.md` | RQ-M002 closed; RQ-M001 conditionally closed | Both milestones are independent of each other and of the 1.0.13 publication gate. Raised by the 2026-12-07 quality audit at `8c095db`. RQ-M002 is closed. RQ-M001 keeps acceptance criterion 5 partial (four basic-auth decoders stay separate because physical convergence needs a public API addition the milestone forbids) and WP-J (`FromStr::Err` for `ProtocolSpec`) deferred by decision on 2026-12-07. |

## Implementation plans and dependency state

| Subsystem | Milestone | Status | Implementation plan | Dependency / consumer |
|---|---|---|---|---|
| Proxy core and relay | M003 optional connection-wide no-progress timeout | conditionally closed | `plans/implementation/proxy-core-relay/003-optional-relay-idle-timeout.md` | Closure: `plans/closure/proxy-core-relay/003-status.md`; post-publication issue handoff remains. |
| Transports | M003 downstream-safe bounded WebSocket composition API | ready | `plans/implementation/transports/003-downstream-safe-bounded-websocket-composition-api.md` | Published v1.0.11 baseline; requested by Eggtunnel M019 to remove direct Tungstenite ownership. |
| Transports | M004 TLS trust/default advisory remediation | closed | `plans/implementation/transports/004-tls-trust-and-dependency-advisory-remediation.md` | `plans/closure/transports/004-status.md` |
| Transports | M005 `russh` 0.65 advisory migration | closed | `plans/implementation/transports/005-russh-065-advisory-migration.md` | `plans/closure/transports/005-status.md` |
| Protocols Edge | M003 SOCKS4 credential enforcement and UDP private-egress policy | closed | `plans/implementation/protocols-edge/003-socks4-auth-and-udp-private-egress.md` | `plans/closure/protocols-edge/003-status.md` |
| Routing, health, metrics, admin | M003 CIDR canonicalization and admin exposure | closed | `plans/implementation/routing-health-observability/003-cidr-canonicalization-and-admin-exposure.md` | `plans/closure/routing-health-observability/003-status.md` |
| Delivery | M004 updater trust, advisory gate, and credential-output hardening | closed | `plans/implementation/delivery/004-updater-trust-and-advisory-gate.md` | `plans/closure/delivery/004-status.md` (tracked `zip` exception) |
| Parity Compat | M003 auth reuse semantics and compatibility redaction | closed | `plans/implementation/parity-compat/003-auth-reuse-and-compat-redaction.md` | `plans/closure/parity-compat/003-status.md` |
| Parity Compat | M004 parity-default shipping and remaining capability gaps | closed | `plans/implementation/parity-compat/004-default-parity-shipping-and-remaining-gaps.md` | `plans/closure/parity-compat/004-status.md`; ADR-0004 and ADR-0005 |
| Parity Compat | M005 post-2.7.9 `httpadmin://` boundary | boundary recorded (not implemented) | `plans/implementation/parity-compat/005-httpadmin-boundary.md` | Not in the pinned 2.7.9 contract; promotion needs the five decisions in the record |
| Parity Compat | M006 post-M004 parity audit corrective | closed | `plans/implementation/parity-compat/006-post-m004-parity-audit-corrective.md` | `plans/closure/parity-compat/006-status.md`; ADR-0006 supersedes ADR-0005's premise only |
| Delivery | M005 Python binding concurrency correctness | closed | `plans/implementation/delivery/005-python-binding-concurrency-correctness.md` | `plans/closure/delivery/005-status.md` — six of nine probes failed on the baseline, all pass after; workspace 3151 passed / 0 failed. |
| Delivery | M006 free-threaded wheel distribution and verification | closed | `plans/implementation/delivery/006-free-threaded-wheel-distribution.md` | `plans/closure/delivery/006-status.md` — free-threaded `cp314-cp314t` wheel (linux-x86_64-gnu) built, enumerated by the exact validator, and green in the GIL-disabled hosted lane; the named release-path condition was discharged by the `v1.0.13` release run on 2026-12-08 (`build-free-threaded-wheel`, `collect-artifacts`, `free-threaded-smoke`, and `publish-pypi` all green). |
| Repository quality | RQ-M001 Rust code consolidation, idiom, and comment hygiene | conditionally closed | `plans/implementation/repository-quality/001-rust-code-consolidation-and-comment-hygiene.md` | `plans/closure/repository-quality/001-status.md` — nine of ten work packages landed: the UDP standalone scaffold is shared (1,356 production lines → 322 across the two wire adapters plus one 844-line driver), one SOCKS address codec, one bounded basic-auth predicate maintained behaviourally across four crates, no phase/milestone/work-package vocabulary left in `crates/`, the four facade inline test modules moved to sibling files, six duplications resolved, and an explicit six-lint workspace policy with its fixes landed. WP-J (`FromStr::Err` for `ProtocolSpec`) is deferred by decision on 2026-12-07 rather than scheduled. |
| Repository quality | RQ-M002 documentation, skill, and agent-artifact truth | closed | `plans/implementation/repository-quality/002-documentation-skill-and-agent-artifact-truth.md` | `plans/closure/repository-quality/002-status.md` — all seven work packages landed: one architecture tree, a link guard (`scripts/check_doc_links.py`, 227 files clean), a documentation index that classifies every top-level document, frontmatter on all twelve skills with a validator, `AGENTS.md` rewritten to a third of its previous line length with every invariant preserved, and the twelve skill files renamed to `SKILL.md` with every live reference repointed. |

The six security-corrective plans above closed on 2026-11-16 after the
coordinator broad gate. Delivery M003 landed and closed 2026-09-29
(`plans/closure/delivery/003-status.md`).

## Authorized work in flight

Python free-threading workstream (registered 2026-12-03; ADR-0007 **accepted** 2026-12-03; M005 closed 2026-12-03 and M006 closed 2026-12-08):

| Document | Status | Purpose | Dependency |
|---|---|---|---|
| `plans/adrs/ADR-0007-python-free-threaded-support-boundary.md` | accepted | Amends the delivery non-goal; fixes the free-threaded artifact boundary and keeps the `gil_used = false` attestation | — |
| `plans/implementation/delivery/005-python-binding-concurrency-correctness.md` | closed | Fix the measured lifecycle borrow errors and the `close()`/`read()` lock inversion | ADR-0007; `plans/closure/delivery/005-status.md` |
| `plans/implementation/delivery/006-free-threaded-wheel-distribution.md` | closed | Free-threaded wheel family, exact artifact validation, GIL-disabled CI lane | `plans/closure/delivery/006-status.md`; the publish jobs executed green in the `v1.0.13` release run on 2026-12-08 |

Proxy core and relay M003 source implementation is complete and conditionally closed pending the named verification and post-publication handoff in its closure record.

## Current execution order and dependency gates

**1.0.10 gate (closed — published 2026-09-24):** the 1.0.10 runtime/TLS implementation, package dry-run, and CI were qualified (physical H2 isolation proven by handshake counts with shared-registry control at `c5826b3`; Rust CI `36032622797` success). `v1.0.10` is tagged and published (PyPI, crates.io, GitHub Release with five CLI archives). Archive phase-records retain their original "prepared, unpublished" wording as provenance.

**Compat-contract gate:** claims remain governed by the manifest plus matrix. Changing a claim requires a manifest update and the oracle/differential/interop suite. Generated reports follow the manifest.

**WebSocket downstream-boundary gate:** Transports M003 is ready and additive. It must preserve existing WebSocket methods/defaults while adding an Eggress-owned finite message/frame configuration seam. Source closure does not authorize or imply a version tag; downstream Eggtunnel adoption remains operationally blocked until the API is published through the normal release process.

**Verification gate:** `docs/CI_STATUS.md` owns verification policy; `docs/TESTING.md` owns the suite inventory. Ordinary changes use the narrowest test first, then the broad gate before merging substantial Rust changes.

**Security corrective gate (closed 2026-11-16):** the 2026-11-16 audit corrective program at `plans/subsystems/security-hardening-roadmap.md` is implemented and verified. S1 removed the distrusted-root/webpki exposure and the default-graph TLS/QUIC/tokio advisories; S2 moved optional SSH to `russh 0.65.2`; S3 restored pproxy SOCKS4 full-credential semantics and enforced UDP private-egress policy after DNS; S4 canonicalized CIDR matching and added admin Host/Origin validation; S5 hardened the updater and added the advisory gate; S6 corrected the compatibility auth-reuse contract and redacted compat diagnostics. The remaining audit items are the seven `zip 6.0.0` advisories in the updater graph (owner: Delivery M004) and the unmaintained `chrono` transitive through `russh-util` on the optional `ssh` path (owner: Transports M005), both tracked as narrow, commented `deny.toml` exceptions with review by 2027-05-01. No tag or publication is authorized by these plans.

**Relay M003 gate:** ADR-0003 is accepted and source implementation is conditionally closed. Workspace-wide tests, Clippy, and formatting pass on the reconciled tree. After a compatible API release is authorized and published, open linked adoption issues for Eggchaos configuration and Eggtunnel exact-pin/adoption; do not create those issues before publication.

**Eggup updater-convergence gate (closed 2026-09-28; consumer landed 2026-09-29):** Delivery M003 is registered at `plans/implementation/delivery/003-eggup-archive-pair-self-update-adoption.md` and closed in `plans/closure/delivery/003-status.md`. Eggup Archive M001d is runtime-qualified (`eggstack/eggup@18d83de`, hosted run `36335233644`), and the required post-M001d APIs shipped as compatible registry packages: `eggup-core 0.1.2` + `eggup-archive 0.1.2` (Eggup M009 closure, `eggstack/eggup@v0.1.2`). The final Cargo dependency cutover landed against the registry versions with hosted Linux/macOS/Windows updater evidence. Eggress release/checksum/version/CLI policy remains local.

## Blocked work

- **`zip 6.0.0` / `eggup-archive` (tracked residual)** — RUSTSEC-2026-0429/-0367/-0368/-0369 and, published 2026-11-17, -0545/-0547/-0548 remain in the updater dependency graph. `eggup-archive 0.1.2` and `0.2.0` pin `zip = "6.0.0"`; an upstream Eggup release with `zip >= 9.0.0` is required. The vulnerable `extract`/`ZipStreamReader` APIs are not used by Eggup's bounded extractor and `aes-crypto` is disabled, so the advisory gate carries a narrow, commented exception with owner (Delivery M004) and review date (2027-05-01); delete it when the upstream dependency lands.
- **`chrono` unmaintained / `russh-util` (tracked residual)** — RUSTSEC-2026-0543 is unmaintained (not a vulnerability) and is pulled unconditionally by `russh-util 0.52.0` through `russh 0.65.2`, the latest published and fixed SSH line. Reachable only through the optional `ssh` feature; no safe upgrade exists. Narrow, commented exception with owner (Transports M005) and review by 2027-05-01. `cargo deny --workspace check` passes on 2026-11-17 with exactly these exceptions.

No other implementation blocker. Relay M003 source work is conditionally closed pending post-publication issue handoff (see `plans/closure/proxy-core-relay/003-status.md`).

## Closure work and current control points

| Subsystem | Status | Controlling evidence |
|---|---|---|
| Proxy core and relay M003 | conditionally closed | `plans/closure/proxy-core-relay/003-status.md`; post-publication downstream handoff remains |
| 1.0.10 H2/pool/ALPN qualification | closed, published as `v1.0.10` (2026-09-24) | `plans/archive/phase-records/H2_PHYSICAL_SESSION_EVIDENCE_CORRECTIVE.md`, `ONE_ZERO_TEN_CLOSURE_EVIDENCE_PASS.md`, `H2_TLS_OVERRIDE_ALPN_PRESERVATION_AND_1_0_10_QUALIFICATION_CORRECTIVE.md`, `POOLED_TRANSPORT_POLICY_IDENTITY_AND_1_0_10_ROLLFORWARD.md`; implementation `c5826b3`; Rust CI `36032622797` |
| Distribution/release maintenance | closed | `plans/archive/phase-records/DISTRIBUTION_AND_RELEASE_MAINTENANCE_ROADMAP.md`, `PYPI_WHEEL_MATRIX_EXPANSION.md`, `MANUAL_CRATES_IO_PUBLISHING_SIMPLIFICATION.md` |
| Eggfetch 0.2 consolidation | closed | `plans/archive/phase-records/EGGFETCH_0_2_HTTP_CONNECT_CONSOLIDATION.md`, `EGGFETCH_0_2_CORRECTIVE_CLOSURE.md`, `EGGFETCH_0_2_EVIDENCE_DOCUMENTATION_CLEANUP.md` |
| Security corrective program (2026-11-16 audit) | closed 2026-11-16 | `plans/subsystems/security-hardening-roadmap.md`; closure records `transports/004`, `transports/005`, `protocols-edge/003`, `routing-health-observability/003`, `delivery/004`, `parity-compat/003`; tracked `zip` exception |
| Pre-transition flat index | archived | `plans/archive/phase-records-README-legacy.md` (the former `plans/README.md`) |
