# Delivery Milestone 006 — Free-threaded wheel distribution and verification

Status: proposed — not authorized for handoff; blocked on ADR-0007 acceptance
and on Milestone 005 closure

Repository baseline: `79cbe87` (`main`, clean working tree)

Source roadmap:

- `plans/subsystems/delivery-roadmap.md` §2 (invariants), §7 (Milestones 6), §9 (verification strategy)

Long-term requirements:

- `plans/000-long-term-specification.md` §2 (goal 6–7), §4 (invariants 9, 11)
- `plans/001-terminology-and-domain-model.md` §2 (Deployment forms)

Applicable ADRs:

- `plans/adrs/ADR-0007-python-free-threaded-support-boundary.md` (proposed; must
  be accepted before this milestone is handed off)
- `plans/adrs/ADR-0004-parity-target-and-default-shipping.md` (release-boundary
  precedent: shipped artifacts must match documented defaults)

Primary class: capability / infrastructure

## 1. Objective

Ship installable artifacts for free-threaded CPython without weakening the
existing GIL-build wheel family or the exact-artifact validation gate: add a
free-threaded wheel family, record the tag each build actually emits, extend
validation and smoke coverage to that set, and add a free-threaded test lane
that proves the module runs with the GIL disabled.

## 2. Why this milestone is ready

- The extension already builds against a free-threaded interpreter with no
  source changes (measured; see §3).
- The full Python suite already passes under a GIL-disabled interpreter
  (measured: 2314 passed, 115 skipped, 0 failed).
- The pinned toolchain supports the work: `pyo3 0.29.0` (Cargo.lock) and
  `maturin 1.14.1` (workflow and local). maturin 1.14.0 added "Support pyo3
  abi3t features on Python3.15 and PyO3 0.29".
- The release path is manual-gated and already enumerates families explicitly,
  so a new family can be added without changing publication authority.

Hard dependencies:

- `plans/implementation/delivery/005-python-binding-concurrency-correctness.md`
  closed. Publishing a free-threaded wheel before the C1/C2/C3 defects are fixed
  would ship the deadlock to a new audience.
- ADR-0007 accepted, because it amends the delivery non-goal.

## 3. Findings ledger

### D1 (B) — the published wheel family is uninstallable on free-threaded CPython

Measured on CPython 3.14.3 free-threaded via `packaging.tags`:

```text
sys_tags(): 0 tags containing "-abi3-", 507 tags containing "-abi3t-"
eggress-1.0.12-cp39-abi3-manylinux_2_28_x86_64.whl   compatible: False
eggress-1.0.12-cp314-cp314t-manylinux_2_39_x86_64.whl compatible: True
eggress-1.0.12-cp315-abi3t-manylinux_2_28_x86_64.whl  compatible: False   (constructed tag probe, not a published artifact)
```

Consequence: `pip install eggress` on a free-threaded interpreter falls back to
the sdist, which builds a version-specific extension. The fallback works but is
untested and undocumented.

### D2 (S) — the artifact validator hard-codes a single tag pair

`scripts/validate_release_artifacts.py` declares
`EXPECTED_PYTHON_TAG = "cp39"`, `EXPECTED_ABI_TAG = "abi3"`, and fails when
`len(wheels) != len(EXPECTED_FAMILIES)`. Any added wheel trips all three checks.
`publish-python.yml` documents the validator as "the canonical validation table
[that] must be updated together with the matrix".

### D3 (S) — the publish workflow declares free-threading out of scope

`publish-python.yml` header: "Free-threaded CPython (`abi3t`/version-specific
`t` wheels) is explicitly separate and is not built here." That comment, the
build matrix, and the validator must move together.

### D4 (S) — no CI lane executes the bindings with the GIL disabled

`ci.yml` and `publish-python.yml` both use GIL-enabled interpreters. The
attestation (`Py_MOD_GIL_NOT_USED`, emitted by PyO3's `gil_used = false`
default) is therefore never exercised in CI.

### D5 (P) — documentation and classifiers describe only the abi3 family

`architecture/python-bindings.md` ("abi3-py39"), `.skills/python-bindings/skill.md`
("abi3-py39"), `docs/PYTHON_BINDINGS.md`, `docs/python/PACKAGING.md`, and
`docs/PYPI_RELEASE.md` describe one wheel family. `crates/eggress-python/pyproject.toml`
lists Python 3.9–3.15 but has no free-threading classifier.

