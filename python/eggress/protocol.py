"""Protocol object model matching pproxy 2.7.9's ``pproxy.proto`` interface.

Provides typed metadata for composition resolution (A2 composition cells)
without reimplementing the wire protocol.  Wire-level handling is delegated
to the Rust layer via ``eggress-protocol-*`` crates.
"""

from __future__ import annotations

import asyncio
import copy
import re
import socket
import struct
from typing import Any, Sequence


# ---------------------------------------------------------------------------
# Constants
# ---------------------------------------------------------------------------

DEBUG: bool = False
"""Module-level debug flag.  When True, protocol errors propagate with full
context.  When False, protocol errors are logged and suppressed."""

HTTP_LINE = re.compile(r"([^ ]+) +(.+?) +(HTTP/[^ ]+)$")

_SECRET_PATTERNS: list[re.Pattern[str]] = [
    re.compile(r"^[a-zA-Z0-9_+/=-]{20,}$"),  # long token / key
    re.compile(r"^[0-9a-fA-F]{32,}$"),  # hex-encoded key
]


# ---------------------------------------------------------------------------
# Errors
# ---------------------------------------------------------------------------


class UnsupportedFeatureError(Exception):
    """Raised when a protocol is recognised but not implemented by eggress."""


# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------


def packstr(s: bytes, n: int = 1) -> bytes:
    """Encode *s* with a big-endian length prefix of *n* bytes."""
    return len(s).to_bytes(n, "big") + s


def netloc_split(
    loc: str,
    default_host: str | None = None,
    default_port: int | None = None,
) -> tuple[str | None, int | None]:
    """Split a ``host:port`` or ``[ipv6]:port`` string.

    Returns ``(host, port)`` with *default_host* / *default_port* as fallbacks.
    """
    ipv6 = re.fullmatch(r"\[([0-9a-fA-F:]*)\](?::(\d+)?)?", loc)
    if ipv6:
        host_name, port = ipv6.groups()
    elif ":" in loc:
        host_name, port = loc.rsplit(":", 1)
    else:
        host_name, port = loc, None
    return host_name or default_host, int(port) if port else default_port


def _redact_param(protocol_name: str, param: str) -> str:
    """Return a repr-safe version of *param*, hiding obvious secrets."""
    if not param:
        return param
    # Shadowsocks uses "cipher:password" format
    if protocol_name == "ss" and ":" in param:
        cipher, _, _ = param.partition(":")
        return f"{cipher}:***"
    for pattern in _SECRET_PATTERNS:
        if pattern.match(param):
            return "***"
    return param


def decode_socks_address(data: bytes) -> tuple[str, int, bytes]:
    """Decode a SOCKS-style address from *data*.

    Returns ``(host, port, remaining_bytes)`` where *remaining_bytes* is any
    trailing data after the address/port.  Raises ``ValueError`` on truncated
    or malformed input.
    """
    if not data:
        raise ValueError("empty data")

    atyp = data[0]
    offset = 1

    if atyp == 0x01:  # IPv4
        if len(data) < 7:
            raise ValueError(f"truncated IPv4 address: need 7 bytes, got {len(data)}")
        host = ".".join(str(b) for b in data[1:5])
        port = struct.unpack("!H", data[5:7])[0]
        offset = 7
    elif atyp == 0x03:  # Domain name
        if len(data) < 2:
            raise ValueError("truncated domain length")
        domain_len = data[1]
        if len(data) < 2 + domain_len + 2:
            raise ValueError(f"truncated domain: need {2 + domain_len + 2} bytes, got {len(data)}")
        host = data[2 : 2 + domain_len].decode("ascii")
        port = struct.unpack("!H", data[2 + domain_len : 4 + domain_len])[0]
        offset = 4 + domain_len
    elif atyp == 0x04:  # IPv6
        if len(data) < 19:
            raise ValueError(f"truncated IPv6 address: need 19 bytes, got {len(data)}")
        ipv6_bytes = data[1:17]
        # Format IPv6 address
        parts = []
        for i in range(0, 16, 2):
            parts.append(f"{ipv6_bytes[i]:02x}{ipv6_bytes[i + 1]:02x}")
        host = ":".join(parts)
        port = struct.unpack("!H", data[17:19])[0]
        offset = 19
    else:
        raise ValueError(f"unsupported address type: 0x{atyp:02x}")

    return host, port, data[offset:]


# ---------------------------------------------------------------------------
# Base protocol
# ---------------------------------------------------------------------------


