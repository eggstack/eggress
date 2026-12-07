# Repository Quality Milestone 002 — Documentation, skill, and agent-artifact truth

Status: proposed — not authorized for handoff.

Repository baseline: `8c095db` (`main`, clean working tree, workspace version 1.0.13,
untagged and unpublished).

Source roadmap:

- `plans/subsystems/repository-quality-roadmap.md` §6 (RQ-M002)

Long-term requirements:

- `plans/000-long-term-specification.md` — documentation as a contract surface
- `plans/001-terminology-and-domain-model.md` — canonical naming

Applicable ADRs:

- `plans/adrs/ADR-0001-planning-conventions.md`

Primary class: infrastructure.

## 1. Objective

Make the repository's prose tell the truth, and make its agent-facing artifacts small and
loadable. Concretely: one authoritative architecture tree, every maintained link resolving,
no stale verification stamps, a documentation index, and skills that a standard loader can
discover.

Explicit non-goals: no source-code change (RQ-M001 owns that), no new capability claims, no
compatibility-tier edits, no version change, no tag, no publication.

## 2. Why this milestone is ready

- Every defect below is mechanically reproducible (link checker, line counts, grep).
- The archive/provenance boundary is already established in `AGENTS.md`, so 'delete versus
  keep' has a stated rule.
- The skill defects are additive to fix in the safe direction: frontmatter can be added
  without moving a file.

## 3. Findings ledger

Severity: (B) blocking for the milestone, (S) should fix, (P) polish.

### D1 (S) — 25 broken relative links, 10 of them in maintained documentation

`docs/release/MIGRATION_FROM_PPROXY_FINAL.md` accounts for all 10 maintained failures: it uses
`../../` prefixes that escape the repository root, and it links `RELEASE_NOTES_PARITY_RC.md`,
which does not exist. The remaining 15 are provenance links inside `plans/archive/`.

Per `AGENTS.md`, archive records keep their original wording. The two maintained
`docs/release/` failures are real defects.

### D2 (B) — three architecture trees, two of them superseded, all three stamped stale

| Tree | Size | Self-description | Stamp |
|---|---|---|---|
| `architecture/` | 26 files, 6,237 lines | maintained review index | "last verified against the 1.0.10 tree on 2026-09-30" |
| `docs/architecture/` | 28 files, 2,600 lines | "Earlier Per-Crate Notes (Superseded)" | "last verified against the 1.0.7 tree on 2026-09-22" |
| `docs/ARCHITECTURE.md` | 700 lines | "Maintained elsewhere" | "last verified against the 1.0.10 tree" |

All three stamps are stale: the workspace is at 1.0.13. That is ~3,300 lines of superseded
architecture prose sitting one directory away from the authoritative copy, each with a banner
that a hurried reader — or an agent doing a broad grep — will not necessarily honour.

The `architecture/` counts themselves are still correct (28 crates, 26 files, 11 fuzz targets,
5 benches, 4 workflows), so only the stamp is wrong there.

### D3 (S) — no documentation index

`docs/` holds 24 top-level `.md` files plus 10 subdirectories and has no `README.md`. Nothing
states which of the 24 are current and which are historical.

### D4 (S) — historical documents are not separated from current ones

Top-level `docs/` files that are explicitly historical or superseded:
`COMPATIBILITY_EVIDENCE.md` ("retained for provenance"), `PPROXY_PARITY_SPEC.md`
("Historical document"), `REAL_PPROXY_PARITY_ROADMAP.md` ("Historical implementation record"),
`ARCHITECTURE.md` (see D2).

Repository root carries two more: `EGRESS_ROADMAP.md` (889 lines, "retained for provenance",
referenced only by a legacy archive index) and `eggpack-adoption-research.md` (62 lines,
referenced by nothing at all).

`WHEEL_AUDIT.md`, `CAPABILITIES.md`, and `COMPATIBILITY_EVIDENCE.md` need a currency decision
each; do not assume they are stale without reading them.

### D5 (S) — 'last verified against version X' stamps rot silently

Three files carry the pattern, three different versions, none current (D2). The stamp
records a human memory of a verification, not a check. Either replace it with a mechanical
assertion or drop it.

### D6 (P) — `AGENTS.md` is dense

60 lines, 12,998 bytes: mean line length 214 characters, longest 850. It is the first thing
every agent reads and it is markedly harder to scan than it needs to be for the amount of
actual instruction it contains.

### D7 (B) — no skill is discoverable by a standard loader

All 12 skills live at `.skills/<name>/skill.md` and none has YAML frontmatter — every file
begins directly with an `# H1` title.

The Agent Skills convention is a `SKILL.md` file whose YAML frontmatter carries at minimum
`name` and `description`, because the description is what a loader matches a task against.
A file without it cannot be routed to by description.

Observed in this session: `AGENTS.md:10` instructs "Load via the `skill` tool", and an
attempt to load `python-bindings` did not resolve. The instruction and the artifact disagree.

`AGENTS.md` also documents the mirror rule (add to `.skills/` plus a symlink in each mirror);
the 12 symlinks in `.agents/skills/` and `.opencode/skills/` are present and correct, so the
mirroring is not the problem — the file shape is.