### Explicitly out of scope findings

- `abi3t` timing. CPython documents `abi3t` from 3.15; a `cp315-abi3t` wheel was
  measured as **not** compatible on 3.14t. Adoption is a work package, not a
  finding.
- 3.13t support. The community guide recommends targeting 3.14+; building 3.13t
  is optional and requires its own build proof.

## 4. Invariants that must not regress

- The `cp39-abi3` family remains the only family for GIL builds and is not
  narrowed, renamed, or dropped; 3.9–3.15 GIL resolution is unchanged.
- `requires-python = ">=3.9"` and the version-lockstep places are unchanged.
- Publication stays manual-gated; no plan authorizes a tag push. Both publish
  workflows fire on `v*`.
- The validator stays exact: it must fail on missing, duplicate, mislabeled, or
  unexpected families. No wildcard or "allow extra" relaxation.
- `eggress` still ships only the `eggress` package plus `_eggress`; the `pproxy`
  namespace stays owned by `python-pproxy-compat`.
- No Rust or Python API change; no protocol, relay, transport, or compat claim
  moves.
- No `--all-features`; feature slices are unaffected by this milestone.

## 5. Scope

### In scope

- A free-threaded wheel family in the build matrix, built one family per
  invocation and proven per target.
- Artifact validation restructured around an explicit expected-family table.
- Smoke coverage on a free-threaded interpreter, including a GIL-disabled
  assertion and a negative tag-boundary check.
- A CI lane running the Python suite with the GIL disabled.
- Classifier, packaging, and architecture documentation updates.

### Explicitly out of scope

- The C1–C4 concurrency fixes (Milestone 005).
- `abi3t` adoption unless a 3.15 build lane is actually established; the plan
  describes the acceptance evidence, not a commitment to ship it now.
- Tier B platform expansion for free-threaded targets.
- `cibuildwheel` migration.
- Any tag, release, or PyPI publication.
- 3.13t unless a maintainer requests it and a build proof exists.

## 6. Required production changes

### Delivery (CLI/embed/Python/release)

**a. Declare the free-threaded ABI capability in the crate.** The PyO3
features must be able to express both stable-ABI families so a 3.15 build can
emit `abi3t` when adopted, while a 3.14t build emits a version-specific
extension. PyO3 supports activating `abi3-py39` and `abi3t-py315` together and
selects per interpreter; maturin selects **at most one** stable-ABI family per
build. Do not assume that one build yields both families.

**b. Build one wheel per family and record the emitted tag.** For each family
the build job must record the produced filename. The measured 3.14t result is
`eggress-1.0.12-cp314-cp314t-<platform>.whl` with the maturin warning "abi3 does
not yet support CPython 3.14t ... the build artifacts will be version-specific".
The 3.15 tag is **not** assumed here; whichever tag a 3.15 build emits becomes
the expected tag.

**c. Restructure `scripts/validate_release_artifacts.py`** to an explicit table
of expected families, each with its interpreter tag, ABI tag, and platform
family, so that:

- the GIL family keeps exactly its current ten targets;
- each free-threaded family is enumerated per target and must appear exactly
  once;
- the total count check remains exact;
- a tag shape that does not match the recorded build output fails.

**d. Extend `publish-python.yml`** with the free-threaded matrix entries, the
matching artifact upload, and smokes that run on a free-threaded interpreter.
Update the header comment that currently declares free-threading out of scope.

