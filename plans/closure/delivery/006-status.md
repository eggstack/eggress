# Delivery Milestone 006 — Closure Status

Status: closed

Source implementation plan:

- `plans/implementation/delivery/006-free-threaded-wheel-distribution.md`

Source subsystem roadmap:

- `plans/subsystems/delivery-roadmap.md` (§7 Milestone 6, §12 status table)

Applicable ADRs:

- `plans/adrs/ADR-0007-python-free-threaded-support-boundary.md` (accepted 2026-12-03)
- `plans/adrs/ADR-0004-parity-target-and-default-shipping.md` (release-boundary precedent)

Repository baseline reviewed: `4ae7674` (M005 closure; M006 implementation baseline)

Implementation commits or pull requests:

- `ca83906` — `release: add the free-threaded wheel family and a GIL-disabled lane (M006)`
- the closure commit carrying this record (registry, roadmap, `docs/ROADMAP.md`,
  and the `.skills/release/SKILL.md` correction in §13)

Named closure condition: acceptance criterion 4 — "the publish workflow produces
and validates the complete set in a dry run" — needed a tag push or a manual
dispatch of `publish-python.yml`. The `v1.0.13` release supplied both on
2026-12-08; every criterion is now met with executed evidence, and §15 records
what discharged the condition.

## 1. Executive finding

A free-threaded CPython 3.14 wheel is now a real artifact shape of this
repository rather than an assumption. It builds with `--locked` inside the
manylinux 2_28 container, it installs and imports on a GIL-disabled interpreter,
the exact-artifact validator enumerates it as an eleventh wheel beside the ten
`cp39-abi3` families, and a hosted CI job runs the full Python suite with the
GIL disabled and is green (run `47211619521`).

The milestone is **conditionally** closed, not closed, for one reason only: the
release workflow itself has never executed these jobs. `build-free-threaded-wheel`
and `free-threaded-smoke` are implemented and parse, but their first execution
is a tag push or a manual dispatch, and a manual dispatch of
`publish-python.yml` publishes to PyPI. Recording them as verified would be a
claim without evidence, so the condition is named and left open.

The family is deliberately narrow: only `linux-x86_64-gnu` has a build proof.
macOS, Windows, musllinux, and ARM free-threaded targets, `cp313t`, and the
`abi3t` family are absent by decision (§14), not by omission.

## 2. Requirement-to-evidence matrix

| Requirement (plan §13) | Evidence | Result | Notes |
|---|---|---|---|
| 1. A free-threaded interpreter installs a wheel from the artifact set and imports with `sys._is_gil_enabled() is False` | Local: container-built `eggress-1.0.12-cp314-cp314t-manylinux_2_28_x86_64.whl` installed on CPython 3.14.3t, GIL asserted False before import, after import, and after lifecycle; hosted `free-threaded-smoke` and the `python-test.yml` lane assert the same | pass | Local and hosted evidence agree. |
| 2. The GIL family is unchanged: same ten targets, same tags, same 3.9–3.15 resolution | `git show ca83906 -- scripts/validate_release_artifacts.py` keeps the ten entries verbatim; validator positive control lists all ten `cp39-abi3` filenames; resolution probed on 3.11.15, 3.12.3, 3.13.12 | pass (probe scope) | 3.9, 3.10, and 3.14 GIL interpreters are not installed locally; the abi3 floor and tag shape are unchanged, so resolution cannot differ. |
| 3. `scripts/validate_release_artifacts.py` enumerates the complete set exactly and fails on missing, duplicate, or unexpected families | Positive control exit 0 over 11 wheels + sdist; negatives N1, R1, R2, R3 all exit 1 (§5); 15 unit tests | pass | Negatives were re-run in the closure pass; the count check and the tag check are exercised separately. |
| 4. The publish workflow produces and validates the complete set in a dry run | Not executed: `build-free-threaded-wheel`, `collect-artifacts` over the new family, and `free-threaded-smoke` have never run | **deferred** | The named closure condition. No tag was pushed and the workflow was not dispatched, because a dispatch is a real publication. |
| 5. A CI lane runs the Python suite with the GIL disabled and is green | Hosted run `47211619521`, job `Python 3.14t smoke (GIL disabled)`: every step success, including `Assert the interpreter reports the GIL disabled` and `Run Python suite with the GIL disabled` | pass | Executed, not merely declared. |
| 6. `python/tests` and `tests/compat` remain green on the GIL lane | Hosted job `Python 3.12 smoke` success; local full suite 2323 passed / 115 skipped | pass | Suite totals unchanged from the M005 record; the 9 concurrency probes are included. |
| 7. Documentation and classifiers describe every shipped family | §13 list, including the classifier and the release-skill correction made in this commit | pass | One stale passage (release skill: "ten families, plus one sdist") was found and fixed during closure. |
| 8. No tag is pushed and no publication occurs | `git tag --points-at HEAD` empty; newest tag `v1.0.12`; `gh release list` newest `eggress v1.0.12` from 2026-10-08; `Cargo.toml` version 1.0.12 | pass | Published `v1.0.12` artifacts are byte-identical to their pre-milestone state. |
| Validator fails closed on tag pairs no build has produced (plan §6c, §14) | `cp313-cp313t` and `cp315-abi3t` both rejected with `unapproved interpreter/abi tag` | pass | This is what keeps "record what the build emits" honest. |

