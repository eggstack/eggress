---
name: release
description: Cutting a release: version lockstep, release-candidate verification, PyPI publication, the prebuilt CLI archives on GitHub Releases, and optional crates.io publication. Load before any version bump, tag push, or publish step.
---

# Release Process

## When to use
Use when cutting a new release — bumping versions, verifying the release candidate, publishing Python packages to PyPI, publishing prebuilt CLI binaries to GitHub Releases, and optionally publishing Rust crates to crates.io.

## Version convention

Default bump is **+0.0.1** (patch). Use +0.1.0 (minor) or +1.0.0 (major) only when explicitly requested.

Current version locations — all must be moved in lockstep:

| File | Field | Notes |
|------|-------|-------|
| `Cargo.toml` (workspace) | `[workspace.package]` `version` | Authoritative workspace version |
| `Cargo.toml` (workspace) | every internal `=x.y.z` pin under `[workspace.dependencies]` (27 entries; `eggress-python` has no workspace pin) | Required for crates.io resolution |
| `crates/eggress-python/pyproject.toml` | `project.version` | Python wheel |
| `python-pproxy-compat/pyproject.toml` | `project.version` (+ its `eggress==x.y.z` dependency pin) | Opt-in compat distribution |

Notes:
- `crates/eggress-python/Cargo.toml` uses `version.workspace = true`; it has no independent version.
- `python/pyproject.toml` is a local dev convenience that currently hardcodes the same version; keep it aligned on bump (it is intentionally outside the preflight gate, which checks only the workspace, `crates/eggress-python/pyproject.toml`, and `python-pproxy-compat/pyproject.toml`). The Python fallback `__version__` in `python/eggress/__init__.py` and the path-package versions recorded in the standalone `fuzz/Cargo.lock` are also ungated; keep them aligned (refresh the fuzz lock with `cargo check --manifest-path fuzz/Cargo.toml --bins`, then verify with `--locked`).
- The publish workflow hard-fails if a pushed tag does not match the workspace version.

## Release steps

### 1. Determine the new version

```bash
# Read current version from workspace Cargo.toml
grep '^version' Cargo.toml | head -1
```

Increment by +0.0.1 unless the user specifies otherwise.

### 2. Update all version files

Use `sed` or manual edits to update every version location listed above. Verify all files match:

```bash
rg -n '1\.<old>' Cargo.toml crates/eggress-python/pyproject.toml python-pproxy-compat/pyproject.toml
```

### 3. Verify the release candidate

Run the broad local gate on the release commit:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
```

Run dependency checks (release inputs are changing):

```bash
cargo deny --workspace check
cargo audit --ignore RUSTSEC-2023-0071
```

For Python-facing releases, also verify the Python build:

```bash
python3 -m venv .venv-release
.venv-release/bin/python -m pip install --upgrade pip
.venv-release/bin/python -m pip install "maturin>=1.0,<2.0" pytest "pytest-asyncio>=0.23,<1" "cryptography>=42,<47"
(cd crates/eggress-python && ../../.venv-release/bin/maturin develop)
.venv-release/bin/python -m pytest python/tests tests/compat -q
```

### 4. Commit the version bump

```bash
git add -A
git commit -m "release: bump version to v<new_version>"
git push origin main
```

### 5. Verify the release-only Python workflow

The authoritative workflow is `.github/workflows/publish-python.yml`. It is
release-only and bounded to eleven wheels plus one sdist: ten `cp39-abi3`
families (Linux x86_64/aarch64/armv7l GNU + musllinux x86_64/aarch64/armv7l,
macOS x86_64/arm64, Windows x86_64/ARM64) and one free-threaded
`cp314-cp314t` wheel for Linux x86_64 GNU. GNU wheels use the manylinux floor
declared per matrix entry (2014 for x86_64/aarch64, 2_28 for armv7l — never an
invented armv7l manylinux2014 tag, and 2_31 has no maturin-action container); musl wheels use `musllinux_1_2`. The
free-threaded wheel is built inside `quay.io/pypa/manylinux_2_28_x86_64` with an
explicit `--interpreter`, because `PyO3/maturin-action` has no interpreter
input and without one maturin emits a `cp39-abi3` wheel from a 3.14t
interpreter. The
collector (`scripts/validate_release_artifacts.py`, `packaging`-based)
enumerates both families keyed by interpreter/ABI tag and platform, and fails
on missing targets, duplicate targets, an unapproved tag pair (including
`cp315-abi3t`, which no build here produces), unapproved platforms,
debug artifacts, or an unexpected sdist. Its installed-artifact smoke is
`scripts/release_artifact_smoke.py`, which imports both `eggress` and top-level
`pproxy`, starts a port-0 service, checks readiness/bound addresses, shuts it
down, and checks readiness is false. The `free-threaded-smoke` job installs the
3.14t wheel on a GIL-disabled interpreter, asserts `sys._is_gil_enabled() is
False`, and asserts the `cp39-abi3` wheel does not resolve there.

Manually dispatch the workflow with `publish_target=pypi` (the only manual
option; there is no TestPyPI path — it was removed because TestPyPI has no
usable trusted publisher for this repo). A dispatch is a real publication, not a
dry run: `build-free-threaded-wheel` and `free-threaded-smoke` cannot be
exercised without a dispatch or a tag, so their first execution is release-time
verification. Confirm every build, collection,
wheel smoke, compatibility-range smoke, sdist smoke, and publish job succeeds.
Record the run URL and artifact filenames in the corrective plan before
production use. Do not push a production tag solely to test the workflow.

### 6. Publish Python package + CLI binaries (tag push)

Push a version tag to trigger both release workflows (`publish-python.yml`
and `release-binaries.yml`):

```bash
git tag -a v<new_version> -m "Release v<new_version>"
git push origin v<new_version>
```

The Python workflow builds prebuilt wheels for Linux (x86_64, aarch64, armv7l; GNU + musl), macOS (x86_64, arm64), and Windows (x86_64, ARM64), plus one source distribution, then publishes to PyPI via OIDC trusted publishers. Production publication enforces version coherence and fails on existing versions rather than skipping. Ordinary CPython 3.9–3.15 is covered by one `cp39-abi3` artifact per platform (3.15 RC-qualified); free-threaded CPython 3.14 installs the `cp314-cp314t` wheel on Linux x86_64 and falls back to the sdist elsewhere.

The binary workflow (`release-binaries.yml`) validates the tag with `scripts/release-preflight.sh`, builds the five canonical `eggress-cli` archives with default features (`eggress`+`pproxy` per archive), smoke-tests `eggress version` / `pproxy --version` natively, and creates/updates the GitHub Release with archives, SHA-256 sidecars, and `packaging/install.sh` / `packaging/install.ps1`. It never publishes crates.io packages and never reruns the ordinary suite.

Verify publication:
- Check the workflow runs: `gh run list --workflow=publish-python.yml --limit=1` and `gh run list --workflow=release-binaries.yml --limit=1`
- Verify on PyPI: `curl -s https://pypi.org/pypi/eggress/<new_version>/json | python -m json.tool | head -5`
- Verify the GitHub Release: `gh release view v<new_version> --json assets --jq '.assets[].name'`
- Smoke the public installer against the new release (see `docs/INSTALLATION.md`).
- From a binary install of the new release, `eggress update` must report already-latest and change nothing; `eggress update` is the same verified-asset path the release workflow smoke-tests (`eggress version` / `pproxy --version` agreement).

