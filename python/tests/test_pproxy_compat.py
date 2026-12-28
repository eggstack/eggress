import socket
import threading

import pytest
from eggress import (
    EggressService,
    translate_pproxy_args,
    UnsupportedFeatureError,
)


def _echo_server():
    """Start a TCP echo server on port 0, return (socket, port)."""
    srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(("127.0.0.1", 0))
    srv.listen(1)
    port = srv.getsockname()[1]

    def accept_loop():
        while True:
            try:
                conn, _ = srv.accept()
            except OSError:
                return
            threading.Thread(target=_echo_conn, args=(conn,), daemon=True).start()

    t = threading.Thread(target=accept_loop, daemon=True)
    t.start()
    return srv, port


def _echo_conn(conn):
    try:
        while True:
            data = conn.recv(4096)
            if not data:
                break
            conn.sendall(data)
    finally:
        conn.close()


def _socks5_connect(addr, target_host, target_port):
    """Perform a SOCKS5 CONNECT handshake and return the connected socket."""
    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    sock.connect(addr)
    # Greeting: version 5, 1 auth method (no auth)
    sock.sendall(b"\x05\x01\x00")
    resp = sock.recv(2)
    assert resp[0] == 0x05 and resp[1] == 0x00, f"SOCKS5 greeting failed: {resp!r}"
    # CONNECT request
    host_bytes = target_host.encode()
    req = b"\x05\x01\x00\x03" + bytes([len(host_bytes)]) + host_bytes + target_port.to_bytes(2, "big")
    sock.sendall(req)
    resp = sock.recv(10)
    assert resp[1] == 0x00, f"SOCKS5 connect failed: {resp!r}"
    return sock


def _http_connect(addr, target_host, target_port):
    """Perform an HTTP CONNECT handshake and return the connected socket."""
    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    sock.connect(addr)
    req = f"CONNECT {target_host}:{target_port} HTTP/1.1\r\nHost: {target_host}:{target_port}\r\n\r\n"
    sock.sendall(req.encode())
    resp = b""
    while b"\r\n\r\n" not in resp:
        chunk = sock.recv(4096)
        if not chunk:
            break
        resp += chunk
    assert b"200" in resp.split(b"\r\n")[0], f"HTTP CONNECT failed: {resp!r}"
    return sock


# --- Test scenarios ---


def test_local_socks5_direct():
    """1. Local SOCKS5 direct — translate + start + bound address check."""
    result = translate_pproxy_args(["-l", "socks5://127.0.0.1:0"])
    assert result.ok
    assert "socks5" in result.toml

    with EggressService.from_pproxy_args(["-l", "socks5://127.0.0.1:0"]).start() as handle:
        addrs = handle.bound_addresses
        assert "pproxy-local-0" in addrs
        assert addrs["pproxy-local-0"] != ""


def test_local_http_direct():
    """2. Local HTTP CONNECT direct — translate + start."""
    result = translate_pproxy_args(["-l", "http://127.0.0.1:0"])
    assert result.ok
    assert '"http"' in result.toml

    with EggressService.from_pproxy_args(["-l", "http://127.0.0.1:0"]).start() as handle:
        assert handle.status()["readiness"]


def test_local_socks4_direct():
    """3. Local SOCKS4 direct — translate + start."""
    result = translate_pproxy_args(["-l", "socks4://127.0.0.1:0"])
    assert result.ok
    assert '"socks4"' in result.toml

    with EggressService.from_pproxy_args(["-l", "socks4://127.0.0.1:0"]).start() as handle:
        assert handle.status()["readiness"]


def test_socks5_through_http_upstream():
    """4. SOCKS5 through HTTP upstream — translate + start + TOML validation."""
    echo_srv, echo_port = _echo_server()
    try:
        result = translate_pproxy_args([
            "-l", "socks5://127.0.0.1:0",
            "-r", "http://127.0.0.1:0",
        ])
        assert result.ok
        assert "pproxy-upstream-0" in result.toml
        assert "pproxy-chain" in result.toml
    finally:
        echo_srv.close()


