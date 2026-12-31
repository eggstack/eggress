# CI and Verification Policy

This document is the source of truth for repository verification. It supersedes older phase-completion documents and workflow descriptions that treated every available check as a mandatory gate.

## Policy

Egress uses deliberately small hosted CI. GitHub Actions is a smoke signal for ordinary development, not a release engine, compatibility evidence archive, or substitute for focused local testing.

The repository has four hosted release and smoke workflows:

- `.github/workflows/ci.yml`: one Ubuntu Rust job running format, Clippy, the default workspace test suite, bounded optional-compat and embed/outbound feature-boundary compile checks, a required local OpenSSH embed runtime regression, and fuzz-target compilation. The job installs `openssh-server` immediately before that runtime gate. A second `updater-matrix` job (ubuntu/macos/windows) runs `cargo test -p eggress-cli --locked --bin eggress update::` plus the `release_contract` / `cli_exit_codes` suites. A third `advisories` job installs a pinned `cargo-deny` (`cargo install cargo-deny --locked --version 0.19.0`) and runs `cargo deny --workspace check`. A fourth `pqc-matrix` job (ubuntu/macos/windows) exercises the opt-in shared hybrid TLS (`pqc`) transport features: dependency-boundary checks that stock `full` and `slim` graphs stay free of `eggnet-tls`/`aws-lc-*`/`cmake`, strict and legacy TCP TLS, QUIC/H3, outbound required-hybrid tests, feature-boundary checks, and Clippy.
- `.github/workflows/python-test.yml`: two path-scoped Ubuntu jobs for the Python binding and compatibility packages: a Python 3.12 smoke, and a Python `3.14t` lane that builds the wheel against the free-threaded interpreter, asserts `sys._is_gil_enabled()` is `False` before and after import, and runs the same `python/tests` + `tests/compat` suite with the GIL disabled.
- `.github/workflows/publish-python.yml`: a real release path, not a smoke job. It fires on every `v*` tag push, validates the tag against the workspace version, builds ten `cp39-abi3` wheel families (Linux x86_64/aarch64/armv7l GNU + musl, macOS x86_64/arm64, Windows x86_64/ARM64) plus one version-specific `cp314-cp314t` free-threaded family (Linux x86_64 GNU, built in the PyPA manylinux_2_28 image) and an sdist, smoke-tests them (native per-platform smokes, musl/ARMv7 execution smokes, exhaustive 3.9–3.15 compat smoke on Linux x86_64, and a 3.14t smoke that asserts the GIL stays disabled), and publishes to PyPI through the protected `pypi` GitHub environment (the only manual `publish_target` option is `pypi`, so a dispatch is a real publication).
- `.github/workflows/release-binaries.yml`: a real release path, not a smoke job. It fires on every `v*` tag push (or manual dispatch against an existing tag), validates the tag with `scripts/release-preflight.sh`, then runs the dependency advisory gate (`cargo deny --workspace check`) so a tag cannot ship with an unreviewed advisory, builds the five canonical `eggress-cli` target archives with default features, smoke-tests both executables natively, and creates/updates the GitHub Release with archives, SHA-256 sidecars, and installers. Ordinary CI never builds this matrix.

Three additional temporary frozen-candidate rehearsal workflows exist for the 1.0.14 cycle only: `.github/workflows/egg14-frozen-packages.yml`, `.github/workflows/egg14-frozen-python.yml`, and `.github/workflows/egg14-frozen-binaries.yml`. Each is branch-triggered (the `work/release-prep-1.0.14-rehearsal` and `work/release-prep-1.0.14-binary-rehearsal` branches), pins `ref: 22484b1ee792c20da9115bd11443d3af17c24069`, runs with `contents: read`, and only uploads artifacts; none of them can publish, create/update a GitHub Release, or push tags. Their rehearsal runs were green (`52695612481` crates dry-run, `52695612398` Python, `52695673120` CLI artifacts) and they are rehearsal scaffolding, not release paths.

There are no crates-publishing workflows or mandatory compatibility-evidence uploads. Ordinary CI includes the updater matrix and the shared PQC transport matrix on Linux, macOS and Windows (`pqc` is an opt-in feature, not a default build). Pushing a version tag is a release action; ordinary pushes never publish anything.

## Routine development

Use the narrowest local command that exercises the code being changed. Examples:

```bash
cargo test -p eggress-routing
cargo test -p eggress-runtime retry_fallback
cargo test -p eggress-cli --test cli_exit_codes
```

Formatting should normally be applied locally before commit:

```bash
cargo fmt --all
```

