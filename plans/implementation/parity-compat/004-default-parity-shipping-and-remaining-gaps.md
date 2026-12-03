# Parity Compat M004 — Parity-default shipping and remaining capability gaps

Status: implemented — closed (see `plans/closure/parity-compat/004-status.md`)

Repository baseline: `main` at `782995f` (workspace 1.0.12)

Source roadmaps:

- `plans/subsystems/parity-compat-roadmap.md` (milestone M004, and M005 for W5)

Long-term requirements:

- `plans/000-long-term-specification.md` §5 (compat contract)
- `plans/001-terminology-and-domain-model.md` §3–§4 (tier vs status, manifest authority)

Applicable ADRs:

- `plans/adrs/ADR-0004-parity-target-and-default-shipping.md`
- `plans/adrs/ADR-0005-macos-pf-original-destination.md` (new, W1)

Primary class: capability / invariant

## 1. Objective

Make at least full functional parity with `pproxy==2.7.9` the shipping default,
and close the remaining capability gaps recorded in the canonical manifest.

## 2. Why this milestone was ready

ADR-0004 is accepted. Every protocol family already existed behind a feature
flag, so default shipping needed no new protocol code, and the default build
compiles. The remaining gaps were independent of each other and of the release
process.

## 3. Contract and default shipping (landed)

### A. Default feature graph

- `eggress-cli` `full` includes `ssh`, `quic`, `pproxy-legacy`, `legacy-crypto`
  and `pproxy-daemon`; `slim` reproduces the previous reduced set.
- `eggress-embed` `full` includes `ssh`, `quic` and `legacy-crypto`; `slim`
  reproduces the previous set. The facade has no daemon feature.
- `insecure-quic` remains test-only and is not reachable from either default.

### B. Contract inversion

- `docs/parity/README.md` and the matrix state parity as the required target.
- `protocol.macos_pf_transparent`,
  `protocol.shadowsocks_legacy_unsupported_methods` and
  `protocol.socks5_udp_framing` moved away from their previous
  `intentional_non_parity` / `supported_difference` dispositions, and
  `protocol.ssr_udp_and_external_plugins` was added, so every unclosed
  capability was visible as a `gap` instead of being disposed of.
- The intermediate state validated with 164 capabilities and zero
  `intentional_non_parity` entries; all four `gap` records are now resolved
  (§4), and the manifest validates with 163 capabilities, zero
  `intentional_non_parity` and zero `gap`.

### C. Shipping documentation

`AGENTS.md`, `README.md`, `docs/INSTALLATION.md`, `docs/CAPABILITIES.md`,
`docs/PPROXY_MIGRATION.md`, `docs/CONFIG_REFERENCE.md`,
`docs/architecture/pproxy-compat.md`, `docs/architecture/uri.md`,
`docs/protocols/ADVANCED_TRANSPORTS.md`, the crate READMEs, the composition
matrix note, the release workflow comment and the affected skills describe the
parity-default build and the `slim` opt-out.

## 4. Capability closure

Ordered as executed: W4, W2, W1, W3 (withdrawn as a false gap), then the W5
follow-up record.

### W4 — pproxy SOCKS5 UDP reply framing

Closed against pinned oracle evidence, and the recorded gap was narrower than
the record claimed. `proto.py:Socks5` overrides neither `udp_pack` nor
`udp_unpack`, so `server.py:106-128 datagram_handler` replies with the bare
payload while `Socks5.udp_accept` still requires standard RFC 1928
`RSV/FRAG/ATYP` framing and `udp_connect` still emits a standard header. A
live probe against the pinned oracle confirmed both directions: a
standard-framed request `000000017f000001913f68656c6c6f` returned
`4543484f3a68656c6c6f` (`b'ECHO:hello'`) with no header.

The divergence is therefore **reply direction only**. `eggress-udp` gained
`UdpFraming::{Rfc1928, Pproxy}` and `UdpFraming::for_mode`; request decoding is
identical in both framings. `standalone_udp_relay_with_framing` selects the
reply framing explicitly from the compiled UDP listener mode, and the
`standalone_pproxy_udp` supervisor path now starts that relay — it previously
bound nothing at all, so the documented standalone mode was a silent no-op.
`socks5_udp_associate` and the shared `relay.rs` path keep strict RFC 1928 in
both directions.

