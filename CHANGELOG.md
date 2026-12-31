# Changelog

All notable changes to this project are recorded here. The workspace version in
`Cargo.toml` is authoritative; every artifact channel uses the same
`vX.Y.Z` tag.

## [1.0.14]

Released 2026-12-31 from the `v1.0.14` tag: PyPI (`eggress` 1.0.14, eleven
wheels — ten `cp39-abi3` plus the `cp314-cp314t` free-threaded wheel — and the
source distribution), crates.io (all 28 crates), and the GitHub Release with
the five prebuilt CLI archives, their checksums, and installers.

### Added

- Opt-in verified hybrid X25519MLKEM768 TLS 1.3 for the Rust TCP TLS, QUIC,
  HTTP/3 CONNECT and listener-free outbound composition surfaces, using
  `eggnet-tls` 0.2.7. Strict hybrid policy rejects classical-only peers,
  preserves certificate and hostname verification, and does not configure a
  process-global provider. Existing default CLI, Python, TCP and QUIC policy
  is unchanged. This is not a claim of CNSA 2.0 qualification.
- Required-hybrid outbound constructors protect verified TCP TLS proxy hops;
  destination TLS remains independently caller-owned. Unsupported route and
  insecure combinations fail explicitly. See [the embedding guide](docs/EMBED_API.md).

### Fixed

- Explicit local provider selection prevents dual-provider TLS/QUIC builds
  from implicitly choosing a global provider in legacy paths.

### Security

- Updated the P-521, ECDSA and elliptic-curve dependency lock to address
  RUSTSEC-2026-0662.

### Dependencies

- `eggnet-tls` 0.2.7 behind the opt-in `pqc` feature provides the verified
  hybrid TLS 1.3 policy; default `full`/`slim` and Python wheel graphs remain
  `eggnet-tls`-free and ring-only.

## [1.0.13]

Released 2026-12-08 from the `v1.0.13` tag: PyPI (`eggress` 1.0.13, eleven
wheels plus the source distribution), crates.io (all 28 crates), and the
GitHub Release with the five prebuilt CLI archives and their checksums.

### Changed

- **Parity-by-default builds.** `eggress-cli` and `eggress-embed` default
  features are now the `full` parity set: `ssh`, `quic`, `pproxy-legacy`
  (SSR framing), `legacy-crypto`, and, for the CLI, `pproxy-daemon`. The
  published `v1.0.12` archives predate this and carry the reduced set that
  `slim` selects today.
- **Python package classifier.** `Development Status` moves from `3 - Alpha`
  to `5 - Production/Stable`; the free-threading classifier stays at
  `2 - Beta` because only the Linux x86_64 wheel is proven.

### Added

- **Free-threaded CPython wheel.** A version-specific
  `cp314-cp314t` wheel for Linux x86_64 GNU, built in the PyPA manylinux_2_28
  image with an explicit interpreter. Other free-threaded targets install from
  the source distribution. The release workflow now builds eleven wheels plus
  the sdist, and a negative check asserts the `cp39-abi3` wheel does not
  resolve on a 3.14t interpreter.
- **GIL-disabled CI lane.** `python-test.yml` runs the full `python/tests` and
  `tests/compat` suites on CPython 3.14t with `sys._is_gil_enabled()` asserted
  `False`.
- **Optional relay idle timeout.** An additive connection-wide no-progress
  timeout in `eggress-relay`, opt-in and off by default; existing
  `relay()`/`relay_with_options()` behaviour is unchanged.

### Fixed

- **Python lifecycle races.** Overlapping `shutdown()`/`status()`/second
  `start()` calls no longer raise `RuntimeError: Already borrowed`;
  `close()` interrupts a pending `read()` instead of waiting for the peer; a
  blocked reader no longer stalls other Python threads.
- **macOS `pf` original-destination recovery.** `DIOCNATLOOK` now uses the
  84-byte `struct pfioc_natlook` layout with the correct
  `sport`/`dport`/`af`/`proto`/`direction` offsets; ADR-0006 supersedes
  ADR-0005's premise. The capability remains `platform_limited` because no
  macOS runner executes it end to end.
- **pproxy SOCKS5 UDP reply framing.** `standalone_pproxy_udp` and its SOCKS5
  UDP upstream path reply with the bare payload, matching 2.7.9; RFC 1928
  framing remains the behaviour of `socks5_udp_associate`.
- **SSR OTA-tagged address types** in SSR framing.

### Security

- Removed the distrusted-root/webpki TLS exposure and cleared the TLS, QUIC,
  and Tokio advisories in the default graph.
- Optional SSH moved to `russh 0.65.2`.
- Restored pproxy SOCKS4 full-credential semantics and enforced the UDP
  private-egress policy after DNS resolution.
- Canonicalized CIDR matching and added admin `Host`/`Origin` validation.
- Hardened the updater and added the dependency advisory gate; corrected the
  compatibility auth-reuse contract and redacted compat diagnostics.

### Dependencies

- `curve25519-dalek` 5.1.0 (RUSTSEC-2026-0620).
- `serde_json` 1.0.157 (RUSTSEC-2026-0649, RUSTSEC-2026-0650).
- `pin-project-lite` 0.2.19; 0.2.17 was yanked upstream.
- `eggup` 0.2.2 with `zip` 9, `url` 2.5.9, `wnaf` 0.14.1.

### Internal

- Workspace lint policy is explicit rather than implicit: `clippy::all` plus six
  house-style lints, enforced by the `-D warnings` gate, with every fix landed in
  the same change that enabled the lint.
- Comment hygiene: no Rust comment in `crates/` names a phase, milestone, work
  package, delivery id or audit outcome. Process notes survive only as the
  behaviour they guarantee.
- One architecture tree. `docs/architecture/`, `docs/ARCHITECTURE.md` and the
  legacy root `EGRESS_ROADMAP.md` moved to `plans/archive/superseded-docs/`, and
  `scripts/check_doc_links.py` now fails on any relative link that does not
  resolve.
- Agent-facing artifacts: `AGENTS.md` rewritten to one fact per line, every skill
  carries `name` and `description` frontmatter validated by
  `scripts/check_skill_frontmatter.py`, and the twelve skill files are `SKILL.md`.

### Notes

- This entry was published 2026-12-08 from the `v1.0.13` tag. The eleven
  wheels and the sdist are on PyPI, the five prebuilt CLI archives are on the
  GitHub Release, and the 28 crates are on crates.io. `eggress-pproxy-compat`
  stays a manual channel and is not published.
- `cargo audit` reports one allowed warning at this commit: `chrono`
  unmaintained (tracked RUSTSEC-2026-0543). The `pin-project-lite` yank recorded
  earlier in this entry is resolved by the 0.2.19 bump.
