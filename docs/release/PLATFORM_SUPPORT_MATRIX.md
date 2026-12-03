# Platform Support Matrix (Phase 36)

This matrix records per-platform feature availability for the parity release
candidate. Every claim here must be backed by either a passing differential
test, a unit test, or an explicit `intentional_non_parity` rationale in the
manifest.

**Source of truth:** `docs/parity/pproxy_capability_manifest.toml`.
**Frozen targets:** `docs/release/PARITY_TARGET_FREEZE.md`.

## Legend

- ✅ Supported and tested
- 🟡 Supported with caveats (see notes); covers manifest status `platform_limited`
- 🟦 Eggress-native extension (no pproxy equivalent)
- ⛔ Intentional non-parity
- ❌ Not implemented / not applicable

## Matrix

| Feature | Linux x86_64 | Linux aarch64 | macOS arm64 | macOS x86_64 | Windows x86_64 | Unix (other) |
|---|---|---|---|---|---|---|
| TCP proxy modes (HTTP CONNECT, SOCKS4/4a/5) | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ |
| HTTP forward proxy (RFC 7230) | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ |
| Shadowsocks AEAD TCP (SIP003) | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ |
| Trojan TLS upstream (client) | 🟡 | 🟡 | 🟡 | 🟡 | 🟡 | ❌ |
| UDP direct forwarding | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ |
| UDP SOCKS5 ASSOCIATE relay | 🟡 | 🟡 | 🟡 | 🟡 | 🟡 | ❌ |
| UDP standalone relay (`mode = standalone_pproxy_udp`) | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ |
| UDP Shadowsocks AEAD | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ |
| Unix domain socket listener | ✅ | ✅ | ✅ | ✅ | ❌ | ✅ |
| Transparent TCP proxy (`SO_ORIGINAL_DST`, Linux) | ✅ | ✅ | ❌ | ❌ | ❌ | ❌ |
| macOS PF original-destination recovery (`pf://`) | ❌ | ❌ | 🟡 | 🟡 | ❌ | ❌ |
| Reverse / backward proxy (control channel) | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ |
| System proxy inspection (read-only) | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ |
| System proxy apply CLI | ❌ | ❌ | ❌ | ❌ | ❌ | ❌ |
| System proxy rollback CLI | ❌ | ❌ | ❌ | ❌ | ❌ | ❌ |
| Hot-reload of routing + upstreams | 🟦 | 🟦 | 🟦 | 🟦 | 🟦 | ❌ |
| HTTP/2 CONNECT tunnel | 🟦 | 🟦 | 🟦 | 🟦 | 🟦 | ❌ |
| WebSocket tunnel (server + upstream) | 🟦 | 🟦 | 🟦 | 🟦 | 🟦 | ❌ |
| Raw fixed-target tunnel | 🟦 | 🟦 | 🟦 | 🟦 | 🟦 | ❌ |
| Python embed API (`eggress-embed`) | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ |
| Python package on PyPI | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ |
| Prometheus metrics endpoint | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ |
| `eggress pproxy translate` (pproxy CLI parity) | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ |
| `eggress pproxy check --json` | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ |
| `eggress pproxy run` | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ |
| `eggress system-proxy inspect` | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ |
| Cargo deny + cargo audit in CI | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ |
| Property tests (parsers, codecs, routes) | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ |
| Resource-leak smoke tests | ✅ | ✅ | ✅ | ✅ | ✅ | ❌ |

## Platform-specific notes

### Linux x86_64 / aarch64

- Transparent TCP proxy uses `SO_ORIGINAL_DST` (IPv4) and `IP6T_SO_ORIGINAL_DST`
  (IPv6). Both are tested with a Linux capability probe.
- The kernel feature for transparent bind (`IP_TRANSPARENT`) is required for
  the listener; eggress reports `MissingPrivilege` or `KernelUnsupported`
  through `eggress-runtime::platform::check_capability()`.

### macOS arm64 / x86_64

- The `SO_ORIGINAL_DST` equivalent is `DIOCNATLOOK` against `/dev/pf` (a `rdr`
  rule must be installed first). It is implemented in
  `eggress-runtime` against a correctly sized 84-byte `struct pfioc_natlook`,
  with `std::mem::offset_of!`/`size_of` compile-time asserts that also run on
  Linux hosts. This is `platform_limited` (`compatible_with_warning`) per
  manifest entry `protocol.macos_pf_transparent`; the decision and the second
  documented unsafe exception are recorded in
  `plans/adrs/ADR-0005-macos-pf-original-destination.md` (implementation
  decision), with the corrected premise recorded in
  `plans/adrs/ADR-0006-macos-pf-natlook-layout.md`.
- End-to-end original-destination recovery on macOS hardware has **not** been
  executed. No macOS runner exists in CI, so the claim stays `platform_limited`
  and never `matched`. `eggress-runtime::platform` reports the capability as
  `MissingPrivilege`/`KernelUnsupported` when `/dev/pf` cannot be opened.
- Pproxy 2.7.9's `!16s16s32xHxxHxx8xBBxB` format is 84 bytes, with
  `sport`/`dport` at 64/68 and `af`/`proto`/`direction` at 80/81/83
  (`proto_variant`@82 is zero); its `rdaddr`@48 and `rdxport.port`@76 reads
  are correct. The request is byte-equivalent to Eggress's, and the upstream-
  defect conclusion is withdrawn (ADR-0006). Runtime verification still needs
  a disposable macOS runner, so the capability stays `platform_limited`.
- System proxy inspection uses `networksetup -getwebproxy` /
  `-getsecurewebproxy` / `-getsocksfirewallproxy`. The Rust library retains
  platform command-planning primitives, but no public apply or rollback CLI
  command is released.

### Windows x86_64

- Unix domain sockets are not implemented (`intentional_non_parity` for that
  row).
- Transparent TCP proxy is not applicable (`intentional_non_parity`).
- System proxy inspection reads the registry:
  `HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings`.

### Unix (other)

- Out of release scope. No wheels, no CI, no compatibility claim.

## Python wheel availability

The CI matrix builds wheels for the following target triples:

- `cp39-manylinux_x86_64`, `cp310-manylinux_x86_64`, `cp311-manylinux_x86_64`,
  `cp312-manylinux_x86_64`, `cp313-manylinux_x86_64`, `cp314-manylinux_x86_64`
- ~~`cp39-manylinux_aarch64`, `cp310-manylinux_aarch64`, `cp311-manylinux_aarch64`,
  `cp312-manylinux_aarch64`, `cp313-manylinux_aarch64`, `cp314-manylinux_aarch64`~~
  **Not built** — Linux aarch64 wheels require cross-compilation via Docker/manylinux
  and are not included in the CI matrix.
- `cp39-macosx_x86_64`, …, `cp314-macosx_x86_64`
- `cp39-macosx_arm64`, …, `cp314-macosx_arm64`
- `cp39-win_amd64`, …, `cp314-win_amd64`

Source distribution (`sdist`) is built for any platform but requires a Rust
toolchain at install time.

## How to update this matrix

When adding a platform-specific feature:

1. Add or update the manifest entry with `category = "platform"` and a
   divergence that names the supported platforms (Linux, macOS, Windows, Unix).
2. Update the matching row in this matrix.
3. Run `cargo test -p eggress-testkit --lib manifest` to confirm the validator
   passes.
4. Reference this file from `parity/PPROXY_PRACTICAL_COMPATIBILITY_MATRIX.md` if the feature is user-facing.