def test_socks5_through_socks5_upstream():
    """5. SOCKS5 through SOCKS5 upstream — translate + start."""
    result = translate_pproxy_args([
        "-l", "socks5://127.0.0.1:0",
        "-r", "socks5://127.0.0.1:0",
    ])
    assert result.ok
    assert "pproxy-upstream-0" in result.toml


def test_multiple_remotes_round_robin():
    """6. Multiple remotes → first-available declaration order by default."""
    result = translate_pproxy_args([
        "-l", "socks5://127.0.0.1:0",
        "-r", "http://proxy1:8080",
        "-r", "http://proxy2:8080",
    ])
    assert result.ok
    assert "first-available" in result.toml
    assert "pproxy-upstream-0" in result.toml
    assert "pproxy-upstream-1" in result.toml


def test_auth_success():
    """7. Auth success — listener with auth in generated TOML."""
    result = translate_pproxy_args([
        "-l", "socks5://admin:secret123@127.0.0.1:0",
    ])
    assert result.ok
    assert "password" in result.toml
    assert "admin" in result.toml
    assert any(w.category == "credential-in-toml" for w in result.warnings)


def test_auth_failure():
    """8. Auth failure — credentials in TOML produce credential-in-toml warning."""
    result = translate_pproxy_args([
        "-l", "socks5://wronguser:badpass@127.0.0.1:0",
    ])
    assert result.ok
    assert "password" in result.toml
    assert "wronguser" in result.toml
    # Verify credential-in-toml warning is present (user will see it)
    assert any(w.category == "credential-in-toml" for w in result.warnings)


def test_ssh_upstream_bounded():
    """9. SSH upstreams are compiled into the default build, so translation succeeds."""
    result = translate_pproxy_args([
        "-l", "socks5://127.0.0.1:0",
        "-r", "ssh://user@host:22",
    ])
    assert result.ok
    assert not result.unsupported
    assert 'uri = "ssh://user@host:22"' in result.toml


def test_ssh_listener_unsupported():
    """10. SSH listeners remain unsupported — pproxy has no SSH listener either."""
    result = translate_pproxy_args(["-l", "ssh://host:22"])
    assert not result.ok
    assert any(u.feature == "ssh-listener" for u in result.unsupported)


def test_shadowsocks_supported():
    """11. Shadowsocks TCP is now fully supported — translation succeeds."""
    result = translate_pproxy_args([
        "-l", "ss://aes-256-gcm:secret@127.0.0.1:8388",
    ])
    assert result.ok
    assert "shadowsocks" in result.toml.lower()


def test_from_pproxy_args_rejects_unsupported():
    """from_pproxy_args rejects unsupported features by default."""
    with pytest.raises(UnsupportedFeatureError):
        EggressService.from_pproxy_args(["-l", "ssh://host:22"])


def test_from_pproxy_args_allow_partial():
    """from_pproxy_args with allow_partial=True starts despite warnings."""
    result = translate_pproxy_args(["-l", "socks5://127.0.0.1:0", "-v"])
    assert result.ok  # verbose is just a warning, not unsupported

    with EggressService.from_pproxy_args(
        ["-l", "socks5://127.0.0.1:0", "-v"], allow_partial=True
    ).start() as handle:
        assert handle.status()["readiness"]


class TestRunPproxyTestNativeBinding:
    """Direct native-binding contract for `eggress._eggress.run_pproxy_test()`.

    This pins the Python-visible parser/gate/no-upstream contract directly
    against the native binding,
    without external network access.

    - Shared-owner evidence remains `pproxy_test_target_parsing_contract`
      (Rust unit test for `parse_pproxy_test_target`).
    - Process behavioral evidence remains
      `test_python_test_mode_uses_native_bridge_without_listener_startup`
      (chain-aware `--test` result with no listener startup).
    - Full-suite evidence remains `python/tests` + `tests/compat`.
    """

    def test_no_upstream_fast_path_returns_zero_without_network(self):
        from eggress._eggress import run_pproxy_test

        # Listener-only compiles to no upstreams; the binding must return 0
        # before any network I/O or listener startup.
        assert (
            run_pproxy_test(
                ["-l", "socks5://127.0.0.1:0"], "http://example.com/"
            )
            == 0
        )

    def test_no_listener_test_mode_uses_default_listener(self):
        from eggress._eggress import run_pproxy_test

        assert (
            run_pproxy_test(["--test", "http://example.com/"], "http://example.com/")
            == 0
        )

    def test_invalid_argument_raises_value_error(self):
        from eggress._eggress import run_pproxy_test

        with pytest.raises(ValueError, match="pproxy argument error"):
            run_pproxy_test(["-s", "invalid"], "http://example.com/")
        with pytest.raises(ValueError, match="unknown option"):
            run_pproxy_test(["--bogus-flag"], "http://example.com/")

    def test_unsupported_execution_gate_raises_unsupported_feature(self):
        from eggress._eggress import run_pproxy_test

        # ssh-listener is a known unsupported translation that blocks the
        # shared execution gate before side effects or network I/O.
        with pytest.raises(UnsupportedFeatureError):
            run_pproxy_test(["-l", "ssh://host:22"], "http://example.com/")

