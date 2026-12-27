# pproxy Compatibility Layer — Rust Crate + Python Distribution

Compatibility is treated as an evidence-backed contract, not a marketing claim.
This component owns argument/URI translation, tier classification, structured
diagnostics, and the fail-closed startup gate.

## Layout / module map

### Rust crate (`crates/eggress-pproxy-compat/src/`)

| File | Role |
|---|---|
| `lib.rs` | Primary entry points (selected): `PproxyArgs`, `translate_pproxy_args`, `translate_from_uris`, `classify_aggregate_tier`, `evaluate_execution_gate`, `ManifestTier`, `DiagnosticCode`, `StructuredDiagnostic`, `CompatIssue`, `IssueSeverity`, `CompatRegex`, `PproxyRuleFile` (full list in `lib.rs:15-33`) |
| `args.rs` | `PproxyArgs`: frozen pproxy 2.7.9 flag parser; strict violations for unknown flags/values |
| `uri.rs` | `PproxyUri`/`PproxyChain`/`PproxyPluginSpec` — compat grammar over shared `eggress-uri::syntax` primitives; native tokens delegate to `ProtocolSpec::parse_name`, compat-only tokens stay explicit |
| `translate/` | Split by semantic area: `entry` (arg-level entry points + `CombinedTranslation`), `intermediates` (shared semantic builder), `mod` (module re-exports), `model` (TOML structs shared by builder/renderers), `rules` (patterns/rule files), `toml_render` (presentation-only TOML), `native` (native compilation + `NativeTranslation`), `tests` (renderer unit tests) |
| `issues.rs` | `CompatIssue` (severity, code, category/feature tags, tier, message, suggestion) — the single stored diagnostic model; `IssueSeverity::{Warning, Unsupported, Info}` |
| `tier.rs` | `ManifestTier` enum (5 variants) + `classify_aggregate_tier` + `manifest_tier_for_category` |
| `diagnostics.rs` | `DiagnosticCode` enum (26 variants), `StructuredDiagnostic` JSON output, `classify_unsupported_feature_tier` |
| `gate.rs` | `ExecutionGate` / `BlockReason` — fail-closed startup gate |
| `warnings.rs` | `CompatWarning`/`UnsupportedFeature` (legacy view types) + `TranslationOutput { toml, issues }` storing typed issues with `warnings()`/`unsupported()`/`diagnostics()` views |
| `exit_codes.rs` | 10 stable exit codes (0-7, 130, 143) |
| `error.rs` | `CompatError` enum |
| `regex_compat.rs` | `CompatRegex`, `PproxyRuleFile`, `RegexBackend` — pproxy line-based rule-file parsing |
| `diagnose.rs` | Diagnostic helpers |
| `tests.rs` | Unit tests (translation/gate/tier; crate-level integration tests live in `tests/{native_equivalence,uri_syntax_equivalence}.rs`) |

### Five-tier vocabulary (`tier.rs`)

```
ManifestTier::DropIn                   = "drop_in"
ManifestTier::CompatibleWithWarning    = "compatible_with_warning"
ManifestTier::NativeEquivalent         = "native_equivalent"
ManifestTier::IntentionalNonParity     = "intentional_non_parity"
ManifestTier::Unsupported              = "unsupported"
```

Aggregate classification (`classify_aggregate_tier` at `tier.rs:103`) picks the
worst tier from all warnings and unsupported features. Severity order:
unsupported > intentional_non_parity > compatible_with_warning >
native_equivalent > drop_in. Unknown categories/features fail closed to
`Unsupported`.

### Stable exit codes (`exit_codes.rs`)

| Code | Name | Meaning |
|---|---|---|
| 0 | `success` | Clean startup |
| 1 | `runtime_failure` | Runtime error |
| 2 | `cli_parse_error` | Unknown flag or malformed argument |
| 3 | `config_validation` | TOML validation failed |
| 4 | `bind_failure` | Could not bind listener |
| 5 | `unsupported_feature` | Unsupported feature detected |
| 6 | `platform_missing` | Platform capability missing |
| 7 | `external_dependency` | External dependency unavailable |
| 130 | `interrupted_by_sigint` | SIGINT received |
| 143 | `terminated_by_sigterm` | SIGTERM received |

### Execution gate (`gate.rs`)

`evaluate(args, output)` at `gate.rs:56` combines:
1. Parser-side unknown flags (`args.strict_parser_violations()`) -> `BlockReason::UnknownFlag`
2. Translator-side unsupported features (`output.unsupported()` view) -> `BlockReason::Unsupported`
3. Benign warnings (`output.warnings()` view) -> no block