class BaseProtocol:
    """Base class for all protocol objects.

    Subclasses must preserve the ``__init__(self, param='')`` signature so
    that instances are picklable via ``__reduce__``.
    """

    # A2 composition metadata (overridden by subclasses as needed)
    _SUPPORTED_IN_EGRESS: bool = True
    _TRAFFIC_KINDS: tuple[str, ...] = ("tcp",)
    _ROLE: str = "both"  # "listener" | "upstream" | "both"

    def __init__(self, param: str = "") -> None:
        self.param = param
        self.target: str | None = None
        self.dest: str | None = None
        self.source: str | None = None

    # -- identity -----------------------------------------------------------

    @property
    def name(self) -> str:
        return self.__class__.__name__.lower()

    def reuse(self) -> bool:
        return False

    # -- UDP ----------------------------------------------------------------

    def udp_accept(self, data: bytes, **kw: Any) -> Any:
        raise NotImplementedError(f"{self.name} does not support UDP server")

    def udp_connect(
        self,
        rauth: bytes | None,
        host_name: str,
        port: int,
        data: bytes,
        **kw: Any,
    ) -> Any:
        raise NotImplementedError(f"{self.name} does not support UDP client")

    def udp_unpack(self, data: bytes) -> bytes:
        return data

    def udp_pack(self, host_name: str, port: int, data: bytes) -> bytes:
        return data

    # -- TCP ----------------------------------------------------------------

    async def connect(
        self,
        reader_remote: Any,
        writer_remote: Any,
        rauth: bytes | None,
        host_name: str,
        port: int,
        **kw: Any,
    ) -> None:
        raise NotImplementedError(f"{self.name} does not support client mode")

    # -- protocol detection stubs (used by module-level accept/udp_accept) ---

    async def guess(self, reader: Any, **kw: Any) -> Any:
        raise NotImplementedError(f"{self.name} does not implement guess")

    async def accept(self, reader: Any, user: Any, **kw: Any) -> tuple[Any, str, int]:
        raise NotImplementedError(f"{self.name} does not implement accept")

    # -- bidirectional relay -------------------------------------------------

    async def channel(
        self,
        reader: Any,
        writer: Any,
        stat_bytes: Any,
        stat_conn: Any,
    ) -> None:
        """Bidirectional relay between reader and writer (matching pproxy oracle)."""
        try:
            if stat_conn is not None:
                stat_conn(1)
            while not reader.at_eof() and not writer.is_closing():
                data = await reader.read(65536)
                if not data:
                    break
                if stat_bytes is not None:
                    stat_bytes(len(data))
                writer.write(data)
                await writer.drain()
        except Exception:
            pass
        finally:
            if stat_conn is not None:
                stat_conn(-1)
            writer.close()

    async def http_channel(
        self,
        reader: Any,
        writer: Any,
        stat_bytes: Any,
        stat_conn: Any,
    ) -> None:
        """HTTP-aware relay for forward proxy mode.

        Performs required HTTP transformations before relaying:

        - Rewrites absolute-form request target (``GET http://host/path``)
          to origin-form (``GET /path``).
        - Removes ``Proxy-Authorization`` and ``Proxy-Connection`` headers.
        - Preserves ``Host`` header and other standard headers.
        - For non-HTTP data, relays raw bytes.

        Matches the pproxy 2.7.9 oracle exactly.
        """
        import re as _re
        import urllib.parse

        _HTTP_LINE = _re.compile(r"([^ ]+) +(.+?) +(HTTP/[^ ]+)$")

        try:
            if stat_conn is not None:
                stat_conn(1)

            while not reader.at_eof() and not writer.is_closing():
                data = await reader.read(65536)
                if not data:
                    break

                # Check if data starts with a valid HTTP request line
                if (
                    b"\r\n" in data
                    and _HTTP_LINE.match(data.split(b"\r\n", 1)[0].decode())
                ):
                    # Read remaining headers if not yet received
                    if b"\r\n\r\n" not in data:
                        try:
                            data += await reader.readuntil(b"\r\n\r\n")
                        except (asyncio.IncompleteReadError, Exception):
                            pass

                    # Split headers from body
                    header_part, body = data.split(b"\r\n\r\n", 1)
                    lines = header_part.decode().split("\r\n")

                    # Parse request line
                    m = _HTTP_LINE.match(lines.pop(0))
                    if m:
                        method, path, ver = m.groups()
                        # Rewrite absolute-form to origin-form
                        newpath = urllib.parse.urlparse(path)._replace(
                            netloc="", scheme=""
                        ).geturl()
                    else:
                        newpath = None
                        method = ""
                        ver = ""
                        body = data

                    # Filter out empty lines (trailing delimiters) and Proxy-* headers
                    filtered_lines = [
                        line for line in lines
                        if line and not line.startswith("Proxy-")
                    ]

                    if newpath is not None:
                        if filtered_lines:
                            header_str = "\r\n".join(filtered_lines)
                            data = f"{method} {newpath} {ver}\r\n{header_str}\r\n\r\n".encode() + body
                        else:
                            data = f"{method} {newpath} {ver}\r\n\r\n".encode() + body

                if stat_bytes is not None:
                    stat_bytes(len(data))
                writer.write(data)
                await writer.drain()
        except Exception:
            pass
        finally:
            if stat_conn is not None:
                stat_conn(-1)
            writer.close()

    # -- equality / hashing / repr ------------------------------------------

    def __eq__(self, other: object) -> bool:
        return (
            type(self) is type(other)
            and self.param == getattr(other, "param", None)
        )

    def __hash__(self) -> int:
        return hash((type(self), self.param))

    def __repr__(self) -> str:
        redacted = _redact_param(self.name, self.param)
        if redacted:
            return f"{self.__class__.__name__}({redacted!r})"
        return f"{self.__class__.__name__}()"

    def __str__(self) -> str:
        return self.name

    # -- pickling / copying -------------------------------------------------

    def __reduce__(self) -> tuple[type[BaseProtocol], tuple[str], dict[str, str | None]]:
        state: dict[str, str | None] = {}
        if self.target is not None:
            state["target"] = self.target
        if self.dest is not None:
            state["dest"] = self.dest
        if self.source is not None:
            state["source"] = self.source
        return (self.__class__, (self.param,), state)

    def __copy__(self) -> BaseProtocol:
        c = self.__class__(self.param)
        c.target = self.target
        c.dest = self.dest
        c.source = self.source
        return c

    def __deepcopy__(self, memo: dict[int, Any]) -> BaseProtocol:
        c = self.__class__(copy.deepcopy(self.param, memo))
        c.target = copy.deepcopy(self.target, memo)
        c.dest = copy.deepcopy(self.dest, memo)
        c.source = copy.deepcopy(self.source, memo)
        return c

    def __setstate__(self, state: dict[str, str | None]) -> None:
        self.target = state.get("target")
        self.dest = state.get("dest")
        self.source = state.get("source")


