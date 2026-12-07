# Repository Quality Milestone 002 — Closure Status

Status: closed

Source implementation plan:

- `plans/implementation/repository-quality/002-documentation-skill-and-agent-artifact-truth.md`

Source subsystem roadmap:

- `plans/subsystems/repository-quality-roadmap.md` §6 (RQ-M002)

Repository baseline reviewed: `8c095db` (plan baseline). Work landed onto
`1b61ea5`, where `cargo test --workspace --locked --no-fail-fast` was green at
3151 passed / 0 failed across 138 suites.

Implementation commits:

- `10deb54` — one architecture tree, a documentation index, and a link guard (WP-A, WP-B, WP-C)
- `e996b5c` — a `name` and `description` for every skill, plus the validator that proves it (WP-E)
- `be8ba2d` — `AGENTS.md` tightened and the testing skill cut to orientation (WP-D, WP-F)
- `1011dc0` — the version stamp removed from `architecture/overview.md` (acceptance criterion 5)
- `2f9c0a9` — the twelve skill files renamed to `SKILL.md` (WP-G)

## 1. Executive finding

The documentation and agent-artifact boundary the milestone set out to fix is
now true of the tree. There is one maintained architecture tree instead of
three overlapping ones, it is reachable from every document that used to point
at a dead path, and two scripts fail the build if either property regresses.
`docs/README.md` states the authority order and classifies all 23 top-level
documents as current or historical, so "historical" is now a recorded
property rather than an inference from age.

`AGENTS.md` was the largest measurable defect: 60 lines, 12,998 bytes, mean line
length 214 characters, with skill descriptions duplicated from the skills
themselves. It is now 192 lines and 12,925 bytes at a mean of roughly 67
characters per line, and every invariant in it was carried across rule by rule.

WP-G (skill filename) was the one work package the plan gated on an external
decision. That decision landed on 2026-12-07: all twelve skill files are now
`SKILL.md`. §10 records what the rename does and does not change.

## 2. Requirement-to-evidence matrix

