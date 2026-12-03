# ADR-0007: Python free-threaded support boundary

Status: accepted

Date: 2026-12-03

Decision owners: project maintainers

Related specification sections:

- `plans/000-long-term-specification.md` §2 (goals 6–7), §4 (invariants 9, 11)
- `plans/001-terminology-and-domain-model.md` §2 (Deployment forms)
- `plans/002-long-term-roadmap.md` (Phases 13–17, distribution/release maintenance)

Affected subsystem roadmaps:

- `plans/subsystems/delivery-roadmap.md` (§3 non-goals, §7 milestones, §12 status)

Related implementation plans:

- `plans/implementation/delivery/005-python-binding-concurrency-correctness.md`
- `plans/implementation/delivery/006-free-threaded-wheel-distribution.md`

## Context

`plans/subsystems/delivery-roadmap.md` §3 lists free-threaded Python as an
explicit non-goal, and `docs/ROADMAP.md` repeats that boundary for the closed
distribution campaign. That boundary no longer matches what the shipped
extension actually claims to CPython.

Since PyO3 0.28, `#[pymodule]` defaults to `gil_used = false`, so the
`_eggress` module sets the `Py_MOD_GIL_NOT_USED` slot without any annotation in
`crates/eggress-python/src/lib.rs`. A statement of thread-safety is therefore
already made on every import, whether or not a free-threaded wheel is published.
Measured on CPython 3.14.3 (free-threaded) with `eggress-1.0.12`:

```text
sys._is_gil_enabled() before import: False
after import eggress:                False
after service start/status/shutdown: False
```

The distribution side is disjoint from that claim. On the same interpreter,
`packaging.tags.sys_tags()` contains **0** plain `-abi3-` tags and 507
`-abi3t-` tags, so the published `cp39-abi3` wheel is not installable there:

```text
eggress-1.0.12-cp39-abi3-manylinux_2_28_x86_64.whl   compatible-on-3.14t: False
eggress-1.0.12-cp314-cp314t-manylinux_2_39_x86_64.whl compatible-on-3.14t: True
eggress-1.0.12-cp315-abi3t-manylinux_2_28_x86_64.whl  compatible-on-3.14t: False
```

The third row is a constructed filename used to probe the tag boundary; it is not
a published artifact. It confirms that `abi3t` does not cover 3.14t, consistent
with CPython documenting `abi3t` from 3.15.

Two consequences follow, and they point in opposite directions:

1. **Shipping nothing does not opt out.** An sdist install on a free-threaded
   host builds against that host interpreter, so abi3 is ignored and a
   version-specific extension is produced. That path was observed directly: a
   maturin build driven by the 3.14t interpreter emitted
   `eggress-1.0.12-cp314-cp314t-manylinux_2_39_x86_64.whl` and warned that
   "abi3 does not yet support CPython 3.14t ... artifacts will be
   version-specific". Users who build from source already run with the GIL off.
2. **Shipping a wheel turns an untested attestation into a supported one.**
   A published free-threaded wheel is a promise that the bindings behave under
   concurrency without the GIL, which is exactly the property that has not been
   verified.

The current state of that property, measured against the same build:

- The whole Python suite passes under a GIL-disabled interpreter: **2314 passed,
  115 skipped, 0 failed** (`python/tests` + `tests/compat`, 170.69 s).
- Two lifecycle methods that the documentation describes as safe from any
  thread raise `RuntimeError: Already borrowed` when callers overlap, because
  they take `&mut self` and then release the GIL. Reproduced on the first trial
  for two concurrent `shutdown()` calls and for `shutdown()` racing `status()`.
- In the GIL build, `close()` on an outbound stream while another thread is
  blocked in `read()` freezes the interpreter (faulthandler fired at its 10 s
  bound; the control run without the concurrent `close()` completed in 1.00 s).
  The lock/GIL cycle behind that freeze is inferred from the code, not measured.

The workspace sets `unsafe_code = "deny"`, and `crates/eggress-python` contains
no `unsafe` blocks. The attestation therefore cannot produce undefined
behaviour that Rust would not catch; the exposure is spurious exceptions and
contention defects, not memory unsafety. That materially lowers the risk of
keeping `gil_used = false` while the defects are fixed, and materially raises
the cost of publishing a wheel before they are.

## Decision drivers

- The thread-safety attestation is already emitted and cannot be un-emitted
  without changing behaviour for every free-threaded source install.
- A `cp39-abi3` wheel cannot serve a free-threaded interpreter at all; the
  question is which artifact family to add, not whether the current one suffices.
- `abi3t` (stable ABI for free-threaded builds) exists only from CPython 3.15
  and does not cover 3.14t, so it cannot be the sole answer for current
  free-threaded interpreters.
- Per-version wheels multiply the release matrix; the decision must bound that
  cost rather than let it grow implicitly.
- The repository's delivery invariants (version lockstep, manual-gated
  publication, exact artifact validation, never push tags casually) must not be
  weakened to accommodate a new family.

## Considered options

### Option A — Remain out of scope

Keep the non-goal, ship no free-threaded artifacts, leave `gil_used = false`.

Benefits: no new release surface; no matrix growth; no new support claim.
Costs: source installs on free-threaded hosts already run with the GIL off, so
the attestation is exercised but never tested, and the known contention defects
stay unfixed for those users. The non-goal also reads as "unsupported" while the
produced module attests the opposite. Failure mode: silent divergence between
documented scope and shipped behaviour.

### Option B — Version-specific `cp313t`/`cp314t` wheels only

