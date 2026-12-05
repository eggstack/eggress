# Installation

## Package name

The package is published on PyPI as `eggress`.

## Install from PyPI

```bash
pip install eggress
```

The canonical `eggress` wheel provides the `eggress` namespace. Install the
optional `eggress-pproxy-compat` distribution when the bounded top-level
`pproxy` namespace is required. Do not install that compatibility distribution
alongside upstream `pproxy` because both distributions provide the same namespace.

## Install from a wheel file

```bash
pip install eggress-*.whl
```

No Rust toolchain is required when installing from a pre-built wheel.

## Install from source

Requires a Rust toolchain (stable) and [maturin](https://github.com/PyO3/maturin).

```bash
cd crates/eggress-python
maturin build --release --out ../../dist
pip install ../../dist/eggress-*.whl
```

## Supported platforms

Prebuilt wheels are published for Linux x86_64/aarch64/armv7l (GNU + musllinux),
macOS x86_64/arm64, and Windows x86_64/ARM64. Exact tags: [PACKAGING.md](PACKAGING.md).

## Python version

Requires Python >= 3.9. Every GIL-enabled version from 3.9 to 3.15 resolves one
`cp39-abi3` wheel per platform.

Free-threaded CPython 3.14 additionally gets a version-specific
`cp314-cp314t` wheel for Linux x86_64 GNU, first shipped in 1.0.13; earlier
releases and every other free-threaded platform install from the source
distribution.

## Import examples

```python
import eggress

from eggress import pproxy
import pproxy

from eggress.pproxy import Server
```

## The `eggress.pproxy` namespace

The `eggress.pproxy` namespace provides compatibility helpers for translating
pproxy-style arguments and URIs into eggress TOML configuration. It is **not**
the bounded public replacement for `import pproxy`.

The pproxy compatibility layer exposes:

- `translate_pproxy_args(args)` — translate CLI arguments to TOML
- `translate_pproxy_uri(local, remotes)` — translate URIs to TOML
- `check_pproxy_args(args)` — alias for `translate_pproxy_args`
- `describe_reverse_pproxy_uri(uri)` — inspect a reverse pproxy URI

See [MIGRATION_FROM_PPROXY.md](MIGRATION_FROM_PPROXY.md) for migration
guidance.

## Native outbound client streams

`eggress.OutboundConnector` and `eggress.ProxyConnection` provide native TCP
streams without a temporary local listener. Install the optional cipher support
when using the AEAD API directly:

```bash
pip install "eggress[cipher-api]"
```

## See also

- [IMPORT_STRATEGY.md](IMPORT_STRATEGY.md) — canonical import paths
- [PACKAGING.md](PACKAGING.md) — wheel build matrix and module structure
- [MIGRATION_FROM_PPROXY.md](MIGRATION_FROM_PPROXY.md) — migrating from pproxy
- [RELEASE_CHECKLIST.md](RELEASE_CHECKLIST.md) — release procedure
