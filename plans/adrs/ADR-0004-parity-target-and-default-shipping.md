# ADR-0004: Parity is the required target, and parity features ship by default

Status: accepted

Date: 2026-12-02

Decision owners: project maintainers

Related specification sections:

- plans/000-long-term-specification.md §5 (compat contract)
- plans/001-terminology-and-domain-model.md §3–§4 (tier vs status, manifest authority)

Affected subsystem roadmaps:

- plans/subsystems/parity-compat-roadmap.md
- plans/subsystems/delivery-roadmap.md

## Context

The 2.7.9 compatibility contract recorded *practical* compatibility: a bounded
surface with `intentional_non_parity` entries for macOS `pf://` and four legacy
cipher names, and opt-in Cargo features for SSH, QUIC/H3, SSR framing, legacy
ciphers and daemonization.

A capability review on 2026-12-02 found two properties that are unacceptable as
a product target:

1. **Declining is a disposition, not a capability.** `intentional_non_parity`
   let a missing pproxy capability be recorded as final. A user migrating from
   `pproxy` reads it as "Eggress will not do this", and the only durable
   difference between a declined capability and an unimplemented one was
   wording.
2. **The default binary was below the contract.** `eggress-cli` default `full`
   omitted `ssh`, `quic`, `pproxy-legacy`, `legacy-crypto` and
   `pproxy-daemon`, and the release workflow builds with default features. A
   user installing the released archive got HTTP/SOCKS/AEAD, while
   `pip install pproxy` includes SSR and the pure-Python cipher inventory with
   no extras. The matrix described a build almost nobody ran.

The oracle stays pinned to `pproxy==2.7.9` at `09d4752f`. Both
`qwj/python-proxy` and `moreati/pproxy` `master` have since moved to `c3a8446`,
adding `httpadmin://` and `pproxy/admin.py`, still unreleased on PyPI.

## Decision drivers

- A migration target must not document missing behavior as an accepted boundary.
- "Installed from the release archive" must be the configuration that satisfies
  the contract.
- The oracle must stay reproducible; a moving upstream cannot be the test target.
- Reduced builds stay legitimate for size-constrained deployments, but they are
  the exception and must be named.
- The security posture for unauthenticated legacy ciphers is unchanged: they
  are warning-bearing and never a runtime default.

## Considered options

### Option A — Keep the tiered contract and document the build gap

Cheapest, but leaves the shipped artifact below the contract and keeps
`intentional_non_parity` available for future declines. Rejected.

### Option B — Parity target with default-on features and tracked gaps (selected)

Make at least full functional parity with pproxy 2.7.9 the required target.
Remove `intentional_non_parity` as an acceptable disposition for an upstream
capability: previously declined capabilities become `gap` entries with an
owning milestone. Compile every protocol family into the default `full` build
so the release archives satisfy the contract. Add `slim` for reduced builds.
Keep the 2.7.9 pin and track post-2.7.9 upstream work separately.

### Option C — Track upstream `master` as the oracle

Rejected: the oracle would move without a release, differential evidence would
stop being reproducible, and `pproxy` on PyPI remains 2.7.9. `httpadmin`
becomes a follow-up milestone instead.

## Decision

Adopt Option B.

- Target: at least full functional parity with `pproxy==2.7.9`, including the
  exotic protocols, in the default build.
- `intentional_non_parity` no longer disposes of an upstream capability. The
  remaining gaps are macOS `pf://`; `cast5-cfb`, `idea-cfb`, `rc2-cfb` and
  `seed-cfb`; SSR over UDP and external SSR plugins; and pproxy's non-standard
  SOCKS5 UDP framing.
- `eggress-cli` and `eggress-embed` `full` include `ssh`, `quic`,
  `pproxy-legacy` and `legacy-crypto` (plus `pproxy-daemon` for the CLI).
  `slim` reproduces the previous reduced set. `insecure-quic` is never in a
  default.
- The oracle remains `pproxy==2.7.9` at `09d4752f`; post-2.7.9 upstream work is
  a separate milestone.

## Consequences

- Default build time and binary size grow (russh, quinn/h3, legacy ciphers,
  flate2). `slim` and `common` remain the reduced paths.
- `cargo deny` already audits the all-features graph; the default graph now
  contains `russh`/`quinn`, so the `chrono` (`russh-util`) exception sits on the
  default path rather than an optional one. Its review date is unchanged.
- Legacy ciphers are *compiled* by default but stay unauthenticated,
  warning-bearing, and unselected unless configured.
- A `gap` entry blocks a parity claim; it is no longer a documented boundary.
- Documentation and skills that described parity features as "not in the
  default binary" are stale and were updated in the same change.