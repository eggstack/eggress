from __future__ import annotations

import asyncio
import warnings
from typing import Any

from eggress._asyncio import AsyncBridge, CloseWaiter, LoopAffinityError, wrap_blocking_call
from eggress.connection import Connection, ConnectionError, ConnectionState


class AsyncConnection:
    """Async wrapper around Connection with loop affinity.

    Lifecycle invariants:

    - Created inside a running event loop; binds on first use.
    - Construction never blocks the event loop; the native connection starts
      lazily on :meth:`open`, ``async with``, or the first awaited lifecycle
      operation.
    - Cross-loop use raises :class:`LoopAffinityError` before any native
      work begins.
    - Cancellation propagates to the executor future (best-effort).
    - ``aclose()`` / ``await_closed()`` are idempotent and race-safe.
    - Multiple ``await_closed()`` callers all unblock simultaneously.
    - ``__del__`` never blocks; issues a ``ResourceWarning`` and best-
      effort closes the underlying connection.

    Usage::

        conn = await AsyncConnection.open("socks5://127.0.0.1:0")
        try:
            # use connection
            pass
        finally:
            await conn.aclose()

    Or::

        async with AsyncConnection("socks5://127.0.0.1:0") as conn:
            pass
    """

    __slots__ = (
        "_conn",
        "_loop",
        "_bridge",
        "_waiter",
        "_closed",
        "_uris",
        "_start_task",
    )

    def __init__(self, *uris: str, **kwargs: Any) -> None:
        try:
            self._loop = asyncio.get_running_loop()
        except RuntimeError:
            raise RuntimeError(
                "AsyncConnection must be created inside a running event loop. "
                "Use Connection for synchronous usage."
            )
        if kwargs:
            unexpected = ", ".join(sorted(kwargs))
            raise TypeError(f"unexpected keyword argument(s): {unexpected}")
        if not uris:
            raise ConnectionError("at least one URI argument is required")
        self._uris = tuple(uris)
        self._conn: Connection | None = None
        self._start_task: asyncio.Task[Connection] | None = None
        self._bridge = AsyncBridge(label="AsyncConnection")
        self._waiter = CloseWaiter()
        self._closed = False

    @classmethod
    async def open(cls, *uris: str, **kwargs: Any) -> AsyncConnection:
        """Create an AsyncConnection on the current running loop and start it."""
        conn = cls(*uris, **kwargs)
        await conn._ensure_started()
        return conn

    def _check_loop(self) -> None:
        """Verify we're being called from the correct event loop."""
        try:
            current_loop = asyncio.get_running_loop()
        except RuntimeError:
            return  # No running loop, skip check (sync context)
        if current_loop is not self._loop:
            raise LoopAffinityError(
                f"AsyncConnection was created on loop {self._loop!r} "
                f"but called from loop {current_loop!r}"
            )

    def _on_start_done(self, task: "asyncio.Task[Connection]") -> None:
        if task.cancelled():
            if self._start_task is task:
                self._start_task = None
            return
        error = task.exception()
        if error is not None:
            if self._start_task is task:
                self._start_task = None
            return
        conn = task.result()
        if self._conn is None:
            self._conn = conn
        if self._closed and not conn.closed:
            try:
                conn.close()
            except Exception:
                pass

    async def _ensure_started(self) -> Connection:
        """Start the native connection off the event loop, once."""
        self._check_loop()
        if self._conn is not None:
            if self._closed:
                raise ConnectionError("AsyncConnection is closed")
            return self._conn
        if self._closed:
            raise ConnectionError("AsyncConnection is closed")
        task = self._start_task
        if task is None:
            task = asyncio.ensure_future(wrap_blocking_call(Connection, *self._uris))
            self._start_task = task
            task.add_done_callback(self._on_start_done)
        try:
            conn = await asyncio.shield(task)
        except asyncio.CancelledError:
            raise
        except Exception:
            if self._start_task is task:
                self._start_task = None
            raise
        if self._closed:
            if not conn.closed:
                try:
                    conn.close()
                except Exception:
                    pass
            raise ConnectionError("AsyncConnection is closed")
        self._conn = conn
        return conn

    @property
    def state(self) -> str:
        self._check_loop()
        if self._closed:
            return ConnectionState.CLOSED.value
        if self._conn is None:
            if self._start_task is not None and not self._start_task.done():
                return ConnectionState.CONNECTING.value
            return ConnectionState.CREATED.value
        return self._conn.state

    @property
    def closed(self) -> bool:
        return self._closed or (
            self._conn is not None and self._conn.closed
        )

    @property
    def config(self) -> str:
        """Raw, credential-bearing TOML configuration.

        Use :attr:`redacted_config` for display, logging, and diagnostics.
        """
        self._check_loop()
        if self._conn is None:
            return ""
        return self._conn.config

    @property
    def redacted_config(self) -> str:
        """Credential-redacted TOML configuration for display and logging."""
        self._check_loop()
        if self._conn is None:
            return ""
        return self._conn.redacted_config

    @property
    def peername(self) -> tuple[str, int] | None:
        self._check_loop()
        if self._conn is None:
            return None
        return self._conn.peername

    @property
    def sockname(self) -> tuple[str, int] | None:
        self._check_loop()
        if self._conn is None:
            return None
        return self._conn.sockname

    def extra_info(self) -> dict[str, Any]:
        self._check_loop()
        if self._conn is None:
            return {"state": self.state}
        return self._conn.extra_info()

    async def aclose(self) -> None:
        """Async close. Idempotent and race-safe."""
        self._check_loop()
        if self._closed:
            return

        async def _cleanup() -> None:
            conn = self._conn
            if conn is None:
                start_task = self._start_task
                if start_task is not None and not start_task.done():
                    try:
                        await asyncio.shield(start_task)
                    except asyncio.CancelledError:
                        raise
                    except Exception:
                        return
                conn = self._conn
            if conn is not None:
                await self._bridge.run(conn.close)

        await self._waiter.close(_cleanup)
        self._closed = True
        self._bridge.close()

    async def await_closed(self) -> None:
        """Async wait for close. Idempotent and multi-waiter safe."""
        self._check_loop()
        await self._waiter.wait_closed()
        self._closed = True

    async def __aenter__(self) -> AsyncConnection:
        self._check_loop()
        await self._ensure_started()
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
        if getattr(self, "_closed", True):
            return
        conn = getattr(self, "_conn", None)
        if conn is not None and conn.closed:
            return
        warnings.warn(
            "AsyncConnection was not properly closed. "
            "Use 'async with' or call await aclose().",
            ResourceWarning,
            stacklevel=2,
        )
        self._closed = True
        try:
            if conn is not None:
                conn.close()
            else:
                start_task = getattr(self, "_start_task", None)
                if start_task is not None and not start_task.done():
                    start_task.cancel()
        except Exception:
            pass
        bridge = getattr(self, "_bridge", None)
        if bridge is not None:
            bridge.close()

    def __repr__(self) -> str:
        state = "closed" if self._closed else self.state
        try:
            sock = self._conn.sockname if self._conn is not None else None
        except Exception:
            sock = None
        return f"AsyncConnection(state='{state}', sockname={sock!r})"

    def __bool__(self) -> bool:
        return not self._closed