`ExecutionGate.allows_start()` returns `false` if any blocker exists.
The CLI binary and `eggress pproxy run` both apply this gate before startup.

### Diagnostic codes (`diagnostics.rs`)

26 stable `DiagnosticCode` variants (snake_case serialized):
`unsupported_protocol`, `unsupported_transport_wrapper`, `unsupported_flag`,
`unsupported_platform`, `unsupported_security_sensitive_legacy_feature`,
`invalid_uri_syntax`, `invalid_chain_composition`, `missing_target`,
`missing_credential`, `invalid_cipher_method`, `bind_failure`,
`privilege_capability_missing`, `external_dependency_missing`,
`rulefile_error`, `invalid_regex_pattern`, `fancy_regex_backend`,
`uri_preserved_unsupported_component`, `h2_handshake_failure`,
`h2_connect_rejected`, `h2_stream_reset`, `h2_goaway_received`,
`h2_pool_exhausted`, `h2_flow_control_stall`, `h2_auth_failure`,
`h2_unsupported_cleartext`, `h2_tls_alpn_mismatch`.

Each `StructuredDiagnostic` carries: `code`, optional `feature_id`,
optional `tier`, `message`, optional `suggestion`.

### Unsupported feature classification (`diagnostics.rs:382`)

`classify_unsupported_feature` (private, :382) is the single canonical table mapping feature
strings to `(DiagnosticCode, tier, suggestion)` triples (`classify_unsupported_feature_code` at :484 and
`classify_unsupported_feature_tier` at :493 delegate to it). Key mappings:

| Feature | Code | Tier |
|---|---|---|
| `ssh-listener`, `ssh-upstream` | `unsupported_protocol` | `intentional_non_parity` |
| `ssr-udp` (current translation); legacy `ssr-listener`/`ssr-upstream` diagnostics are retained aliases | `unsupported_security_sensitive_legacy_feature` | `intentional_non_parity` |
| `daemon` without `pproxy-daemon` | `unsupported_flag` | `unsupported` (fail-closed); with the Linux `pproxy-daemon` feature it is `compatible_with_warning` per the `cli.daemon` entry in `docs/parity/pproxy_capability_manifest.toml` |
| `legacy-cipher` | `invalid_cipher_method` | `unsupported` |
| `socks4-bind`, `socks5-bind` | `unsupported_protocol` | `unsupported` |
| `system-proxy`, `auth-timeout` | `unsupported_flag` | `compatible_with_warning` |

## URI layer: shared lexing, separate grammar

```
shared lexical primitives != shared grammar
```

`uri.rs` reuses `eggress_uri::syntax` for chain splitting
(`split_chain_hops`), top-level delimiter scans (`split_once_outside_brackets`
for `?`/`#`/`/`), userinfo separation (`find_userinfo_separator`),
host/port splitting (`parse_host_port` + `split_userinfo`), and host
formatting (`format_host`). Empty/duplicate-`__` policy, percent-decoding
(native-only; compat keeps values verbatim), default ports (compat 8080/ssh
22; native requires explicit), and empty-host allowance (compat listeners;
native proxy hops reject) stay with the owning grammar.

Native-capable protocol tokens delegate to the canonical
`eggress_uri::ProtocolSpec::parse_name` path. Only eight pproxy-specific
tokens stay in the explicit compat table: `https`, `direct`, `redir`, `echo`,
`bind`, `listen`, `backward`, `rebind` (plus `tls`/`ssl`/`secure`/`in`
modifiers, fixed targets, plugins, fragments, rule files). Reverse/plugin
concepts are never added to the native AST. Outbound validation in
`translate/native.rs` (`compile_chain_to_native`) uses the same delegation
for single tokens and keeps only the historical `quic+http` combined forms
plus `ssh`/`unix`/`redir` roles explicit.

## Runtime ownership boundary

```
pproxy syntax/policy
      -> compatibility lowering / CLI startup decisions
      -> compiled native runtime config + narrow runtime-only hooks
      -> generic runtime/data plane
```

The facade (`eggress-cli`, `eggress-pproxy-compat`, `PproxyArgs`) owns:
`-d`/`-v` log-level selection via `default_log_level()` (with `RUST_LOG`
precedence), structured compatibility warnings, and translation to native
TOML/`RuntimeConfig`. It resolves `--auth` via `effective_auth_timeout()`
into a pre-built `AuthReuseCache`, `--sys` into `Some(SystemProxyRequest)`,
and SSH env via `ssh_insecure_acknowledged()`.