**e. Add a free-threaded CI lane** to `ci.yml` (path-scoped to the Python
surface, matching `python-test.yml`'s existing scope) that:

- provisions a free-threaded interpreter;
- builds/installs the wheel;
- asserts `sys._is_gil_enabled() is False` after `import eggress`;
- runs `python/tests` and `tests/compat`.

**f. Add a negative tag-boundary assertion** that the `cp39-abi3` wheel is not
selected on the free-threaded interpreter, so a future accidental publish of
abi3-only artifacts is caught.

**Tooling version question to resolve during handoff** (do not assume):
`actions/setup-python` supports free-threaded selection — the `python-version:
"3.14t"` form is documented for `@v7`, and a `freethreaded: true` input also
exists. This repository pins `@v5`. The work package must either verify the
input form on the pinned major version or bump the action, and must record which
was used.

### Documentation and static guards

- `architecture/python-bindings.md`: wheel/module description.
- `.skills/python-bindings/skill.md`: the abi3-py39 statements.
- `docs/PYTHON_BINDINGS.md`, `docs/python/PACKAGING.md`, `docs/PYPI_RELEASE.md`,
  `docs/release/PLATFORM_SUPPORT_MATRIX.md` if it enumerates wheel families.
- `crates/eggress-python/pyproject.toml` classifiers.

### Core/relay, Server/runtime/config, Routing/health/observability, Protocols/transports/chain, Compat translation and manifest

No changes. Any needed change here means the milestone drifted (see §14).

## 7. Ordered work packages

### Work package A — Build proof per family

Intent: establish what the toolchain actually emits before touching validation.

Required changes: none in-tree beyond a scratch build; record commands, host
interpreter version, maturin version, and the exact wheel filenames for the GIL
family and each free-threaded family considered.

Acceptance evidence: a table of `(interpreter, abi, emitted tag, wheel filename)`
for at least one GIL and one free-threaded build, produced on Linux.

### Work package B — Validator restructure

Intent: validation follows the build proof.

Required changes: `scripts/validate_release_artifacts.py`.

Acceptance evidence: validator fails with a clear message when a free-threaded
wheel is missing, duplicated, or mislabeled, and passes on the complete set.

### Work package C — Publish matrix and smokes

Intent: publish workflow builds and validates the new family.

Required changes: `publish-python.yml` matrix, upload, smoke jobs, header
comment.

Acceptance evidence: a dry run (no tag) that produces the complete artifact set
and passes validation plus smokes; recorded artifact list.

### Work package D — Free-threaded CI lane

Intent: the GIL-disabled path is exercised on every relevant change.

Required changes: `ci.yml` (or `python-test.yml`) lane; document the
interpreter-provisioning decision.

Acceptance evidence: lane green; `sys._is_gil_enabled() is False` assertion
visible in logs; suite totals recorded.

### Work package E — Metadata and documentation

Intent: the documented surface matches the shipped families.

Required changes: §12 list.

Acceptance evidence: classifier present; no doc claims abi3 is the only family.

## 8. Failure, cancellation, restart, and contention semantics

- **Missing free-threaded artifact:** validation fails the release; there is no
  silent fallback to the GIL family.
- **Interpreter without a matching wheel:** pip falls back to the sdist, which
  builds a version-specific extension; this is documented, not an error path.
- **Repeated/duplicate artifact:** validation fails on duplicate target.
- **Build failure on one target:** `fail-fast: false` keeps the remaining
  families visible; the release fails as a whole.
- **Restart:** not applicable (release-time only).
- **Contention:** the CI lane runs the same suite as the GIL lane; any
  free-threaded-only flake must be triaged, not skipped, because it is evidence
  about the attestation.

## 9. Compatibility and migration

- Additive only: a new wheel family alongside the existing ten GIL families plus
  sdist. No file is removed or renamed.
- Existing pins (`eggress==<version>` in `python-pproxy-compat`) are
  unaffected.
- No config migration, no protocol negotiation, no tier change.
- If a free-threaded family is later withdrawn, the removal criterion is: the
  corresponding interpreter is out of support and the wheel no longer resolves
  for any supported version; removing it is a separate plan.

## 10. Required tests

### Focused unit tests

- `scripts/validate_release_artifacts.py` negative cases: missing
  free-threaded family, duplicate family, mislabeled ABI tag, extra unexpected
  wheel.

### Integration tests

- Wheel install + import smoke on a free-threaded interpreter asserting
  `sys._is_gil_enabled() is False` after import and a working service
  start/status/shutdown.
- Tag-boundary negative assertion (abi3 wheel not selected on 3.14t).

### Restart and recovery tests

- Not applicable.

### Contention and cancellation tests

- The free-threaded lane runs `python/tests/test_native_concurrency.py` (added
  by Milestone 005), which is the point of the lane.

### Security and negative tests

- Confirm no new artifact embeds credentials or generated config; packaging
  contents unchanged apart from the extension binary.
- Reuse `scripts/release_artifact_smoke.py` in the new smokes.

### Migration and compatibility tests

- On 3.9 and 3.12, confirm the `cp39-abi3` wheel is still the selected artifact
  after the new family is added.

## 11. Required verification commands

```bash
# build proof (host interpreter of each family; record filenames)
(cd crates/eggress-python && maturin build --interpreter python3.12 --out /tmp/gil)
(cd crates/eggress-python && maturin build --interpreter <3.14t path> --out /tmp/ft)

# module identity on a free-threaded interpreter
<3.14t venv>/bin/python -c "import sys, eggress; print(sys._is_gil_enabled())"   # expect False

# artifact validation against the assembled set
python3 scripts/validate_release_artifacts.py

# python suites on the free-threaded lane
<3.14t venv>/bin/python -m pytest python/tests tests/compat -q

# unchanged gates
.venv/bin/python -m pytest python/tests tests/compat -q
cargo fmt --all -- --check
```

The exact free-threaded interpreter provisioning command is a work-package
decision and must be recorded, not invented here.

## 12. Documentation updates

- `architecture/python-bindings.md` — wheel families and abi3/abi3t status.
- `.skills/python-bindings/skill.md` — abi3-py39 statements.
- `docs/PYTHON_BINDINGS.md` — installation matrix and GIL behaviour.
- `docs/python/PACKAGING.md`, `docs/PYPI_RELEASE.md` — artifact set.
- `docs/release/PLATFORM_SUPPORT_MATRIX.md` — if it enumerates families.
- `crates/eggress-python/pyproject.toml` — free-threading classifier.
- `publish-python.yml` header — the out-of-scope comment.

## 13. Acceptance criteria

1. A free-threaded interpreter can install a wheel from the local artifact set
   and imports with `sys._is_gil_enabled() is False`.
2. The GIL family is unchanged: the same ten targets, the same tags, and the
   same resolution on 3.9–3.15.
3. `scripts/validate_release_artifacts.py` enumerates the complete expected set
   exactly and fails on missing, duplicate, or unexpected families.
4. The publish workflow produces and validates the complete set in a dry run.
5. A CI lane runs the Python suite with the GIL disabled and is green.
6. `python/tests` and `tests/compat` remain green on the GIL lane.
7. Documentation and classifiers describe every shipped family.
8. No tag is pushed and no publication occurs.

## 14. Stop conditions

Stop and report rather than improvise when:

- ADR-0007 is not accepted;
- Milestone 005 is not closed;
- a matrix target cannot produce a build proof (do not add it on the strength of
  an assumption);
- the emitted tag does not match any documented tag shape;
- validation would have to be relaxed to pass;
- a free-threaded lane requires disabling or skipping an existing test to go
  green;
- the change would require touching Rust crates outside `eggress-python` and
  `Cargo.toml` feature declarations;
- any step would push a tag or publish.

## 15. Closure evidence required

- The build-proof table: interpreter, ABI, emitted tag, filename, host platform,
  maturin version.
- Dry-run artifact listing and validator output for the complete set.
- Negative validator outputs (missing/duplicate/mislabeled/extra).
- Free-threaded lane log showing `sys._is_gil_enabled()` is `False` and the
  suite totals.
- GIL-lane resolution evidence on at least two Python versions.
- Documentation diff list.
- Explicit statement that no tag, release, or publication occurred.

## 16. Handoff notes

- The 3.14t wheel measured here was built with a uv-provisioned
  `cpython-3.14.3+freethreaded` interpreter; the wheel platform tag reflected the
  host (`manylinux_2_39`), which is a local artifact, not a release decision.
- Do not hard-code `cp315-abi3.abi3t`; the combined tag shape appears in the wild
  (for example `cryptography` publishes `cp315-abi3.abi3t` wheels) but this
  repository has not produced one. Record what the build emits.
- `cryptography 46.0.7` publishes a `cp314-cp314t` wheel inside the pinned
  `>=42,<47` range, so `python-pproxy-compat` installs on 3.14t. The equivalent
  3.13t check was not performed.
- macOS and Windows free-threaded builds were not verified in the audit; they
  need the same build-proof discipline as Linux.
- Keep the free-threaded family strictly additive; the quickest way to break
  this milestone is to let a single build stand in for two families.
