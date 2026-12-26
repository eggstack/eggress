from __future__ import annotations

try:
    from eggress._eggress import __version__ as __version__
except ImportError:
    __version__ = "1.0.13"

import sys
from typing import Any, Sequence

_NATIVE_IMPORT_ERROR = None

# Stable Eggress API subsets. The compatibility manifest and native feature
# registry describe broader capability; these values remain the long-standing
# `capabilities()` contract.
_CAPABILITY_PROTOCOLS = (
    "http", "socks4", "socks4a", "socks5", "shadowsocks", "trojan"
)
_CAPABILITY_SCHEDULERS = (
    "round_robin", "least_connections", "first_available", "random"
)

try:
    from eggress._eggress import (
        EggressError,
        ConfigError,
        StartupError,
        ReloadError,
        ShutdownError,
        UnsupportedFeatureError,
        InternalError,
    )
    _HAS_NATIVE = True
except ImportError as error:
    _NATIVE_IMPORT_ERROR = error
    _HAS_NATIVE = False
    class EggressError(Exception): pass  # type: ignore[no-redef]
    class ConfigError(EggressError): pass  # type: ignore[no-redef]
    class StartupError(EggressError): pass  # type: ignore[no-redef]
    class ReloadError(EggressError): pass  # type: ignore[no-redef]
    class ShutdownError(EggressError): pass  # type: ignore[no-redef]
    class UnsupportedFeatureError(EggressError): pass  # type: ignore[no-redef]
    class InternalError(EggressError): pass  # type: ignore[no-redef]


class NativeExtensionError(ImportError):
    """Raised when a native-backed API is used without the extension."""


def _raise_native_extension_error(*_args: Any, **_kwargs: Any) -> None:
    message = (
        "eggress native extension is unavailable; install the egress wheel "
        "for the current Python platform"
    )
    raise NativeExtensionError(message) from _NATIVE_IMPORT_ERROR


class _MissingNative:
    def __new__(cls, *_args: Any, **_kwargs: Any) -> Any:
        _raise_native_extension_error()

    @classmethod
    def from_toml(cls, *_args: Any, **_kwargs: Any) -> Any:
        return _raise_native_extension_error()

    @classmethod
    def from_file(cls, *_args: Any, **_kwargs: Any) -> Any:
        return _raise_native_extension_error()

try:
    from eggress.config import EggressConfig
except ImportError:
    EggressConfig = _MissingNative  # type: ignore[assignment,misc]

try:
    from eggress.service import EggressService, EggressHandle, AsyncEggressHandle, PPProxyHandle
except ImportError:
    EggressService = EggressHandle = AsyncEggressHandle = PPProxyHandle = _MissingNative  # type: ignore[assignment,misc]

try:
    from eggress.pproxy import (
        TranslationResult,
        TranslationWarning,
        UnsupportedFeature,
        translate_pproxy_args,
        translate_pproxy_uri,
        check_pproxy_args,
        describe_reverse_pproxy_uri,
        ReverseUriSummary,
        UriInfo,
        check_pproxy_uri,
        redact_pproxy_uri,
        Diagnostic,
        diagnostics_for_uri,
        supported_features,
        compatibility_version,
        AlreadyStartedError,
        Server,
        PProxyCompatibilityError,
        UnsupportedPProxyFeature,
        explain_config_toml,
        explain_pproxy_args,
        explain_pproxy_uri,
        route_explain,
        check_upstream,
        CompatibilityReport,
        FeatureInfo,
        PPProxyService,
    )
except ImportError:
    # pproxy module not available without native extension. Bind every
    # exported name so __all__ stays complete and calls fail with the
    # dedicated NativeExtensionError instead of NameError.
    TranslationResult = TranslationWarning = UnsupportedFeature = ReverseUriSummary = UriInfo = Diagnostic = _MissingNative
    CompatibilityReport = FeatureInfo = PPProxyService = Server = _MissingNative
    translate_pproxy_args = _raise_native_extension_error
    translate_pproxy_uri = _raise_native_extension_error
    check_pproxy_args = _raise_native_extension_error
    describe_reverse_pproxy_uri = _raise_native_extension_error
    check_pproxy_uri = _raise_native_extension_error
    redact_pproxy_uri = _raise_native_extension_error
    diagnostics_for_uri = _raise_native_extension_error
    supported_features = _raise_native_extension_error
    explain_config_toml = _raise_native_extension_error
    explain_pproxy_args = _raise_native_extension_error
    explain_pproxy_uri = _raise_native_extension_error
    route_explain = _raise_native_extension_error
    check_upstream = _raise_native_extension_error

    def compatibility_version() -> str:
        return "2.7.9"

    class AlreadyStartedError(EggressError): pass  # type: ignore[no-redef]
    class PProxyCompatibilityError(RuntimeError): pass  # type: ignore[no-redef]
    class UnsupportedPProxyFeature(PProxyCompatibilityError): pass  # type: ignore[no-redef]