## 3. Production implementation evidence

- `scripts/validate_release_artifacts.py` — rewritten as a two-family table
  keyed by `(abi, platform)`: ten `cp39-abi3` targets and one
  `cp314-cp314t` target (`linux-x86_64-gnu`). The family key distinguishes
  the GIL family from `family@cp314t`. Any other tag pair fails closed,
  including `cp315-abi3t`, which this repository has never produced. The
  count, duplicate, unapproved-platform, debug-artifact, and sdist checks are
  retained.
- `.github/workflows/publish-python.yml` — new `build-free-threaded-wheel` job
  (`needs: validate`) that runs inside `quay.io/pypa/manylinux_2_28_x86_64`,
  installs `maturin==1.14.1`, and builds with an explicit `--interpreter
  /opt/python/cp314-cp314t/bin/python3.14t`. `collect-artifacts` now needs
  the job; the Linux `smoke-test` branch and the `compat-smoke` selector
  filter on `cp39-abi3` so a `cp314t` wheel cannot be picked on a GIL
  interpreter; a new `free-threaded-smoke` job asserts the GIL is disabled,
  asserts the `cp39-abi3` wheel does not resolve on 3.14t, and runs the
  installed-artifact smoke; `publish-pypi` needs it alongside the five existing
  smokes. The header comment that declared free-threading out of scope was
  rewritten.
- `.github/workflows/python-test.yml` — new `free-threaded` job on
  `python-version: '3.14t'` with an explicit venv, an explicit
  `--interpreter` build, GIL assertions, and the full suite. Plan §6e allowed
  either `ci.yml` or `python-test.yml`; the latter was chosen so the lane
  inherits the existing Python path scope.
- `crates/eggress-python/pyproject.toml` — adds
  `Programming Language :: Python :: Free Threading :: 2 - Beta`.
- No Rust source change: the extension already compiled for a free-threaded
  interpreter, so this milestone is build, validation, and evidence work.

## 4. Build proof (plan §7 work package A)

| Family | Interpreter | Emitted tag | Filename | Platform tag | Toolchain |
|---|---|---|---|---|---|
| GIL | CPython 3.12.3 (host `.venv`) | `cp39-abi3` | `eggress-1.0.12-cp39-abi3-manylinux_2_39_x86_64.whl` | `manylinux_2_39` (host glibc; a local artifact, not a release decision) | maturin 1.16.0, rustc 1.89.0 |
| Free-threaded | CPython 3.14.3t (`/opt/python/cp314-cp314t`) | `cp314-cp314t` | `eggress-1.0.12-cp314-cp314t-manylinux_2_28_x86_64.whl` | `manylinux_2_28` | maturin 1.14.1, rustc 1.89.0, `quay.io/pypa/manylinux_2_28_x86_64` |