### D8 (P) — `testing/skill.md` is the largest agent artifact

522 lines, versus 290 for the next largest. A large part of it is a test-suite inventory that
duplicates `docs/TESTING.md`. Skills are loaded into a context window; they should point at
inventory rather than reproduce it.

### D9 — verified non-findings (record, do not 'fix')

- Skill path references are accurate: 144 path-like tokens checked, and every one that names
  a file with a directory component resolves once the owning crate is taken from context.
  `eggress-config/src/model.rs`, `compile/mod.rs`, `eggress-routing/src/matcher.rs` and the
  other module paths the skills cite all exist.
- Cross-skill duplication is low: only 10 lines longer than 45 characters appear in more than
  one skill, and they are shared command references.
- The `docs/architecture/README.md` crate/fuzz/bench/workflow counts (28/26/11/5/4) are
  correct; only its version stamp is stale.

## 4. Invariants that must not regress

- `plans/000`–`003` and `plans/archive/` are never rewritten. Historical wording is
  provenance; amend with a pointer, never delete.
- Authority order is unchanged: `docs/parity/pproxy_capability_manifest.toml` plus
  `docs/parity/PPROXY_PRACTICAL_COMPATIBILITY_MATRIX.md` are the compat contract;
  `architecture/` is the architecture reference; `docs/ROADMAP.md` and `plans/registry.md`
  are the planning control surface and must agree.
- `v1.0.12` is the published line. `1.0.13` is prepared in-tree and must not be described as
  published anywhere.
- No documentation may claim a verification that was not performed.
- `python/eggress` remains the canonical Python package; only `python-pproxy-compat/` owns the
  top-level `pproxy` namespace.

## 5. Scope

### In scope

- Consolidating or retiring the two superseded architecture trees (D2).
- Fixing maintained broken links (D1).
- Adding a `docs/README.md` index and separating historical from current documents (D3, D4).
- Removing or replacing verification stamps (D5).
- Tightening `AGENTS.md` (D6).
- Adding skill frontmatter; trimming `testing/skill.md` (D7, D8).

### Explicitly out of scope

- Any `crates/` change (RQ-M001).
- Compat-manifest edits, tier changes, generated parity reports.
- `plans/archive/` link repair (accepted as provenance).
- Version pins, `CHANGELOG.md` release content, tag, and publication.
- Rewriting `docs/parity/` manifests, which are authoritative contracts, not prose.

## 6. Required changes

### Work package A — One architecture tree (D2, D5)

Intent: a reader who greps for an architecture answer finds exactly one.

Required changes: decide whether the superseded prose in `docs/architecture/` and
`docs/ARCHITECTURE.md` contains anything the maintained `architecture/` tree lacks. Migrate
anything still true and unreplicated, then delete the superseded files rather than leaving
them banner-marked. If a file must be kept as provenance, move it under `plans/archive/`
where provenance lives, not under `docs/`. Drop the 'last verified against version X' stamp.

Acceptance evidence: exactly one architecture tree under a non-archive path;
`architecture/overview.md` no longer carries a version stamp; the crate/fuzz/bench/workflow
counts remain correct.

### Work package B — Fix maintained links, keep archive provenance (D1)

Required changes: repair the nine links in `docs/release/MIGRATION_FROM_PPROXY_FINAL.md`
(correct the relative depth; remove or redirect the `RELEASE_NOTES_PARITY_RC.md` target).
Leave `plans/archive/` untouched and record that decision.

Acceptance evidence: the link checker reports zero broken relative links outside
`plans/archive/`.

### Work package C — Documentation index and historical separation (D3, D4)

Required changes: add `docs/README.md` that states authority order and classifies each
top-level document as current, reference, or historical. For each of
`COMPATIBILITY_EVIDENCE.md`, `PPROXY_PARITY_SPEC.md`, `REAL_PPROXY_PARITY_ROADMAP.md`, and
`ARCHITECTURE.md`, read it and either promote it, retire it, or move it under `plans/archive/`
with a pointer from the index. Remove `eggpack-adoption-research.md` from the repository root;
it is referenced by nothing and is a research note, not part of the product. Move
`EGRESS_ROADMAP.md` to `plans/archive/` and update the one legacy reference to it.

Acceptance evidence: `docs/README.md` exists and every top-level `docs/*.md` appears in it;
`ls *.md` at the repository root returns only `AGENTS.md`, `README.md`, `CHANGELOG.md`,
`SECURITY.md`, `LICENSE`.

### Work package D — `AGENTS.md` tightening (D6)

Required changes: keep every load-bearing rule — the invariants section is the most valuable
content in the repository — while reducing line density. Prefer shorter clauses and more
list structure over long compound sentences. Do not delete an invariant to shorten the file,
and do not move invariants into a document an agent will not read.

Acceptance evidence: no line exceeds ~120 characters; every current invariant is still
present (compare rule-by-rule against the baseline file); the file is shorter in bytes.

### Work package E — Skill frontmatter (D7)

Intent: make each skill routable by description.

