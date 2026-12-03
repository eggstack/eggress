# ADR-0005: macOS `pf://` original-destination recovery

Status: superseded on 2026-12-03 by ADR-0006 (corrected premise: pproxy 2.7.9 packs the same 84-byte layout; the implementation decision in this record stands).

Date: 2026-12-02

Decision owners: project maintainers

Related:

- `plans/adrs/ADR-0004-parity-target-and-default-shipping.md` (parity is the target;
  `intentional_non_parity` no longer disposes of an upstream capability)
- `plans/implementation/parity-compat/004-default-parity-shipping-and-remaining-gaps.md`
  work package W1
- `docs/adr/ADR_macos_pf_transparent_proxy.md` (superseded decision, retained as
  historical provenance)
- `docs/adr/ADR_transparent_proxy_unsafe_boundary.md` (the first narrow
  `unsafe_code` exception)

## Context

pproxy 2.7.9 exposes `pf://` as a transparent listener on macOS. Its
`Pf.query_remote` (`pproxy/proto.py`) issues `DIOCNATLOOK` against `/dev/pf` to
recover the original destination of a redirected TCP connection.

Eggress accepted the scheme structurally but refused runtime support, first as
`intentional_non_parity` and then, under ADR-0004, as a tracked `gap`. M004
requires the gap to close with evidence. Two facts forced this ADR:

1. The workspace denies `unsafe_code`, and `DIOCNATLOOK` is an `ioctl` over a
   kernel-defined C struct. No maintained safe wrapper exists.
2. The upstream implementation in the pinned oracle is malformed, so a faithful
   byte-copy would not recover a destination.

### The upstream defect (primary source)

XNU `bsd/net/pfvar.h` defines:

```c
struct pfioc_natlook {
    struct pf_addr saddr, daddr, rsaddr, rdaddr;  /* 16 bytes each: 0,16,32,48 */
    union pf_state_xport sxport, dxport, rsxport, rdxport; /* 4 bytes each: 64,68,72,76 */
    sa_family_t af;          /* u8, offset 80 */
    u_int8_t proto;          /* offset 81 */
    u_int8_t proto_variant;  /* offset 82 */
    u_int8_t direction;      /* offset 83 */
};
#define DIOCNATLOOK _IOWR('D', 23, struct pfioc_natlook)  /* 0xc0544417, size 0x54 = 84 */
```

`pproxy/proto.py` packs the struct as
`!16s16s32xHxxHxx8xBBxB`, which is 82 bytes. That places `af`, `proto` and
`direction` at offsets 78, 79 and 81 instead of 80, 81 and 83, leaves
`proto_variant` unset, and lets the kernel read 84 bytes out of an 82-byte
buffer. Its read offsets (`rdaddr` at 48, port at 76) are correct, but the
request it submits is not, so the ioctl cannot recover an original destination
on current Darwin. The intent of the upstream feature is clear; the encoding is
defective.

## Decision

Implement `DIOCNATLOOK` original-destination recovery against the correct
84-byte Darwin layout, gated to `target_os = "macos"`, as the second narrow
`unsafe_code` exception in the workspace.

- The struct is declared once, `#[repr(C)]`, with a compile-time size assert
  (84) and compile-time offset asserts for `rdaddr`, `rdxport`, `af`, `proto`,
  `proto_variant` and `direction`. Those asserts are evaluated on every host,
  so the layout is verified in CI on Linux.
- Exactly one function carries `#[allow(unsafe_code)]` with a `// SAFETY:`
  contract covering the file descriptor, the pointer width/alignment, and the
  kernel-only-writes-within-the-struct invariant.
- The lookup fills `saddr`/`sport` from the accepted connection peer,
  `daddr`/`dport` from the local address, `af` from the address family,
  `proto = IPPROTO_TCP`, `proto_variant = 0`, `direction = PF_OUT (2)`, and
  reads the original destination from `rdaddr`/`rdxport.port`.
- `get_original_destination` dispatches per platform: Linux keeps
  `SO_ORIGINAL_DST`, macOS uses PF, every other platform returns
  `UnsupportedPlatform`.
- The transparent-listener capability gate selects the platform capability from
  the configured transparent protocol (`pf` versus `redir`) instead of always
  probing the Linux capability, which previously downgraded `pf://` listeners
  on macOS even when PF was usable.

### Explicitly out of scope

- PF rule generation or `pfctl` invocation. Operators redirect traffic; eggress
  only reads the kernel state, exactly as pproxy does.
- `AF_DIVERT` sockets.
- Raising the privilege floor. A `pf://` listener needs privileged access to
  `/dev/pf`, exactly as `/dev/pf` requires for pproxy. Other listener types are
  unaffected, and a missing privilege falls back to a normal TCP listener with
  a warning, matching the existing Linux behaviour.

## Consequences

- The `unsafe_code = "deny"` workspace lint stays in force everywhere except
  two documented, platform-gated functions.
- The capability is reported as `compatible_with_warning` /
  `platform_limited`: implemented and compile-verified, with runtime
  verification on macOS hardware outstanding. It is not claimed as `matched`.
- Because the upstream encoding is defective, eggress is not byte-compatible
  with pproxy on this path; it is behaviour-compatible with the feature as
  documented, on a host where pproxy itself cannot complete the lookup.
- Reviewers treat `transparent.rs` as security-sensitive; any new unsafe block
  needs its own `// SAFETY:` comment and a layout or behaviour test.

## Alternatives considered

1. **Copy pproxy's 82-byte packing.** Rejected: the field offsets do not match
   the kernel struct and the ioctl overreads the buffer, so the feature would
   remain non-functional while appearing implemented.
2. **Keep the gap.** Rejected by ADR-0004: a tracked gap blocks the parity
   claim, and the mechanism is implementable without a new dependency.
3. **A dedicated `eggress-ffi` crate with a module-level allow.** Rejected for
   consistency with `ADR_transparent_proxy_unsafe_boundary.md`: one call site
   in an already platform-gated module is easier to audit in place.
4. **Bind `pfctl` and manage rules.** Rejected: it adds a root-only,
   state-mutating surface that pproxy does not have either.

## Validation

- Compile-time layout asserts (size and six offsets) on every host.
- Unit tests that build the request from IPv4/IPv6 address pairs and assert
  each field offset, and that decode a synthetic filled-in reply.
- `cargo check --target aarch64-apple-darwin` for the macOS-gated module when
  the target is installable.
- Runtime verification requires macOS hardware and is recorded as outstanding
  in the capability manifest.