`protocol.socks5_udp_pproxy_framing` is `drop_in` / `matched`.
`protocol.socks5_udp_framing` keeps `compatible_with_warning` plus the
`socks5_udp_framing_divergence` diagnostic, because the native SOCKS5 UDP
ASSOCIATE listener still differs from pproxy; the two entries describe
different listener modes, not a contradiction.

### W2 — `cast5-cfb`, `idea-cfb`, `rc2-cfb`, `seed-cfb`

Closed. `cipherpy.MAP` carries `idea-cfb`, `rc2-cfb` and `seed-cfb`; `cast5-cfb`
exists only in `cipher.py` through pycryptodome (`CAST.MODE_CFB`,
`segment_size=64`). Key/IV lengths are cast5/idea/rc2 16/8 and seed 16/16, and
all four are 64-bit CFB except SEED, which is 128-bit.

`cast5` 0.12, `idea` 0.6 and `rc2` 0.9 are optional `legacy-crypto`
dependencies, driven through their own `cipher 0.5` block helper; the existing
`cipher 0.4` helper and its algorithms are untouched. SEED has no maintained
crate, so it is an in-tree safe-Rust port of pproxy's MIT `cipherpy.py` SEED
with attribution and no `unsafe`. Every method is asserted against
oracle-generated ciphertexts and raw block vectors.

Oracle note worth keeping: pproxy's `RAW.CACHE` in `cipherpy.py` is shared
across all pure-Python block ciphers and keyed only by the derived key, so the
first cipher used poisons later ones in the same process. Each vector had to be
generated in a fresh process.

`protocol.shadowsocks_legacy_unsupported_methods` is renamed
`protocol.shadowsocks_legacy_exotic_methods` and is `compatible_with_warning` /
`supported_difference` with runtime `complete`. It stays short of `matched` for
two recorded reasons: SEED is an in-tree port rather than a third-party
implementation, and the Python `eggress.cipher` convenience classes still raise
for these four because no `cryptography` backend provides them, so the `python`
layer is `partial`.

### W1 — macOS `pf://` original-destination recovery

Closed as `compatible_with_warning` / `platform_limited`, never `matched`.

`eggress-runtime` opens `/dev/pf` for the capability probe, and
`eggress-server` issues `DIOCNATLOOK` (`0xc0544417`) against a correctly sized
84-byte `pfioc_natlook`: four 16-byte `pf_addr` at 0/16/32/48, four 4-byte
`union pf_state_xport` at 64/68/72/76, then `af`/`proto`/`proto_variant`/
`direction` at 80/81/82/83. `std::mem::offset_of!`/`size_of` compile-time
asserts pin the layout and also evaluate on Linux, where the two unit tests run.

Pinned pproxy 2.7.9 packs 82 bytes (`!16s16s32xHxxHxx8xBBxB`) for that 84-byte
structure, so the kernel reads two bytes past its buffer and its own pf path is
malformed. This implements the correct layout deliberately and does not
reproduce the upstream defect. ADR-0005 records the second documented
per-function `#[allow(unsafe_code)]`, following
`docs/adr/ADR_transparent_proxy_unsafe_boundary.md`, which is extended to
catalogue it; `docs/adr/ADR_macos_pf_transparent_proxy.md` is superseded with a
banner, not rewritten.

> **Correction (M006, 2026-12-03; ADR-0006).** `struct.calcsize` for
> `!16s16s32xHxxHxx8xBBxB` is 84, with `sport`/`dport` at 64/68 and
> `af`/`proto`/`direction` at 80/81/83 (`proto_variant`@82 is zero); pproxy's
> reads of `rdaddr`@48 and `rdxport.port`@76 are correct. The request is
> byte-equivalent to Eggress's. Encoding is differential-checkable; runtime
> verification needs a disposable macOS runner.

Residual: no macOS runner exists in CI, so end-to-end recovery has not been
executed. That is why the claim stays `platform_limited`.

### W3 — SSR over UDP and external plugins: withdrawn as a false gap

Withdrawn on pinned-source evidence, not implemented. `proto.py:SSR` has only
`guess`/`accept`/`connect`; the `udp_*` methods exist solely on `SS(SSR)`, so
pproxy 2.7.9 has no SSR-over-UDP. `plugin.py:152` builds `PLUGIN` from module
globals and `get_plugin` only indexes it, so there is no external plugin loader.
Neither is a 2.7.9 capability, so neither can be a parity gap.