try:
    from eggress.connection import (
        Connection,
        ConnectionState,
        ConnectionError as ConnectionBaseError,
        ConnectionClosedError,
        TimeoutError as ConnectionTimeoutError,
        DnsError as ConnectionDnsError,
        AuthError as ConnectionAuthError,
        TlsError as ConnectionTlsError,
        LoopMismatchError,
        ConnectionCancelledError,
        UseAfterCloseError,
        UdpAssociationError,
        UnsupportedCompositionError,
    )
except ImportError:
    Connection = ConnectionState = _MissingNative  # type: ignore[assignment,misc]
    ConnectionBaseError = ConnectionClosedError = ConnectionTimeoutError = EggressError
    ConnectionDnsError = ConnectionAuthError = ConnectionTlsError = EggressError
    LoopMismatchError = ConnectionCancelledError = EggressError
    UseAfterCloseError = UdpAssociationError = UnsupportedCompositionError = EggressError

try:
    from eggress.pproxy_connection import ProxyConnection
except ImportError:
    ProxyConnection = _MissingNative  # type: ignore[assignment,misc]

try:
    from eggress.async_connection import AsyncConnection
except ImportError:
    AsyncConnection = _MissingNative  # type: ignore[assignment,misc]

try:
    from eggress.outbound import AsyncOutboundStream, OutboundConnector, OutboundStream
except ImportError:
    AsyncOutboundStream = OutboundConnector = OutboundStream = _MissingNative  # type: ignore[assignment,misc]

try:
    from eggress._asyncio import AsyncBridge, CloseWaiter, LoopAffinityError
except ImportError:
    AsyncBridge = CloseWaiter = LoopAffinityError = _MissingNative  # type: ignore[assignment,misc]

try:
    from eggress._compat import (
        PY_VERSION,
        PY_MAJOR,
        PY_MINOR,
        HAS_TASKGROUP,
        HAS_EXCEPTIONGROUP,
    )
except ImportError:
    PY_VERSION = (sys.version_info.major, sys.version_info.minor, sys.version_info.micro)
    PY_MAJOR, PY_MINOR = PY_VERSION[0], PY_VERSION[1]
    HAS_TASKGROUP = HAS_EXCEPTIONGROUP = PY_MINOR >= 11 or PY_MAJOR > 3

try:
    from eggress.protocol import (
        BaseProtocol,
        Direct,
        HTTP,
        HTTPOnly,
        Socks4,
        Socks5,
        SS,
        SSR,
        Trojan,
        WS,
        H2,
        H3,
        SSH,
        Transparent,
        Redir,
        Pf,
        Tunnel,
        Echo,
        MAPPINGS as PROTOCOL_MAPPINGS,
        get_protos,
        packstr,
        netloc_split,
        HTTP_LINE,
    )
except ImportError:
    BaseProtocol = Direct = HTTP = HTTPOnly = Socks4 = Socks5 = SS = SSR = Trojan = _MissingNative
    WS = H2 = H3 = SSH = Transparent = Redir = Pf = Tunnel = Echo = _MissingNative
    get_protos = packstr = netloc_split = _raise_native_extension_error
    PROTOCOL_MAPPINGS = {}
    HTTP_LINE = None

try:
    from eggress.cipher import (
        BaseCipher,
        AEADCipher,
        StreamCipher,
        PacketCipher,
        AES_256_GCM_Cipher,
        AES_192_GCM_Cipher,
        AES_128_GCM_Cipher,
        ChaCha20_IETF_POLY1305_Cipher,
        MAP as CIPHER_MAP,
        get_cipher,
    )
except ImportError:
    BaseCipher = AEADCipher = PacketCipher = _MissingNative
    AES_256_GCM_Cipher = AES_192_GCM_Cipher = AES_128_GCM_Cipher = _MissingNative
    ChaCha20_IETF_POLY1305_Cipher = _MissingNative
    get_cipher = _raise_native_extension_error
    CIPHER_MAP = {}