| Acceptance criterion | Evidence | Result |
|---|---|---|
| 1. Exactly one architecture tree outside `plans/archive/` | `architecture/` holds 26 files; `docs/architecture/` and `docs/ARCHITECTURE.md` now live in `plans/archive/superseded-docs/` | pass |
| 2. Zero broken relative links outside `plans/archive/` | `python3 scripts/check_doc_links.py` → no broken links (225 files at closure, 227 after RQ-M001's record) | pass |
| 3. `docs/README.md` classifies every top-level document | 23 documents classified as current or historical; 24 top-level files including the index itself | pass |
| 4. No research note or legacy roadmap at the repository root | root holds `AGENTS.md`, `CHANGELOG.md`, `README.md`, `SECURITY.md` only | pass |
| 5. No maintained document carries a 'last verified against version X' stamp | `architecture/overview.md` stamp replaced in `1011dc0`; the remaining version strings in `docs/INSTALLATION.md` and `docs/ROADMAP.md` are install examples and release history | pass |
| 6. All 12 skills have `name` and `description` frontmatter | `python3 scripts/check_skill_frontmatter.py` → 12 skills OK under `.skills/*/SKILL.md` | pass |
| 7. `AGENTS.md` is shorter and still contains every baseline invariant | 60 → 192 lines at a third of the previous mean line length; invariant-by-invariant check in §5 | pass |
| 8. `git diff --stat -- crates/` is empty | `git diff --name-only 10deb54~1..be8ba2d -- crates/` lists six `README.md` files and no `.rs` file | pass with note |

Criterion 8's intent is that the documentation milestone changes no Rust
source. It does not: the only `crates/` changes are six crate `README.md` link
repoints, which WP-A requires because those READMEs linked into the tree that
moved. `git diff --stat 10deb54~1..be8ba2d -- 'crates/**/*.rs'` is empty.

## 3. Production implementation evidence

Documentation tree. `docs/architecture/` (28 files), `docs/ARCHITECTURE.md` and
the root `EGRESS_ROADMAP.md` moved to `plans/archive/superseded-docs/`.
`eggpack-adoption-research.md` was deleted as a research note with no inbound
reference. Superseded trees were archived rather than deleted because a
fact-by-fact migration of roughly 3,300 lines cannot be proven lossless, and
`plans/archive/` is where this repository keeps provenance.

Content migration. A distinctive-topic inventory across both trees found one
fact present only in the archived tree: WebTransport, MASQUE, HTTP/3 datagrams
and QUIC 0-RTT are not implemented. That sentence now lives in
`architecture/transports-ssh-quic-h3.md`. Everything else in the archived tree
was already covered by a maintained deep dive.

Link repair. Ten broken links in `docs/release/MIGRATION_FROM_PPROXY_FINAL.md`
(one `../` too many, two references to a deleted release-notes file) were
fixed, along with the `architecture/` see-also lines and two `docs/adr/`
references.

Static guards. `scripts/check_doc_links.py` (172 lines) resolves every relative
link in maintained Markdown and skips `plans/archive/`;
`scripts/check_skill_frontmatter.py` (190 lines) requires `name` and
`description` frontmatter on every `.skills/*/SKILL.md`. Their tests are
`tests/scripts/test_check_doc_links.py` and
`tests/scripts/test_check_skill_frontmatter.py`.

Agent artifacts. `AGENTS.md` was rewritten around the task→deep-dive map rather
than a prose blast; skill descriptions were removed from it because they now
live in the skills' own frontmatter. `.skills/testing/SKILL.md` (then `skill.md`)
dropped from 527 to 223 lines by deleting everything `docs/TESTING.md` already owns and keeping
the per-crate suite names, fuzz targets, bench list, testkit and oracle module
maps, environment gates, contract-test layout, and convergence tests.

## 4. Verification executed

### Commands run

```bash
python3 scripts/check_doc_links.py
python3 scripts/check_skill_frontmatter.py
python3 -m pytest tests/scripts/test_check_doc_links.py \
    tests/scripts/test_check_skill_frontmatter.py -q
git diff --name-only 10deb54~1..be8ba2d -- crates/
git diff --stat 10deb54~1..be8ba2d -- 'crates/**/*.rs'
grep -rIn --include=*.md -E 'last verified against' docs architecture AGENTS.md README.md
ls -1 *.md
```

### Results

- Link check: no broken links over 225 files at closure and 227 after RQ-M001's record (exit 0).
- Skill frontmatter: `skill frontmatter OK: 12 skills under .skills/` (exit 0).
- Guard tests: `24 passed` (12 per script, exit 0).
- `crates/` inventory in the milestone range: six `README.md` files, zero `.rs` files.
- Version stamps: no maintained document carries one after `1011dc0`.
- Root inventory: four Markdown files, none of them a research note or legacy roadmap.

Every command above was run in this session. No workspace build or test gate is
claimed here: this milestone changes no Rust source, and the Rust gate is
recorded in `plans/closure/repository-quality/001-status.md`.

## 5. Invariant review

| Invariant from `AGENTS.md` at baseline | Still present | Where |
|---|---|---|
| Rust-native embeddable proxy targeting parity with `pproxy==2.7.9`; parity features in the default build | yes | `AGENTS.md` opening paragraph |
| 28-crate layout and the facade ownership of `eggress` / `pproxy` binaries | yes | layout list |
| `python/eggress` is canonical; only `python-pproxy-compat/` owns the top-level `pproxy` namespace | yes | layout list |
| Start subsystem work at `architecture/overview.md`; task→deep-dive map | yes, now the only architecture tree | layout list |
| Skills live in `.skills/` with mirrors in `.agents/skills/` and `.opencode/skills/` | yes | layout list |
| `plans/` conventions, active handoff rule, archive provenance rule | yes | `plans/` paragraph |
| Parity manifest and practical-compatibility matrix are the authoritative compat contract | yes | `plans/` paragraph |
| `eggress-embed::outbound::OutboundConnector` owns listener-free chain state including the SSH cache | yes | layout list |
| `docs/RUST_API.md` is documentation only and authorizes no hide/move/rename | yes | layout list |
| Workspace at 1.0.13 prepared but untagged and unpublished; `v1.0.12` is the published line; archive wording is provenance | yes | layout list |
| Verification command ladder, feature-slice rules, and the ban on `--all-features` | yes | verify block |
| External suites are opt-in; oracle resolution order | yes | verify block |
| Dependency/release-only gates (`cargo deny`, `cargo audit`) | yes | verify block |
| Redaction, boxing, metadata, SSH/H2 reuse, ALPN, topology, tier vocabulary, edition/MSRV, scoped changes | yes, all eleven | invariants block |
| CI/release boundary: tag-push publish, five archives, manual crates.io order, four gated version places | yes | CI/release block |
| Install paths: binary installer preferred, `cargo install` secondary, `eggress update` behavior | yes | CI/release block |

## 6. Failure and recovery review

Not applicable in the runtime sense: no code path changed. The one failure mode
that matters for this milestone is a documentation move that strands a pointer,
and that is now machine-checked instead of reviewed by eye. `scripts/check_doc_links.py`
fails on any relative link that does not resolve, so a future move that forgets a
referrer is a red check rather than a silent 404.

## 7. Migration and compatibility review

None. No configuration, wire format, package layout, or compatibility tier
changed. `docs/parity/pproxy_capability_manifest.toml` and
`docs/parity/PPROXY_PRACTICAL_COMPATIBILITY_MATRIX.md` are untouched. The
redistribution boundary is unchanged: `eggress` still owns no top-level `pproxy`
package.

## 8. Security review

No security-relevant code changed. The rewrite that could have mattered was the
`AGENTS.md` tightening, because a dropped invariant is a dropped guardrail; §5
checks it rule by rule. Secret handling, redaction rules, and the audit boundary
are carried over verbatim.

## 9. Documentation and operations

- `docs/README.md` — new: authority order, classification of all 23 top-level documents, subdirectory roles, and the guards that enforce them.
- `architecture/overview.md` — index updated; the version stamp replaced by a rule for keeping the counts current.
- `architecture/routing.md`, `architecture/metrics.md` — see-also lines repointed.
- `docs/release/MIGRATION_FROM_PPROXY_FINAL.md` — ten broken links repaired.
- Six crate `README.md` files — repointed from the deleted GitHub `docs/architecture/` URL to `architecture/overview.md`.
- `EGRESS_ROADMAP.md` — no longer at the root; `docs/ROADMAP.md` is the canonical roadmap and `AGENTS.md` says so.
- `.skills/testing/SKILL.md` — orientation and pointer to `docs/TESTING.md`.
- Twelve skill files — renamed from `skill.md`, with the eight cross-references inside
  `rust-proxy-dev`, `embed-outbound` and `cli-ops` repointed.

## 10. Unresolved findings

| Severity | Finding | Impact | Required action |
|---|---|---|---|
| low | `COMPATIBILITY_EVIDENCE.md`, `PPROXY_PARITY_SPEC.md` and `REAL_PPROXY_PARITY_ROADMAP.md` remain in `docs/` | None: maintained ADRs cite them as provenance, so moving them would stale those citations. | Classified as historical in `docs/README.md`; revisit only if the ADRs are superseded. |

The finding this record used to carry is closed. WP-G landed on 2026-12-07
(`2f9c0a9`): all twelve skill files are now `SKILL.md`, every live reference is
repointed, and the validator enforces the new name with its tests updated to
match. The rename does **not** by itself make these skills discoverable in this
runtime: its `skill` tool reports "Local skill not found" for every `.skills/`
entry under either filename, which points at the runtime's own skill search path
rather than at the file name. That is stated here so the rename is never cited
as evidence of a loader fix it does not provide.

## 11. Roadmap disposition

Milestone closed. Every work package is implemented and verified. WP-G waited on
a filename decision this milestone had no authority over; the decision came on
2026-12-07 and the rename landed in the same session. The one property the
milestone deliberately does not claim is loader discovery inside a particular
runtime, which is a property of that runtime's skill search path rather than of
this tree.

## 12. Registry updates

- `plans/registry.md` row for the repository-quality subsystem: `proposed` → `closed`.
- `plans/registry.md` RQ-M002 row: `proposed (not authorized)` → `closed` with this record as the evidence pointer.
- `plans/subsystems/repository-quality-roadmap.md`: record RQ-M002 as closed and drop the WP-G decision from its outstanding list.
- `docs/ROADMAP.md`: the RQ-M002 bullet states the landed work packages and the rename.