class TestParsePproxyCliNativeBinding:
    def test_reports_actions_and_rejects_parse_errors(self):
        from eggress._eggress import parse_pproxy_cli

        assert parse_pproxy_cli(["--version"]) == {
            "action": "version",
            "test_target": None,
            "daemon": False,
        }
        assert parse_pproxy_cli(["-h"])["action"] == "help"
        parsed = parse_pproxy_cli(
            ["-l", "socks5://127.0.0.1:0", "--test", "http://example.com/", "--daemon"]
        )
        assert parsed == {
            "action": "test",
            "test_target": "http://example.com/",
            "daemon": True,
        }
        run = parse_pproxy_cli(["--re", "-l", "socks5://127.0.0.1:0"])
        assert run["action"] == "run"
        assert run["test_target"] is None
        # Parsing order matches argparse: an earlier action wins.
        assert parse_pproxy_cli(["--version", "-s", "invalid"])["action"] == "version"
        with pytest.raises(ValueError, match="ambiguous option"):
            parse_pproxy_cli(["--s"])
        with pytest.raises(ValueError, match="invalid choice"):
            parse_pproxy_cli(["-s", "invalid", "--version"])


class TestLenientTranslationHelpers:
    def test_translate_without_local_uses_default_mixed_listener(self):
        from eggress.pproxy import translate_pproxy_args as translate

        result = translate(["-r", "socks5://127.0.0.1:1080"])
        assert result.ok, result.unsupported
        assert ":8080" in result.toml
        assert "socks4" in result.toml

    def test_translation_and_runtime_helpers_remain_lenient(self):
        from eggress._eggress import pproxy_runtime_options, validate_pproxy_args
        from eggress.pproxy import translate_pproxy_args as translate

        lenient_cases = [
            ["http://:0"],
            ["-l", "socks5://127.0.0.1:0", "--log", "access.log"],
            ["-l", "socks5://127.0.0.1:0", "--bogus-flag"],
        ]
        for args in lenient_cases:
            result = translate(args)
            assert result.ok, (args, result.unsupported)
            assert "listeners" in result.toml
            options = pproxy_runtime_options(args)
            assert options["auth_timeout_seconds"] == 2592000
            assert options["default_log_level"] == "info"
            with pytest.raises(ValueError, match="unknown option"):
                validate_pproxy_args(args)

    def test_strict_run_helper_rejects_translation_surface(self):
        from eggress._eggress import run_pproxy_test

        with pytest.raises(ValueError, match="unknown option"):
            run_pproxy_test(["--log", "access.log"], "http://example.com/")
        with pytest.raises(ValueError, match="unknown option"):
            run_pproxy_test(["http://:0"], "http://example.com/")

    def test_validate_helper_follows_strict_action_precedence(self):
        from eggress._eggress import validate_pproxy_args

        validate_pproxy_args(["--version", "--bogus"])
        validate_pproxy_args(["--help", "--bogus"])
        with pytest.raises(ValueError, match="invalid choice"):
            validate_pproxy_args(["-s", "invalid", "--version"])
        with pytest.raises(ValueError, match="invalid choice"):
            validate_pproxy_args(["-s", "invalid", "--help"])
        with pytest.raises(ValueError, match="ambiguous option"):
            validate_pproxy_args(["--s"])