try:
    from eggress.plugin import (
        PluginRegistry,
        PluginBridge,
        PluginError,
        PluginTimeoutError,
        PluginRejectedError,
        PluginShutdownError,
        PluginReentrantError,
        CallbackResult,
        CallbackMetrics,
        CallbackWrapper,
    )
except ImportError:
    PluginRegistry = PluginBridge = CallbackResult = CallbackMetrics = CallbackWrapper = _MissingNative
    PluginError = PluginTimeoutError = PluginRejectedError = EggressError
    PluginShutdownError = PluginReentrantError = EggressError

try:
    from eggress.wrapper import (
        BaseWrapper,
        TLS,
        Plugin as PluginWrapper,
        Chain,
        normalize_chain,
    )
except ImportError:
    BaseWrapper = TLS = PluginWrapper = Chain = _MissingNative
    normalize_chain = _raise_native_extension_error

try:
    from eggress._asyncio_adapter import (
        CompatibleStreamReader,
        CompatibleStreamWriter,
        open_tcp_connection,
    )
except ImportError:
    CompatibleStreamReader = CompatibleStreamWriter = _MissingNative
    open_tcp_connection = _raise_native_extension_error

try:
    from eggress._pproxy_proxy import (
        AuthTable,
        ProxyDirect,
        ProxySimple,
        ProxyBackward,
        ProxyH2,
        ProxySSH,
        ProxyQUIC,
        ProxyH3,
        DIRECT as PROXY_DIRECT,
    )
except ImportError:
    AuthTable = ProxyDirect = ProxySimple = ProxyBackward = _MissingNative
    ProxyH2 = ProxySSH = ProxyQUIC = ProxyH3 = PROXY_DIRECT = _MissingNative


def start_pproxy(
    args: Sequence[str] | None = None,
    *,
    local: str | None = None,
    remote: str | Sequence[str] | None = None,
    config: str | None = None,
    config_path: str | None = None,
    allow_partial: bool = False,
    background: bool = True,
    log_format: str | None = None,
) -> EggressHandle:
    """Start an eggress service from pproxy-style CLI arguments.

    Supports multiple input modes (mutually exclusive):

    - ``args``: pproxy CLI-style arguments (e.g. ``["-l", "socks5://:1080"]``)
    - ``local``: shorthand for a single local listener URI
    - ``remote``: shorthand for remote upstream URI(s)
    - ``config``: a TOML configuration string
    - ``config_path``: path to a TOML configuration file

    Args:
        args: pproxy-style CLI arguments (excluding argv[0]).
        local: Single local listener URI (e.g. ``"socks5://127.0.0.1:1080"``).
        remote: Remote upstream URI string or list of strings.
        config: TOML configuration string.
        config_path: Path to a TOML configuration file.
        allow_partial: If True, start even when unsupported features exist.
        background: Reserved for API compatibility (currently ignored).
        log_format: Reserved for future use.

    Returns:
        A handle to the running service.

    Raises:
        ValueError: If conflicting input modes are provided.
        ConfigError: If configuration is invalid.
        UnsupportedFeatureError: If unsupported features exist and allow_partial is False.

    Example::

        with start_pproxy(["-l", "socks5://:1080", "-r", "http://proxy:8080"]) as handle:
            print(handle.bound_addresses)

        with start_pproxy(local="socks5://127.0.0.1:0") as handle:
            print(handle.bound_addresses)
    """
    provided = []
    if args is not None:
        provided.append("args")
    if local is not None:
        provided.append("local")
    if config is not None:
        provided.append("config")
    if config_path is not None:
        provided.append("config_path")
    if len(provided) > 1:
        raise ValueError(
            f"conflicting input modes: {', '.join(provided)} are mutually exclusive"
        )

    if args is not None:
        return EggressService.from_pproxy_args(
            args, allow_partial=allow_partial
        ).start()

    if local is not None:
        remote_list = [remote] if isinstance(remote, str) else list(remote or [])
        return PPProxyService.from_uri(
            local, remote_list, allow_partial=allow_partial
        ).start()

    if config is not None:
        return EggressService.from_toml(config).start()

    if config_path is not None:
        return EggressService.from_file(config_path).start()

    raise ValueError(
        "at least one of args, local, config, or config_path must be provided"
    )


def version() -> str:
    """Return the eggress version string.

    Returns:
        The version string, e.g. ``"0.1.0"``.
    """
    return __version__


