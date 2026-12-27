from __future__ import annotations

import warnings

from eggress._asyncio import wrap_blocking_call
from enum import Enum
from typing import Any, Optional, Sequence

try:
    from eggress._eggress import (
        EggressError,
        ConnectionError as _NativeConnectionError,
        ConnectionClosedError as _NativeConnectionClosedError,
        TimeoutError as _NativeTimeoutError,
        DnsError as _NativeDnsError,
        AuthError as _NativeAuthError,
        TlsError as _NativeTlsError,
        UnsupportedFeatureError,
        PyConnection as _PyConnection,
        ConnectionCancelledError as _ConnectionCancelledError,
        UseAfterCloseError as _UseAfterCloseError,
        UdpAssociationError as _UdpAssociationError,
        UnsupportedCompositionError as _NativeUnsupportedCompositionError,
        LoopMismatchError as _NativeLoopMismatchError,
    )

    _HAS_NATIVE_CONNECTION = True
except ImportError:
    from eggress import EggressError, UnsupportedFeatureError

    _NativeConnectionError = EggressError  # type: ignore[no-redef]
    _NativeConnectionClosedError = EggressError  # type: ignore[no-redef]
    _NativeTimeoutError = EggressError  # type: ignore[no-redef]
    _NativeDnsError = EggressError  # type: ignore[no-redef]
    _NativeAuthError = EggressError  # type: ignore[no-redef]
    _NativeTlsError = EggressError  # type: ignore[no-redef]
    _NativeUnsupportedCompositionError = EggressError  # type: ignore[no-redef]
    _NativeLoopMismatchError = EggressError  # type: ignore[no-redef]
    _ConnectionCancelledError = EggressError  # type: ignore[no-redef]
    _UseAfterCloseError = EggressError  # type: ignore[no-redef]
    _UdpAssociationError = EggressError  # type: ignore[no-redef]

    def _PyConnection(*_args, **_kwargs):  # type: ignore[no-redef]
        from eggress import _raise_native_extension_error

        _raise_native_extension_error()

    _HAS_NATIVE_CONNECTION = False


class ConnectionState(str, Enum):
    CREATED = "created"
    CONNECTING = "connecting"
    CONNECTED = "connected"
    CLOSING = "closing"
    CLOSED = "closed"
    FAILED = "failed"


ConnectionError = _NativeConnectionError
ConnectionClosedError = _NativeConnectionClosedError
TimeoutError = _NativeTimeoutError
DnsError = _NativeDnsError
AuthError = _NativeAuthError
TlsError = _NativeTlsError


LoopMismatchError = _NativeLoopMismatchError


ConnectionCancelledError = _ConnectionCancelledError
UseAfterCloseError = _UseAfterCloseError
UdpAssociationError = _UdpAssociationError


UnsupportedCompositionError = _NativeUnsupportedCompositionError


class Connection:
    """eggress managed proxy connection (listener + relay).

    .. warning::

        This class starts a **full managed proxy service** (listener + relay),
        which is fundamentally different from pproxy's ``Connection`` factory.
        pproxy's ``Connection`` returns protocol handler objects for outbound
        connections; this class starts an inbound listener.

        For pproxy-compatible outbound connections, use
        :class:`~eggress.pproxy_connection.ProxyConnection` instead.

    Accepts pproxy-style URI strings and starts a managed proxy service
    that listens on the specified address and relays traffic through the
    configured proxy chain.

    Example::

        # This starts a SOCKS5 listener on an ephemeral port
        with Connection("socks5://127.0.0.1:0") as conn:
            print(conn.sockname)  # ('127.0.0.1', <port>)
    """

    __slots__ = ("_inner", "_state", "_closed")

    def __init__(self, *uris: str, **kwargs: Any) -> None:
        if kwargs:
            unexpected = ", ".join(sorted(kwargs))
            raise TypeError(f"unexpected keyword argument(s): {unexpected}")
        if not uris:
            raise ConnectionError("at least one URI argument is required")

        try:
            self._inner = _PyConnection(list(uris))
        except UnsupportedFeatureError:
            raise
        except EggressError as e:
            raise ConnectionError(str(e)) from e

        self._state = ConnectionState.CREATED
        self._closed = False

    @property
    def state(self) -> str:
        if self._closed:
            return ConnectionState.CLOSED.value
        try:
            return self._inner.state
        except Exception:
            return self._state.value

    @property
    def closed(self) -> bool:
        return self._closed or self._inner.closed

    @property
    def config(self) -> str:
        """Raw, credential-bearing TOML configuration.

        Use :attr:`redacted_config` for display, logging, and diagnostics.
        """
        return self._inner.config

    @property
    def redacted_config(self) -> str:
        """Credential-redacted TOML configuration for display and logging."""
        return self._inner.redacted_config

    @property
    def peername(self) -> tuple[str, int] | None:
        raw = self._inner.peername
        if raw is None:
            return None
        try:
            host, port_str = raw.rsplit(":", 1)
            return (host.strip("[]"), int(port_str))
        except (ValueError, IndexError):
            return None

    @property
    def sockname(self) -> tuple[str, int] | None:
        raw = self._inner.sockname
        if raw is None:
            return None
        try:
            host, port_str = raw.rsplit(":", 1)
            return (host.strip("[]"), int(port_str))
        except (ValueError, IndexError):
            return None

    def extra_info(self) -> dict[str, Any]:
        return self._inner.extra_info()

    def close(self) -> None:
        if self._closed:
            return
        self._state = ConnectionState.CLOSING
        try:
            self._inner.close()
        except Exception as e:
            self._state = ConnectionState.FAILED
            raise ConnectionError(f"close failed: {e}") from e
        self._closed = True
        self._state = ConnectionState.CLOSED

    def wait_closed(self) -> None:
        if self._closed:
            return
        self.close()

    async def aclose(self) -> None:
        # Blocking shutdown (joins service threads) via maintained bridge:
        # contextvars preservation + cancellation propagation, no direct
        # run_in_executor outside the canonical bridge.
        await wrap_blocking_call(self.close)

    async def await_closed(self) -> None:
        await wrap_blocking_call(self.wait_closed)

    def __enter__(self) -> Connection:
        return self

    def __exit__(
        self,
        exc_type: type[BaseException] | None,
        exc_val: BaseException | None,
        exc_tb: Any,
    ) -> bool:
        self.close()
        return False

    async def __aenter__(self) -> Connection:
        return self

    async def __aexit__(
        self,
        exc_type: type[BaseException] | None,
        exc_val: BaseException | None,
        exc_tb: Any,
    ) -> bool:
        await self.aclose()
        return False

    def __del__(self) -> None:
        if not getattr(self, "_closed", True):
            warnings.warn(
                "Connection was not properly closed. Use 'with' statement or call close().",
                ResourceWarning,
                stacklevel=2,
            )
            try:
                self._inner.close()
            except Exception:
                pass
            self._closed = True

    def __repr__(self) -> str:
        state = "closed" if self._closed else self.state
        try:
            sock = self._inner.sockname
        except Exception:
            sock = None
        return f"Connection(state='{state}', sockname={sock!r})"

    def __bool__(self) -> bool:
        return not self._closed
