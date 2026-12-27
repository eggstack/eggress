# Python Bindings Reference

Python bindings for the eggress proxy, built on PyO3 and the `eggress-embed` crate.

## Overview

The `eggress` Python package provides a Pythonic interface to the Rust-based
eggress proxy. It wraps the `eggress-embed` stable API via PyO3, giving Python
programs access to the full proxy lifecycle: configuration parsing, service
startup, status/metrics, hot-reload, and graceful shutdown.

The native module is built with [maturin](https://github.com/PyO3/maturin) and
distributed as a platform-specific wheel.

## Installation

### From PyPI (recommended)

```bash
pip install eggress
```

Prebuilt wheels are available for Linux x86_64/aarch64/armv7l (GNU + musl), macOS x86_64/arm64, and Windows x86_64/ARM64. Those wheels use the Python stable ABI (`abi3-py39`), so one wheel per platform supports all declared GIL-enabled Python versions (3.9–3.15; 3.15 is RC-qualified until final 3.15 is tested).

Free-threaded CPython cannot install that family: `abi3` does not apply to a GIL-disabled interpreter, and a free-threaded interpreter resolves `abi3t` tags, not `abi3`. The release workflow builds a version-specific `cp314-cp314t` wheel for Linux x86_64 GNU; it first appears in 1.0.13, so `v1.0.12` and earlier — and every other free-threaded target and 3.13t — fall back to the source distribution, which builds a version-specific extension against the host interpreter. The module keeps the GIL disabled: `sys._is_gil_enabled()` stays `False` before import, after import, and across service start/status/shutdown.

### Local development

```bash
# From the workspace root
cd crates/eggress-python
maturin build --release --target x86_64-apple-darwin   # adjust target
pip install --force-reinstall target/wheels/eggress-*.whl
```

### From a wheel file

```bash
pip install dist/eggress-*.whl
```

### From source distribution

```bash
pip install eggress --no-binary eggress
```

Requires a Rust toolchain. The source distribution builds the native extension locally.

### Requirements

- Python >= 3.9
- Rust toolchain (for building from source)
- maturin >= 1.0

## Quick start

### Context manager (recommended)

```python
from eggress import EggressService

toml = """
version = 1

[[listeners]]
name = "proxy"
bind = "127.0.0.1:1080"
protocols = ["socks5"]
"""

with EggressService.from_toml(toml).start() as handle:
    print("Listening on", handle.bound_addresses)
    # ... use the proxy ...
# service is shut down automatically
```

### Async context manager

```python
import asyncio
from eggress import EggressService

TOML = """
version = 1

[[listeners]]
name = "socks"
bind = "127.0.0.1:0"
protocols = ["socks5"]
"""

async def main():
    async with await EggressService.from_toml(TOML).astart() as handle:
        print("Listening on", await handle.bound_addresses())

asyncio.run(main())
```

### Explicit start/stop

```python
from eggress import EggressService

svc = EggressService.from_toml(toml)
handle = svc.start()

print(handle.status())
print(handle.metrics_text())

handle.shutdown()
```

### Loading from a file

```python
from eggress import EggressConfig, EggressService

config = EggressConfig.from_file("config.toml")
handle = EggressService(config).start()
```

### Starting from pproxy arguments

```python
from eggress import EggressService

svc = EggressService.from_pproxy_args([
    "-l", "socks5://127.0.0.1:1080",
    "-r", "http://proxy:8080",
])

with svc.start() as handle:
    print("Listening on", handle.bound_addresses)
```

Or use the convenience function:

```python
from eggress import start_pproxy

with start_pproxy(["-l", "socks5://:1080", "-r", "http://proxy:8080"]) as handle:
    print(handle.bound_addresses)
```

## API reference

### `EggressConfig`

Parsed and validated TOML configuration.

| Method | Description |
|---|---|
| `EggressConfig.from_toml(toml: str)` | Parse a TOML configuration string |
| `EggressConfig.from_file(path: str \| PathLike)` | Load and validate a TOML file |
| `config.redacted_toml() -> str` | TOML source with credentials redacted |

### `EggressService`

Pre-start service builder. Consumed by `start()`.

| Method | Description |
|---|---|
| `EggressService(config)` | Create from an `EggressConfig` |
| `EggressService.from_toml(toml: str)` | Parse TOML and create a service |
| `EggressService.from_file(path: str \| PathLike)` | Load file and create a service |
| `EggressService.from_pproxy_args(args, allow_partial=False)` | Create from pproxy-style CLI arguments |
| `service.start() -> EggressHandle` | Start the service (blocking) |
| `service.astart() -> AsyncEggressHandle` | Start asynchronously through the same compatibility-aware native selector as `start()` |

### `EggressHandle`

Handle to a running service. Supports the context manager protocol.

| Method / Property | Description |
|---|---|
| `handle.bound_addresses` | `dict[str, str]` — listener name to address mapping |
| `handle.status() -> dict` | Generation, readiness, uptime, connections, listeners, UDP, upstreams |
| `handle.metrics_text() -> str` | Prometheus metrics text |
| `handle.reload_toml(toml: str) -> dict` | Hot-reload routing/upstreams; returns `{generation, upstreams}` |
| `handle.shutdown()` | Graceful shutdown (idempotent) |
| `with handle:` | Context manager — calls `shutdown()` on exit |

### `AsyncEggressHandle`

Async handle to a running service. All methods return awaitables.

| Method | Description |
|---|---|
| `await handle.bound_addresses` | Listener name to address mapping |
| `await handle.status() -> dict` | Current service status |
| `await handle.metrics_text() -> str` | Prometheus metrics text |
| `await handle.reload_toml(toml: str) -> dict` | Hot-reload routing |
| `await handle.shutdown()` | Graceful shutdown |
| `async with handle:` | Async context manager |

## Connection object

`eggress.Connection` provides a pproxy-compatible low-level connection object backed by Rust-owned networking. Connection exception names from `eggress.connection`, `eggress.exceptions`, and `eggress._eggress` remain importable; the maintained facade uses the native connection hierarchy so broad native and facade catches agree.

### Constructor

```python
conn = Connection('socks5://:1080', 'http://proxy:8080')
```

Accepts pproxy-style URI arguments (variadic `*uris`). Builds shared semantic translation intermediates once, then projects them to native typed config/runtime forms for startup (no TOML serialize/parse round-trip) and to TOML for display/migration/diagnostics; creates an embedded service, and returns a managed connection object. TOML is a presentation/compatibility projection, not the execution path.

### Properties

- `state` — current lifecycle state string: `"created"`, `"connecting"`, `"connected"`, `"closing"`, `"closed"`, `"failed"`
- `closed` — `True` when the connection is closed or failed
- `config` — the raw TOML configuration used by this connection (may contain credentials)
- `redacted_config` — the same TOML with credentials masked; use for logs and display
- `peername` — remote address as `(host, port)` tuple, or `None`
- `sockname` — local bound address as `(host, port)` tuple, or `None`

### Methods

- `extra_info()` — returns a dict with state, bound address, remote address, and error info
- `close()` — close the connection and shut down the underlying service (idempotent)
- `wait_closed()` — wait for the connection to close (initiates close if needed)

### Async methods

- `aclose()` — async version of `close()`
- `await_closed()` — async version of `wait_closed()`

### Context manager

Supports both sync and async context managers:

```python
with Connection('socks5://:1080') as conn:
    print(conn.sockname)

async with Connection('socks5://:1080') as conn:
    print(conn.state)
```

### Async outbound I/O and resource management

Native `PyOutboundStream.write(data)` and high-level `OutboundStream.write(data)`
are synchronous completion operations: they submit to the ordered native write
pump and wait on the completion barrier before returning success. Queued bytes
are never reported as durably written.

`AsyncOutboundStream.write(data)` remains synchronous and returns the number of
bytes accepted, but only submits via the private native `_submit_write` to the
same ordered pump. Transport I/O runs on the shared Tokio runtime;
`await stream.drain()` is the completion and failure point for writes submitted
before it. `close()` is non-blocking and interrupts a pending `read()`, while
`await stream.wait_closed()` waits for pump cleanup. Boxed transports remain supported; no file descriptor is
required. `OutboundConnector.preview_connect()["hop_count"]` reports chain hops
(`hop_count()`, 0 for direct), not the upstream count.

If a `Connection` object is garbage collected without being closed, a `ResourceWarning` is issued and best-effort cleanup is performed. Always prefer explicit `close()` or context manager usage.

### Exception hierarchy

All connection-specific exceptions inherit from `EggressError`. The
`eggress.connection`, `eggress.exceptions`, top-level `eggress`, and native
`eggress._eggress` names for the same exception are a single runtime class
identity (not parallel hierarchies):

- `ConnectionError` — base for all connection errors
- `ConnectionClosedError` — operation on a closed connection
- `TimeoutError` — connection or operation timed out
- `DnsError` — DNS resolution failure
- `AuthError` — authentication failure
- `TlsError` — TLS handshake failure
- `LoopMismatchError` — used from wrong event loop
- `ConnectionCancelledError` — operation was cancelled
- `UseAfterCloseError` — operation attempted on a closed connection
- `UdpAssociationError` — UDP association failure
- `UnsupportedCompositionError` — unsupported protocol/transport composition

### Connection statistics

```python
from eggress.connection import Connection

# Get live/total connection counts (useful for leak detection)
stats = Connection.connection_stats()
print(stats)  # {"live": 2, "total_created": 15}

# Reset counters (useful in tests)
Connection.reset_connection_stats()
```

### Async wrapper

For asyncio-native usage with loop affinity checking:

```python
import asyncio
from eggress.async_connection import AsyncConnection

async def main():
    async with AsyncConnection("socks5://:1080") as conn:
        print(conn.state)
        print(conn.sockname)

asyncio.run(main())
```

`AsyncConnection` wraps `Connection` and adds:
- **Loop affinity**: created on a specific event loop; operations from a different loop raise `LoopAffinityError`
- **`AsyncConnection.open(*uris)`**: async class method for ergonomic creation
- **`aclose()` / `await_closed()`**: native async close/wait — idempotent and race-safe
- **`async with` context manager**: automatic cleanup with no resource warnings
- **Cancellation propagation**: cancelling `aclose()` does not corrupt state
- **Multi-waiter close**: multiple concurrent `await_closed()` callers all unblock

### Async bridge (Phase C5)

The `eggress._asyncio` module provides the core async primitives used by
`AsyncConnection`, `AsyncEggressHandle`, and `Server`:

- **`AsyncBridge`**: Enforces loop affinity (first-use binding), propagates
  cancellation to executor futures, preserves operation exception identity,
  and preserves `contextvars` across the bridge. Idempotent `close()`.
- **`CloseWaiter`**: Coordinates concurrent `close()` and `wait_closed()`
  callers. `close()` runs an optional cleanup callback, then signals all
  waiters. Idempotent, race-safe, handles cleanup exceptions.
- **`LoopAffinityError`**: Raised when an async operation crosses loop boundaries.

### Python version compatibility (Phase C5)

The `eggress._compat` module centralizes version-specific logic:

- **`PY_VERSION`**, **`PY_MAJOR`**, **`PY_MINOR`**: runtime version tuple
- **`HAS_TASKGROUP`**: `True` on Python 3.11+ (TaskGroup/ExceptionGroup built-in)
- **`HAS_EXCEPTIONGROUP`**: same as `HAS_TASKGROUP`
- **`CANCELLED_ERROR_BASE`**: `BaseException` on 3.9+, `Exception` on older
- **`get_running_loop()`**: returns the running loop or `None`
- **`cancelled_error_is_base(exc)`**: normalised CancelledError check

## Error model

All exceptions inherit from `EggressError`, which inherits from Python's
`Exception`. Subclasses map to specific error categories:

```
Exception
└── EggressError
    ├── ConfigError        — invalid or unsupported configuration
    ├── StartupError       — service failed to start
    ├── ReloadError        — hot-reload failed
    ├── ShutdownError      — shutdown encountered an error
    ├── UnsupportedFeatureError — requested feature not available
    ├── InternalError      — unexpected internal failure
    ├── ConnectionError    — base for all connection errors
    │   ├── ConnectionClosedError — operation on closed connection
    │   ├── TimeoutError         — connection or operation timed out
    │   ├── DnsError             — DNS resolution failure
    │   ├── AuthError            — authentication failure
    │   ├── TlsError             — TLS handshake failure
    │   ├── ConnectionCancelledError — operation was cancelled
    │   ├── UseAfterCloseError   — operation on closed connection
    │   └── UdpAssociationError  — UDP association failure
    ├── LoopMismatchError  — used from wrong event loop
    └── UnsupportedCompositionError — unsupported protocol/transport composition
```

`ConfigError` is also a subclass of `EggressError`, so catching either works:

```python
from eggress import EggressConfig, ConfigError

try:
    EggressConfig.from_toml("invalid")
except ConfigError:
    print("bad config")
except EggressError:
    print("other eggress error")
```

## Thread and GIL behavior

All Rust calls that perform blocking I/O or CPU work release the GIL via
`py.detach()`. This means:

- Multiple Python threads can call eggress methods without serializing on the GIL.
- The Tokio runtime inside the service runs on dedicated threads and does not
  hold the Python GIL.
- Service startup (`start()`) blocks the calling thread while the Rust runtime
  initializes, but does not hold the GIL.
- Lifecycle calls are safe and idempotent from any thread. `start()`,
  `shutdown()`, `close()`, `wait_closed()`, and `restore()` keep their state in
  take-once interior storage, so a second caller arriving while the first has
  released the GIL gets the documented result (a no-op, or the existing
  "already started"/"handle consumed" error) instead of
  `RuntimeError: Already borrowed`.
- `close()` interrupts a pending `read()`: the blocked reader unblocks with
  `ConnectionClosedError` rather than waiting for the peer.
- A stream has single-reader semantics. Concurrent readers serialize on the
  stream without holding the GIL, so an unrelated Python thread keeps running
  while a read waits.

## Lifecycle management

**Always use explicit lifecycle management.** Do not rely on Python garbage
collection or `__del__` to shut down the service. Object destruction is a
best-effort fallback, not the lifecycle API.

### Context manager (recommended)

```python
with EggressService.from_toml(toml).start() as handle:
    print("Listening on", handle.bound_addresses)
    # ... use the proxy ...
# service is shut down automatically on exit
```

### Explicit start/stop

```python
handle = EggressService.from_toml(toml).start()
try:
    print(handle.status())
finally:
    handle.shutdown()
```

### Async context manager

```python
async with await EggressService.from_toml(TOML).astart() as handle:
    print("Listening on", await handle.bound_addresses())
# service is shut down automatically on exit
```

### Why explicit lifecycle?

- `shutdown()` is idempotent: calling it twice is safe.
- `__exit__` calls `shutdown()` and returns `False` (exceptions propagate).
- `__aexit__` awaits `shutdown()` and returns `False`.
- Rust `Drop` cancels the shutdown token and attempts a best-effort join with
  a 5-second timeout. If the process exits before the timeout, cleanup may be
  incomplete. Relying on `Drop` for lifecycle management is unreliable.
- After `shutdown()` or `__exit__`, subsequent calls to `status()`,
  `bound_addresses()`, etc. raise a clear error ("handle consumed").

## Metrics and status

```python
with EggressService.from_toml(toml).start() as handle:
    # Prometheus text format
    print(handle.metrics_text())

    # Structured status
    status = handle.status()
    print(f"Generation: {status['generation']}")
    print(f"Ready: {status['readiness']}")
    print(f"Active connections: {status['active_connections']}")
    print(f"Listeners: {status['listeners']}")
```

## Reload support

Hot-reload replaces routing rules, upstream definitions, upstream groups, and
health configuration. Listener topology (bind addresses, protocol detection) is
not changed and requires a full restart.

```python
new_config = """
version = 1

[[listeners]]
name = "proxy"
bind = "127.0.0.1:1080"
protocols = ["socks5"]

[[upstreams]]
name = "upstream1"
addr = "proxy.example:8080"
"""

result = handle.reload_toml(new_config)
print(f"Generation: {result['generation']}")
```

A failed reload leaves the service running with the previous configuration.

## pproxy compatibility

The Python bindings expose the `eggress-pproxy-compat` translation layer directly.
Translate pproxy-style arguments without subprocesses:

```python
from eggress import translate_pproxy_args, translate_pproxy_uri, check_pproxy_args

# Translate CLI args
result = translate_pproxy_args(["-l", "socks5://:1080", "-r", "http://proxy:8080"])
print(result.toml)
print(result.warnings)
print(result.unsupported)

# Translate URI strings
result = translate_pproxy_uri("socks5://:1080", ["http://proxy:8080"])

# Start a service directly from pproxy args
from eggress import start_pproxy
with start_pproxy(["-l", "socks5://:1080"]) as handle:
    ...
```

### Translation result types

| Type | Description |
|---|---|
| `TranslationResult` | Result with `.toml`, `.warnings`, `.unsupported`, `.ok`, `.config()` |
| `TranslationWarning` | `.category` and `.message` describing a partial-behavior note |
| `UnsupportedFeature` | `.feature` and `.message` for unsupported pproxy features |

## URI inspection and diagnostics (Phase 31)

### `check_pproxy_uri(uri)`

Parse a pproxy URI and return structured information. Never raises — errors
are captured in the `error` field of the returned `UriInfo`.

```python
from eggress import check_pproxy_uri

info = check_pproxy_uri("socks5://user:pass@example.com:1080+tls")
print(info.scheme)       # "socks5"
print(info.host)         # "example.com"
print(info.port)         # 1080
print(info.tls)          # True
print(info.has_auth)     # True
print(info.ok)           # True (no error)

# Error handling
info = check_pproxy_uri("invalid://")
print(info.ok)           # False
print(info.error)        # error message
```

| Field | Type | Description |
|---|---|---|
| `scheme` | `str` | Protocol scheme (socks5, http, ss, etc.) |
| `host` | `str` | Target host |
| `port` | `int` | Target port |
| `tls` | `bool` | TLS enabled |
| `ssl` | `bool` | SSL suffix present (normalized to +tls in display) |
| `inbound` | `bool` | Inbound listener mode (+in modifier) |
| `backward_num` | `int` | Backward chain depth |
| `has_auth` | `bool` | Credentials present |
| `has_rule` | `bool` | Rule query parameter present |
| `is_reverse_listener` | `bool` | Reverse listener scheme (bind/listen/backward/rebind) |
| `redacted_display` | `str` | URI display with credentials redacted |
| `error` | `str \| None` | Parse error message (None if successful) |
| `ok` | `bool` | True if no parse error |

### `redact_pproxy_uri(uri)`

Return the URI with credentials redacted. Raises `EggressError` on invalid URI.

```python
from eggress import redact_pproxy_uri

print(redact_pproxy_uri("socks5://secret:word@proxy:1080"))
# "socks5://****:****@proxy:1080"
```

### `diagnostics_for_uri(uri)`

Translate a URI and return structured diagnostics for all warnings and
unsupported features. Raises `EggressError` on invalid URI.

```python
from eggress import diagnostics_for_uri

diags = diagnostics_for_uri("ssh://proxy:22")
for d in diags:
    print(f"[{d.code}] {d.message}")
    print(f"  Suggestion: {d.suggestion}")
```

| Field | Type | Description |
|---|---|---|
| `code` | `str` | Stable diagnostic code (e.g., "unsupported_protocol") |
| `feature_id` | `str` | Feature identifier |
| `tier` | `str` | Compatibility tier |
| `message` | `str` | Human-readable message |
| `suggestion` | `str` | Suggested action |

### `supported_features()`

Return a list of all supported pproxy protocol features as strings.

```python
from eggress import supported_features

features = supported_features()
print("socks5" in features)  # True
print("http" in features)    # True
print("ssh" in features)     # True in the default build
```

## Reverse URI inspection (Phase 31)

### `describe_reverse_pproxy_uri(uri)`

Parse a pproxy reverse URI and return a structured :class:`ReverseUriSummary`.
Never raises; returns a summary with safe defaults for invalid input.

```python
from eggress import describe_reverse_pproxy_uri

summary = describe_reverse_pproxy_uri("socks5+in://user:pass@host:1080")
print(summary.role)          # "client"
print(summary.toml_section)  # "reverse_clients"
print(summary.has_auth)      # True
print(summary.tls)           # False
print("+in" in summary.modifiers)  # True
```

| Field | Type | Description |
|---|---|---|
| `role` | `str` | `"server"`, `"client"`, or `"unknown"` |
| `scheme` | `str` | URI scheme |
| `target` | `str` | Redacted `host:port` (never includes credentials) |
| `has_auth` | `bool` | Credentials present in URI |
| `toml_section` | `str` | `"reverse_servers"`, `"reverse_clients"`, or `"unknown"` |
| `tls` | `bool` | TLS modifier present |
| `modifiers` | `tuple[str, ...]` | URI modifiers (e.g., `"+in"`, `"+tls"`) |

## Config explanation (Phase 31)

The `explain_*` functions parse a configuration source and return a structured
dict describing listeners, upstreams, upstream groups, rules, reverse servers,
and reverse clients. They never raise on invalid input.

### `explain_config_toml(toml_str)`

```python
from eggress import explain_config_toml

info = explain_config_toml("""
version = 1

[[listeners]]
name = "socks"
bind = "127.0.0.1:1080"
protocols = ["socks5"]
""")
print(info["listeners"])   # [{"name": "socks", "bind": "127.0.0.1:1080", ...}]
print(info["upstreams"])   # []
print(info["rules"])       # []
```

### `explain_pproxy_args(args)`

Translate pproxy CLI arguments and return a dict with the same shape as
`explain_config_toml`, plus `warnings`, `unsupported`, `toml`, `raw_toml`, and
`ok` keys. `toml` is credential-redacted; `raw_toml` is the unredacted
configuration for callers that need the raw value.

```python
from eggress import explain_pproxy_args

info = explain_pproxy_args(["-l", "socks5://:1080", "-r", "http://proxy:8080"])
print(info["ok"])        # True
print(info["warnings"])  # []
print(info["toml"])      # full TOML config
```

### `explain_pproxy_uri(uri)`

Translate a single pproxy URI and return a dict with the same shape as
`explain_pproxy_args` (redacted `toml` plus additive unredacted `raw_toml`).

## Routing and upstream helpers (Phase 31)

### `route_explain(config_toml, target)`

Compile a TOML config and run the routing engine against the target address.
Returns a dict describing the matched rule, action, upstream group, scheduler,
eligible upstreams, and selected upstream.

```python
from eggress import route_explain

info = route_explain(toml_str, "example.com:443")
print(info["matched_rule"])
print(info["action"])            # "direct" | "deny" | "use_upstream"
print(info["upstream_group"])
print(info["scheduler"])
print(info["selected_upstream"])
```

### `check_upstream(uri, timeout=5.0)`

Attempt a TCP connection to the upstream URI. Returns a dict with `host`,
`port`, `scheme`, `has_auth`, `redacted_uri`, `connected`, `latency_us`,
and `error` keys.

```python
from eggress import check_upstream

result = check_upstream("socks5://proxy.example.com:1080", timeout=2.0)
if result["connected"]:
    print(f"latency: {result['latency_us']} us")
else:
    print(f"error: {result['error']}")
```

## Package metadata (Phase 32)

### `version()`

```python
import eggress
print(eggress.version())  # e.g. "1.0.13"
```

### `capabilities()`

Return a dict describing eggress capabilities and runtime metadata:

```python
import eggress
caps = eggress.capabilities()
print(caps["version"])                      # e.g. "1.0.13"
print(caps["python_version"])               # "3.12.4"
print(caps["pproxy_compatibility_version"]) # "2.7.9"
print(caps["supported_protocols"])          # ["http", "socks4", "socks4a", "socks5", ...]
print(caps["supported_schedulers"])         # ["round_robin", "least_connections", "first_available"]
```

### `compatibility_version()`

Return the pproxy version that eggress targets for compatibility.

```python
from eggress.pproxy import compatibility_version

print(compatibility_version())  # "2.7.9"
```

## Server (Phase C3)

`Server` is a pproxy-compatible server wrapper that manages the full
lifecycle: construction, start, observe, reload, and close. It translates
pproxy-style listen/remote URIs to eggress configuration and delegates to
the underlying Rust supervisor.

```python
from eggress import Server

# Sync usage
with Server(listen=["socks5://127.0.0.1:1080"], remote=["http://proxy:8080"]) as srv:
    print(srv.addresses)     # {"socks5": "127.0.0.1:1080"}
    print(srv.is_ready)      # True
    print(srv.sessions)      # 0 (active connections)
    print(srv.status())      # {"readiness": True, "active_connections": 0, ...}

# Async usage
async with Server(config=my_config) as srv:
    print(srv.addresses)

# Blocking (main thread only)
server = Server(listen=["socks5://:1080"], remote=["http://proxy:8080"])
server.run()  # blocks until SIGINT/SIGTERM
```

### Constructor

```python
Server(
    listen=None,       # list[str] — pproxy listener URIs
    remote=None,       # list[str] — pproxy upstream URIs
    *,                 # keyword-only
    config=None,       # EggressConfig — pre-built config (mutually exclusive with listen/remote)
    allow_partial=False,  # bool — start even with unsupported features
)
```

### Lifecycle methods

| Method | Returns | Description |
|---|---|---|
| `start()` | `self` | Start the server; returns self for chaining |
| `stop()` | `None` | Stop the server (alias for `close()`) |
| `close()` | `None` | Stop the server; idempotent |
| `run()` | `None` | Start and block until SIGINT/SIGTERM (main thread only) |
| `astart()` | `self` | Async start through the shared `AsyncBridge` and the same compatibility-aware selector as `start()` |
| `aclose()` | `None` | Async stop through the handle's shared `AsyncBridge` |
| `wait_closed()` | `None` | Async wait until server is closed |
| `reload(toml)` | `dict` | Hot-reload routing/upstreams/health from TOML |

### Properties

| Property | Type | Description |
|---|---|---|
| `addresses` | `dict[str, str]` | Bound listener addresses; empty when stopped |
| `is_ready` | `bool` | True when service is started and ready |
| `listener_info` | `list[dict]` | Listener details from the running service; empty when stopped |
| `metrics_text` | `str` | Prometheus metrics text; empty when stopped |
| `config` | `EggressConfig` | The configuration used to construct/start the server |
| `sessions` | `int` | Number of active connections; 0 when stopped |
| `last_error` | `Exception \| None` | Most recent error from start/reload/shutdown |

### Observability

```python
srv = Server(listen=["socks5://127.0.0.1:0"])
srv.start()

# Structured status
status = srv.status()
print(status["readiness"])           # True
print(status["active_connections"])  # 0
print(status["listeners"])           # [{name, bind, protocols, ...}, ...]

# Active session count
print(srv.sessions)  # 0

# Error tracking
print(srv.last_error)  # None (no errors yet)
```

### Hot reload

Only routing, upstreams, groups, and health settings are hot-reloadable.
Listener topology changes require a restart.

```python
srv.reload(new_toml_config)
```

### Resource management

`Server` supports sync and async context managers, and issues a
`ResourceWarning` if garbage-collected without being properly closed.

```python
# Recommended: use context manager
with Server(listen=["socks5://127.0.0.1:0"]) as srv:
    ...

# Or explicit close
srv = Server(listen=["socks5://127.0.0.1:0"])
srv.start()
try:
    ...
finally:
    srv.close()
```

### Thread safety

- Construction: safe from any thread
- `start()`/`close()`: safe from any thread, including concurrent callers
  (close is idempotent; a second start raises the documented "already started"
  error)
- `run()`: must be called from the main thread
- `astart()`/`aclose()`: must be called from an asyncio event loop thread

### Server test coverage

The `Server` class is tested by 84 tests in `python/tests/test_server_lifecycle.py`:

- **Import & construction** (11 tests): argument validation, config property, `allow_partial`
- **Start/stop lifecycle** (13 tests): start, close, idempotent close, context managers, `wait_closed`, `run()`
- **Observability** (15 tests): `status()`, `sessions`, `last_error`, `is_ready`, `listener_info`, `metrics_text`
- **Reload & error paths** (2 tests): reload before start, reload with valid TOML
- **Multi-instance & protocol relay** (8 tests): SOCKS5 relay, multiple listeners, coexistence with `PPProxyService`
- **TLS** (2 tests): TLS listener with self-signed cert, TLS config presence
- **Auth** (3 tests): auth listener start, wrong-password rejection, auth config presence
- **Chains & routing** (2 tests): upstream chain config, chain URI translation
- **UDP** (2 tests): UDP-enabled listener, standalone UDP mode
- **IPv6** (1 test): IPv6 loopback listener (platform-gated)
- **Loop & thread** (2 tests): loop affinity, interpreter shutdown
- **Exception mapping** (4 tests): bind conflict, TLS missing cert, invalid TOML, invalid reload TOML
- **Advanced lifecycle** (8 tests): partial bind rollback, GIL release, FD leak detection, pproxy examples (socks, multi-listener, auth, chain), close with active session, reload with upstream change, sessions with active connection, status listeners, metrics content

### Phase C5 asyncio semantic compatibility (107 tests)

The `test_asyncio_semantic.py` suite covers all 10 workstreams:

- **Loop-affinity** (7 tests): construction outside loop, first-use binding, cross-loop error, sequential loops, concurrent thread loops
- **Native awaitable bridge** (8 tests): return values, args/kwargs, contextvars, executor dispatch, exception conversion, cancellation, close idempotency, post-close error, `__del__` warning
- **Cancellation semantics** (3 tests): cancel during bridge run, cancel aclose, cancel astart
- **Cancellation semantics extended** (9 tests): cancel wait_closed, concurrent cancel aclose, cancel server wait_closed, concurrent bridge.cancel, cancel-close idempotent, aclose leaves reusable, plugin timeout, plugin CancelledError, handle shutdown cancel
- **Close/shutdown ordering** (11 tests): `CloseWaiter` mark_closed/failed, idempotent close, cleanup callbacks, cleanup exceptions, multi-waiter, `AsyncConnection` close/await_closed, `Server` close/aclose/wait_closed
- **Callback/context** (6 tests): contextvars preservation, exception capture, timeout, reentrancy detection, bounded concurrency, async shutdown
- **Exception/task reporting** (3 tests): CancelledError mapping, exception chaining, asyncio debug mode
- **Interpreter/GC safety** (9 tests): `__del__` warnings, no-warn after close, context managers, repeated `asyncio.run()` cycles
- **Version compatibility** (5 tests): `_compat` module exports, `get_running_loop`, `cancelled_error_is_base`, `HAS_TASKGROUP`, init exports
- **Stress/race** (6 tests): concurrent waiters, rapid cycles, bridge stress, plugin stress, server stress, cancel-during-close
- **Stress/race extended** (9 tests): AsyncConnection/Server repeated loops, concurrent close/aclose, rapid mark, rapid open/close, plugin stress, context manager stress
- **Cross-loop AsyncConnection** (2 tests): cross-loop detection via live threads, AsyncBridge cross-loop both live
- **Asyncio debug-mode extended** (4 tests): bridge run+close, CloseWaiter multi-waiter, plugin executions, concurrent bridge runs under debug mode
- **Representative pproxy programs** (8 tests): server lifecycle, async context manager, service from args, translation, compatibility check, concurrent servers, hot reload, plugin callbacks
- **Manifest/doc agreement** (8 tests): async method docstrings, invariant documentation, compat version, C1 classification, cancellation test count, stress test count
- **Documentation contract** (7 tests): API surface verification for all new types

## pproxy oracle testing (Phase 29)

The Python bindings include an oracle test harness that verifies eggress
Python API behavior against a frozen pproxy 2.7.9 API snapshot. Tests are
**auto-gated** — they require pproxy to be installed and skip otherwise.
The legacy env var `EGRESS_REQUIRE_PPROXY_ORACLE=1` is accepted for backward
compatibility but is no longer required.

```bash
# Run oracle tests (auto-skips if pproxy is not installed)
python -m pytest python/tests/test_pproxy_oracle.py -v
```

The oracle fixture lives at `tests/compat/fixtures/pproxy_api_snapshot.json`
and is generated by `scripts/snapshot_pproxy_api.py`. The test suite covers:

- Module exports parity
- Protocol class availability
- Translation function behavior
- Snapshot consistency

Phase 29 deliverables include 66 compatibility fixture test cases
(`tests/compat/fixtures/python_api_cases.toml`), 12 new manifest entries,
and comprehensive API inventory documents under `docs/python/`.

## Limitations

- **Blocking native start**: `start()` is synchronous; `astart()` provides the
  maintained async facade through `AsyncBridge`.
- **Single-threaded startup**: The service runs one Tokio runtime internally.
  Concurrent `start()` calls on the same `EggressService` will fail.
- **No listener hot-reload**: Adding or removing listeners requires a full
  restart.
- **Unix-domain sockets**: supported by the Rust runtime
  (`UnixListenerConfig`, compiled Unix listener state, `unix_socket` runtime
  tests). Distinguish three layers: (1) runtime capability exists, (2) generic
  `RuntimeConfig`/`EggressConfig::from_toml` exposes it through the
  embed/Python service facade, (3) no dedicated Python Unix-listener
  convenience class exists — configure via TOML/`EggressConfig`, not via a
  special Python object.
- **Platform-specific wheels**: Each platform/architecture requires its own
  built wheel.
- **pproxy compat**: Shadowsocks TCP uses standard SIP003 AEAD framing
  (wire-compatible with `shadowsocks-rust`/`ssserver`/`sslocal`). Runtime
  capability, service-facade exposure, and dedicated Python convenience API
  are distinct: the generic `RuntimeConfig` path supports Shadowsocks/Trojan
  listener sections; the embed/Python service facade exposes TCP/UDP upstream
  Shadowsocks plus SOCKS5/HTTP inbound convenience paths in the current
  release. Legacy stream ciphers are compiled into the default wheel via
  `legacy-crypto` and remain compatibility-only. SSH upstreams are compiled in
  via `ssh`; SSH remains upstream-only. Linux pproxy daemon mode is compiled in
  via `pproxy-daemon`. Multiple remotes default to round-robin.
- **mypy/typing**: `py.typed` marker plus maintained `.pyi` stubs ship for all
  public modules (see “Type stubs” below). PyO3 private-implementation
  attributes may still have limitations where tests/type checking prove them;
  runtime/stub agreement is covered by public-export and API-boundary tests.
  Do not claim complete static-typing quality beyond what is tested.

## Relationship to pproxy compatibility

The Python bindings bundle the internal `eggress-pproxy-compat` translation layer
directly via `translate_pproxy_args`, `translate_pproxy_uri`, and
`check_pproxy_args`. See the [pproxy compatibility](#pproxy-compatibility)
section above. For CLI-based translation, you can still use:

```bash
eggress pproxy translate -- -l socks5://:1080 -r http://proxy:8080
```

### Native outbound streams and Python imports

`OutboundConnector` opens a TCP stream through the configured upstream chain
without starting a local listener. The blocking methods release the GIL while
Rust performs DNS, handshakes, and relay setup:

```python
from eggress import OutboundConnector

connector = OutboundConnector.from_pproxy_uri("direct://127.0.0.1:0")
stream = connector.connect_tcp("example.com", 443, timeout=10)
stream.sendall(b"GET / HTTP/1.0\\r\\nHost: example.com\\r\\n\\r\\n")
response = stream.recv(4096)
stream.close()
```

`OutboundStream` supports `read`, `recv`, `readexactly`, `write`, `sendall`,
`drain`, `write_eof`, `close`, `wait_closed`, `peername`, `sockname`, and
`get_extra_info`. `OutboundConnector.aconnect_tcp()` returns
`AsyncOutboundStream`. `ProxyConnection.tcp_connect()` and `atcp_connect()`
use this native path and never create a temporary local listener. UDP remains
listener-based.

The canonical `eggress` wheel installs only the `eggress` namespace; it never
aliases `pproxy` through `sys.modules` and does not install a top-level
`pproxy` package. The optional `eggress-pproxy-compat` distribution owns the
bounded top-level `pproxy` compatibility package. Uninstall upstream `pproxy`
before installing the compatibility distribution because both own the same
import namespace.

**Bundled helper approach:** use the `eggress.pproxy` subpackage for
translation and service helpers:

```python
from eggress.pproxy import compatibility_version
from eggress import translate_pproxy_args, check_pproxy_args, start_pproxy
```

## Phase 40: pproxy-shaped migration API

### PPProxyService

`PPProxyService` is a pproxy-shaped migration service builder that accepts
pproxy-style arguments and manages the service lifecycle. Its object, stream,
and async contracts are not strict pproxy drop-in contracts.

```python
from eggress import PPProxyService

# From pproxy CLI args
with PPProxyService.from_args(["-l", "socks5://:1080", "-r", "http://proxy:8080"]) as handle:
    print(handle.bound_addresses)

# From local/remote URIs
with PPProxyService.from_uri("socks5://127.0.0.1:0") as handle:
    print(handle.bound_addresses)

# From TOML string
with PPProxyService.from_toml(toml_str) as handle:
    print(handle.bound_addresses)

# From TOML file
with PPProxyService.from_file("config.toml") as handle:
    print(handle.bound_addresses)
```

Factory methods:

- `from_args(args, allow_partial=False)` — pproxy CLI arguments. Process-level `--test` and `--daemon` are translated as configuration/diagnostics only; `--test` execution and the foreground `--daemon` warning live in the `python -m pproxy` entry point (`pproxy.server.main`).
- `from_uri(local, remotes=(), allow_partial=False)` — local URI and optional remote URIs
- `from_toml(toml)` — TOML configuration string
- `from_file(path)` — path to TOML configuration file
- `start()` — start the service and return an `EggressHandle`

### PPProxyHandle

`PPProxyHandle` is a type alias for `EggressHandle`. All handle
operations (`bound_addresses`, `status`, `metrics_text`, `reload_toml`,
`shutdown`) are available.

### CompatibilityReport

`check_pproxy_args` returns a `CompatibilityReport` instead of a
`TranslationResult`. The report includes tier classification, diagnostics,
parsed URIs, and generated TOML.

```python
from eggress import check_pproxy_args

report = check_pproxy_args(["-l", "socks5://127.0.0.1:0"])
print(report.tier)       # "drop_in", "compatible_with_warning", "native_equivalent", "intentional_non_parity", or "unsupported"
print(report.ok)         # True if no unsupported features
print(report.toml)       # Generated TOML (credentials redacted)
print(report.features)   # List[FeatureInfo]
print(report.parsed_uris)  # Dict[str, UriInfo]
```

Fields:

- `tier: str` — "drop_in", "compatible_with_warning", "native_equivalent", "intentional_non_parity", or "unsupported"
- `ok: bool` — True if no unsupported features
- `warnings: list[Diagnostic]` — translation warnings
- `unsupported: list[Diagnostic]` — unsupported feature diagnostics
- `diagnostics: list[Diagnostic]` — all diagnostics combined
- `features: list[FeatureInfo]` — feature tier classifications
- `toml: str | None` — generated TOML with redacted credentials
- `parsed_uris: dict[str, UriInfo]` — parsed URI info from args
- `raw_args: list[str]` — original input arguments

### FeatureInfo

Each feature from the pproxy compatibility manifest:

- `feature_id: str` — feature identifier
- `tier: str` — "drop_in", "compatible_with_warning", "native_equivalent", "intentional_non_parity", or "unsupported"
- `supported: bool` — whether eggress supports this feature

### Updated start_pproxy

`start_pproxy` now supports multiple input modes (mutually exclusive):

```python
import eggress

# From pproxy CLI args
with eggress.start_pproxy(["-l", "socks5://:1080"]) as handle:
    print(handle.bound_addresses)

# From local URI
with eggress.start_pproxy(local="socks5://127.0.0.1:0") as handle:
    print(handle.bound_addresses)

# From TOML string
with eggress.start_pproxy(config=toml_str) as handle:
    print(handle.bound_addresses)

# From TOML file
with eggress.start_pproxy(config_path="config.toml") as handle:
    print(handle.bound_addresses)
```

Parameters:

- `args` — pproxy CLI-style arguments
- `local` — single local listener URI
- `remote` — remote upstream URI or list of URIs
- `config` — TOML configuration string
- `config_path` — path to TOML configuration file
- `allow_partial` — start even with unsupported features
- `background` — reserved for API compatibility
- `log_format` — reserved for future use

### Type stubs

`.pyi` stub files are provided for all public modules; declarations include the
strict `parse_pproxy_cli` binding, `run_pproxy_test`, `Connection.redacted_config`,
and `TranslationResult.tier`:

- `eggress/_eggress.pyi` — native extension module
- `eggress/__init__.pyi` — public API
- `eggress/pproxy.pyi` — pproxy compatibility layer
- `eggress/service.pyi` — service and handle classes
- `eggress/config.pyi` — configuration
- `eggress/exceptions.pyi` — exception types

### Credential redaction

The `CompatibilityReport.toml` output has credentials automatically
redacted. Password values are replaced with `"****"` and URI credentials
are replaced with `****@host:port`. `explain_pproxy_args`/`explain_pproxy_uri`
return a redacted `toml` alongside an additive unredacted `raw_toml`, and
`Connection.config`/`AsyncConnection.config` remain raw while
`redacted_config` returns the masked TOML for logs and display.

## Protocol Objects (Phase C4)

The `eggress.protocol` module provides pproxy-compatible protocol objects for
composition resolution and configuration.  These objects carry typed metadata
matching pproxy 2.7.9's `pproxy.proto` interface without reimplementing the
wire protocol.

### Supported protocols

| Class | Scheme | Rust backend | Status |
|-------|--------|-------------|--------|
| `Direct` | `direct` | `eggress-core` | Supported |
| `HTTP` | `http` | `eggress-protocol-http` | Supported |
| `HTTPOnly` | `httponly` | `eggress-protocol-http` | Supported |
| `Socks4` | `socks4` | `eggress-protocol-socks` | Supported |
| `Socks5` | `socks5` | `eggress-protocol-socks` | Supported |
| `SS` | `ss` | `eggress-protocol-shadowsocks` | AEAD only |
| `Trojan` | `trojan` | `eggress-protocol-trojan` | Supported |
| `WS` | `ws` | `eggress-protocol-websocket` | Supported |
| `H2` | `h2` | `eggress-protocol-http` | Supported |
| `Transparent` | — | `eggress-server` | Linux/macOS |
| `Redir` | `redir` | `eggress-server` | Linux only |
| `Pf` | `pf` | `eggress-server` | macOS only |
| `Tunnel` | `tunnel` | `eggress-protocol-raw` | Supported |
| `Echo` | `echo` | `eggress-server` | Testing |

### Unsupported protocols

| Class | Reason |
|-------|--------|
| `SSR` | Legacy Shadowsocks — rejected with clear diagnostics |
| `H3` | HTTP/3/QUIC — optional behind the `quic` feature |
| `SSH` | Optional native upstream transport; protocol-class facade remains structural |

### Usage

```python
from eggress.protocol import MAPPINGS, get_protos, Socks5, SS, Direct

# Look up protocol by scheme
proto_cls = MAPPINGS["socks5"]  # Socks5

# Parse protocol list from URI
error, protos = get_protos(["http+ss"])
# error is None, protos = [HTTP(), SS()]

# Direct instantiation
p = Socks5()
print(p.name)  # 'socks5'
print(p.reuse)  # False
```

### MAPPINGS dict

`MAPPINGS` maps 21 scheme strings to protocol classes (or empty strings for
TLS/QUIC/in markers):

```python
MAPPINGS = {
    "direct": Direct, "http": HTTP, "httponly": HTTPOnly,
    "socks": Socks5, "socks4": Socks4, "socks5": Socks5,
    "ss": SS, "ssr": SSR, "trojan": Trojan, "ws": WS,
    "h2": H2, "h3": H3, "ssh": SSH,
    "redir": Redir, "pf": Pf, "tunnel": Tunnel, "echo": Echo,
    "ssl": "", "secure": "", "quic": "", "in": "",
}
```

### Security

- Protocol parameters containing secrets (e.g. Shadowsocks passwords) are
  redacted in `repr()` and `str()`.
- Objects are picklable for config serialization.
- Equality and hashing are based on `(type, param)`.

## Cipher Objects (Phase C4)

The `eggress.cipher` module provides pproxy-compatible cipher objects matching
pproxy 2.7.9's `pproxy.cipher` interface.

### Supported ciphers

| Class | Name | Key length | Status |
|-------|------|-----------|--------|
| `AES_256_GCM_Cipher` | `aes-256-gcm` | 32 | AEAD — delegates to Rust |
| `AES_192_GCM_Cipher` | `aes-192-gcm` | 24 | AEAD — delegates to Rust |
| `AES_128_GCM_Cipher` | `aes-128-gcm` | 16 | AEAD — delegates to Rust |
| `ChaCha20_IETF_POLY1305_Cipher` | `chacha20-ietf-poly1305` | 32 | AEAD — delegates to Rust |

### Legacy ciphers (unsupported)

All stream ciphers (`rc4`, `rc4-md5`, `chacha20`, `chacha20-ietf`, `salsa20`),
block CFB/CFB8/OFB/CTR variants (`aes-*-cfb`, `aes-*-cfb8`, `aes-*-ofb`,
`aes-*-ctr`, `bf-cfb`, `cast5-cfb`, `des-cfb`) are recognized in `MAP` but
raise `UnsupportedFeatureError` on encrypt/decrypt.  Legacy ciphers are handled
by Track F (not Phase C4).

### Usage

```python
from eggress.cipher import MAP, get_cipher, AES_256_GCM_Cipher

# Look up cipher class by name
cipher_cls = MAP["aes-256-gcm"]  # AES_256_GCM_Cipher

# Create cipher from pproxy-style string
error, apply_fn = get_cipher("aes-256-gcm:mypassword")
# error is None, apply_fn is callable

# Manual instantiation
cipher = AES_256_GCM_Cipher(b"32-byte-key-here-for-testing")
print(cipher.name())  # 'aes-256-gcm'
```

### Key derivation

pproxy uses OpenSSL's `EVP_BytesToKey` (MD5-based) for stream cipher key
derivation.  AEAD ciphers use the raw key directly (HKDF is done at the
protocol level in Rust).

### Security

- Key material is never exposed in `repr()`, `str()`, logs, or exceptions.
- `get_cipher()` accepts the `!ota` marker for One-Time Authentication.
- `PacketCipher` wraps ciphers for UDP datagram use.

## Plugin Bridge (Phase C4, C5)

The `eggress.plugin` module provides a bounded, cancellation-safe bridge between
Rust async tasks and Python callbacks for pproxy-compatible plugin extension points.

### Architecture

```
Rust task → PluginBridge.submit_async() → asyncio.Semaphore (backpressure)
         → CallbackWrapper.execute() → Python callback (GIL acquired)
         → CallbackResult → Rust task
```

Key properties:
- **Bounded concurrency**: `max_queue` controls maximum concurrent callbacks
- **Timeout enforcement**: per-callback and per-call timeouts
- **Cancellation propagation**: `asyncio.CancelledError` flows through
- **Reentrancy detection**: prevents recursive callback submission; uses `contextvars.ContextVar` for per-task isolation (Phase C5), so different asyncio tasks on the same thread are not falsely flagged
- **Contextvars preservation**: caller-side context is copied and restored during callback execution (Phase C5)
- **GIL safety**: GIL acquired only during callback execution
- **Backpressure**: new submissions suspend when at capacity
- **Async shutdown**: `shutdown_async(cancel_active=True)` cancels tracked tasks (Phase C5)

### Usage

```python
from eggress.plugin import PluginRegistry, PluginBridge

registry = PluginRegistry()
registry.register("on_connect", my_handler)

bridge = PluginBridge(registry=registry, max_queue=64)

# Async usage
result = await bridge.submit_async("on_connect", peer_addr="1.2.3.4:80")

# Sync usage (creates event loop internally)
result = bridge.submit("on_connect", peer_addr="1.2.3.4:80")

bridge.shutdown()
```

### Built-in hooks

| Hook | When called |
|------|------------|
| `on_protocol_detect` | During protocol detection |
| `on_cipher_select` | During cipher selection |
| `on_connect` | Connection established |
| `on_data` | Data transfer (costly — no queue by default) |

### Error types

- `PluginError` — base error
- `PluginTimeoutError` — callback exceeded timeout
- `PluginRejectedError` — callback rejected the operation
- `PluginShutdownError` — bridge is shut down
- `PluginReentrantError` — recursive callback detected

## Milestone C: Functional Internal API

Milestone C makes the Python internals exposed by `pproxy==2.7.9` behaviorally functional, not merely import-compatible.

### Completed workstreams

- **C1 — Server utilities**: `prepare_ciphers()` builds real cipher objects from cipher specs; `check_server_alive()` performs real TCP connectivity checks; `compile_rule()` returns structured rule data; `stream_handler()` and `datagram_handler()` are functional handlers.
- **C8 — TLS wrapping**: `pproxy.proto.sslwrap()` is a functional TLS wrapping function using Python's `ssl` module.
- **C9/C10 — Cipher inventory and key derivation**: All non-AEAD stream ciphers (RC4, RC4-MD5, ChaCha20, ChaCha20-IETF, AES-CFB/CFB8/OFB/CTR) have functional encrypt/decrypt via the `cryptography` library. RC4 uses a pure-Python implementation. Salsa20, Blowfish, CAST5, DES remain unsupported. `_evp_bytes_to_key()` corrected to match OpenSSL's algorithm. `-py` variant aliases added.
- **C11 — PacketCipher**: `PacketCipher.encrypt()` and `PacketCipher.decrypt()` are functional for AEAD ciphers.
- **C12 — Plugin registry**: Already fully implemented in Milestone B.
- **C14 — Exceptions and debug behavior**: Graceful fallback for missing native extension.

### Test coverage

342 Python tests pass, including 73 new Milestone C functional tests and 25 pproxy compat tests. Tests cover cipher round-trips, key derivation, server utilities, protocol namespace, and address parsing.

### Out of scope (Milestone D)

- QUIC/H3 transport is optional behind the `quic` feature; SSH remains
  available behind its own optional feature.
- Salsa20, Blowfish, CAST5, DES ciphers (no `cryptography` backend)
- UDP chains containing non-UDP protocols and reverse composition beyond the documented compatibility adapter
- Full CLI/process parity

## Wrapper and Composition Objects (Phase C4)

The `eggress.wrapper` module provides TLS, plugin, and chain composition
objects that wrap base protocols to add transport layers, matching pproxy's
composition model.

### Classes

| Class | Purpose |
|-------|---------|
| `BaseWrapper` | Abstract base — delegates metadata to inner protocol |
| `TLS(inner, certfile, keyfile, sni)` | Wraps any protocol with TLS transport |
| `Plugin(inner, handler)` | Wraps any protocol with a plugin callback |
| `Chain(protocols)` | Ordered list of protocols/wrappers |
| `normalize_chain(protocols)` | Orders protocols: base → TLS → Plugin |

### Usage

```python
from eggress.protocol import SS, Socks5
from eggress.wrapper import TLS, Plugin, Chain, normalize_chain

# Wrap SS with TLS
tls_ss = TLS(SS("aes-256-gcm:password"), certfile="/path/cert.pem", sni="example.com")

# Wrap with plugin
plugin_ss = Plugin(SS("aes-256-gcm:password"), handler=my_callback)

# Create a chain
chain = Chain([SS("aes-256-gcm:password"), TLS(...)])

# Normalize ordering (base first, then TLS, then Plugin)
normalized = normalize_chain([TLS(...), SS("aes-256-gcm:password"), Plugin(...)])
# → Chain([SS(...), TLS(...), Plugin(...)])

# Flat list unwraps wrappers
flat = chain.flat()  # → [SS(...)]

# Validate against composition constraints
errors = chain.validate()  # → [] if valid
```

### Properties

All wrappers delegate these to the inner protocol:
- `target`, `dest`, `source` — composition cell resolution
- `_SUPPORTED_IN_EGRESS`, `_TRAFFIC_KINDS`, `_ROLE` — A2 metadata

### Serialization

All wrapper and chain objects support pickle, copy, and deepcopy.
