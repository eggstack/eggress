# ADR-0006: Correct macOS PF `pfioc_natlook` layout premise

Status: accepted

Date: 2026-12-03

Decision owners: project maintainers

Related:

- `plans/adrs/ADR-0004-parity-target-and-default-shipping.md`
- `plans/adrs/ADR-0005-macos-pf-original-destination.md`
- `plans/implementation/parity-compat/006-post-m004-parity-audit-corrective.md`

Affected subsystem roadmaps:

- `plans/subsystems/parity-compat-roadmap.md`

## Context

XNU `bsd/net/pfvar.h` defines `struct pfioc_natlook` with four 16-byte
`pf_addr` fields at offsets 0, 16, 32 and 48; four 4-byte
`pf_state_xport` fields at 64, 68, 72 and 76; and `af`, `proto`,
`proto_variant` and `direction` at 80, 81, 82 and 83. The 84-byte size is
`0x54`, matching `DIOCNATLOOK = 0xc0544417`.

Pinned pproxy 2.7.9 uses `!16s16s32xHxxHxx8xBBxB`. Its size and field positions
are:

```bash
python3 -c "import struct; f='!16s16s32xHxxHxx8xBBxB'; b=bytearray(struct.pack(f,b'S'*16,b'D'*16,0x1111,0x2222,0xAA,0xBB,0xCC)); print(len(b), struct.calcsize(f), b.find(b'\x11\x11'), b.find(b'\x22\x22'), b.find(b'\xaa'), b.find(b'\xbb'), b.find(b'\xcc'))"
```

The output is `84 84 64 68 80 81 83`: `sport` and `dport` are at 64 and 68;
`af`, `proto` and `direction` are at 80, 81 and 83. `proto_variant` at 82 is
zero padding in this packed format. pproxy reads `rdaddr` at 48 and
`rdxport.port` at 76, both correctly. Its request is therefore byte-equivalent
to Eggress's 84-byte XNU layout; the earlier assertion that the request was
shorter, displaced the final fields and used an invalid encoding was
arithmetically false.

## Decision drivers

- Correct the primary-source premise recorded in ADR-0005 without rewriting an
  accepted ADR's historical record.
- Preserve the confirmed XNU ABI implementation and its narrow unsafe boundary.
- Do not promote runtime capability evidence beyond what has executed on macOS.

## Considered options

### Option A — Keep the false premise

Rejected: the format's calculated size is 84, and the encoded field offsets
match the XNU layout.

### Option B — Withdraw the PF implementation as unnecessary

Rejected: the parity gap was missing runtime support and verification, not an
incorrect request encoding. The existing implementation remains required.

### Option C — Rewrite ADR-0005 in place

Rejected: accepted ADRs are superseded, not rewritten; the original text is
retained as provenance.

## Decision

No code change. The 84-byte `#[repr(C)]` struct, compile-time size and offset
asserts, single per-function `#[allow(unsafe_code)]` function, and macOS
platform gating recorded in ADR-0005 are correct and stay. Only ADR-0005's
stated premise that pproxy's ioctl encoding is malformed is superseded.

## Consequences

### Positive

- The implementation and the corrected upstream arithmetic agree: Eggress's
  request is byte-equivalent to pproxy 2.7.9's packing.
- The encoding is differentially checkable; the arithmetic/packing check in
  this ADR is one such check.

### Negative

- End-to-end original-destination recovery has never executed on macOS, so
  runtime behavior remains unverified.

### Neutral or deferred

- `protocol.macos_pf_transparent` stays `platform_limited` because end-to-end
  recovery has never executed on macOS. The old conclusion that PF
  “cannot be differential-tested against the oracle at all” is withdrawn:
  encoding comparison is possible, and what is missing is a disposable macOS
  runner, not an upstream defect.

## Compatibility and migration

No protocol, configuration, API, or implementation migration is required.
The capability remains `platform_limited`; this correction does not change any
tier, status, or evidence level.

## Security and reliability implications

The existing macOS-only ioctl boundary, one per-function unsafe allowance,
layout assertions, and `/dev/pf` privilege requirements are unchanged. Runtime
verification on a disposable macOS runner remains necessary before making a
stronger runtime claim.

## Verification

- Reproduced the pinned pproxy packing with the command in Context: output
  `84 84 64 68 80 81 83`.
- Confirmed the encoded size is 84 and the field offsets match XNU, including
  the correctly read `rdaddr`@48 and `rdxport.port`@76.
- Validate documentation references and the retained capability tier; no code
  behavior change is part of this decision.

## Supersession

Supersedes ADR-0005's premise only. The implementation decision in ADR-0005
stands.