The generic supervisor owns only `Option<CompatibilityRuntimeHooks>`
(`auth_reuse` handle, `system_proxy` post-bind hook,
`allow_insecure_ssh_host_keys` bool). Native startup passes `None`.
No parser diagnostics, CLI log state, URI semantics, or broad
`compatibility_mode` boolean live in runtime.

Legacy source compatibility (closure shim, not state):

```
CompatibilityOptions / start_from_config_with_options
    = legacy public source-compatible facade
    -> converts immediately to CompatibilityRuntimeHooks

CompatibilityRuntimeHooks / start_from_config_with_compatibility
    = canonical typed runtime path

ServiceSupervisor internal state
    = Option<CompatibilityRuntimeHooks>, never CompatibilityOptions
```

## How it works

1. **Argument parsing**: one option table/tokenizer drives both surfaces.
   `PproxyArgs::parse()` is the lenient translation parser: unknown tokens are
   collected as `strict_parser_violations()` so translation/explain can
   annotate them. `PproxyArgs::parse_for_execution()` implements the strict
   pproxy 2.7.9 argparse contract and returns an additive `ExecutionArgs`
   (`Run`/`Version`/`Help`): unambiguous long-option abbreviations among
   upstream option names only, attached `--opt=value` values, clustered or
   attached short forms, `--`, negative-number values, prescan ambiguity
   errors, and sequential action/validation ordering (a value/choice error
   before `--help`/`--version` fails; an action stops parsing immediately, so
   later unknown flags are ignored). Migration aliases (`--listen`, `--remote`,
   etc.) are accepted only as exact spellings in strict mode.

2. **Semantic translation**: shared `build_intermediates()` produces typed
   `TranslationIntermediates` (listeners/upstreams/groups/rules/reverse/
   pac). TOML rendering (`translate_pproxy_args()` / `translate_from_uris()`
   → `TranslationOutput { toml, issues }` with `warnings()`/`unsupported()`/`diagnostics()` views) and native
   compilation (`translate_to_runtime_config()` /
   `translate_pproxy_args_to_native()` → `NativeTranslation` /
   `CombinedTranslation { runtime, warnings, unsupported }`) are both
   renderers over the same intermediates — no `toml::to_string` /
   `toml::from_str` round trip in the native path. Outbound
   (`compile_chain_to_native()` → `ProxyChainSpec`) bypasses TOML entirely.

3. **Gate evaluation**: `evaluate_execution_gate()` combines parser violations
   and unsupported features into an `ExecutionGate`. The gate is checked
   before any runtime startup or system modification (no temp config exists).

4. **Tier classification**: `classify_aggregate_tier()` picks the worst tier
   from all diagnostics. The `PyTranslationResult.tier` getter in the Python
   bindings calls this function directly.

5. **Python facade**: `eggress.pproxy.TranslationResult` wraps
   `PyTranslationResult` and exposes `.tier`, `.ok`, `.toml`, `.warnings`,
   `.unsupported`. `CompatibilityReport` aggregates diagnostics, parsed URIs,
   and feature info for `check_pproxy_args()`. `python -m pproxy` calls the
   strict `parse_pproxy_cli(args)` binding before any service work and maps
   failures to the shared exit codes (2 parse, 3 config, 4 listener/admin bind,
   5 unsupported, 1 other runtime); SIGINT returns 130 and SIGTERM 143.
   `--daemon` is `not_applicable` for the Python runtime: the entry point emits
   an explicit warning and runs in the foreground when it is the only
   unsupported feature, while `--test` runs the shared native upstream probe.
   `from_args` translates process-level `--test`/`--daemon` as configuration
   only; `explain_pproxy_args`/`explain_pproxy_uri` return a redacted `toml`
   plus an additive unredacted `raw_toml`, and `Connection`/`AsyncConnection`
   expose `redacted_config` beside the raw `config`.

## Namespace / boundary rules

### Rust crate

- Public API is explicitly re-exported in `lib.rs` — no wildcard imports.
- `PproxyArgs`, `translate_pproxy_args`, `classify_aggregate_tier` are the
  primary entry points consumed by `eggress-embed`, `eggress-cli`, and
  `eggress-python`.

### Python distribution (`python-pproxy-compat/`)