# ---------------------------------------------------------------------------
# Protocol implementations
# ---------------------------------------------------------------------------


class Direct(BaseProtocol):
    """Direct connection (no proxy protocol).

    Note: This class is construction-only. It carries typed metadata for
    composition resolution (A2 composition cells) without implementing
    functional wire-level protocol handling.
    """

    def __init__(self, param: str = "") -> None:
        super().__init__(param)
        self.target = param or None


class HTTP(BaseProtocol):
    """HTTP forward proxy (CONNECT tunnelling and plain HTTP).

    Note: This class is construction-only. It carries typed metadata for
    composition resolution (A2 composition cells) without implementing
    functional wire-level protocol handling.
    """

    def __init__(self, param: str = "") -> None:
        super().__init__(param)
        self.target = param or None
        self.httpget: dict[str, Any] = {}
        self._buffered: bytes = b""

    async def guess(self, reader: Any, **kw: Any) -> Any:
        """Read up to 1024 bytes and check for valid HTTP method prefix."""
        data = await reader.read(1024)
        if not data:
            return None

        # Check for valid HTTP method prefix
        http_methods = (b"GET", b"POST", b"CONNECT", b"PUT", b"DELETE",
                        b"HEAD", b"OPTIONS", b"PATCH")
        for method in http_methods:
            if data.startswith(method):
                self._buffered = data
                return data

        return None

    async def accept(self, reader: Any, user: Any, writer: Any, **kw: Any) -> tuple[Any, str, int]:
        """Parse HTTP request line to extract host and port."""
        data = self._buffered
        if not data:
            data = await reader.read(1024)
        self._buffered = b""

        # Find the end of the first line
        first_line_end = data.find(b"\r\n")
        if first_line_end == -1:
            raise ValueError("incomplete HTTP request line")

        first_line = data[:first_line_end].decode("ascii", errors="ignore")
        match = HTTP_LINE.match(first_line)
        if not match:
            raise ValueError(f"malformed HTTP request line: {first_line!r}")

        method, target, version = match.groups()

        # Extract host and port from target or Host header
        host = ""
        port = 80

        if method.upper() == "CONNECT":
            # CONNECT host:port HTTP/1.1
            host, port = netloc_split(target, default_port=443)
            if host is None:
                raise ValueError("CONNECT without target host")
            port = port or 443
        else:
            # For plain HTTP, look for Host header
            remaining = data[first_line_end + 2:]
            while remaining:
                line_end = remaining.find(b"\r\n")
                if line_end == -1:
                    break
                line = remaining[:line_end]
                remaining = remaining[line_end + 2:]

                if line.lower().startswith(b"host:"):
                    host_port = line[5:].decode("ascii", errors="ignore").strip()
                    host, port = netloc_split(host_port, default_port=80)
                    port = port or 80
                    break

            if not host:
                # Try to extract from URL
                if "://" in target:
                    scheme, _, rest = target.partition("://")
                    host, port = netloc_split(rest.split("/")[0], default_port=80)
                    port = port or 80

        if not host:
            raise ValueError("could not determine target host")

        return user, host, port

    async def connect(
        self,
        reader: Any,
        writer: Any,
        host: str,
        port: int,
        stat_bytes: Any = None,
        **kw: Any,
    ) -> tuple[Any, Any]:
        """Perform HTTP CONNECT handshake.

        Sends ``CONNECT host:port HTTP/1.1`` and reads the response.
        Returns ``(reader, writer)`` on 200; raises ``ConnectionError``
        otherwise.
        """
        request = f"CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n"
        writer.write(request.encode("ascii"))
        await writer.drain()

        # Read response line
        response_line = await reader.readline()
        if not response_line:
            raise ConnectionError("HTTP CONNECT: connection closed before response")

        # Parse status code
        parts = response_line.split(b" ", 2)
        if len(parts) < 2:
            raise ConnectionError(f"HTTP CONNECT: malformed response: {response_line!r}")

        status_code = int(parts[1])

        # Read headers until empty line
        while True:
            header_line = await reader.readline()
            if not header_line or header_line == b"\r\n":
                break

        if status_code != 200:
            raise ConnectionError(f"HTTP CONNECT failed with status {status_code}")

        return reader, writer


class HTTPOnly(HTTP):
    """HTTP-only forward proxy (no CONNECT tunnelling).

    Note: This class is construction-only. It carries typed metadata for
    composition resolution (A2 composition cells) without implementing
    functional wire-level protocol handling.
    """


