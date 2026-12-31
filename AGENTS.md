# AGENTS.md

Rust-native, embeddable multi-protocol proxy framework and CLI. Target: at least full
functional parity with Python `pproxy==2.7.9` (the oracle pin), with parity features in the
default build. Parity is never inferred from names or shapes; evidence rules still apply.

## Layout

28 crates in `crates/`, plus the root `eggress-bench` package (Criterion benches in
`benches/`).

- `eggress-relay` — leaf byte-relay engine.
- Foundation — `eggress-core`, `eggress-uri`, `eggress-config`, `eggress-routing`,
  `eggress-metrics`.
- `eggress-outbound` — listener-free chain execution: concrete hops, executor factory,
  shared classifier, `OutboundConnector`.
- Services — `eggress-server`, `eggress-runtime`, `eggress-admin`, `eggress-udp`,
  `eggress-system-proxy`.
- Protocols — `eggress-protocol-{http,socks,shadowsocks,trojan,websocket,raw,reverse,h3}`.
- Transports — `eggress-transport-{tls,ssh,quic}`.
- Facades — `eggress-cli` (installs both `eggress` and `pproxy`), `eggress-embed`
  (full-service facade; its `outbound` module re-exports `eggress-outbound`),
  `eggress-python`, `eggress-pproxy-compat`.
- Test support — `eggress-testkit`.

- `python/eggress` is the canonical Python package. Only `python-pproxy-compat/` may own
  the top-level `pproxy` namespace: never alias `pproxy` from `eggress`, and never install
  upstream `pproxy` beside `eggress-pproxy-compat`.
- Start subsystem work at `architecture/overview.md`, the index into the per-component deep
  dives, rather than re-deriving layout from source. Task→deep-dive: CLI/ops → `cli.md`
  (+`admin.md`, `metrics.md`, `system-proxy.md`); protocols/transports → `protocols-*.md`
  and `transports-*.md`; outbound chains → `outbound.md` (+`server.md` for listener
  sessions, `embed.md` for the facade); byte relay → `relay.md` (+`core.md` for the legacy
  facade); embedding → `embed.md` and `python-bindings.md`; compat claims →
  `pproxy-compat.md`; config/reload/lifecycle → `config.md` and `runtime.md`; UDP/reverse →
  `udp.md` and `protocols-reverse.md`; verification → `testing-and-tooling.md`. That is the
  only architecture tree; retired material is under `plans/archive/superseded-docs/`.
- Skills live in `.skills/`, mirrored by symlink into `.agents/skills/` and
  `.opencode/skills/` (add a skill there plus a symlink in each mirror). Each carries
  `name` and `description` frontmatter describing when to load it, checked by
  `python3 scripts/check_skill_frontmatter.py`. Start with `rust-proxy-dev`, `cli-ops`,
  `embed-outbound`, `testing` or `python-bindings`; reach for `security-dev`,
  `config-reload`, `routing-rules`, `udp-protocol`, `advanced-transports`,
  `reverse-proxy` or `release` when the task is specific to those areas.
- `plans/` (see `plans/README.md`) follows codegg-style conventions: canonical `000`–`003`,
  `registry.md` as the control surface, and `adrs/`, `subsystems/`, `implementation/`,
  `closure/`, `archive/` (pre-transition flat records under `archive/phase-records/`). An
  implementation handoff is active only when both `plans/registry.md` and `docs/ROADMAP.md`
  register it.
- Authority order is in `docs/README.md`. When two documents disagree: the parity
  manifest and `docs/parity/PPROXY_PRACTICAL_COMPATIBILITY_MATRIX.md` are the compatibility
  contract, `docs/CI_STATUS.md` the verification policy, `docs/TESTING.md` the suite
  inventory, `docs/ROADMAP.md` the roadmap, and `architecture/` the architecture reference.
- `eggress-embed::outbound::OutboundConnector` (facade over `eggress-outbound`, the single
  implementation authority) owns listener-free chain execution state, including the SSH
  session cache when `ssh` is enabled: native/TOML uses verified known-hosts policy, while
  `from_pproxy_uri()` uses compatibility host-key behaviour only with both `ssh` and
  `pproxy-compat`.
- `docs/RUST_API.md` maintains public-surface classification and representative
  compatibility contracts. That is documentation and qualification only: it does not
  authorize hiding, moving, renaming, or signature-changing an already-published item.
- Workspace is at `1.0.14` (prepared, unpublished). The previous `1.0.13` was
  published 2026-12-08 to PyPI, crates.io and GitHub Release with five CLI
  archives; `v1.0.12` was published 2026-10-08. Archive phase-records under
  `plans/archive/` predate publication and keep "prepared, unpublished" wording as
  provenance: do not "fix" them or read them as current release state.

