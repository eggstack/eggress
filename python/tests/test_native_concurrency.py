"""Native binding concurrency regressions (Delivery M005).

Every probe that could block indefinitely on a regressed build runs in a child
process with a timeout, so a regression fails the suite instead of hanging it.
"""

from __future__ import annotations

import asyncio
import subprocess
import sys
import textwrap
import threading
import time
from pathlib import Path

import pytest

pytest.importorskip("eggress._eggress")


_ROOT = Path(__file__).resolve().parents[2]
_VALID_TOML = """\
version = 1
[[listeners]]
name = "socks"
bind = "127.0.0.1:0"
protocols = ["socks5"]
"""


def _run_child(code: str, *, timeout: float = 6.0) -> subprocess.CompletedProcess[str]:
    """Run a native probe out-of-process so deadlocks are bounded."""
    try:
        return subprocess.run(
            [sys.executable, "-c", textwrap.dedent(code)],
            cwd=str(_ROOT),
            capture_output=True,
            text=True,
            timeout=timeout,
            check=False,
        )
    except subprocess.TimeoutExpired as exc:
        pytest.fail(f"native concurrency probe timed out after {timeout}s: {exc}")


def _assert_child_ok(result: subprocess.CompletedProcess[str], name: str) -> None:
    assert result.returncode == 0, (
        f"{name} child failed (exit {result.returncode})\n"
        f"stdout:\n{result.stdout}\nstderr:\n{result.stderr}"
    )


def test_concurrent_status_and_metrics():
    """Concurrent shared borrows of status and metrics remain safe."""
    result = _run_child(f"""
        import threading
        from eggress import EggressService
        service = EggressService.from_toml({ _VALID_TOML!r })
        handle = service.start()
        errors = []
        barrier = threading.Barrier(9, timeout=4)
        def inspect_handle():
            try:
                barrier.wait()
                for _ in range(20):
                    assert isinstance(handle.status(), dict)
                    assert isinstance(handle.metrics_text(), str)
            except BaseException as exc:
                errors.append(exc)
        workers = [threading.Thread(target=inspect_handle, daemon=True) for _ in range(8)]
        for worker in workers: worker.start()
        barrier.wait()
        for worker in workers: worker.join(timeout=3)
        assert not any(worker.is_alive() for worker in workers), "worker stalled"
        assert not errors, errors
        handle.shutdown()
        print("PASS")
    """)
    _assert_child_ok(result, "concurrent status and metrics")
    assert "PASS" in result.stdout


def test_concurrent_shutdown_is_idempotent():
    """Repeated barrier-synchronized shutdown races return normally."""
    result = _run_child(f"""
        import threading
        from eggress import EggressService
        toml = { _VALID_TOML!r }
        for trial in range(20):
            handle = EggressService.from_toml(toml).start()
            barrier = threading.Barrier(5, timeout=3)
            errors = []
            def stop():
                try:
                    barrier.wait()
                    handle.shutdown()
                except BaseException as exc:
                    errors.append(exc)
            workers = [threading.Thread(target=stop, daemon=True) for _ in range(4)]
            for worker in workers: worker.start()
            barrier.wait()
            for worker in workers: worker.join(timeout=2)
            assert not any(worker.is_alive() for worker in workers), "trial stalled"
            assert not errors, errors
        print("PASS 20 trials")
    """, timeout=10.0)
    _assert_child_ok(result, "concurrent shutdown")
    assert "PASS 20 trials" in result.stdout


def test_shutdown_racing_status_does_not_raise_borrow_error():
    """Status racing shutdown may see consumed state, never a borrow error."""
    result = _run_child(f"""
        import threading
        from eggress import EggressService, EggressError
        handle = EggressService.from_toml({ _VALID_TOML!r }).start()
        barrier = threading.Barrier(7, timeout=4)
        errors = []
        def statuses():
            try:
                barrier.wait()
                for _ in range(100):
                    try:
                        handle.status()
                    except EggressError as exc:
                        if "handle consumed" not in str(exc): errors.append(exc)
            except BaseException as exc:
                errors.append(exc)
        def shutdown():
            try:
                barrier.wait()
                handle.shutdown()
            except BaseException as exc:
                errors.append(exc)
        workers = [threading.Thread(target=statuses, daemon=True) for _ in range(5)]
        workers.append(threading.Thread(target=shutdown, daemon=True))
        for worker in workers: worker.start()
        barrier.wait()
        for worker in workers: worker.join(timeout=3)
        assert not any(worker.is_alive() for worker in workers), "worker stalled"
        assert not errors, errors
        print("PASS")
    """)
    _assert_child_ok(result, "shutdown racing status")
    assert "PASS" in result.stdout


