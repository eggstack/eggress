# Documentation Index

Which document to read, and which ones are contracts rather than prose.

## Authority order

When two documents disagree, the earlier entry wins.

1. `parity/pproxy_capability_manifest.toml` and `parity/PPROXY_PRACTICAL_COMPATIBILITY_MATRIX.md`
   — the compatibility contract. Everything else describes it; nothing overrides it.
2. `CI_STATUS.md` — verification policy: what must run, and what is opt-in.
3. `ROADMAP.md` and `../plans/registry.md` — the planning control surface. They must
   agree on active work; an implementation handoff is active only when both say so.
4. `../architecture/overview.md` — the architecture reference. There is exactly one
   architecture tree; retired material is in `../plans/archive/superseded-docs/`.
5. `RUST_API.md` — classification of the published Rust surface.

## Current documents

| Document | What it is |
|---|---|
| `CI_STATUS.md` | Verification policy and the exact gate commands |
| `ROADMAP.md` | Canonical roadmap; active milestones and their status |
| `CAPABILITIES.md` | Capability status, and the evidence each claim requires |
| `TESTING.md` | Full suite inventory by crate and purpose |
| `DIFFERENTIAL_TESTING.md` | Gated differential and interoperability environment |
| `INTEROPERABILITY.md` | Pointer to the interoperability inventory and gates |
| `CONFIG_REFERENCE.md` | Every TOML key for runtime configuration |
| `URI_GRAMMAR.md` | Native URI grammar shared by the CLI and compat layer |
| `EMBED_API.md` | Embedding eggress as a Rust library |
| `PYTHON_BINDINGS.md` | Python API surface built on the PyO3 extension |
| `PPROXY_MIGRATION.md` | Translating pproxy invocations and URIs to eggress |
| `OPERATIONS.md` | Running the proxy: service, update, diagnostics |
| `INSTALLATION.md` | Canonical install and update guide |
| `METRICS.md` | Prometheus metric names, types and meanings |
| `FAILURE_SEMANTICS.md` | Internal failure to client-visible reply, per protocol |
| `SECURITY_REVIEW.md` | Threat model and the mitigations that answer it |
| `DEPENDENCY_POLICY.md` | Crypto, TLS and dependency admission rules |
| `RUST_API.md` | Public-surface classification and compatibility contracts |
| `PYPI_RELEASE.md` | Publishing the Python packages |
| `WHEEL_AUDIT.md` | Wheel artifact and supply-chain audit checks |

## Historical documents

These record a past state. They are kept because decision records cite them, and
they are not evidence of current support — read the manifest and matrix instead.

| Document | Why it is historical |
|---|---|
| `COMPATIBILITY_EVIDENCE.md` | An evidence table from an earlier audit |
| `PPROXY_PARITY_SPEC.md` | A historical implementation and audit state |
| `REAL_PPROXY_PARITY_ROADMAP.md` | A historical implementation record |

## Subdirectories

| Directory | Contents |
|---|---|
| `adr/` | Decision records for design choices that are still in force |
| `cli/` | Exit codes and the pproxy CLI flag inventory |
| `parity/` | The compat contract: manifests, schema, matrices, skip inventory |
| `performance/` | Benchmark inventory and dated baselines |
| `protocols/` | Per-protocol wire behaviour and framing notes |
| `python/` | Python packaging, import strategy and API state |
| `release/` | Release procedure, platform matrix, parity target freeze |
| `security/` | Hardening guide, redaction policy, open-proxy prevention |
| `system_proxy/` | Per-platform system-proxy integration |

## Elsewhere

- `../architecture/` — the maintained architecture review index.
- `../plans/` — planning control surface, milestones, closure records, provenance.
- `../.skills/` — task-oriented agent guides, mirrored into `.agents/skills/` and
  `.opencode/skills/`.
- Package install and update instructions stay in `INSTALLATION.md`; the root
  `README.md` links there rather than restating them.

## Guards

Two scripts keep this tree honest; both are wired into `tests/scripts/`.

```bash
python3 scripts/check_doc_links.py        # every relative link resolves
python3 scripts/check_skill_frontmatter.py # every skill has name + description
```

`scripts/check_doc_links.py` skips `plans/archive/` on purpose: those records keep
the links they were written with.