Required changes: add YAML frontmatter with `name` (matching the directory) and a
`description` written to answer 'when should an agent load this', to all 12 `skill.md` files.
Keep the existing `# H1` and `## When to use` section; the description must not duplicate the
whole body.

**Do not rename `skill.md` to `SKILL.md` in this work package.** The rename is gated on
WP-G because it breaks 12+ cross-references and the exact loader rule must be confirmed
against the tools the maintainers actually use, not assumed.

Acceptance evidence: all 12 files parse as YAML frontmatter; names match directories;
descriptions are distinct and task-oriented.

### Work package F — Trim the testing skill (D8)

Required changes: reduce `testing/skill.md` to orientation plus the rules an agent must not
get wrong (which suite to run, what is opt-in, what is serial). Replace the reproduced
inventory with a pointer to `docs/TESTING.md`.

Acceptance evidence: the file is materially shorter; every command it still lists is one an
agent actually needs; no unique knowledge is lost from the repository.

### Work package G — Gated skill filename decision (D7)

Do not implement without maintainer confirmation. Required before any rename: establish which
loader(s) consume `.skills/`, whether they accept `skill.md`, and whether `SKILL.md` is
required. If a rename is warranted, update the mirrors and every intra-skill reference
(`.skills/cli-ops/skill.md:7,97`, `.skills/rust-proxy-dev/skill.md:130,159,181,288`,
`.skills/embed-outbound/skill.md:7-8`) in the same commit, plus `AGENTS.md:10`.

## 7. Ordered work packages

The work-package definitions are in §6, in execution order. Ordering constraints:

| Package | Depends on | May run in parallel with |
|---|---|---|
| A — One architecture tree | — | B, D, E, F |
| B — Fix maintained links | — | A, D, E, F |
| C — Documentation index and historical separation | A, B | D, E, F |
| D — `AGENTS.md` tightening | C | E, F |
| E — Skill frontmatter | — | A, B, C, F |
| F — Trim the testing skill | E | A, B, C, D |
| G — Gated skill filename decision | maintainer confirmation | — |

C follows A and B so the index is written against a settled file inventory. G is excluded from
ordinary execution until the loader rule is confirmed.

## 8. Failure, cancellation, restart, and contention semantics

Not applicable: documentation and skill files have no runtime behaviour. The one operational
hazard is deleting a document that something still links to. WP-A, C and D must each finish
with the link checker green, which is the mechanical guard against that.

## 9. Compatibility and migration

No compatibility effect. Link targets that move must leave a pointer at the old path or have
their inbound references updated in the same work package. `docs/parity/` is not edited.

## 10. Required tests

There are no unit tests for prose. The guards are mechanical:

- link checker over every tracked `*.md`, excluding `plans/archive/`;
- a YAML frontmatter parse over `.skills/*/skill.md`;
- a grep confirming no maintained document claims `1.0.13` was published.

A small script under `scripts/` is justified here because the checks are already needed
repeatedly; keep it to one file with a matching test under `tests/scripts/`.

## 11. Required verification commands

The two scripts below do not exist at the baseline; creating them is the first action of
WP-A and WP-B respectively. Do not record them as run until they exist and have passed.

```bash
# link integrity (outside plans/archive)
python3 scripts/check_doc_links.py

# skill frontmatter parses and names match directories
python3 scripts/check_skill_frontmatter.py

# no source change was smuggled in
git diff --stat -- crates/
```

## 12. Documentation updates

Self-referential and listed per work package. `docs/CI_STATUS.md` gains any new script guard.
`AGENTS.md` is updated once, in WP-D, not piecemeal.

## 13. Acceptance criteria

1. Exactly one architecture tree exists outside `plans/archive/`.
2. Zero broken relative links outside `plans/archive/`.
3. `docs/README.md` classifies every top-level document.
4. The repository root contains no research note or legacy roadmap.
5. No maintained document carries a 'last verified against version X' stamp.
6. All 12 skills have `name` and `description` frontmatter.
7. `AGENTS.md` is shorter and still contains every baseline invariant.
8. `git diff --stat -- crates/` is empty.

## 14. Stop conditions

Stop and report when:

- deleting a superseded architecture file would lose information not present in the
  maintained tree, and migrating it is not obviously safe;
- a 'historical' document turns out to be the only record of a decision;
- a skill description cannot be written without either over-claiming or duplicating the body;
- the loader rule for WP-G cannot be confirmed.

## 15. Closure evidence required

- The before/after file inventory for `docs/`, `architecture/`, and the repository root.
- Link-checker output before and after.
- Frontmatter validation output for all 12 skills.
- A rule-by-rule check that `AGENTS.md` retained every invariant.
- Confirmation that no `crates/` file changed.

## 16. Handoff notes

- Read `AGENTS.md` before touching anything; it defines the authority order this milestone
  depends on.
- Do not 'fix' wording inside `plans/archive/` or `plans/000`–`003`. If a historical record is
  wrong, add a pointer from the index; do not rewrite the record.
- The 1.0.13 publication state is a separate open item recorded in
  `plans/closure/delivery/006-status.md`; this milestone must not change it.
