# pproxy compatibility

Eggress targets **at least full functional parity** with `pproxy==2.7.9`:
every protocol, URI form, CLI flag, cipher and Python surface the tagged
release exposes — including the exotic ones (SSR framing and plugins, SSH
upstream, QUIC/H3, legacy stream ciphers, reverse/backward channels,
`redir`) — and that functionality ships in the default binary and the
canonical release archives. `intentional_non_parity` is no longer an
acceptable disposition for an upstream capability: declining one is a gap to
close, not a boundary to document.

Parity is the required target, not a completed claim. The manifest records
per-capability evidence, and after M004 no entry carries `status = gap`: every
previously declined upstream behavior is either implemented or was withdrawn
with pinned-source evidence. A matching name or a successful import still does
not establish behavioral parity: the evidence rules below are unchanged.

The final strict contract is pinned to the `2.7.9` tag at commit
`09d4752f17ed6787e1a073c93980eec019887ee3` in
[`qwj/python-proxy`](https://github.com/qwj/python-proxy). Source locations in
the manifest are evidence references to that frozen tree. Post-2.7.9 upstream
work (`httpadmin://`, upstream `master` after `c3a8446`) is tracked as its
own follow-up milestone rather than folded into this contract, so the oracle
stays reproducible.

The maintained user-facing summary is
[`PPROXY_PRACTICAL_COMPATIBILITY_MATRIX.md`](PPROXY_PRACTICAL_COMPATIBILITY_MATRIX.md).
The active manifest uses these status labels:

| Label | Meaning |
|---|---|
| `matched` | Representative oracle comparison or direct interoperability confirms the defined behavior. |
| `supported_difference` | Usable, with a documented observable difference or narrower boundary. |
| `intentional_non_parity` | Reserved for capabilities pproxy does not implement; no longer used to dispose of an upstream capability (ADR-0004). |
| `platform_limited` | Available where the required operating-system facility exists. |

`gap` means an intended target is not implemented and therefore blocks the
parity goal; no manifest entry uses it today. `intentional_non_parity` remains
defined for capabilities that pproxy itself does not implement, and no entry
uses that either: withdrawing a claimed gap now requires pinned-source evidence
that the oracle never had the capability. Runtime diagnostics use the separate five-level `tier` vocabulary
below; that vocabulary classifies build-feature refusals, and it is not a
compatibility percentage or certification.

The machine-readable manifest also records `strict_phase`, evidence references,
and `strict_closure_required` for each entry. `tier` remains the practical
compatibility reporter vocabulary; it is not a parity percentage.

### Tier classification rules

`crates/eggress-pproxy-compat/src/tier.rs` is the **single executable
owner** for both per-diagnostic and aggregate compatibility tier
semantics. `manifest_tier_for_category()` maps diagnostic warning
categories to the five-tier vocabulary;
`classify_unsupported_feature_tier()` (in `diagnostics.rs`) maps
unsupported feature ids to tiers and is reused by
`manifest_tier_for_unsupported_feature()` so per-diagnostic and
aggregate classification never disagree.

`classify_aggregate_tier()` picks the worst tier from a set of
warnings and unsupported features, with the severity order
(worst first): `unsupported` > `intentional_non_parity` >
`compatible_with_warning` > `native_equivalent` > `drop_in`. Feature-off
refusals (SSH listeners, SSR listener/upstream, legacy Shadowsocks ciphers in
a build without those features) aggregate to `intentional_non_parity` rather
than generic `unsupported`; unknown warning categories and unknown unsupported
feature ids fail closed to `unsupported`. This vocabulary describes the build,
not the product target.

Both the Rust CLI (`pproxy check`) and the Python `check_pproxy_args()`
reporter consume the same native aggregate result via the `tier`
property on `PyTranslationResult`. Python does not maintain an
independent tier table, severity order, or intentional-exclusion set.
A cross-check test in `eggress-testkit` validates that manifest
diagnostic tiers match the Rust reporter.

These rules govern how capabilities are classified:

- **Same flag + different config schema**: Not `drop_in`. A flag with the same
  purpose but incompatible file contents is a `supported_difference`, not
  unchanged-input compatibility.
- **Accepted flag + different output destination**: Not `native_equivalent`. If
  the flag is recognized but the requested outcome does not occur (e.g., log
  file is not written), classify as `supported_difference` and document the
  actual alternative.
- **Same unsupported operation on both implementations**: Not
  `intentional_non_parity`. When pproxy itself does not implement an operation
  (e.g., SOCKS4 BIND), a matching refusal by Eggress is `unsupported`, not
  Eggress-specific non-parity.

## Authoritative documents

- [`PPROXY_PRACTICAL_COMPATIBILITY_MATRIX.md`](PPROXY_PRACTICAL_COMPATIBILITY_MATRIX.md) — maintained public matrix and exclusions.
- [`PPROXY_CLOSURE_SCENARIOS.md`](PPROXY_CLOSURE_SCENARIOS.md) — compact optional oracle and smoke scenario index.
- [`pproxy_capability_manifest.toml`](pproxy_capability_manifest.toml) — detailed machine-readable implementation inventory.
- [`composition_matrix.toml`](composition_matrix.toml) — protocol, role, and traffic-kind composition constraints.
- [`../PYTHON_BINDINGS.md`](../PYTHON_BINDINGS.md) — native and pproxy-compatible Python workflows.
- [`../PPROXY_PARITY_SPEC.md`](../PPROXY_PARITY_SPEC.md) — historical implementation/audit provenance; not current vocabulary.

The older strict manifest, evidence inventories, and phase completion records
are historical or diagnostic inputs. They are not a release claim and must not
be used to infer aggregate parity percentages. External oracle checks remain
optional and are not part of routine hosted CI.

Phase 0 specifically removes `--log`, `-f/--config`, and `--rulefile` from the
upstream flag inventory because none is declared by the tagged parser. Eggress
may still accept some of these as native or compatibility extensions. SOCKS4
and SOCKS5 BIND are likewise not pproxy 2.7.9 capabilities: their refusal is
not a strict Eggress gap.

The final qualified claim is: Eggress provides broad pproxy 2.7.9 compatibility
for documented HTTP/SOCKS, modern encrypted-proxy, routing, CLI, UDP, reverse,
SSH/QUIC, SSR framing and the legacy cipher inventory, and Python workflows,
subject to the matrix boundaries. The former deliberate exclusions are closed:
macOS PF original-destination recovery is implemented and reported as
`platform_limited` (privileged `/dev/pf` access plus macOS hardware, so runtime
verification is outstanding), and `cast5-cfb`, `idea-cfb`, `rc2-cfb` and
`seed-cfb` are implemented, warning-bearing, and unselected unless configured.

The Python distribution is `eggress`. Its wheel contains the `eggress`
namespace. The separately published `eggress-pproxy-compat` distribution
contains the bounded top-level `pproxy` package. Do not install that
compatibility distribution beside upstream `pproxy` because both distributions
own the same import namespace.

## Verification commands

```bash
cargo test -p eggress-pproxy-compat
cargo test -p eggress-cli --test cli_tests --test pproxy_binary
cargo test -p eggress-cli --test integration
python -m pytest python/tests/test_wheel_import_smoke.py \
  python/tests/test_proxy_connection.py \
  python/tests/test_server_lifecycle.py -q
```

Optional paired checks require a local `pproxy==2.7.9` oracle environment:

```bash
EGRESS_RUN_PPROXY_DIFFERENTIAL=1 \
  cargo test -p eggress-cli --test pproxy_differential -- --ignored --test-threads=1
```