- `pyproject.toml` declares setuptools with `package-dir = {pproxy = "../python/pproxy"}`.
- The distribution **owns** the top-level `pproxy` namespace, mapping it to
  `../python/pproxy/` (shim modules re-exporting from `eggress.*`).
- Depends on `eggress==<same version>` + `cryptography>=42,<47`.
- **MUST NOT** be installed alongside upstream `pproxy` (same import namespace).
- The canonical `eggress` wheel must never install `pproxy`.
- Version moves in lockstep with the workspace (tag/version mismatch fails CI).

## Verification workflow

```bash
# Rust crate tests
cargo test -p eggress-pproxy-compat

# Python compat tests
python3 -m venv .venv
.venv/bin/python -m pip install "maturin>=1.0,<2.0" pytest "pytest-asyncio>=0.23,<1" "cryptography>=42,<47"
(cd crates/eggress-python && ../../.venv/bin/maturin develop)
.venv/bin/python -m pip install --no-deps ./python-pproxy-compat
.venv/bin/python -m pytest tests/compat -q

# Differential/oracle (opt-in, requires pproxy==2.7.9)
EGRESS_REQUIRE_EXTERNAL_INTEROP=1 \
  cargo test -p eggress-cli --test differential_pproxy -- --ignored --test-threads=1
```

## Test coverage map

| Location | What it covers |
|---|---|
| `crates/eggress-pproxy-compat/tests/uri_syntax_equivalence.rs` | Cross-parser shared-syntax corpus, intentional differences, compat-only constructs |
| `crates/eggress-pproxy-compat/src/tests.rs` | Translation correctness, gate evaluation, tier classification |
| `crates/eggress-pproxy-compat/src/tier.rs` (inline tests) | Aggregate tier logic, category/feature mapping |
| `crates/eggress-pproxy-compat/src/diagnostics.rs` (inline tests) | Diagnostic code display, JSON serialization, redaction |
| `crates/eggress-pproxy-compat/src/gate.rs` (inline tests) | Gate evaluation, blocker summary |
| `tests/compat/test_pproxy_api_contract.py` | API contract validation against extracted pproxy 2.7.9 contract |
| `tests/compat/fixtures/` | URI corpus, CLI cases, API snapshots, behavioral docs |
| `python/tests/test_pproxy_*.py` | Translation, diagnostics, differential, drop-in, redaction |
| `compat/pproxy-2.7.9/` | Frozen oracle assets (provenance, hashes, known defects, baselines) |
| `docs/parity/pproxy_capability_manifest.toml` | Canonical tier contract |
| `docs/parity/pproxy_2_7_9_strict_manifest.toml` | Strict behavioral contract |

## Reviewer gotchas

- `manifest_tier_for_category` at `tier.rs:39` defaults unknown categories to
  `Unsupported` to surface new gaps. Do not add catch-all branches.
- `classify_aggregate_tier` at `tier.rs:103` consults per-diagnostic native
  tiers for unsupported features. SSH/SSR report as `intentional_non_parity`,
  not generic `unsupported`.
- `ExecutionGate` does NOT use exit codes directly — the CLI entry point
  maps `BlockReason` to `exit_codes.rs` constants.
- `validate_pproxy_args` (Python binding) validates the frozen parser contract
  without starting a service; `check_pproxy_args` does full translation.
  `parse_pproxy_cli` is the strict execution parser used by the Python entry
  point; translation and runtime-option helpers stay on the lenient
  `PproxyArgs::parse()` so migration aliases keep working.
- `redact_uri_for_error`/`redact_argv_tokens` mask schemeless userinfo and
  `#fragment` values; strict diagnostics redact credentials even though the
  raw `strict_parser_violations()` list keeps the original token for
  translation annotations.
- The `pproxy.server.Server` / `pproxy.server.Connection` in the shim
  distribution are URI factories (`proxies_by_uri`), NOT lifecycle managers.
  `eggress.pproxy.Server` is the lifecycle class.

## See also

- [python-bindings.md](python-bindings.md) — Python bindings architecture
- [testing-and-tooling.md](testing-and-tooling.md) — test infrastructure
- `docs/parity/pproxy_capability_manifest.toml` — canonical tier contract
- `docs/parity/pproxy_2_7_9_strict_manifest.toml` — strict behavioral contract (historical provenance)
- `docs/parity/README.md` — tier vocabulary and classification rules (`docs/PPROXY_PARITY_SPEC.md` is historical provenance only)
- `python-pproxy-compat/pyproject.toml` — distribution configuration