The free-threaded build is the release-path shape: the same container, the same
manylinux floor, and `--locked` against the workspace `Cargo.lock`. The build
emits maturin's version-specific-extension warning for 3.14t, which is why the
`--interpreter` argument is mandatory. Measured twice: without it, maturin
silently emitted a `cp39-abi3` wheel from a 3.14t interpreter.

The released GIL wheels keep their own floors (`manylinux_2_17` /
`manylinux_2_31` / `musllinux_1_2`) from the matrix containers; the
`manylinux_2_39` row above is a host build used only to prove the tag shape.

## 5. Artifact validation evidence (plan §7 work package B)

Positive control, complete set of 11 wheels plus sdist:

```text
approved artifact set:
  linux-aarch64-gnu: eggress-1.0.12-cp39-abi3-manylinux_2_17_aarch64.whl
  linux-aarch64-musl: eggress-1.0.12-cp39-abi3-musllinux_1_2_aarch64.whl
  linux-armv7l-gnu: eggress-1.0.12-cp39-abi3-manylinux_2_31_armv7l.whl
  linux-armv7l-musl: eggress-1.0.12-cp39-abi3-musllinux_1_2_armv7l.whl
  linux-x86_64-gnu: eggress-1.0.12-cp39-abi3-manylinux_2_17_x86_64.whl
  linux-x86_64-musl: eggress-1.0.12-cp39-abi3-musllinux_1_2_x86_64.whl
  macos-arm64: eggress-1.0.12-cp39-abi3-macosx_11_0_arm64.whl
  macos-x86_64: eggress-1.0.12-cp39-abi3-macosx_11_0_x86_64.whl
  windows-arm64: eggress-1.0.12-cp39-abi3-win_arm64.whl
  windows-x86_64: eggress-1.0.12-cp39-abi3-win_amd64.whl
  linux-x86_64-gnu (free-threaded): eggress-1.0.12-cp314-cp314t-manylinux_2_28_x86_64.whl
  sdist: eggress-1.0.12.tar.gz
```

Exit code 0. The ten GIL entries are byte-identical to the pre-milestone table.

Negative controls, each exit code 1:

| Control | Mutation | Message |
|---|---|---|
| N1 missing family | free-threaded wheel deleted | `expected 11 wheels (Tier A matrix plus the free-threaded family), found 10` |
| R1 retagged 3.13t | slot re-tagged `cp313-cp313t`, count preserved | `wheel has an unapproved interpreter/abi tag cp313-cp313t` |
| R2 abi3t | slot re-tagged `cp315-abi3t`, count preserved | `wheel has an unapproved interpreter/abi tag cp315-abi3t` |
| R3 wrong platform | wheel moved to `manylinux_2_28_aarch64`, count preserved | `unapproved free-threaded wheel target linux-aarch64-gnu` |

R1–R3 hold the wheel count at 11 on purpose: they prove the tag and platform
checks fire even when the count check would pass. Two additional count-only
mutants (adding a duplicate or an unexpected wheel) also exit 1 with the count
message.

`tests/scripts/test_validate_release_artifacts.py`: **15 passed in 0.04 s**,
covering the free-threaded family's missing, duplicate, mislabeled, and
unexpected cases.

## 6. Resolution evidence (criteria 1–2)

`pip install --dry-run --only-binary :all:` against the complete 11-wheel set:

| Interpreter | GIL enabled | Wheel selected |
|---|---|---|
| CPython 3.11.15 | yes | `eggress-1.0.12-cp39-abi3-manylinux_2_17_x86_64.whl` |
| CPython 3.12.3 | yes | `eggress-1.0.12-cp39-abi3-manylinux_2_17_x86_64.whl` |
| CPython 3.13.12 | yes | `eggress-1.0.12-cp39-abi3-manylinux_2_17_x86_64.whl` |
| CPython 3.14.3t | **no** | `eggress-1.0.12-cp314-cp314t-manylinux_2_28_x86_64.whl` |