class Socks4(BaseProtocol):
    """SOCKS4 / SOCKS4a proxy protocol.

    Note: This class is construction-only. It carries typed metadata for
    composition resolution (A2 composition cells) without implementing
    functional wire-level protocol handling.
    """

    def __init__(self, param: str = "") -> None:
        super().__init__(param)
        self.target = param or None
        self._buffered: bytes = b""

    async def guess(self, reader: Any, **kw: Any) -> Any:
        """Read up to 1024 bytes and check for SOCKS4 version byte."""
        data = await reader.read(1024)
        if not data:
            return None

        # SOCKS4 version byte is 0x04
        if data[0] == 0x04:
            self._buffered = data
            return data

        return None

    async def accept(self, reader: Any, user: Any, writer: Any, users: Any, authtable: Any, **kw: Any) -> tuple[Any, str, int]:
        """Parse SOCKS4 request to extract host and port."""
        data = self._buffered
        if not data:
            data = await reader.read(1024)
        self._buffered = b""

        if len(data) < 8:
            raise ValueError("truncated SOCKS4 request")

        # Byte 0: version (0x04)
        # Byte 1: command (0x01 = connect, 0x02 = bind)
        # Bytes 2-3: port (big-endian)
        # Bytes 4-7: IP address
        cmd = data[1]
        port = struct.unpack("!H", data[2:4])[0]
        ip_bytes = data[4:8]

        # Check for SOCKS4a (IP == 0.0.0.x)
        if ip_bytes[0] == 0 and ip_bytes[1] == 0 and ip_bytes[2] == 0 and ip_bytes[3] != 0:
            # SOCKS4a: read hostname after null-terminated userid
            # Find the null byte after the 8-byte header
            null_pos = data.find(b"\x00", 8)
            if null_pos == -1:
                raise ValueError("SOCKS4a missing null terminator after userid")
            hostname_start = null_pos + 1
            hostname_end = data.find(b"\x00", hostname_start)
            if hostname_end == -1:
                raise ValueError("SOCKS4a missing null terminator after hostname")
            host = data[hostname_start:hostname_end].decode("ascii")
        else:
            # Standard SOCKS4: use IP address
            host = ".".join(str(b) for b in ip_bytes)

        return user, host, port

    async def connect(
        self,
        reader: Any,
        writer: Any,
        host: str,
        port: int,
        stat_bytes: Any = None,
        userid: bytes = b"",
        **kw: Any,
    ) -> tuple[Any, Any]:
        """Perform SOCKS4/4a connect handshake.

        For IP addresses, sends a standard SOCKS4 request. For domain names,
        sends a SOCKS4a request (IP 0.0.0.1 followed by the domain). Returns
        ``(reader, writer)`` on success; raises ``ConnectionError`` otherwise.
        """
        # Determine if host is IP or domain
        is_ip = False
        ip_bytes = b"\x00\x00\x00\x01"  # SOCKS4a sentinel (0.0.0.1)
        try:
            parts = host.split(".")
            if len(parts) == 4 and all(0 <= int(p) <= 255 for p in parts):
                ip_bytes = bytes(int(p) for p in parts)
                is_ip = True
        except (ValueError, AttributeError):
            pass

        # Build request: version(0x04) + cmd(0x01) + port(2 bytes) + ip(4 bytes)
        request = b"\x04\x01" + struct.pack("!H", port) + ip_bytes

        # Append userid (null-terminated)
        request += userid + b"\x00"

        # For SOCKS4a, append the domain name after the null terminator
        if not is_ip:
            domain_bytes = host.encode("ascii")
            request += domain_bytes + b"\x00"

        writer.write(request)
        await writer.drain()

        # Read 8-byte response
        response = await reader.readexactly(8)
        if len(response) < 8:
            raise ConnectionError("SOCKS4: incomplete response")

        # Check version and status
        # response[0] = null byte, response[1] = status (0x5a = success)
        if response[1] != 0x5A:
            status = response[1]
            raise ConnectionError(f"SOCKS4: connection failed with status 0x{status:02x}")

        return reader, writer