def test_double_start_raises_already_started():
    """Racing starts of one builder yield one handle and one started error."""
    result = _run_child(f"""
        import threading
        from eggress import EggressService, EggressError
        toml = { _VALID_TOML!r }
        for trial in range(5):
            service = EggressService.from_toml(toml)
            barrier = threading.Barrier(3, timeout=3)
            results = []
            def start():
                try:
                    barrier.wait()
                    results.append(service.start())
                except BaseException as exc:
                    results.append(exc)
            workers = [threading.Thread(target=start, daemon=True) for _ in range(2)]
            for worker in workers: worker.start()
            barrier.wait()
            for worker in workers: worker.join(timeout=3)
            assert not any(worker.is_alive() for worker in workers), "start worker stalled"
            handles = [item for item in results if not isinstance(item, BaseException)]
            errors = [item for item in results if isinstance(item, BaseException)]
            try:
                assert len(handles) == 1, results
                assert len(errors) == 1, results
                assert isinstance(errors[0], EggressError), repr(errors[0])
                assert "already started" in str(errors[0]), repr(errors[0])
            finally:
                for handle in handles: handle.shutdown()
        print("PASS 5 trials")
    """, timeout=10.0)
    _assert_child_ok(result, "double start")
    assert "PASS 5 trials" in result.stdout


def test_duplicate_restore_is_idempotent():
    """Concurrent duplicate proxy restore is safe; platform refusal skips."""
    result = _run_child("""
        import threading
        import eggress._eggress as native
        try:
            applied = native.apply_system_proxy("http", "127.0.0.1:1")
        except Exception as exc:
            print("SKIP: platform refused system-proxy setup: " + str(exc))
            raise SystemExit(0)
        errors = []
        barrier = threading.Barrier(3, timeout=3)
        def restore():
            try:
                barrier.wait()
                applied.restore()
            except BaseException as exc:
                errors.append(exc)
        workers = [threading.Thread(target=restore, daemon=True) for _ in range(2)]
        for worker in workers: worker.start()
        barrier.wait()
        for worker in workers: worker.join(timeout=2)
        assert not any(worker.is_alive() for worker in workers), "restore stalled"
        assert not errors, errors
        applied.restore()
        print("PASS")
    """)
    if result.stdout.startswith("SKIP:"):
        pytest.skip(result.stdout.strip())
    _assert_child_ok(result, "duplicate system-proxy restore")
    assert "PASS" in result.stdout


def test_close_interrupts_pending_read():
    """Closing a stream promptly interrupts a peer-silent pending read."""
    result = _run_child("""
        import socket, threading, time
        from eggress.outbound import OutboundConnector
        listener = socket.socket()
        listener.bind(("127.0.0.1", 0))
        listener.listen(1)
        peer_ready = threading.Event()
        peers = []
        def accept_peer():
            try:
                peer, _ = listener.accept()
                peers.append(peer)
                peer_ready.set()  # deliberately never send data
            except OSError:
                pass
        threading.Thread(target=accept_peer, daemon=True).start()
        host, port = listener.getsockname()
        stream = OutboundConnector.from_pproxy_uri("direct://127.0.0.1:0").connect_tcp(host, port, timeout=3)
        assert peer_ready.wait(2), "peer did not accept connection"
        entered = threading.Event()
        finished = threading.Event()
        def pending_read():
            entered.set()
            try: stream.read(1)
            except BaseException: pass
            finally: finished.set()
        reader = threading.Thread(target=pending_read, daemon=True)
        reader.start()
        assert entered.wait(1), "reader did not start"
        time.sleep(0.08)
        started = time.monotonic()
        stream.close()
        elapsed = time.monotonic() - started
        assert elapsed < 0.8, f"close took {elapsed:.3f}s"
        reader.join(timeout=1)
        assert not reader.is_alive(), "pending read stayed blocked after close"
        assert finished.is_set(), "pending read did not finish"
        for peer in peers: peer.close()
        listener.close()
        print("PASS")
    """, timeout=5.0)
    _assert_child_ok(result, "close interrupts pending read")
    assert "PASS" in result.stdout


