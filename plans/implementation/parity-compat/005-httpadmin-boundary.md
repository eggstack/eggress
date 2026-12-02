# Parity Compat M005 — post-2.7.9 upstream follow-up: `httpadmin://`

Status: boundary recorded — not implemented, not in the 2.7.9 contract

Repository baseline: `main` at `782995f` (workspace 1.0.12)

Source roadmaps:

- `plans/subsystems/parity-compat-roadmap.md` (milestone M005)

Long-term requirements:

- `plans/000-long-term-specification.md` §5 (compat contract)
- `plans/adrs/ADR-0004-parity-target-and-default-shipping.md`

Primary class: capability / boundary

## 1. Why this record exists

M004 work package W5 requires a decision record rather than an implementation:
the feature exists only on upstream `master`, not in any released `pproxy`, so
it cannot enter the pinned-2.7.9 capability contract.

## 2. Evidence

- The oracle pin is `pproxy==2.7.9` at
  `09d4752f17ed6787e1a073c93980eec019887ee3`.
- `qwj/python-proxy` and `moreati/pproxy` `master` both sit at `c3a8446`
  (2024-11-16), four commits past the pin.
- Those commits add `pproxy/admin.py` and the `httpadmin` protocol: an
  `httpadmin://` scheme serving `/status` and `/configs`, with
  POST-triggered reload.
- PyPI still resolves the latest `pproxy` release as 2.7.9, so no published
  artifact contains the feature.
- The string `httpadmin` does not appear in `crates/` or `python/`: eggress has
  no partial implementation to reconcile.

## 3. Decision

`httpadmin://` is outside the 2.7.9 contract and is **not** a parity gap.
It is recorded here as a named follow-up so that (a) the contract stays pinned
and reproducible, and (b) the work is not silently rediscovered later as a
supposed gap.

Eggress already provides an operator HTTP surface through
`eggress-admin`/`docs/admin.md`; `httpadmin` is not the only way to expose
status and reload, so no 2.7.9 user loses a capability when this stays out.

## 4. If this is promoted to implementation work

A future milestone must decide these before writing code, because the upstream
surface is a credential-adjacent control plane:

1. **Authentication and exposure.** pproxy binds an operator endpoint with no
   authentication model that fits eggress's threat model. Any implementation
   must default to loopback, require an explicit opt-in for a non-loopback
   bind, and document the exposure.
2. **Redaction.** `/configs` renders configuration. Credentials, secret-bearing
   URIs, and SSH known-host material must be redacted by construction, reusing
   the existing compat redaction layer.
3. **Reload semantics.** POST-triggered reload must map onto the existing
   routing/upstream/group/health state swap; listener topology stays
   non-reloadable.
4. **Contract placement.** Promoting it moves the oracle question: the pin
   would either advance to a release that contains the feature, or the
   capability would be documented as an intentional extension beyond 2.7.9.
5. **Evidence.** Route-level tests for `/status` and `/configs`, an
   authentication test, a redaction test, and a reload-convergence test.

## 5. Acceptance to close this record

Either:

- an implementation lands with the five decisions above recorded in an ADR and
  the capability enters the manifest with non-gap evidence; or
- the maintainers reaffirm the boundary in `docs/parity/README.md` with the pin
  still at 2.7.9, and this record is closed as `archived`.
