# Python Release Checklist

Pre-tag, local-only checks for the `eggress` Python package. This file does not
describe how to publish: publication happens only through the tag-triggered
`.github/workflows/publish-python.yml`. The authoritative procedure is
[`RELEASE_PROCESS.md`](../release/RELEASE_PROCESS.md).

## 1. Version lockstep

The workspace `Cargo.toml` is authoritative — not `pyproject.toml`. Every place
moves together:

- `Cargo.toml`: `[workspace.package]` `version` and every internal `=x.y.z` pin
  under `[workspace.dependencies]`
- `crates/eggress-python/pyproject.toml`
- `python-pproxy-compat/pyproject.toml`, including its `eggress==x.y.z` pin
- `python/pyproject.toml` and the `python/eggress/__init__.py` fallback, kept
  aligned although the preflight does not gate on them

```bash
scripts/release-preflight.sh --check-versions-only
```

## 2. Manifest validation

```bash
cargo test -p eggress-testkit manifest
```

Verifies `docs/parity/pproxy_capability_manifest.toml` is internally consistent and all
evidence levels match the status claims (`python3 scripts/validate_pproxy_parity_manifest.py --strict docs/parity/pproxy_capability_manifest.toml`).

## 3. Python tests pass

```bash
python -m pytest python/tests -q
```

All non-gated tests must pass.

## 4. Wheel smoke test

```bash
./scripts/test_wheel.sh
```

Builds a wheel, installs it in a clean venv, runs pytest, and verifies the
native module loads.

## 5. Source distribution smoke test

```bash
cd crates/eggress-python
maturin sdist --out ../../dist
```

Verify the sdist builds without error. Manual inspection:

```bash
tar tzf dist/eggress-*.tar.gz | head -20
```

Check that `crates/`, `python/`, and `pyproject.toml` are included.

## 6. pproxy oracle gated tests (if applicable)

Oracle tests auto-skip if pproxy is not installed; the legacy env var
`EGRESS_REQUIRE_PPROXY_ORACLE=1` is accepted but no longer required.

```bash
python -m pytest python/tests/test_pproxy_oracle.py -v
```

Run only if the pproxy oracle test harness is relevant to the release. These
tests verify Python API behavior against a frozen pproxy 2.7.9 snapshot.

## 7. Corrective closure checks (Phase 29-32)

The Phase 29-32 corrective closure added the following checks. Run them as
part of every release to prevent doc/test drift from regressing:

```bash
# Validate python_api_cases.toml schema (>= 50 cases, valid tiers)
cargo test -p eggress-testkit workspace_python_api_cases_are_valid

# Manifest references test names must exist in python/ or crates/
cargo test -p eggress-testkit manifest_test_names_exist

# Wheel smoke (build wheel, install in clean venv, verify imports come from wheel)
./scripts/test_wheel.sh

# Documented examples must run
python -m pytest python/tests/test_docs_examples.py -v
```

These checks catch:

- Missing test references in manifest entries
- Schema drift in `python_api_cases.toml`
- Source-tree shadowing during wheel install
- Documentation example breakage (every code block in `docs/PYTHON_BINDINGS.md`)

## 8. Metadata checks

- The classifiers in `crates/eggress-python/pyproject.toml` name every supported
  Python version, the development status, and the free-threading status.
- `readme` in `crates/eggress-python/pyproject.toml` points at a file that exists
  and renders on PyPI.

```bash
python -c "
import tomllib
with open('crates/eggress-python/pyproject.toml', 'rb') as f:
    cfg = tomllib.load(f)
print('readme:', cfg['project']['readme'])
print('classifiers:', len(cfg['project']['classifiers']))
"
```

## 9. Release notes

Add the version's section to `CHANGELOG.md` before tagging: new features, bug
fixes, behaviour changes, and any artifact-set change (for example a new wheel
family). A release that changes defaults or ships a new artifact family is not
ready without notes.

## 10. What not to do

- **Do not upload manually.** `maturin upload` and `twine upload` bypass the
  protected `pypi` environment and the OIDC trusted publisher. Publication is
  automated and fires on a `v*` tag.
- **There is no TestPyPI path.** The only `publish_target` option on
  `workflow_dispatch` is `pypi`, so a manual dispatch is a real production
  publication, not a rehearsal. Rehearse with the local gates above.
- **Do not attach wheels to a GitHub Release.** PyPI owns the Python wheels;
  `release-binaries.yml` owns the GitHub Release and attaches only the CLI
  archives, checksums, and installers.
- **Do not push a tag to test a workflow.** Tags are immutable release actions
  for both publish workflows.