def test_concurrent_reads_do_not_stall_other_threads():
    """A blocked second reader cannot starve an unrelated counter thread."""
    result = _run_child("""
        import socket, threading, time
        from eggress.outbound import OutboundConnector
        listener = socket.socket()
        listener.bind(("127.0.0.1", 0))
        listener.listen(1)
        peer_ready = threading.Event()
        peers = []
        def accept_peer():
            try:
                peer, _ = listener.accept()
                peers.append(peer)
                peer_ready.set()  # leave both reads blocked
            except OSError:
                pass
        threading.Thread(target=accept_peer, daemon=True).start()
        host, port = listener.getsockname()
        stream = OutboundConnector.from_pproxy_uri("direct://127.0.0.1:0").connect_tcp(host, port, timeout=3)
        assert peer_ready.wait(2), "peer did not accept connection"
        first_started = threading.Event()
        second_started = threading.Event()
        def read(started):
            started.set()
            try: stream.read(1)
            except BaseException: pass
        first = threading.Thread(target=read, args=(first_started,), daemon=True)
        first.start()
        assert first_started.wait(1)
        time.sleep(0.08)
        second = threading.Thread(target=read, args=(second_started,), daemon=True)
        second.start()
        assert second_started.wait(1)
        last_tick = [time.monotonic()]
        running = threading.Event()
        running.set()
        def counter():
            while running.is_set():
                last_tick[0] = time.monotonic()
                time.sleep(0.005)
        ticker = threading.Thread(target=counter, daemon=True)
        ticker.start()
        time.sleep(0.2)
        gap = time.monotonic() - last_tick[0]
        running.clear()
        stream.close()
        first.join(timeout=1)
        second.join(timeout=1)
        listener.close()
        for peer in peers: peer.close()
        assert not first.is_alive() and not second.is_alive(), "reader stayed blocked after close"
        assert gap < 0.15, f"counter made no progress for {gap:.3f}s while second read blocked"
        print("PASS")
    """, timeout=5.0)
    _assert_child_ok(result, "concurrent readers and counter")
    assert "PASS" in result.stdout


def test_async_bridge_two_thread_first_use_raises_loop_affinity():
    """Two active loops racing for first use have one owner and one rejection."""
    result = _run_child("""
        import asyncio, threading
        from eggress._asyncio import AsyncBridge, LoopAffinityError
        bridge = AsyncBridge(label="two-thread-first-use")
        barrier = threading.Barrier(2, timeout=3)
        outcomes = []
        errors = []
        def use_from_thread():
            loop = asyncio.new_event_loop()
            asyncio.set_event_loop(loop)
            async def use_bridge():
                barrier.wait()
                await bridge.run(lambda: None)
            try:
                loop.run_until_complete(use_bridge())
                outcomes.append("bound")
            except LoopAffinityError:
                outcomes.append("affinity")
            except BaseException as exc:
                errors.append(exc)
            finally:
                loop.close()
        workers = [threading.Thread(target=use_from_thread, daemon=True) for _ in range(2)]
        for worker in workers: worker.start()
        for worker in workers: worker.join(timeout=4)
        bridge.close()
        assert not any(worker.is_alive() for worker in workers), "bridge binding thread stalled"
        assert not errors, errors
        assert sorted(outcomes) == ["affinity", "bound"], outcomes
        print("PASS")
    """)
    _assert_child_ok(result, "two-thread first-use bridge binding")
    assert "PASS" in result.stdout


def test_cancelled_then_reused_bridge():
    """Cancelling a bridge await leaves it usable for a subsequent call."""
    result = _run_child("""
        import asyncio, threading
        import pytest
        from eggress._asyncio import AsyncBridge
        async def exercise():
            bridge = AsyncBridge(label="cancel-reuse")
            started = threading.Event()
            release = threading.Event()
            def blocked_call():
                started.set()
                release.wait(1.5)
            try:
                task = asyncio.create_task(bridge.run(blocked_call))
                assert await asyncio.wait_for(asyncio.to_thread(started.wait), timeout=1)
                task.cancel()
                with pytest.raises(asyncio.CancelledError):
                    await asyncio.wait_for(task, timeout=1)
                release.set()
                assert await asyncio.wait_for(bridge.run(lambda: "reused"), timeout=1) == "reused"
            finally:
                release.set()
                bridge.close()
        asyncio.run(exercise())
        print("PASS")
    """)
    _assert_child_ok(result, "cancelled then reused bridge")
    assert "PASS" in result.stdout
