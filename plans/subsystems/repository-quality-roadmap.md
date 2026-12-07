# Repository Quality Subsystem Roadmap

Status: conditionally closed — RQ-M001 and RQ-M002 are both conditionally closed
(`plans/closure/repository-quality/001-status.md`, `002-status.md`), each with one remainder
gated on an external decision.

This roadmap is the source for the repository-quality implementation plans. It exists
because the 2026-12-07 quality audit found cross-cutting legibility debt that no single
existing subsystem owns: duplicated production code, planning artifacts embedded in Rust
comments, documentation that describes superseded trees, and skills that no loader can
discover.

## 1. Purpose and ownership boundary

Repository quality owns the *legibility and truthfulness* of the repository as an artifact:

- Rust source shape where it is duplicated, over-verbose, non-idiomatic, or mis-commented;
- documentation that no longer matches code;
- skills and agent-facing instructions that are wrong, undiscoverable, or context-heavy.

It does **not** own behaviour, protocol claims, compatibility tiers, or release state.
A change that alters observable behaviour belongs to the subsystem that owns that behaviour.
A change that alters a parity claim additionally requires the manifest plus
oracle/differential/interop evidence and is out of scope here.

## 2. References

- `plans/000-long-term-specification.md` — constraints on invariants and error handling
- `plans/001-terminology-and-domain-model.md` — naming vocabulary
- `plans/003-planning-process.md` §2.3, §2.4, §7 (corrective passes), §11 (anti-patterns)
- `plans/adrs/ADR-0001-planning-conventions.md`
- `docs/RUST_API.md` — public-surface classification; published items must not be hidden,
  moved, renamed, or re-signatured
- `docs/CI_STATUS.md` — verification policy
- `architecture/overview.md` — the maintained architecture index

## 3. Invariants and non-goals

Invariants:

- `cargo test --workspace --locked` stays green at every work package boundary.
- `cargo clippy --workspace --all-targets -- -D warnings` stays green.
- No public API break: no item hidden, moved, renamed, or re-signatured. Any change to a
  published signature is gated on an explicit release decision (see RQ-M001 C9).
- Protocol wire behaviour, compatibility tiers, and redaction rules are unchanged.
- `unsafe_code = "deny"` holds; the four narrow `#[allow(unsafe_code)]` sites in
  `eggress-server/src/listener/transparent.rs` remain as ADR-0005/ADR-0006 describe them.

Non-goals:

- No new dependencies, no edition or MSRV change.
- No merging of the protocol or transport crates; the crate split is deliberate.
- No behaviour change under the banner of cleanup.
- No cosmetic churn in `plans/000`–`003` or `plans/archive/`; historical wording is
  provenance and is never rewritten.

## 4. Current-state summary (measured 2026-12-07, baseline `8c095db`)

| Signal | Measurement |
|---|---|
| Workspace size | 28 crates, 347 `.rs` files, 170,518 lines |
| `src/` production vs inline test | 77,802 production / 43,821 inline test (36% of `src/`) |
| Worst test-to-production ratio | `eggress-config/src/lib.rs` 2,529 test / 76 production; `eggress-routing/src/lib.rs` 1,904 / 26; `eggress-admin/src/lib.rs` 747 / 26 |
| Largest genuine production duplication | `eggress-udp` standalone assemblers: ~400 of ~680 production lines identical |
| Planning-artifact comments in `crates/` | 51 references (`Phase N`, `M00x`, `Outcome B`, `NOTE (O-02)`, ADR ids) plus 117 `=====` section banners (80 in `tests/`, 37 in `src/`) |
| Pedantic clippy diagnostics | 3,602, unenforced (only `clippy::all = warn` is configured) |
| Broken relative doc links | 25 (15 inside `plans/archive/`, provenance; 10 in `docs/release/MIGRATION_FROM_PPROXY_FINAL.md`) |
| Superseded architecture prose | 3,300 lines across `docs/ARCHITECTURE.md` and `docs/architecture/` |
| Skills a description-based loader can route | none of 12 (no YAML frontmatter; lowercase `skill.md`) |