def capabilities() -> dict[str, Any]:
    """Return a dict describing eggress capabilities and metadata.

    Returns a dict with the following keys:

    - ``version``: eggress version string
    - ``python_version``: Python runtime version (e.g. ``"3.12.4"``)
    - ``pproxy_compatibility_version``: target pproxy version (e.g. ``"2.7.9"``)
    - ``supported_protocols``: list of supported proxy protocol names
    - ``supported_schedulers``: list of supported scheduler names

    Example::

        >>> import eggress
        >>> caps = eggress.capabilities()
        >>> caps["version"]
        '0.1.0'
        >>> caps["pproxy_compatibility_version"]
        '2.7.9'
    """
    return {
        "version": __version__,
        "python_version": f"{sys.version_info.major}.{sys.version_info.minor}.{sys.version_info.micro}",
        "pproxy_compatibility_version": compatibility_version(),
        "supported_protocols": list(_CAPABILITY_PROTOCOLS),
        "supported_schedulers": list(_CAPABILITY_SCHEDULERS),
    }


__all__ = [
    "EggressConfig",
    "EggressService",
    "EggressHandle",
    "AsyncEggressHandle",
    "EggressError",
    "NativeExtensionError",
    "ConfigError",
    "StartupError",
    "ReloadError",
    "ShutdownError",
    "UnsupportedFeatureError",
    "InternalError",
    "TranslationResult",
    "TranslationWarning",
    "UnsupportedFeature",
    "translate_pproxy_args",
    "translate_pproxy_uri",
    "check_pproxy_args",
    "describe_reverse_pproxy_uri",
    "ReverseUriSummary",
    "UriInfo",
    "check_pproxy_uri",
    "redact_pproxy_uri",
    "Diagnostic",
    "diagnostics_for_uri",
    "supported_features",
    "compatibility_version",
    "AlreadyStartedError",
    "Server",
    "PProxyCompatibilityError",
    "UnsupportedPProxyFeature",
    "explain_config_toml",
    "explain_pproxy_args",
    "explain_pproxy_uri",
    "route_explain",
    "check_upstream",
    "start_pproxy",
    "version",
    "capabilities",
    "CompatibilityReport",
    "FeatureInfo",
    "PPProxyService",
    "PPProxyHandle",
    "Connection",
    "ProxyConnection",
    "ConnectionState",
    "ConnectionBaseError",
    "ConnectionClosedError",
    "ConnectionTimeoutError",
    "ConnectionDnsError",
    "ConnectionAuthError",
    "ConnectionTlsError",
    "LoopMismatchError",
    "ConnectionCancelledError",
    "UseAfterCloseError",
    "UdpAssociationError",
    "UnsupportedCompositionError",
    "AsyncConnection",
    "OutboundConnector",
    "OutboundStream",
    "AsyncOutboundStream",
    # Async bridge
    "AsyncBridge",
    "CloseWaiter",
    "LoopAffinityError",
    "PY_VERSION",
    "PY_MAJOR",
    "PY_MINOR",
    "HAS_TASKGROUP",
    "HAS_EXCEPTIONGROUP",
    # Protocol objects
    "BaseProtocol",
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
    "PROTOCOL_MAPPINGS",
    "get_protos",
    "packstr",
    "netloc_split",
    "HTTP_LINE",
    # Cipher objects
    "BaseCipher",
    "AEADCipher",
    "PacketCipher",
    "AES_256_GCM_Cipher",
    "AES_192_GCM_Cipher",
    "AES_128_GCM_Cipher",
    "ChaCha20_IETF_POLY1305_Cipher",
    "CIPHER_MAP",
    "get_cipher",
    # Plugin bridge
    "PluginRegistry",
    "PluginBridge",
    "PluginError",
    "PluginTimeoutError",
    "PluginRejectedError",
    "PluginShutdownError",
    "PluginReentrantError",
    "CallbackResult",
    "CallbackMetrics",
    "CallbackWrapper",
    # Wrapper/composition objects
    "BaseWrapper",
    "TLS",
    "PluginWrapper",
    "Chain",
    "normalize_chain",
    # Asyncio adapter
    "CompatibleStreamReader",
    "CompatibleStreamWriter",
    "open_tcp_connection",
    # Pproxy server proxy objects
    "AuthTable",
    "ProxyDirect",
    "ProxySimple",
    "ProxyBackward",
    "ProxyH2",
    "ProxySSH",
    "ProxyQUIC",
    "ProxyH3",
    "PROXY_DIRECT",
]
