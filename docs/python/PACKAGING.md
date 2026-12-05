# Packaging

## Wheel build matrix

Wheels are built for ten targets using maturin, plus one free-threaded wheel:

| Platform | Architecture | libc | Wheel platform tag |
|----------|-------------|------|--------------------|
| Linux | x86_64 | GNU | `manylinux_2_17_x86_64` |
| Linux | aarch64 | GNU | `manylinux_2_17_aarch64` |
| Linux | armv7l | GNU | `manylinux_2_28_armv7l` |
| Linux | x86_64 | musl | `musllinux_1_2_x86_64` |
| Linux | aarch64 | musl | `musllinux_1_2_aarch64` |
| Linux | armv7l | musl | `musllinux_1_2_armv7l` |
| macOS | x86_64 | — | `macosx_10_12_x86_64` |
| macOS | arm64 | — | `macosx_11_0_arm64` |
| Windows | x86_64 | — | `win_amd64` |
| Windows | ARM64 | — | `win_arm64` |

Each target produces a platform-specific abi3 (`cp39-abi3`) wheel resolved by
pip for the host platform. A GIL-disabled interpreter resolves none of them, so
one additional version-specific `cp314-cp314t` wheel is built for Linux x86_64
GNU inside the PyPA manylinux_2_28 image (`/opt/python/cp314-cp314t`). That
family is additive: `cp39-abi3` stays the only family for GIL builds, and
`abi3t` is not built until a CPython 3.15 lane exists.

## Source distribution

`sdist` builds via `maturin sdist` produce a source archive that requires the
Rust toolchain to compile. The sdist includes:

- `crates/` — full Rust workspace source
- `python/` — pure Python package source
- `crates/eggress-python/pyproject.toml` — maturin build configuration

No pre-compiled artifacts are included in the sdist.

## `py.typed` marker

The `eggress/py.typed` marker file is included in all wheel builds, declaring
the package as PEP 561 compliant. Static type checkers (mypy, pyright) will
recognize inline types.

## No secrets in package data

The build and packaging pipeline does not include:

- Environment variables or API tokens
- TLS certificates or private keys
- Configuration files with real credentials
- `.env` files or secret snapshots

Generated test fixtures and config files in the repository use placeholder
credentials (`user:password`, `example.com`). These are never included in
published wheels.

## maturin as build backend

`pyproject.toml` declares `maturin` as the build backend:

```toml
[build-system]
requires = ["maturin>=1.0,<2.0"]
build-backend = "maturin"
```

The `[tool.maturin]` section configures:

- `features = ["pyo3/extension-module"]` — PyO3 extension module support
- `python-source = "../../python"` — pure Python source directory
- `module-name = "eggress._eggress"` — native module path
- `include = ["eggress/**/*.py", "eggress/py.typed"]` — package data

## Module structure

```
eggress/
├── __init__.py          # Re-exports all public symbols from _eggress + Python wrappers
├── _eggress.*.so        # Native extension (PyO3, platform-specific)
├── config.py            # EggressConfig wrapper
├── service.py           # EggressService, EggressHandle, AsyncEggressHandle
├── connection.py        # Connection (pproxy-style) wrapper
├── async_connection.py  # Async connection lifecycle helpers
├── pproxy.py            # pproxy migration/translation helpers
├── pproxy_connection.py # PPProxyService/PPProxyHandle wiring
├── protocol.py          # pproxy-compatible protocol objects
├── cipher.py            # AEAD cipher objects delegating to Rust
├── plugin.py            # bounded plugin callback bridge
├── outbound.py          # native sync/async outbound stream wrappers
├── _asyncio.py          # asyncio semantic bridge
├── _asyncio_adapter.py  # loop/coroutine adapters
├── wrapper.py           # shared wrapper utilities
├── exceptions.py        # Exception hierarchy
└── py.typed             # PEP 561 marker
```

- `eggress._eggress` — native extension compiled by maturin from
  `crates/eggress-python/src/lib.rs`. All blocking Rust calls release the GIL.
- Pure Python wrappers provide the public API, error hierarchy, and context
  manager support.

The top-level `pproxy` namespace is NOT part of this wheel; it belongs to the
separate `eggress-pproxy-compat` distribution (see IMPORT_STRATEGY.md).

## See also

- [INSTALLATION.md](INSTALLATION.md) — user-facing installation instructions
- [IMPORT_STRATEGY.md](IMPORT_STRATEGY.md) — canonical import paths
- [RELEASE_CHECKLIST.md](RELEASE_CHECKLIST.md) — release procedure