class Socks5(BaseProtocol):
    """SOCKS5 proxy protocol.

    Note: This class is construction-only. It carries typed metadata for
    composition resolution (A2 composition cells) without implementing
    functional wire-level protocol handling.
    """

    _TRAFFIC_KINDS: tuple[str, ...] = ("tcp", "udp")

    def __init__(self, param: str = "") -> None:
        super().__init__(param)
        self.target = param or None
        self._buffered: bytes = b""

    async def guess(self, reader: Any, **kw: Any) -> Any:
        """Read up to 1024 bytes and check for SOCKS5 version byte."""
        data = await reader.read(1024)
        if not data:
            return None

        # SOCKS5 version byte is 0x05
        if data[0] == 0x05:
            self._buffered = data
            return data

        return None

    async def accept(self, reader: Any, user: Any, writer: Any, users: Any, authtable: Any, **kw: Any) -> tuple[Any, str, int]:
        """Parse SOCKS5 handshake and connect request, sending replies.

        Matches the pproxy 2.7.9 oracle: reads greeting, negotiates auth,
        sends method selection reply, reads CONNECT request, sends CONNECT
        reply, and returns ``(user, host_name, port)``.
        """
        data = self._buffered
        if not data:
            data = await reader.read(1024)
        self._buffered = b""

        # SOCKS5 greeting: version (0x05), nmethods, methods[nmethods]
        if len(data) < 3:
            raise ValueError("truncated SOCKS5 greeting")

        version = data[0]
        if version != 0x05:
            raise ValueError(f"invalid SOCKS5 version: {version}")

        nmethods = data[1]
        methods = data[2 : 2 + nmethods]
        data = data[2 + nmethods :]

        # Negotiate auth method — match oracle behavior exactly
        is_authed = authtable.authed() if authtable else None
        if users and (not is_authed or b"\x00" not in methods):
            if b"\x02" not in methods:
                raise Exception("Unauthorized SOCKS")
            if writer is not None:
                writer.write(b"\x05\x02")
            # Read auth sub-negotiation: version(1) + ulen(1) + user + plen(1) + pass
            if len(data) < 2:
                data += await reader.read(1024)
            auth_version = data[0]
            if auth_version != 0x01:
                raise ValueError(f"invalid auth version: {auth_version}")
            ulen = data[1]
            if len(data) < 2 + ulen + 1:
                data += await reader.read(1024)
            username = data[2 : 2 + ulen]
            plen = data[2 + ulen]
            if len(data) < 2 + ulen + 1 + plen:
                data += await reader.read(1024)
            password = data[3 + ulen : 3 + ulen + plen]
            data = data[3 + ulen + plen :]
            cred = username + b":" + password
            if cred not in (users or []):
                raise Exception(f"Unauthorized SOCKS {username}:{password}")
            user = cred
            if writer is not None:
                writer.write(b"\x01\x00")
        elif users and not is_authed:
            raise Exception("Unauthorized SOCKS")
        else:
            if writer is not None:
                writer.write(b"\x05\x00")

        if users and authtable:
            authtable.set_authed(user)

        # Read CONNECT request: VER(1) CMD(1) RSV(1) ATYP(1) ADDR PORT(2)
        required = 4
        if len(data) < required:
            data += await reader.read(1024)
        if data[:3] != b"\x05\x01\x00":
            raise ValueError("Unknown SOCKS protocol")
        atyp = data[3]

        if atyp == 0x01:  # IPv4
            if len(data) < 10:
                data += await reader.read(1024)
            addr_bytes = data[4:8]
            port = int.from_bytes(data[8:10], "big")
            host_name = socket.inet_ntoa(addr_bytes)
            raw_addr_port = data[4:10]
            data = data[10:]
        elif atyp == 0x03:  # Domain
            if len(data) < 5:
                data += await reader.read(1024)
            domain_len = data[4]
            if len(data) < 5 + domain_len + 2:
                data += await reader.read(1024)
            host_name = data[5 : 5 + domain_len].decode()
            port = int.from_bytes(data[5 + domain_len : 5 + domain_len + 2], "big")
            raw_addr_port = data[4:5 + domain_len + 2]
            data = data[5 + domain_len + 2 :]
        elif atyp == 0x04:  # IPv6
            if len(data) < 22:
                data += await reader.read(1024)
            host_name = socket.inet_ntop(socket.AF_INET6, data[4:20])
            port = int.from_bytes(data[20:22], "big")
            raw_addr_port = data[4:22]
            data = data[22:]
        else:
            raise ValueError(f"unsupported address type: 0x{atyp:02x}")

        # Send CONNECT success reply: VER(1) REP(1) RSV(1) BND.ADDR+BND.PORT
        if writer is not None:
            writer.write(b"\x05\x00\x00" + raw_addr_port)
        return user, host_name, port

    async def connect(
        self,
        reader: Any,
        writer: Any,
        host: str,
        port: int,
        stat_bytes: Any = None,
        auth: tuple[str, str] | None = None,
        **kw: Any,
    ) -> tuple[Any, Any]:
        """Perform SOCKS5 handshake and connect.

        Sends greeting, handles optional username/password auth, then sends
        the CONNECT request. Returns ``(reader, writer)`` on success; raises
        ``ConnectionError`` otherwise.
        """
        # Step 1: Send greeting
        if auth:
            greeting = b"\x05\x01\x02"  # version 5, 1 method, username/password
        else:
            greeting = b"\x05\x01\x00"  # version 5, 1 method, no auth
        writer.write(greeting)
        await writer.drain()

        # Step 2: Read server choice
        choice = await reader.readexactly(2)
        if choice[0] != 0x05:
            raise ConnectionError(f"SOCKS5: invalid version: {choice[0]}")
        if choice[1] == 0xFF:
            raise ConnectionError("SOCKS5: no acceptable auth method")

        # Step 3: Auth negotiation
        if auth:
            if choice[1] != 0x02:
                raise ConnectionError(f"SOCKS5: server chose method 0x{choice[1]:02x}, expected 0x02")

            username, password = auth
            user_bytes = username.encode("utf-8")
            pass_bytes = password.encode("utf-8")
            auth_request = b"\x01" + bytes([len(user_bytes)]) + user_bytes + bytes([len(pass_bytes)]) + pass_bytes
            writer.write(auth_request)
            await writer.drain()

            # Read auth response (2 bytes: version + status)
            auth_response = await reader.readexactly(2)
            if auth_response[0] != 0x01:
                raise ConnectionError(f"SOCKS5: invalid auth version: {auth_response[0]}")
            if auth_response[1] != 0x00:
                raise ConnectionError("SOCKS5: authentication failed")

        # Step 4: Build connect request
        # Use domain name (ATYP 0x03) for hostname resolution by the proxy
        domain_bytes = host.encode("ascii")
        connect_request = (
            b"\x05\x01\x00"  # version 5, connect cmd, reserved
            + b"\x03"  # address type: domain
            + bytes([len(domain_bytes)])
            + domain_bytes
            + struct.pack("!H", port)
        )
        writer.write(connect_request)
        await writer.drain()

        # Step 5: Read connect response
        response = await reader.readexactly(4)
        if response[0] != 0x05:
            raise ConnectionError(f"SOCKS5: invalid response version: {response[0]}")
        if response[1] != 0x00:
            # Map SOCKS5 reply codes to human-readable errors
            reply_codes = {
                0x01: "general SOCKS server failure",
                0x02: "connection not allowed by ruleset",
                0x03: "network unreachable",
                0x04: "host unreachable",
                0x05: "connection refused",
                0x06: "TTL expired",
                0x07: "command not supported",
                0x08: "address type not supported",
            }
            error_msg = reply_codes.get(response[1], f"unknown error 0x{response[1]:02x}")
            raise ConnectionError(f"SOCKS5: connect failed - {error_msg}")

        # Read the bound address (variable length based on address type)
        atyp = response[3]
        if atyp == 0x01:  # IPv4
            await reader.readexactly(4)  # skip bound address
            await reader.readexactly(2)  # skip bound port
        elif atyp == 0x03:  # Domain
            domain_len = (await reader.readexactly(1))[0]
            await reader.readexactly(domain_len + 2)  # skip domain + port
        elif atyp == 0x04:  # IPv6
            await reader.readexactly(16)  # skip bound address
            await reader.readexactly(2)  # skip bound port
        else:
            raise ConnectionError(f"SOCKS5: unexpected address type: 0x{atyp:02x}")

        return reader, writer

    def udp_pack(self, host_name: str, port: int, data: bytes) -> bytes:
        """Encode data with SOCKS5 UDP header."""
        # Encode address using SOCKS address format
        addr = self._encode_socks_address(host_name, port)
        # Reserved (2 bytes 0x00) + Fragment (1 byte 0x00) + Address + Data
        return b"\x00\x00\x00" + addr + data

    def udp_unpack(self, data: bytes) -> tuple[str, int, bytes]:
        """Parse SOCKS5 UDP header and return (host, port, payload)."""
        if len(data) < 4:
            raise ValueError("SOCKS5 UDP header too short")
        # Skip reserved (2 bytes) + fragment (1 byte)
        host, port, remaining = decode_socks_address(data[3:])
        return host, port, remaining

    def _encode_socks_address(self, host: str, port: int) -> bytes:
        """Encode host:port as SOCKS address bytes."""
        # Try to parse as IPv4
        try:
            parts = host.split(".")
            if len(parts) == 4 and all(0 <= int(p) <= 255 for p in parts):
                addr = bytes(int(p) for p in parts)
                return b"\x01" + addr + struct.pack("!H", port)
        except (ValueError, AttributeError):
            pass

        # Try to parse as IPv6
        if ":" in host:
            # Simple IPv6 handling - just encode as-is for now
            # In practice, this needs proper IPv6 parsing
            pass

        # Domain name
        domain_bytes = host.encode("ascii")
        return b"\x03" + bytes([len(domain_bytes)]) + domain_bytes + struct.pack("!H", port)