The dominant finding is not complexity — production code is generally well factored. It is
that the repository has accumulated process residue: test bulk in facade files, phase
vocabulary in comments, three generations of architecture prose, and skills that were
written as prose documents rather than as loadable manifests.

## 5. Dependency graph

Both milestones are independent and may run in either order. Within RQ-M001 the order is:
WP-A (pin the characterization control) → WP-B and WP-C (test relocation and the largest
duplication) → WP-D through WP-I → WP-J (gated API change). RQ-M002 has no dependency on
RQ-M001.

Neither milestone blocks a release. Both are safe to schedule after the 1.0.13 publication,
which is separately gated on the unexecuted publish-workflow dry run recorded in
`plans/closure/delivery/006-status.md`.

## 6. Ordered milestones

| Milestone | Title | Plan | Class |
|---|---|---|---|
| RQ-M001 | Rust code consolidation, idiom, and comment hygiene | `plans/implementation/repository-quality/001-rust-code-consolidation-and-comment-hygiene.md` | polish |
| RQ-M002 | Documentation, skill, and agent-artifact truth | `plans/implementation/repository-quality/002-documentation-skill-and-agent-artifact-truth.md` | infrastructure |

## 7. User-visible exit conditions

- A reader can open any `src/` file and see production code before test code, and a facade
  `lib.rs` no longer contains a multi-thousand-line test module.
- No Rust comment in `crates/` references a milestone, phase, work package, or delivery id.
- Every relative link in maintained documentation resolves.
- Exactly one architecture tree is authoritative, the other two are gone rather than
  banner-marked.
- Each skill is discoverable and loadable by a standard Agent Skills loader.

Landed state: the first four hold today, measured by `scripts/check_doc_links.py` over 226
tracked Markdown files and a `grep` over `crates/` for the planning vocabulary. The fifth
holds for frontmatter and description, which `scripts/check_skill_frontmatter.py` validates
for all twelve skills; the filename is still `skill.md`, which is RQ-M002's gated WP-G.

## 8. Cross-cutting concerns

- **Security:** RQ-M001 C4 unifies two independently hardened basic-auth decoders onto the
  stricter one; C6 consolidates a duplicated dangerous `ServerCertVerifier`. Neither may
  weaken a check.
- **Compatibility:** RQ-M001 C2 touches parity-sensitive Shadowsocks/UDP paths. Behaviour-
  preserving extraction only, with the existing tests as the control.
- **Migration:** none. No config, wire, or data format changes.
- **Observability:** unchanged; metrics names and admin payloads are out of scope.

## 9. Known risks and deferred work

- **Risk — refactor masquerading as cleanup.** The UDP and ATYP consolidations sit on
  parity-critical code. Mitigation: characterization tests pinned before extraction, and a
  rule that any behavioural difference aborts the work package rather than being absorbed.
- **Risk — comment sweeps delete load-bearing knowledge.** Protocol-quirk comments
  document pproxy 2.7.9 and RFC behaviour. Mitigation: C5 enumerates a keep-list and the
  plan forbids removing entries from it without a replacement.
- **Risk — skill rename breaks references.** 12 skills cross-reference each other and
  `AGENTS.md`. Mitigation: frontmatter is added first (additive and non-breaking); the
  filename question is a separate, gated decision.
- **Deferred — needs an external decision:** RQ-M001 WP-J (`FromStr::Err` for
  `ProtocolSpec`) changes a published signature, and RQ-M002 WP-G renames twelve skill files.
  Neither is a cleanup milestone's call.
- **Deferred:** enabling the full `clippy::pedantic` set. 3,602 diagnostics at baseline;
  the plan adopts a curated subset instead.
- **Deferred:** `abi3t`, free-threaded families beyond `linux-x86_64-gnu`, and the 1.0.13
  publication path — all owned by Delivery, not this subsystem.
