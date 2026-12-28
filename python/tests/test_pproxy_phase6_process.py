"""Strict pproxy executable/process contract checks."""

from __future__ import annotations

import signal
import socket
import subprocess
import sys
import time
from pathlib import Path

import pytest


ROOT = Path(__file__).resolve().parents[2]


def run_pproxy(*args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, "-m", "pproxy", *args],
        cwd=ROOT,
        text=True,
        capture_output=True,
        timeout=15,
    )


def test_false_gap_options_fail_before_python_service_start():
    for args, expected in (
        (("--log", "ignored"), "--log"),
        (("--rulefile", "ignored"), "--rulefile"),
        (("--listen", "http://:0"), "--listen"),
        (("-s", "invalid"), "invalid choice"),
    ):
        result = run_pproxy(*args)
        assert result.returncode == 2, result.stderr
        assert expected in result.stderr
        assert "started" not in result.stderr


def test_python_test_mode_uses_native_bridge_without_listener_startup():
    result = run_pproxy(
        "-l",
        "http://:0",
        "-r",
        "socks5://127.0.0.1:1",
        "--test",
        "http://example.com/phase6",
    )
    assert result.returncode == 1, result.stderr
    assert "pproxy-upstream-0" in result.stdout
    assert "started" not in result.stderr
    assert "listen:" not in result.stderr

def test_python_translation_failures_exit_with_config_code():
    # Argument translation failures are configuration errors (exit 3), both
    # for normal startup and for the native --test bridge. A missing rules
    # file is a genuine translation failure; the implicit -l default listener
    # no longer produces a no-listener error.
    missing_remote = "http://proxy:8080?rules_file=/nonexistent/egress-rules.txt"
    for args in (
        ("-r", missing_remote),
        ("-r", missing_remote, "--test", "http://example.com/phase6"),
    ):
        result = run_pproxy(*args)
        assert result.returncode == 3, (args, result.returncode, result.stderr)
        assert "started" not in result.stderr


def test_python_test_mode_without_listener_uses_default_listener():
    result = run_pproxy("--test", "http://example.com/phase6")
    assert result.returncode == 0, result.stderr
    assert "started" not in result.stderr


def test_argparse_action_ordering_and_short_forms():
    for args in (
        ("--version",),
        ("--ver",),
        ("--version", "-s", "invalid"),
        ("--bogus", "--version"),
    ):
        result = run_pproxy(*args)
        assert result.returncode == 0, (args, result.stderr)
        assert result.stdout.strip().startswith("eggress-pproxy-compat "), (
            args,
            result.stdout,
        )

    help_result = run_pproxy("-h", "--bogus")
    assert help_result.returncode == 0
    assert "USAGE: pproxy [OPTIONS]" in help_result.stdout

    for args, expected in (
        (("-s", "invalid", "--version"), "invalid choice"),
        (("-h", "--s"), "ambiguous option"),
        (("--s",), "ambiguous option"),
        (("--", "-h"), "unknown option or positional argument"),
    ):
        result = run_pproxy(*args)
        assert result.returncode == 2, (args, result.stderr)
        assert expected in result.stderr, (args, result.stderr)

    for args in (
        ("-l=socks5://127.0.0.1:0", "--test", "http://example.com/phase6"),
        ("-vl", "socks5://127.0.0.1:0", "--test", "http://example.com/phase6"),
    ):
        result = run_pproxy(*args)
        assert result.returncode == 0, (args, result.stderr)
        assert "started" not in result.stderr


def _free_port() -> int:
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def _wait_for_port(port: int, proc: subprocess.Popen[str], deadline: float = 10.0) -> None:
    end = time.monotonic() + deadline
    while time.monotonic() < end:
        if proc.poll() is not None:
            stderr = proc.communicate(timeout=5)[1]
            raise AssertionError(
                f"pproxy exited before becoming ready: rc={proc.returncode}: {stderr}"
            )
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.2):
                return
        except OSError:
            time.sleep(0.05)
    raise AssertionError(f"pproxy did not listen on 127.0.0.1:{port}")


def test_python_bind_failure_exits_quickly_with_bind_code():
    occupied = socket.socket()
    occupied.bind(("127.0.0.1", 0))
    occupied.listen(1)
    try:
        port = occupied.getsockname()[1]
        started = time.monotonic()
        result = run_pproxy("-l", f"socks5://127.0.0.1:{port}")
        elapsed = time.monotonic() - started
    finally:
        occupied.close()
    assert result.returncode == 4, result.stderr
    assert "listener bind error" in result.stderr
    assert elapsed < 10.0, f"bind failure took {elapsed:.1f}s"
    assert "started" not in result.stderr


def test_python_daemon_warning_only_ignores_the_daemon_marker():
    result = run_pproxy("--daemon", "-l", "ssh://host:22")
    assert result.returncode == 5, result.stderr
    assert "--daemon is not applicable" in result.stderr
    assert "pproxy: unsupported:" in result.stderr
    assert "started" not in result.stderr


@pytest.mark.skipif(sys.platform == "win32", reason="POSIX signal exit codes")
def test_python_signal_exit_codes_and_daemon_warning():
    for signum, expected, extra in (
        (signal.SIGINT, 130, ()),
        (signal.SIGTERM, 143, ("--daemon",)),
    ):
        port = _free_port()
        proc = subprocess.Popen(
            [sys.executable, "-m", "pproxy", *extra, "-l", f"socks5://127.0.0.1:{port}"],
            cwd=ROOT,
            text=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
        )
        try:
            _wait_for_port(port, proc)
            proc.send_signal(signum)
            stderr = proc.communicate(timeout=10)[1]
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.communicate(timeout=5)
        assert proc.returncode == expected, stderr
        if extra:
            assert "--daemon is not applicable" in stderr