class SSR(BaseProtocol):
    """The pproxy 2.7.9 SSR address/prefix protocol surface."""

    _SUPPORTED_IN_EGRESS: bool = True

    async def guess(self, reader: Any, users: Any = None, **kw: Any) -> Any:
        if users:
            size = max(len(user) for user in users)
            header = await reader.readexactly(size)
            if hasattr(reader, "rollback"):
                reader.rollback(header)
            for user in users:
                if header.startswith(user):
                    if hasattr(reader, "readexactly"):
                        await reader.readexactly(len(user))
                    return user
            return None
        header = await reader.readexactly(1)
        if hasattr(reader, "rollback"):
            reader.rollback(header)
        return header[0] in (1, 3, 4, 17, 19, 20)

    async def accept(self, reader: Any, user: Any, **kw: Any) -> tuple[Any, str, int]:
        atyp = (await reader.readexactly(1))[0]
        if atyp == 1:
            host = ".".join(str(value) for value in await reader.readexactly(4))
        elif atyp == 3:
            length = (await reader.readexactly(1))[0]
            host = (await reader.readexactly(length)).decode("ascii")
        elif atyp == 4:
            host = ":".join(
                f"{chunk[0]:02x}{chunk[1]:02x}"
                for chunk in zip(*[iter(await reader.readexactly(16))] * 2)
            )
        else:
            raise ValueError(f"unknown SSR address type: {atyp}")
        port = int.from_bytes(await reader.readexactly(2), "big")
        return user, host, port

    async def connect(self, reader_remote: Any, writer_remote: Any, rauth: bytes | None,
                      host_name: str, port: int, **kw: Any) -> None:
        prefix = rauth or b""
        if "." in host_name and all(part.isdigit() for part in host_name.split(".")):
            address = b"\x01" + bytes(int(part) for part in host_name.split("."))
        elif ":" in host_name:
            import ipaddress
            address = b"\x04" + ipaddress.IPv6Address(host_name).packed
        else:
            encoded = host_name.encode("ascii")
            if len(encoded) > 255:
                raise ValueError("SSR domain is longer than 255 bytes")
            address = b"\x03" + bytes([len(encoded)]) + encoded
        writer_remote.write(prefix + address + port.to_bytes(2, "big"))