The one real divergence underneath was fixed: `SSR` carries no OTA HMAC, so
OTA-tagged ATYPs `0x11`/`0x13`/`0x14` are accepted as aliases of
`0x01`/`0x03`/`0x04`, as upstream does. `protocol.ssr_udp_and_external_plugins`
is deleted; `protocol.ssr` stays `supported_difference` because no oracle run
covers it and the connect-side ATYP choice differs.

### W5 — post-2.7.9 upstream follow-up (`httpadmin://`)

Recorded, not implemented, in
`plans/implementation/parity-compat/005-httpadmin-boundary.md`. Upstream
`master` at `c3a8446` adds `HTTPAdmin` with `/status` and `/configs` and
POST-triggered reload. It is in no released pproxy and stays outside the 2.7.9
contract; the record lists the five decisions a promotion would have to make.

## 5. Invariants that must not regress

- `insecure-quic` never appears in a default or release build.
- Legacy ciphers remain unauthenticated, warning-bearing and unselected unless
  configured, even though they are compiled by default.
- `slim` and `common` stay dependency-free of russh, quinn and legacy crypto.
- The oracle pin stays `pproxy==2.7.9` at `09d4752f`; differential evidence stays
  reproducible.
- Manifest and matrix change together; the validator passes with zero
  `intentional_non_parity` entries and zero `gap` entries for upstream
  capabilities.
- Native SOCKS5 UDP ASSOCIATE keeps strict RFC 1928 in both directions; pproxy
  framing is only selected from a pproxy-shaped listener mode.
- No claim that published `v1.0.12` artifacts contain the new defaults. They do
  not; the next authorized release is the first that can.

## 6. Work package order as executed

1. **W4** — SOCKS5 UDP reply framing, plus the missing `standalone_pproxy_udp`
   supervisor wiring the claim depends on.
2. **W2** — legacy cipher inventory (ADR-free: maintained primitives existed for
   three, and the in-tree SEED port kept `unsafe_code` denied).
3. **W1** — macOS `pf`, behind ADR-0005 and the second unsafe exception.
4. **W3** — confirmation that no 2.7.9 SSR UDP/plugin capability exists.
5. **W5** — httpadmin follow-up record.

## 7. Required tests and evidence

See `plans/closure/parity-compat/004-status.md` §4 for the executed command list
and results. Evidence rules that applied:

- A matching name or import does not establish behavioral parity. W3 was
  withdrawn only with pinned-source evidence showing the oracle never had the
  capability.
- Legacy cipher vectors were generated from the pinned oracle, one process per
  cipher, because of the upstream `RAW.CACHE` defect.
- Live pproxy UDP evidence needed a patched startup banner: pproxy 2.7.9 `-ul`
  cannot start on modern CPython because `print_server_started`
  (`server.py:883-884`) iterates `server.sockets`, which
  `_SelectorDatagramTransport` lacks. Only the banner was patched.
- pproxy's own pf ioctl cannot be differential-tested at all, so W1 rests on the
  XNU ABI plus compile-time layout asserts.

## 8. Acceptance criteria

- All four `gap` entries either close with evidence or are re-scoped with an
  explicit decision that is not `intentional_non_parity`. **Met** — four closed,
  one of them by withdrawal with pinned-source evidence.
- The default release archive demonstrably serves `ssr://`, `ssh://`,
  `h3://`/`quic+http://`, legacy ciphers and `--daemon` on Linux. **Met at build
  level** (`cargo check` on the default feature graph); the archive itself is
  built only by the release workflow, which this milestone did not run.
- Workspace gate passes; manifest validator passes; docs and matrix agree.
- A version bump and tag happen only through a separately authorized release.
  **Not done**, deliberately.

## 9. Residual risks

- Binary size and build time grow for every default consumer.
- The `chrono` advisory through `russh-util` is now on the default dependency
  path; the existing `deny.toml` exception and review date still apply.
- SEED is maintained in-tree, so it has no upstream security feed. Its only
  justification is pproxy compatibility, and it is opt-in per listener.
- The macOS `pf` path is unverified on macOS hardware until a runner exists.