Build one wheel per free-threaded CPython minor version, mirroring the existing
per-platform families.

Benefits: matches how the extension already builds; no new ABI concept; each
wheel is reproducible from a host interpreter of that version.
Costs: matrix growth proportional to free-threaded minor releases; every new
free-threaded Python requires a new build lane; no forward compatibility.
Failure mode: a free-threaded Python released between Eggress releases has no
wheel and silently falls back to a source build.

### Option C — Version-specific now, `abi3t` when 3.15 is a build baseline

Publish `cp313t`/`cp314t` version-specific wheels first, and adopt
`abi3t-py315` for 3.15 and newer when the maintainers add a 3.15 build lane.

Benefits: covers current free-threaded interpreters immediately; `abi3t` later
collapses the per-version growth for 3.15+; each step is independently
verifiable; the existing `abi3` family for GIL builds is untouched.
Costs: a transitional period with two free-threaded artifact shapes; the
validator must describe a mixed family table rather than a single tag pair.
Failure mode: if `abi3t` is adopted without build proof, the emitted tag may not
match the assumed tag, which is why the plan requires recording the tag each
build actually produces instead of hard-coding one.

### Option D — `gil_used = true` until the bindings are audited

Declare `#[pymodule(gil_used = true)]` so CPython re-enables the GIL at import
and warns.

Benefits: unambiguous, conservative, and trivially correct for any
free-threaded host today.
Costs: every free-threaded source install loses free-threading for the whole
process on import, including third-party code that has nothing to do with
Eggress. This is a functional downgrade applied to users who already have the
defect regardless, and it is not a fix.

## Decision

Select **Option C**, gated on the correctness milestone.

1. **The attestation stays `gil_used = false`.** The crate is `unsafe`-free and
   the workspace denies `unsafe`, so the attestation cannot yield undefined
   behaviour; the defects are logic-level and are fixed by
   `plans/implementation/delivery/005-python-binding-concurrency-correctness.md`.
   Option D is rejected because it penalises every free-threaded user of the
   process rather than repairing the bindings, and it would not remove the
   defects from source installs.
2. **Free-threaded artifacts are version-specific first.** `cp313t` and
   `cp314t` wheels are added as a separate family in the existing publish
   matrix. The `cp39-abi3` family remains the only family for GIL builds and is
   not replaced or narrowed.
3. **`abi3t` is adopted only when a 3.15 build lane exists**, and its wheel tag
   is taken from build output rather than assumed. The plan requires a recorded
   build proof per family before the artifact validator is changed.
4. **No free-threaded wheel is published before the correctness milestone is
   closed.** Distribution readiness does not precede binding correctness.
5. **Ownership stays with Delivery.** No protocol, relay, transport, or compat
   claim changes; `python-pproxy-compat` and the `pproxy` namespace boundary are
   unaffected.

Adopting this decision amends the `delivery-roadmap.md` §3 non-goal and the
matching `docs/ROADMAP.md` sentence; the historical wording stays visible with a
pointer to this record rather than being deleted.

## Consequences

### Positive

- The attestation becomes a tested property instead of an accident of the PyO3
  default.
- The contention defects are fixed for GIL users too; the `close()`/`read()`
  freeze is a live bug in the currently published wheel.
- Free-threaded source installs stop being an unqualified path.
- `abi3t` is available later without renegotiating the boundary.

### Negative

- Release matrix growth and a second artifact shape to validate and smoke.
- A transitional period where 3.13t/3.14t need version-specific wheels and 3.15+
  may use `abi3t`.

### Neutral or deferred

- Whether `cp313t` wheels are worth building at all is a maintainer call; the
  community free-threading guide recommends focusing on 3.14+. The plan treats
  3.13t as optional and requires per-family build proof.
- Windows and macOS free-threaded builds are unverified in this audit.

## Compatibility and migration

- `requires-python = ">=3.9"` is unchanged; free-threaded wheels carry their own
  tags and do not affect GIL-build resolution.
- Existing `cp39-abi3` wheels remain installable on 3.9–3.15 GIL builds exactly
  as today.
- No Python or Rust API changes are implied. The correctness milestone is
  behaviour-preserving except where it removes spurious `Already borrowed`
  errors and makes `close()` interrupt a pending `read()`.
- The sdist stays the fallback for interpreters without a wheel; its behaviour
  on free-threaded hosts becomes a documented, supported path rather than an
  accidental one.

## Security and reliability implications

- No credential, secret, or redaction behaviour changes.
- Contention semantics are the subject of the milestone: `close()` must not
  block the interpreter, and lifecycle methods must be idempotent under
  concurrent callers.
- Free-threaded builds remove the GIL as an implicit serializer, so every
  binding-level lock ordering becomes load-bearing; the plan requires that no
  `std` lock is held across `Python::detach`.
- Publication remains manual-gated; this decision authorises no tag or release.

## Verification

- Correctness milestone closure with the deadlock and `Already borrowed`
  regressions proven to fail before and pass after.
- A build proof per wheel family recording the exact emitted filename and tag.
- A free-threaded CI lane that installs the built wheel and asserts
  `sys._is_gil_enabled()` is `False` after import, then runs the Python suite.
- Artifact validation that enumerates the complete expected set exactly and
  fails on missing, duplicate, or unexpected families.

## Supersession

None. This record amends the free-threaded Python non-goal in
`plans/subsystems/delivery-roadmap.md` and the matching sentence in
`docs/ROADMAP.md`; it supersedes neither.