class SS(SSR):
    """Shadowsocks AEAD proxy protocol.

    Note: This class is construction-only. It carries typed metadata for
    composition resolution (A2 composition cells) without implementing
    functional wire-level protocol handling. All encryption and decryption
    is handled by the Rust backend.
    """

    _SUPPORTED_IN_EGRESS: bool = True
    _TRAFFIC_KINDS: tuple[str, ...] = ("tcp", "udp")

    def __init__(self, param: str = "") -> None:
        # Bypass SSR construction details because standard SS has its own
        # initialise directly from BaseProtocol.
        BaseProtocol.__init__(self, param)
        self.cipher: str | None = None
        if param and ":" in param:
            self.cipher, _, _ = param.partition(":")

    async def guess(self, reader: Any, **kw: Any) -> Any:
        """Shadowsocks has no protocol-level prefix to detect.

        SS is detected via config, not sniffing. Return None.
        """
        return None

    async def accept(self, reader: Any, user: Any, reader_cipher: Any = None, **kw: Any) -> tuple[Any, str, int]:
        """Since SS is encrypted, this can't parse without the cipher.

        Return the reader/user as-is for now. The actual handling
        is done by the Rust runtime.
        """
        return user, "", 0

    def udp_pack(self, host_name: str, port: int, data: bytes) -> bytes:
        """Encode data with Shadowsocks UDP address header."""
        addr = self._encode_shadowsocks_address(host_name, port)
        return addr + data

    def udp_unpack(self, data: bytes) -> tuple[str, int, bytes]:
        """Parse Shadowsocks UDP address header and return (host, port, payload)."""
        host, port, remaining = decode_socks_address(data)
        return host, port, remaining

    def _encode_shadowsocks_address(self, host: str, port: int) -> bytes:
        """Encode host:port as Shadowsocks address bytes (same as SOCKS format)."""
        # Try to parse as IPv4
        try:
            parts = host.split(".")
            if len(parts) == 4 and all(0 <= int(p) <= 255 for p in parts):
                addr = bytes(int(p) for p in parts)
                return b"\x01" + addr + struct.pack("!H", port)
        except (ValueError, AttributeError):
            pass

        # Try to parse as IPv6
        if ":" in host:
            # Simple IPv6 handling - just encode as-is for now
            # In practice, this needs proper IPv6 parsing
            pass

        # Domain name
        domain_bytes = host.encode("ascii")
        return b"\x03" + bytes([len(domain_bytes)]) + domain_bytes + struct.pack("!H", port)


class Trojan(BaseProtocol):
    """Trojan proxy protocol.

    Note: This class is construction-only. It carries typed metadata for
    composition resolution (A2 composition cells) without implementing
    functional wire-level protocol handling.
    """

    def __init__(self, param: str = "") -> None:
        super().__init__(param)
        if param:
            _, _, host_part = param.rpartition("@")
            self.target = host_part if host_part else param


class WS(BaseProtocol):
    """WebSocket tunnel protocol.

    Note: This class is construction-only. It carries typed metadata for
    composition resolution (A2 composition cells) without implementing
    functional wire-level protocol handling.
    """

    def __init__(self, param: str = "") -> None:
        super().__init__(param)
        if param:
            self.target = param.split("/", 1)[0] if "/" in param else param


class H2(HTTP):
    """HTTP/2 CONNECT proxy protocol.

    Note: This class is construction-only. It carries typed metadata for
    composition resolution (A2 composition cells) without implementing
    functional wire-level protocol handling.
    """

    def __init__(self, param: str = "") -> None:
        super().__init__(param)


class H3(H2):
    """HTTP/3 proxy protocol -- intentionally unsupported by eggress.

    Note: This class is construction-only. It does not implement functional
    encrypt/decrypt methods. HTTP/3 is rejected with UnsupportedFeatureError
    on construction.
    """

    _SUPPORTED_IN_EGRESS: bool = False

    def __init__(self, param: str = "") -> None:
        raise UnsupportedFeatureError(
            "HTTP/3 (h3://) is not supported by eggress. "
            "Use HTTP/2 (h2://), WebSocket (ws://), or raw tunnel instead."
        )


class SSH(BaseProtocol):
    """Structural SSH protocol facade for the pproxy namespace.

    Native URI/CLI execution uses the Rust ``ssh`` transport, which is
    compiled into the default build. This Python protocol-class facade remains
    construction-incompatible because packet-level SSH operations are owned by
    the native transport.
    """

    _SUPPORTED_IN_EGRESS: bool = False

    def __init__(self, param: str = "") -> None:
        raise UnsupportedFeatureError(
            "SSH protocol-class operations require the native ssh transport "
            "(compiled into the default build); use the native URI/CLI path "
            "for SSH upstreams."
        )


class Transparent(BaseProtocol):
    """Transparent proxy base class (listener-only)."""

    _ROLE: str = "listener"

    async def guess(self, reader: Any, sock: Any, **kw: Any) -> bool:
        remote = self.query_remote(sock)
        return remote is not None and (sock is None or sock.getsockname() != remote)

    async def accept(
        self, reader: Any, user: Any, sock: Any, **kw: Any
    ) -> tuple[Any, str, int]:
        remote = self.query_remote(sock)
        return user, remote[0], remote[1]

    def udp_accept(self, data: bytes, sock: Any, **kw: Any) -> tuple[bool, str, int, bytes]:
        remote = self.query_remote(sock)
        return True, remote[0], remote[1], data

    def query_remote(self, sock: Any) -> tuple[str, int] | None:
        raise NotImplementedError("Subclasses must implement query_remote")