## Verify

Narrowest test first; the broad gate only before merging substantial Rust changes.

```bash
cargo test -p eggress-routing
cargo test -p eggress-runtime retry_fallback
cargo test -p eggress-cli --test cli_exit_codes
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
```

- `eggress-cli` and `eggress-embed` default `full`, which is the parity build: `ssh`,
  `quic`, `pproxy-legacy`, `legacy-crypto` and (CLI only) `pproxy-daemon`. Those are the
  features the 1.0.13 and later archives carry; the published `v1.0.12` archives
  predate that default and carry the reduced (`slim`) set. After touching those
  paths also run `cargo check -p eggress-cli --locked --no-default-features
  --features slim --bins`, plus
  the no-default slice for whichever feature changed. Never substitute `--all-features`:
  it drags in the test-only `insecure-quic` feature.
- `eggress-embed` feature-boundary changes also need the no-default `ssh`, `pproxy-compat`
  and `ssh,pproxy-compat` compile slices, plus the required OpenSSH regression against the
  last of those, with `EGRESS_REQUIRE_OPENSSH_TESTS=1` (exact command in
  `docs/CI_STATUS.md`). That fixture may skip only when OpenSSH tools are genuinely
  unavailable; CI installs `openssh-server` and requires it.
- `eggress-outbound` feature-boundary changes also need the no-default base plus the `toml`,
  `pproxy-compat`, `ssh`, `ssh,pproxy-compat` and `udp` slices; exact commands are in
  `docs/CI_STATUS.md`.
- Shared hybrid TLS is opt-in via `pqc` on the TLS/QUIC/H3/outbound crates, not in
  `full`/`slim`; default CLI and Python artifacts stay `eggnet-tls`-free and ring-only.
  Touching `pqc` or required-hybrid outbound paths requires the shared PQC matrix commands
  in `docs/CI_STATUS.md`.
- Python-facing changes: `(cd crates/eggress-python && ../../.venv/bin/maturin develop)`
  after creating `.venv` with `maturin>=1.0,<2.0`, `pytest`, `pytest-asyncio>=0.23,<1` and
  `cryptography>=42,<47`; also `pip install --no-deps ./python-pproxy-compat`. Always run
  pytest from the repository root, because `pytest.ini` forces `--import-mode=importlib` so
  `python/eggress` cannot shadow the built `_eggress` extension. Target:
  `.venv/bin/python -m pytest python/tests tests/compat -q`.
- `fuzz/` is a standalone workspace: `cargo check --manifest-path fuzz/Cargo.toml --bins`.
  Workspace commands do not cover it.
- Performance qualification is informational, not a CI threshold: `cargo bench --bench
  tcp_relay`, `route_match`, `udp_relay`, `tls_setup` and `http_connect_upstream`. Record
  the host, toolchain and profile for any before/after comparison. Do not change the
  compatibility facade's 64 KiB relay buffer or add UDP pooling without evidence.
- External suites are opt-in because they install and launch outside implementations; run
  them only when the claim changed. The oracle is resolved from `$EGRESS_ORACLE_PYTHON`,
  then `$EGRESS_PYTHON_BIN`, then discovery; prebuilt venvs `.venv-oracle` and
  `.venv-pproxy-279` already exist at the root:

```bash
EGRESS_REQUIRE_EXTERNAL_INTEROP=1 cargo test -p eggress-cli --test differential_pproxy -- --ignored --test-threads=1
EGRESS_REQUIRE_SHADOWSOCKS_INTEROP=1 cargo test -p eggress-cli --test interoperability_shadowsocks -- --ignored --test-threads=1
```

- Dependency changes and release prep only: `cargo deny --workspace check` and
  `cargo audit --ignore RUSTSEC-2023-0071`. Do not run audits, OS matrices, ignored
  interop, benches, soak, fuzz or parity-report generation for unrelated changes.
- Documentation changes: `scripts/check_doc_links.py` and
  `scripts/check_skill_frontmatter.py`, tested under `tests/scripts/`.

## Invariants agents miss

- Redact credentials and secret-bearing URIs before logging, in diagnostics, or in evidence.
- Box streams at protocol and transport boundaries; never leak a generic stream type
  upward. Validate protocol and transport composition before execution. Unsupported
  transports and roles fail closed with structured diagnostics, never a silent fallback.
- When listener-free TCP callers need socket metadata, capture it from the established
  `TcpStream` before boxing and carry it beside the `BoxStream`; chain metadata describes
  the actual first-hop TCP socket. Never re-resolve a hostname just to report metadata, and
  keep address-lookup failure observational.
