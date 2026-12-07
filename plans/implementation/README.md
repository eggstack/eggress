# Milestone Implementation Plans

This directory contains bounded plans handed directly to implementation agents.

Implementation plans are operational documents tied to the current repository state. They may be corrected, superseded, or archived without modifying the canonical long-term documents.

Active plans are registered in `plans/registry.md` and `docs/ROADMAP.md` before handoff. The 2026-11-16 security-corrective set was implemented and closed on 2026-11-16:

- `transports/004-tls-trust-and-dependency-advisory-remediation.md` (`plans/closure/transports/004-status.md`)
- `transports/005-russh-065-advisory-migration.md` (`plans/closure/transports/005-status.md`)
- `protocols-edge/003-socks4-auth-and-udp-private-egress.md` (`plans/closure/protocols-edge/003-status.md`)
- `routing-health-observability/003-cidr-canonicalization-and-admin-exposure.md` (`plans/closure/routing-health-observability/003-status.md`)
- `delivery/004-updater-trust-and-advisory-gate.md` (`plans/closure/delivery/004-status.md`)
- `parity-compat/003-auth-reuse-and-compat-redaction.md` (`plans/closure/parity-compat/003-status.md`)

The previously registered `transports/003-downstream-safe-bounded-websocket-composition-api.md` remains ready; Delivery M003 is closed.

## Layout and naming

```text
implementation/<subsystem>/NNN-short-title.md
```

Milestone numbering is local to the subsystem roadmap unless the roadmap defines another stable identifier. Subsystem names: `proxy-core-relay`, `server-runtime-config`, `routing-health-observability`, `protocols-edge`, `transports`, `outbound-chains`, `parity-compat`, `delivery`, `repository-quality`.

## Required implementation-plan template

```markdown
# <Subsystem> Milestone NNN — <Title>

Status: ready for handoff | active | blocked | implemented | superseded

Repository baseline: `<commit SHA or branch state>`

Source roadmap:

- `plans/subsystems/<subsystem>-roadmap.md#...`

Long-term requirements:

- `plans/000-long-term-specification.md#...`
- `plans/001-terminology-and-domain-model.md#...`

Applicable ADRs:

- `plans/adrs/ADR-NNNN-...md`

Primary class: invariant | capability | infrastructure | polish

## 1. Objective

State one bounded outcome.

## 2. Why this milestone is ready

List closed hard dependencies and stable interface dependencies.

## 3. Current implementation evidence

Describe the relevant code, tests, config, protocols, guards, and known gaps at the repository baseline.

## 4. Invariants that must not regress

- ...

## 5. Scope

### In scope

- ...

### Explicitly out of scope

- ...

## 6. Required production changes

Describe required behavior and ownership changes. Name likely modules where useful, but do not prescribe blind mechanical edits when alternatives are valid.

### Core/relay

### Server/runtime/config

### Routing/health/observability

### Protocols/transports/chain

### Compat translation and manifest

### Delivery (CLI/embed/Python/release)

### Documentation and static guards

## 7. Ordered work packages

### Work package A — Title

Intent:

Required changes:

Acceptance evidence:

### Work package B — Title

...

## 8. Failure, cancellation, restart, and contention semantics

State expected behavior for partial failure, duplicate delivery, process restart, cancellation races, stale generations, and concurrent callers.

## 9. Compatibility and migration

Describe backward compatibility, data migration, protocol negotiation, configuration fallback, tier/manifest effects, and removal criteria for legacy paths.

## 10. Required tests

### Focused unit tests

### Integration tests

### Restart and recovery tests

### Contention and cancellation tests

### Security and negative tests

### Migration and compatibility tests

## 11. Required verification commands

```bash
# narrow tests first

# static guards

# formatting and linting

# broader suite appropriate to the change
```

Do not claim commands that were not actually run in the closure record.

## 12. Documentation updates

- ...

## 13. Acceptance criteria

Use externally observable or contract-level statements.

## 14. Stop conditions

The agent must stop and report rather than improvise when:

- an unresolved architecture decision materially changes ownership;
- a hard dependency is absent;
- required migration cannot be made safely;
- repository evidence contradicts a canonical invariant;
- external evidence is required but unavailable;
- scope would expand into another subsystem roadmap.

## 15. Closure evidence required

List the exact evidence the later closure record must contain.

## 16. Handoff notes

Include known hazards, resource constraints, serial-test requirements, environment requirements, and preserved user changes.
```

## Handoff rules

Before assigning a plan to an agent:

- confirm the repository baseline is current;
- confirm all hard dependencies are closed;
- confirm unresolved decisions have ADRs or are explicitly out of scope;
- ensure the milestone can be completed in one coherent pass;
- ensure tests and closure evidence are specific;
- register the plan in `plans/registry.md` and `docs/ROADMAP.md`.

The implementation agent may adjust file-level mechanics based on current code. It may not weaken canonical invariants or silently enlarge scope. A compat-claim change additionally requires the manifest plus oracle/differential/interop evidence.

## Corrective plans

Corrective work receives a new plan in the same subsystem directory, for example:

```text
004-correctness-and-recovery-closure.md
```

The corrective plan must reference the original plan and closure record, enumerate unclosed findings, and add regression evidence that would have caught them.