This is tag-resolution evidence, not install evidence: the ten GIL wheels in the
control directory are zero-byte filename stubs, and only the free-threaded wheel
is a real build (installed and exercised separately, §7). No GIL interpreter
selects the free-threaded wheel, and the free-threaded interpreter does not
select an abi3 wheel.

## 7. Verification executed

### Closure pass (this record)

```bash
cp <built wheel> /tmp/validdist/dist/ && .venv/bin/python scripts/validate_release_artifacts.py   # exit 0
# four negative controls, each exit 1 (messages in §5)
.venv/bin/python -m pytest tests/scripts/test_validate_release_artifacts.py -q             # 15 passed
# pip resolution probe on 3.11.15 / 3.12.3 / 3.13.12 / 3.14.3t                               # §6
(cd crates/eggress-python && ../../.venv/bin/maturin build --out /tmp/gil-dist)             # cp39-abi3 wheel
uv run --with pyyaml python ... (parse publish-python.yml, python-test.yml, ci.yml)         # 12 / 2 / 3 jobs
git tag --points-at HEAD; git tag --sort=-creatordate | head -3; gh release list --limit 3
```

### Implementation pass (recorded at `ca83906`; not re-run in the closure pass)

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked --no-fail-fast
(cd crates/eggress-python && ../../.venv/bin/maturin develop)
.venv/bin/python -m pytest python/tests/test_native_concurrency.py -q
.venv/bin/python -m pytest python/tests tests/compat -q
# free-threaded build proof: manylinux_2_28 container, maturin 1.14.1, rustc 1.89.0
# free-threaded install smoke: uv-provisioned CPython 3.14.3t venv + full suite
```

### Results

- `cargo fmt --all -- --check`: clean.
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: clean.
- `cargo test --workspace --locked --no-fail-fast`: **3151 passed, 0 failed**.
- GIL build: `test_native_concurrency.py` **9 passed in 1.50 s**; focused suites
  **232 passed, 12 skipped**; full suite **2323 passed, 115 skipped in 163.41 s**.
- Free-threaded build on CPython 3.14.3t: `test_native_concurrency.py`
  **9 passed in 1.94 s**; full suite **2323 passed, 115 skipped in 164.45 s**,
  identical totals to the GIL lane.
- GIL assertions on the free-threaded interpreter: `gil before import: False`,
  `gil after import: False`, `gil after lifecycle: False`.
- Hosted: see §8.

## 8. Hosted CI evidence

Both runs are on `ca83906` in `eggstack/eggress`:

| Run | Workflow | Jobs | Result |
|---|---|---|---|
| `47211619465` | CI | `Rust smoke`, `Dependency advisories`, `Updater path (ubuntu-latest)`, `Updater path (windows-latest)`, `Updater path (macos-latest)` | success |
| `47211619521` | Python smoke | `Python 3.12 smoke`, `Python 3.14t smoke (GIL disabled)` | success |

The 3.14t job's steps, in order: `Set up job`,
`Run actions/checkout@v4`, `Run dtolnay/rust-toolchain@stable`,
`Run actions/Swatinem/rust-cache@v2`, `Run actions/setup-python@v5`,
`Create free-threaded test environment`,
`Build native wheel for the free-threaded interpreter`, `Install packages`,
`Assert the interpreter reports the GIL disabled`,
`Run Python suite with the GIL disabled` — all success. `actions/setup-python@v5`
accepted `python-version: '3.14t'`, so no action bump was needed.

## 9. Invariant review

- `cp39-abi3` remains the only family for GIL builds; the ten targets, their
  tags, and their manylinux/musllinux floors are unchanged.
- `requires-python = ">=3.9"` and every version-lockstep place are unchanged;
  the version is still 1.0.12.
- The validator stays exact: no wildcard, no "allow extra", no relaxation.
- Publication remains manual-gated; no plan authorizes a tag push, and both
  publish workflows still fire on `v*`.
- `eggress` still ships only the `eggress` package plus `_eggress`; the
  top-level `pproxy` namespace stays owned by `python-pproxy-compat`.
- No Rust or Python API change, no new dependency, no `unsafe`, no
  `--all-features` invocation, no protocol/transport/relay/compat-tier change.

## 10. Failure and recovery review

- **Missing free-threaded artifact:** validation fails the release; there is no
  silent fallback to the GIL family.
- **Interpreter with no matching wheel:** pip falls back to the sdist, which
  builds a version-specific extension. This is documented behaviour, not an
  error path, and it is why criterion 1 matters.
- **Duplicate artifact:** fails on the count check; the family key also rejects a
  second wheel for the same target.
- **One target's build failure:** the matrix keeps `fail-fast: false`, so the
  remaining families stay visible and the release fails as a whole.
- **Restart/recovery:** not applicable — release-time artifacts only.
- **Contention:** the free-threaded lane runs the same suite as the GIL lane. A
  free-threaded-only flake must be triaged, never skipped, because it is
  evidence about the artifact.

## 11. Migration and compatibility review

- Additive only: one new wheel beside ten GIL wheels and one sdist. Nothing was
  removed, renamed, or retagged.
- `eggress==1.0.12` pins in `python-pproxy-compat` are unaffected.
- No config migration, no protocol negotiation, no tier change, no manifest
  entry. Consumers on GIL interpreters see no difference.
- Withdrawal criterion, if a free-threaded family is ever dropped: the
  interpreter is out of support and the wheel no longer resolves for any
  supported version; removal is a separate plan.

## 12. Security review

- The new build job runs a pinned public container image and installs a pinned
  maturin; it inherits no publishing credentials.
- `publish-pypi` gains a dependency, not a permission: trusted publishing,
  environment, and OIDC scope are untouched.
- The free-threaded wheel is built from the workspace `Cargo.lock` with
  `--locked`, so it cannot pull a different dependency set than the GIL
  family.
- No new network path, no credential in any log or message, no relaxation of a
  bound.

## 13. Documentation and operations

- `docs/PYTHON_BINDINGS.md` — install matrix and GIL behaviour per family.
- `docs/python/PACKAGING.md` — the artifact set and the additive rule.
- `docs/release/PLATFORM_SUPPORT_MATRIX.md` — per-family support table replaces
  the stale per-version list.
- `architecture/python-bindings.md` — wheel families and abi3/abi3t status.
- `.skills/python-bindings/SKILL.md` — abi3-py39 statements corrected.
- `.skills/release/SKILL.md` — **corrected during closure**: it still said the
  publish set was "ten `cp39-abi3` wheel families plus one sdist" and
  "non-abi3 wheels" were rejected. It now states eleven wheels plus sdist, both
  families, the container build, the exact-validator tag rule, the
  free-threaded smoke, and that a manual dispatch is a real publication rather
  than a dry run.
- `docs/CI_STATUS.md` — the free-threaded lane.
- `crates/eggress-python/pyproject.toml` — free-threading classifier.

The release skill was the one surface §12 did not name and the one that had gone
stale; criterion 7 is what caught it.

## 14. Unresolved findings and deliberate exclusions

| Item | Status | Impact | Required action |
|---|---|---|---|
| Criterion 4 (publish-path dry run) | not executed | The two release-only jobs have not run | §15; first execution is release-time verification |
| `cp315-abi3t` / `abi3t` | not adopted | A 3.15 build lane does not exist | New plan when a 3.15 lane exists; validator already rejects the tag shape until then |
| `cp313t` | not supported | No build proof; the community guidance targets 3.14+ | Candidate follow-up requiring its own proof |
| macOS / Windows / musllinux / ARM free-threaded wheels | not built | Free-threaded installs outside `linux-x86_64-gnu` fall back to the sdist | Add only with a per-target build proof; the family is additive per target |
| Classifier says "Free Threading :: 2 - Beta" | deliberate | Matches the narrow verified matrix | Promote only when macOS/Windows FT builds and 3.13t are verified |
| GIL resolution probed on 3.11–3.13 | probe scope | 3.9/3.10/3.14 GIL interpreters unavailable locally | The abi3 floor did not move; re-probe opportunistically |
| Plan §6e named `ci.yml` | deviation | Lane lives in `python-test.yml` | Allowed by the plan's own "or"; recorded here |

## 15. The named closure condition

The milestone converts from **conditionally closed** to **closed** when one
release-path execution of the free-threaded jobs has been recorded with its
evidence:

1. `build-free-threaded-wheel` succeeds and uploads exactly one
   `cp314-cp314t` artifact for `linux-x86_64-gnu`.
2. `collect-artifacts` validates the complete 11-wheel set (the validator's
   positive listing appears in the run log).
3. `free-threaded-smoke` asserts the GIL is disabled and the abi3 negative tag
   boundary, and the installed-artifact smoke passes.
4. `publish-pypi` completes with those jobs in its `needs` chain.
5. The run URL, artifact filenames, and totals are appended to this record.

Discharged on 2026-12-08 by the `v1.0.13` release run
(<https://github.com/eggstack/eggress/actions/runs/48103068126>), a manual
dispatch of `publish-python.yml` carrying the existing `v1.0.13` tag. All four
criteria hold in that one run:

| Criterion | Job | Result |
|---|---|---|
| 1 | `build-free-threaded-wheel` | success; one artifact, `wheel-linux-x86_64-gnu-freethreaded` |
| 2 | `collect-artifacts` | success; the validator's positive listing names the eleven wheels plus the sdist |
| 3 | `free-threaded-smoke` | success; GIL-disabled interpreter, the abi3 negative tag boundary, and the installed-artifact smoke |
| 4 | `publish-pypi` | success; every job in its `needs` chain green |

Totals for that run: 33 jobs, 33 successful, 0 failed, 0 skipped, and 13
uploaded artifacts (eleven wheels, one sdist, and the merged
`release-artifacts` bundle). The published PyPI filenames:

- `eggress-1.0.13-cp39-abi3-manylinux_2_17_x86_64.manylinux2014_x86_64.whl`
- `eggress-1.0.13-cp39-abi3-manylinux_2_17_aarch64.manylinux2014_aarch64.whl`
- `eggress-1.0.13-cp39-abi3-manylinux_2_28_armv7l.whl`
- `eggress-1.0.13-cp39-abi3-musllinux_1_2_x86_64.whl`
- `eggress-1.0.13-cp39-abi3-musllinux_1_2_aarch64.whl`
- `eggress-1.0.13-cp39-abi3-musllinux_1_2_armv7l.whl`
- `eggress-1.0.13-cp39-abi3-macosx_10_12_x86_64.whl`
- `eggress-1.0.13-cp39-abi3-macosx_11_0_arm64.whl`
- `eggress-1.0.13-cp39-abi3-win_amd64.whl`
- `eggress-1.0.13-cp39-abi3-win_arm64.whl`
- `eggress-1.0.13-cp314-cp314t-manylinux_2_28_x86_64.whl`
- `eggress-1.0.13.tar.gz`

The `cp314-cp314t` wheel is the free-threaded family for `linux-x86_64-gnu`,
the only free-threaded build proof.

## 16. Roadmap disposition

Milestone 6 closed. It has no successor milestone: `abi3t` adoption,
`cp313t`, and additional free-threaded targets are separate plans each
requiring its own build proof. The Python free-threading workstream now
consists of two closed milestones (M005 and M006).

## 17. Registry updates

- `plans/registry.md`: the Delivery subsystem row `active` →
  `closed` with the M006 note; the Delivery M006 implementation row
  `conditionally closed` → `closed` with this record as the controlling evidence
  and the §15 condition discharged; the workstream block updated.
- `plans/subsystems/delivery-roadmap.md`: Milestone 6 status, dependency graph,
  and §12 status table.
- `docs/ROADMAP.md`: the workstream subsection records M006 closed with the
  release-time condition discharged.

Performed in the same commit as this record.