A routine change does not require security audits, cross-platform matrices, ignored interoperability suites, benchmark runs, parity-report regeneration, or completion-evidence documents unless the change directly affects those areas.

## Before merge

For a normal Rust change, the expected broad local check is:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
```

### Lint policy

`[workspace.lints]` in the root `Cargo.toml` is the single source of lint policy.
Every crate opts in with `[lints] workspace = true`, and `unsafe_code` is denied
workspace-wide. The clippy baseline is `clippy::all` plus the house-style set
below, so the gate above means "the whole chosen set is enforced", not "the
default set happens to pass".

```toml
[workspace.lints.clippy]
all = { level = "warn", priority = -1 }

uninlined_format_args = "warn"
redundant_closure_for_method_calls = "warn"
manual_let_else = "warn"
match_same_arms = "warn"
items_after_statements = "warn"
ptr_arg = "warn"

missing_errors_doc = "allow"
missing_panics_doc = "allow"
must_use_candidate = "allow"
```

A lint is either enforced in that block or excluded there with a reason; it is
never silenced at a call site, and the tree carries no `#[allow]` added for a
gate. Adding a lint means landing its fixes in the same change, because the gate
cannot go green otherwise.

Excluded deliberately:

- `format_push_string` (~226 sites) is a `restriction` lint whose suggested fix
  rewrites `out.push_str(&format!(..))` as `let _ = write!(out, ..)`. The rendered
  output is identical, so the trade is a discarded `Result` at every site for no
  behavioural gain.
- `redundant_continue` is not a clippy lint. Its equivalent, `needless_continue`,
  is already part of `clippy::all`.

The three documentation lints are allowed rather than left implicit: requiring an
`# Errors` section on every fallible public function and `#[must_use]` on every
candidate would add roughly 1,600 annotations that restate the signature, so the
choice stays with the author.
The Ubuntu Rust job additionally runs bounded compile-only gates for
product-relevant optional compatibility features that the default `full`
group intentionally leaves off. It is compile verification, not a second
full test suite, and it deliberately excludes the insecure/test-only
`insecure-quic` combination:

```bash
cargo check -p eggress-cli --locked --no-default-features \
  --features slim \
  --bins
```

The same job checks the listener-free embed feature boundary without a
Cartesian matrix:

```bash
cargo check -p eggress-embed --locked --no-default-features --features ssh
cargo check -p eggress-embed --locked --no-default-features --features pproxy-compat
cargo check -p eggress-embed --locked --no-default-features --features ssh,pproxy-compat
```

The same job checks the direct outbound crate boundary, including the `udp`
slice that the default workspace test run leaves uncompiled:

```bash
cargo check -p eggress-outbound --locked --no-default-features
cargo check -p eggress-outbound --locked --no-default-features --features pproxy-compat
cargo check -p eggress-outbound --locked --no-default-features --features ssh
cargo check -p eggress-outbound --locked --no-default-features --features ssh,pproxy-compat
cargo check -p eggress-outbound --locked --no-default-features --features udp
```

The `pqc-matrix` job exercises the opt-in shared hybrid TLS feature on Ubuntu,
macOS and Windows. Its dependency-boundary and test checks are:

```bash
! cargo tree --locked -p eggress-cli -e normal,build | grep -E '(eggnet-tls|aws-lc-rs|aws-lc-sys|cmake) v'
! cargo tree --locked -p eggress-cli --no-default-features --features slim -e normal,build | grep -E '(eggnet-tls|aws-lc-rs|aws-lc-sys|cmake) v'
cargo tree --locked -p eggress-transport-tls --features pqc -e normal,build | grep -F 'eggnet-tls v0.2.7'
cargo test --locked -p eggress-transport-tls --features pqc --test shared_pqc_tcp
cargo test --locked -p eggress-transport-quic --features pqc --test legacy_provider
cargo test --locked -p eggress-transport-quic --features pqc,insecure-quic --lib tests::strict_quic_accepts_only_hybrid_for_h3_alpn -- --exact
cargo test --locked -p eggress-protocol-h3 --features pqc h3_connect_round_trips_over_authenticated_strict_hybrid_quic
cargo test --locked -p eggress-outbound --features pqc,toml,pproxy-compat,udp,ssh,extended --lib required_hybrid
cargo check --locked -p eggress-outbound --no-default-features --features pqc
```

The same job also runs Clippy over the four `pqc` feature boundaries
(`eggress-transport-tls --features pqc`, `eggress-transport-quic --features
pqc,insecure-quic`, `eggress-protocol-h3 --features pqc`, and
`eggress-outbound --features pqc,toml,pproxy-compat,udp,ssh,extended`) with
`--all-targets -- -D warnings`. The full grep assertions live in the workflow.