- Reusable SSH and H2 physical transports are policy-scoped. Nested hops are unpooled;
  hop-zero reuse stays inside its SSH cache or shared TLS-policy scope. An explicit
  `local_bind` disables hop-zero SSH/H2 reuse; explicit insecure H2 is unpooled. Chain H2
  registries are keyed by TLS client-config object identity, not the process-global
  compatibility registry. Full rules: `architecture/outbound.md` and
  `architecture/transports-ssh-quic-h3.md`.
- ALPN adaptation goes through `eggress_transport_tls::client_config_with_alpn`, which
  clones the caller's `ClientConfig` and mutates only `alpn_protocols`. Never rebuild a
  fresh system-roots config when an override exists. Reject `tls_override` combined with
  per-hop `insecure = true` explicitly; never substitute the default insecure verifier.
  Full rules: `architecture/outbound.md`.
- Listener topology is not hot-reloaded; only routing, upstream, group and health state
  swap atomically. Shutdown order: readiness false → listener stop → UDP drain → connection
  drain/cancel → admin last.
- Compat claims use the tier vocabulary (`matched`, `supported_difference`,
  `platform_limited`, `intentional_non_parity`). Changing a claim means updating the
  manifest and running the oracle, differential and interoperability suites. Generated
  reports follow the manifest; they never lead it.
- Edition 2021, MSRV 1.89 (a release contract: do not reopen pinning to recover older
  toolchains), `unsafe_code = "deny"`. Tokio, `thiserror`, `tracing`. No OpenSSL, no C
  dependencies and no build scripts without an explicit architectural reason. Keep protocol
  parsing bounded.
- Keep changes narrowly scoped. Ordinary work needs a clear message and the relevant tests,
  not evidence bundles, screenshots, transcripts or new completion documents.

## CI / release boundary

- Four canonical workflow files, a project-level decision to keep the binary release path,
  plus three temporary non-publishing frozen-candidate rehearsal workflows for the 1.0.14
  cycle (`egg14-frozen-{packages,python,binaries}.yml`: branch-triggered on the
  `work/release-prep-1.0.14-*` rehearsal branches, ref-pinned to `22484b1`, `contents: read`,
  artifact uploads only). `ci.yml` is Ubuntu Rust smoke plus an updater matrix
  (ubuntu, macos, windows) running `cargo test -p eggress-cli --locked --bin eggress
  update::` and the `release_contract` and `cli_exit_codes` suites. `python-test.yml` is path-scoped Python 3.12 smoke plus a
  `3.14t` GIL-disabled lane. **`publish-python.yml` and `release-binaries.yml` both fire on
  every `v*` tag push**: pushing a version tag publishes to PyPI (protected `pypi`
  environment, no TestPyPI path) and builds the five prebuilt CLI archives plus the GitHub
  Release. Never push tags casually.
- `release-binaries.yml` is release-only: `scripts/release-preflight.sh` tag and version
  gate, then five target jobs (`eggress` and `pproxy` default-feature `--locked` builds,
  native `eggress version` and `pproxy --version` plus bind smoke, archives and SHA-256),
  then one `contents: write` assemble job attaching `packaging/install.sh` and
  `packaging/install.ps1`. Ordinary CI never builds this matrix, and the workflow never runs
  `cargo publish` or the workspace suite.
- crates.io is fully manual through the graph-derived helper:
  `python3 scripts/publish-crates.py --list/--dry-run/--execute`. Order comes from
  `cargo metadata`, resume skips already-published versions, backoff is bounded and
  reactive, and `--no-verify` and `--allow-dirty` are never used.
  `cargo publish --workspace` stays nightly-only on stable 1.89.
  `scripts/publish-remaining.sh` is only a compatibility wrapper. Versions are immutable:
  roll forward, never replace.
- A version bump moves four gated places in lockstep or the publish workflows hard-fail:
  the root `[workspace.package]` version, every internal `=x.y.z` pin in
  `[workspace.dependencies]`, `crates/eggress-python/pyproject.toml`, and
  `python-pproxy-compat/pyproject.toml` (including its `eggress==x.y.z` pin). The ungated
  `python/pyproject.toml` is local-dev convenience but must stay aligned. Validate with
  `scripts/release-preflight.sh --check-versions-only`.
- Standalone CLI install is `docs/INSTALLATION.md`: the binary installer is preferred and
  `cargo install eggress-cli --locked` is the developer path. `eggress version` prints
  `eggress X.Y.Z`. `eggress update` self-updates standalone binaries from verified GitHub
  Release assets; installer re-runs remain supported, and Python environments are never
  touched.