class Redir(Transparent):
    """Linux transparent proxy (SO_ORIGINAL_DST / IP6T_SO_ORIGINAL_DST)."""


class Pf(Transparent):
    """macOS PF transparent proxy."""


class Tunnel(Transparent):
    """Fixed-target tunnel (data forwarded to a predetermined destination)."""

    def __init__(self, param: str = "") -> None:
        super().__init__(param)
        self.dest = param or None
        self.destination: str = param

    def query_remote(self, sock: Any) -> tuple[str, int]:
        if not self.param:
            return ("tunnel", 0)
        dst = sock.getsockname() if sock else (None, None)
        return netloc_split(self.param, dst[0], dst[1])

    async def connect(
        self,
        reader_remote: Any,
        writer_remote: Any,
        rauth: Any,
        host_name: str,
        port: int,
        **kw: Any,
    ) -> None:
        pass

    def udp_connect(
        self, rauth: Any, host_name: str, port: int, data: bytes, **kw: Any
    ) -> bytes:
        return data


class Echo(Transparent):
    """Echo server (returns all data back to the sender)."""

    def query_remote(self, sock: Any) -> tuple[str, int]:
        return ("echo", 0)


# ---------------------------------------------------------------------------
# Module-level protocol functions
# ---------------------------------------------------------------------------


async def accept(
    protos: Sequence[BaseProtocol], reader: Any, **kw: Any
) -> tuple[BaseProtocol, Any, Any, Any, Any]:
    """Try each protocol in order; return ``(proto, user, host, port, extra)`` on first match."""
    last_error: Exception | None = None
    for proto in protos:
        try:
            user = await proto.guess(reader, **kw)
        except Exception as exc:
            last_error = exc
            if DEBUG:
                raise
            continue
        if user:
            try:
                ret = await proto.accept(reader, user, **kw)
            except Exception as exc:
                last_error = exc
                if DEBUG:
                    raise
                continue
            while len(ret) < 4:
                ret += (None,)
            return (proto,) + ret
    if DEBUG and last_error:
        raise last_error
    raise Exception("Unsupported protocol")


def udp_accept(
    protos: Sequence[BaseProtocol], data: bytes, **kw: Any
) -> tuple[BaseProtocol, Any, str, int, bytes]:
    """Try each protocol in order; return ``(proto, user, host, port, payload)`` on first match."""
    last_error: Exception | None = None
    for proto in protos:
        try:
            ret = proto.udp_accept(data, **kw)
        except Exception as exc:
            last_error = exc
            if DEBUG:
                raise
            continue
        if ret:
            return (proto,) + ret
    if DEBUG and last_error:
        raise last_error
    raise Exception(f"Unsupported protocol {data[:10]}")


def get_protos(
    rawprotos: Sequence[str],
) -> tuple[str | None, list[BaseProtocol] | None]:
    """Resolve protocol name strings to instances.

    Each entry can be ``"name"`` or ``"name{param}"``.

    Returns ``(error_message, None)`` on failure or ``(None, [instances])``
    on success -- matching pproxy's ``get_protos`` return convention.
    """
    protos: list[BaseProtocol] = []
    for s in rawprotos:
        s, _, param = s.partition("{")
        param = param[:-1] if param else None
        p = MAPPINGS.get(s)
        if p is None:
            return f"existing protocols: {list(MAPPINGS.keys())}", None
        if p and p not in protos:
            protos.append(p(param or ""))
    if not protos:
        return "no protocol specified", None
    return None, protos


# ---------------------------------------------------------------------------
# MAPPINGS -- scheme string to class (or "" for TLS/in markers)
# ---------------------------------------------------------------------------

_PROTOCOL_REGISTRY: dict[str, type[BaseProtocol]] = {
    "direct": Direct,
    "http": HTTP,
    "httponly": HTTPOnly,
    "socks4": Socks4,
    "socks4a": Socks4,
    "socks5": Socks5,
    "socks": Socks5,
    "ss": SS,
    "ssr": SSR,
    "trojan": Trojan,
    "ws": WS,
    "h2": H2,
    "h3": H3,
    "ssh": SSH,
    "redir": Redir,
    "pf": Pf,
    "tunnel": Tunnel,
    "echo": Echo,
}

MAPPINGS: dict[str, type[BaseProtocol] | str] = {
    **_PROTOCOL_REGISTRY,
    "ssl": "",
    "secure": "",
    "https": HTTP,
    "quic": "",
    "httpget": HTTP,
    "in": "",
}


__all__ = [
    # Base
    "BaseProtocol",
    # Protocol classes
    "Direct",
    "HTTP",
    "HTTPOnly",
    "Socks4",
    "Socks5",
    "SS",
    "SSR",
    "Trojan",
    "WS",
    "H2",
    "H3",
    "SSH",
    "Transparent",
    "Redir",
    "Pf",
    "Tunnel",
    "Echo",
    # Registries
    "MAPPINGS",
    "_PROTOCOL_REGISTRY",
    # Constants
    "DEBUG",
    "HTTP_LINE",
    # Errors
    "UnsupportedFeatureError",
    # Helpers
    "packstr",
    "netloc_split",
    "decode_socks_address",
    # Module-level functions
    "get_protos",
    "accept",
    "udp_accept",
]