The same Ubuntu job then provisions `openssh-server` and runs the listener-free
facade regression with fixture setup failures required to fail:

```bash
EGRESS_REQUIRE_OPENSSH_TESTS=1 cargo test -p eggress-embed --locked \
  --no-default-features --features ssh,pproxy-compat \
  --test ssh -- --nocapture
```

For a Python-facing change, also build the extension and run the relevant Python tests:

```bash
python3 -m venv .venv
.venv/bin/python -m pip install "maturin>=1.0,<2.0" pytest "pytest-asyncio>=0.23,<1" "cryptography>=42,<47"
(cd crates/eggress-python && ../../.venv/bin/maturin develop)
.venv/bin/python -m pip install --no-deps ./python-pproxy-compat
.venv/bin/python -m pytest python/tests tests/compat -q
```

A focused test may be sufficient during iteration. The broad workspace check is expected before merging a substantial change, not after every edit.

## Specialized checks

Run these only when their trigger condition applies:

| Check | Trigger |
|---|---|
| `cargo deny --workspace check` | Dependency, feature, or license-policy changes; release preparation; CI `advisories` job and release preflight |
| `cargo audit --ignore RUSTSEC-2023-0071` | Dependency changes; release preparation |
| optional-compat compile gate above | SSH, QUIC/H3, SSR/`pproxy-legacy`, legacy-crypto, or daemon code paths |
| shared PQC transport matrix (`pqc` feature) | Hybrid TLS, TLS/QUIC provider selection, or outbound required-hybrid changes; CI `pqc-matrix` job |
| pproxy differential/oracle suites | Compatibility behavior, manifests, URI translation, or pproxy namespace changes |
| Shadowsocks external interoperability | Shadowsocks wire-format, cipher, or relay changes |
| strict closure audit | Explicit compatibility-certification work |
| benchmarks, load, soak, or fuzzing | Performance, concurrency, parser, or hardening work |
| cross-platform local/hosted checks | Platform-specific code or release preparation |

The commands remain documented in `docs/TESTING.md`, `docs/DIFFERENTIAL_TESTING.md`, and `AGENTS.md`. Their existence does not make them routine merge gates.

The advisory gate runs `cargo deny --workspace check`, not a bare `cargo deny check`: the root manifest is the `eggress-bench` package (not a virtual manifest), so a root-only graph silently omits `eggress-cli` — and with it `eggup-archive -> zip` — and prints a misleading `advisories ok`. `deny.toml` sets `[graph] all-features = true` so dependencies outside the default graph (the `zip` subtree) and the default-graph `russh`/QUIC-H3 crates are scanned as well. It also wrapper-restricts `aws-lc-sys` under `aws-lc-rs` and `cmake` under `aws-lc-sys`, so the opt-in `pqc` backend cannot introduce native build dependencies elsewhere. `deny.toml` carries seven commented `zip 6.0.0` ignores plus one commented `chrono`/`russh-util` ignore (unmaintained only, reached through the default `ssh` path); add nothing to that list without the same owner/removal-condition treatment.

## Evidence and completion records

Ordinary implementation work requires a clear commit message and passing relevant tests. It does not require generated parity reports, uploaded workflow artifacts, large completion documents, screenshots, or copied command transcripts.

Compatibility claims must still be backed by the applicable oracle or interoperability suite. Evidence should be generated when a claim changes or a release is being evaluated, not on every push.

## Release boundary

Rust crates.io publication is entirely manual: the release operator runs local checks and `cargo publish` in dependency order. See `docs/release/RELEASE_PROCESS.md`.

The exceptions to "no publishing automation" are the two tag-triggered release paths: pushing a `v*` tag triggers `publish-python.yml` (PyPI wheel/sdist via the protected `pypi` environment) and `release-binaries.yml` (prebuilt CLI archives + GitHub Release). Both hard-fail on a tag/version mismatch, so a tag push must always be a deliberate release act. GitHub Actions still does not publish crates, push container images, or duplicate the ordinary suite inside release jobs. See `docs/release/RELEASE_PROCESS.md`.

## Design rationale

The previous apparatus duplicated compilation and linting across multiple workflows, ran operating-system and Python-version matrices for routine changes, installed external implementations on every push, generated evidence artifacts continuously, and repeated the same gates inside release automation. That increased latency and maintenance without proportionate correctness benefit.

The lean policy preserves the highest-value invariant checks while moving expensive or environment-sensitive verification to the point where it is technically relevant.