Before tagging, validate lockstep versions locally:

```bash
./scripts/release-preflight.sh --check-versions-only
bash packaging/tests/test-install.sh
```

### 7. Publish Rust crates to crates.io (manual)

Crates.io publication is operator-driven; no workflow publishes crates. All
internal crates carry crates.io metadata and are publishable. The publish
order is derived from `cargo metadata` on every run (never from a
hand-maintained tier list), and registry throttling is handled with bounded
reactive backoff rather than fixed sleeps:

```bash
# List the metadata-derived order
python3 scripts/publish-crates.py --list

# Verify without uploading (workspace package check + registry state)
python3 scripts/publish-crates.py --dry-run

# Publish with resume support (skips already-published versions)
python3 scripts/publish-crates.py --execute
```

`scripts/publish-remaining.sh` is only a thin compatibility wrapper around
the same helper. The normal path never passes `--no-verify` or
`--allow-dirty`. If publication stops midway, rerun `--execute`: it
recomputes the graph, re-verifies versions, and continues with the first
unpublished dependency-ready package. Never overwrite an already-published
version; roll forward instead.

For a single-crate release, publish manually in dependency order (top-level
facades such as `eggress-cli` last):

```bash
cargo publish --dry-run -p eggress-cli
cargo publish -p eggress-cli
```

Verify:
```bash
cargo install eggress-cli --version <new_version> --locked --root /tmp/eggress-release-check
/tmp/eggress-release-check/bin/eggress version
/tmp/eggress-release-check/bin/pproxy --version
/tmp/eggress-release-check/bin/pproxy --help
```

## Roll-forward policy

Crates.io versions are immutable. For a defective release:
1. Yank the affected version when appropriate.
2. Fix the defect.
3. Increment the version.
4. Repeat verification and publish.

Do not delete or retag an existing version to simulate replacement.

## Troubleshooting

### Python publish workflow didn't trigger
- Ensure the tag matches `v*` pattern (e.g., `v1.0.2`)
- The workflow hard-fails if the tag does not equal the workspace version
- Check that the protected `pypi` environment exists in repo settings
- Verify trusted publisher configuration on PyPI matches: repo `eggstack/eggress`, workflow `publish-python.yml`

### Binary release workflow didn't trigger / failed early
- Same tag rule: the tag must be `vX.Y.Z` and equal the workspace version; run `./scripts/release-preflight.sh --tag v<version>` on the tagged commit to reproduce
- Manual dispatch requires an existing tag input and validates it identically; it never synthesizes an untagged release
- The workflow builds from the tag commit, never from the default-branch head; fetch tags and check out the exact tag locally to reproduce
- A mismatched `python-pproxy-compat` `eggress==` pin or internal `=x.y.z` pin fails preflight before any matrix build
- The assemble job refuses incomplete artifact sets (all five archives + checksums required) and re-verifies each SHA-256 before `gh release upload`
- Installer logic is exercised without production releases via `bash packaging/tests/test-install.sh` (file:// fixtures)

### Maturin build fails in CI
- Ensure `rust-toolchain.toml` specifies a valid toolchain
- Check that the workflow uses `dtolnay/rust-toolchain@stable`

### crates.io publish fails
- Throttling (HTTP 429) backs off with a bounded budget honoring any registry-supplied retry delay, then stops with instructions to rerun `--execute` (resume skips already-published versions)
- Wait for index propagation between dependent publishes; the helper confirms visibility before moving to dependents
- Use `python3 scripts/publish-crates.py --dry-run` to diagnose packaging/graph issues
