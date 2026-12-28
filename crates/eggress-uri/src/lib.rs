use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

pub mod syntax;

/// Specification for a proxy chain (one or more hops).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProxyChainSpec {
    /// Ordered list of proxy hops.
    pub hops: Vec<ProxyHopSpec>,
}

/// Specification for a single proxy hop.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProxyHopSpec {
    /// Supported protocols for this hop.
    pub protocols: Vec<ProtocolSpec>,
    /// Endpoint address.
    pub endpoint: EndpointSpec,
    /// Optional credentials.
    #[serde(default)]
    pub credentials: Option<CredentialSpec>,
    /// Optional routing rule.
    #[serde(default)]
    pub rule: Option<String>,
    /// Optional local bind address.
    #[serde(default)]
    pub local_bind: Option<String>,
    /// Whether to wrap this hop in TLS.
    #[serde(default)]
    pub tls: bool,
    /// Optional SNI override for TLS (defaults to endpoint host).
    #[serde(default)]
    pub server_name: Option<String>,
    /// Explicit certificate bypass for compatibility transports.
    #[serde(default)]
    pub insecure: bool,
    /// Ordered pproxy SSR plugin names.
    #[serde(default)]
    pub plugins: Vec<String>,
    /// Optional pproxy SSR user/auth prefix from the URI fragment.
    #[serde(default)]
    pub auth_prefix: Option<String>,
}

/// Supported proxy protocols.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProtocolSpec {
    Http,
    HttpOnly,
    Socks4,
    Socks5,
    Shadowsocks,
    ShadowsocksR,
    Trojan,
    Http2,
    Http3,
    Quic,
    WebSocket,
    Raw,
    Ssh,
    Unix,
}

impl ProtocolSpec {
    /// Canonical URI name for this protocol (matches redacted display).
    ///
    /// This is the single native recognition point: [`ProtocolSpec::parse_name`]
    /// inverts this mapping plus explicit aliases. Compatibility parsing
    /// delegates native-capable tokens here and keeps only pproxy-specific
    /// pseudo-protocols (`bind`, `listen`, `backward`, `rebind`, `direct`,
    /// `redir`, `echo`, `https`, ...) in its own small table.
    pub fn canonical_name(self) -> &'static str {
        match self {
            ProtocolSpec::Http => "http",
            ProtocolSpec::HttpOnly => "httponly",
            ProtocolSpec::Socks4 => "socks4",
            ProtocolSpec::Socks5 => "socks5",
            ProtocolSpec::Shadowsocks => "shadowsocks",
            ProtocolSpec::ShadowsocksR => "ssr",
            ProtocolSpec::Trojan => "trojan",
            ProtocolSpec::Http2 => "h2",
            ProtocolSpec::Http3 => "h3",
            ProtocolSpec::Quic => "quic",
            ProtocolSpec::WebSocket => "ws",
            ProtocolSpec::Raw => "raw",
            ProtocolSpec::Ssh => "ssh",
            ProtocolSpec::Unix => "unix",
        }
    }

    /// Parse one native protocol token, including explicit aliases.
    ///
    /// Accepted aliases (tested):
    /// `socks4a` -> `Socks4`, `ss` -> `Shadowsocks`, `wss` -> `WebSocket`,
    /// `tunnel` -> `Raw`. Transport modifier `tls` is NOT a protocol and
    /// returns `None` so callers handle it separately. Compatibility-only
    /// names (`https`, `direct`, `redir`, `echo`, `bind`, `listen`,
    /// `backward`, `rebind`, `websocket`, `secure`, `in`, ...) intentionally
    /// return `None`.
    pub fn parse_name(name: &str) -> Option<Self> {
        // Schemes/modifiers are case-insensitive (compat parity).
        match name.to_ascii_lowercase().as_str() {
            "http" => Some(ProtocolSpec::Http),
            "httponly" => Some(ProtocolSpec::HttpOnly),
            "socks4" | "socks4a" => Some(ProtocolSpec::Socks4),
            "socks5" => Some(ProtocolSpec::Socks5),
            "shadowsocks" | "ss" => Some(ProtocolSpec::Shadowsocks),
            "ssr" => Some(ProtocolSpec::ShadowsocksR),
            "trojan" => Some(ProtocolSpec::Trojan),
            "h2" => Some(ProtocolSpec::Http2),
            "h3" => Some(ProtocolSpec::Http3),
            "quic" => Some(ProtocolSpec::Quic),
            "ws" | "wss" => Some(ProtocolSpec::WebSocket),
            "raw" | "tunnel" => Some(ProtocolSpec::Raw),
            "ssh" => Some(ProtocolSpec::Ssh),
            "unix" => Some(ProtocolSpec::Unix),
            _ => None,
        }
    }

    /// All native variants in canonical order (for exhaustive disposition tests).
    pub fn all_variants() -> &'static [ProtocolSpec] {
        &[
            ProtocolSpec::Http,
            ProtocolSpec::HttpOnly,
            ProtocolSpec::Socks4,
            ProtocolSpec::Socks5,
            ProtocolSpec::Shadowsocks,
            ProtocolSpec::ShadowsocksR,
            ProtocolSpec::Trojan,
            ProtocolSpec::Http2,
            ProtocolSpec::Http3,
            ProtocolSpec::Quic,
            ProtocolSpec::WebSocket,
            ProtocolSpec::Raw,
            ProtocolSpec::Ssh,
            ProtocolSpec::Unix,
        ]
    }
}

impl FromStr for ProtocolSpec {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ProtocolSpec::parse_name(s).ok_or_else(|| format!("unsupported protocol: {s}"))
    }
}

impl fmt::Display for ProtocolSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.canonical_name())
    }
}

/// Endpoint address specification.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EndpointSpec {
    pub host: String,
    pub port: u16,
}

/// Credential specification.
#[derive(Clone, Deserialize, PartialEq, Eq)]
pub struct CredentialSpec {
    pub username: String,
    pub password: String,
}

impl Serialize for CredentialSpec {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        // Never emit the plaintext password through serialization: any
        // diagnostic or audit path that JSON-encodes a parsed chain must
        // stay credential-free, mirroring the redacting `Debug` impl.
        use serde::ser::SerializeStruct;
        const PASSWORD_PLACEHOLDER: &str = "****";
        let mut state = serializer.serialize_struct("CredentialSpec", 2)?;
        state.serialize_field("username", &self.username)?;
        state.serialize_field("password", PASSWORD_PLACEHOLDER)?;
        state.end()
    }
}

impl fmt::Debug for CredentialSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never emit the plaintext password through Debug (logging, panics,
        // assertion messages); mirror the redacting `Display` behavior.
        f.debug_struct("CredentialSpec")
            .field("username", &self.username)
            .field("password", &"****")
            .finish()
    }
}

/// Errors that can occur during URI parsing.
#[derive(Debug, thiserror::Error)]
pub enum UriParseError {
    #[error("invalid URI format: {message}")]
    InvalidFormat {
        message: String,
        span: Option<usize>,
    },
    #[error("unsupported protocol: {0}")]
    UnsupportedProtocol(String),
    #[error("missing host")]
    MissingHost,
    #[error("invalid port: {0}")]
    InvalidPort(String),
    #[error("empty host not allowed")]
    EmptyHost,
    #[error("duplicate hop separator")]
    DuplicateHopSeparator,
}

/// A redacted display wrapper that hides credentials.
pub struct RedactedUri<'a> {
    chain: &'a ProxyChainSpec,
}

/// Redact userinfo from an arbitrary proxy URI while preserving its endpoint.
///
/// This is intentionally tolerant of URI forms that are not parseable as a
/// native [`ProxyChainSpec`], so callers can safely use it for diagnostics.
/// It is the single canonical tolerant credential-hiding primitive:
/// [`syntax::find_userinfo_separator`] owns `@` detection for both native
/// and compatibility diagnostics.
pub fn redact_proxy_uri(uri: &str) -> String {
    let redacted = if uri.contains("://") {
        redact_scheme_hops(uri)
    } else {
        // No `://` — still redact `user:pass@host` style credentials so
        // raw `user:pass@host` or base64-decoded blobs never leak when
        // callers fallback via `unwrap_or_else(|_| redact_proxy_uri(uri))`.
        // The scan is bounded to the authority so an `@` in a query/path
        // is preserved; the raw last-`@` fallback still masks malformed
        // bracket forms whose unmatched bracket hides the separator.
        let authority_end = uri.find(['/', '?', '#']).unwrap_or(uri.len());
        let authority = &uri[..authority_end];
        match syntax::find_userinfo_separator(authority).or_else(|| authority.rfind('@')) {
            Some(at_pos) => format!("****@{}{}", &authority[at_pos + 1..], &uri[authority_end..]),
            None => uri.to_string(),
        }
    };
    mask_uri_fragment(redacted)
}

/// Whether a raw `scheme` token list includes SSH. SSH userinfo may carry an
/// absolute private-key path (`user::/path/to/key@host`), so `/` does not
/// terminate the authority for SSH hops.
fn scheme_uses_ssh(scheme: &str) -> bool {
    scheme
        .split('+')
        .any(|part| part.eq_ignore_ascii_case("ssh"))
}

/// Redact userinfo on every `scheme://` hop, bounding each scan to that hop's
/// authority so query/path `@` characters are preserved verbatim.
fn redact_scheme_hops(uri: &str) -> String {
    let mut out = String::with_capacity(uri.len());
    let mut rest = uri;
    loop {
        let Some(scheme_end) = rest.find("://") else {
            out.push_str(rest);
            break;
        };
        let after_scheme = scheme_end + 3;
        let scheme = &rest[..scheme_end];
        out.push_str(&rest[..after_scheme]);
        let remainder = &rest[after_scheme..];
        let authority_end = if scheme_uses_ssh(scheme) {
            remainder.find(['?', '#']).unwrap_or(remainder.len())
        } else {
            remainder.find(['/', '?', '#']).unwrap_or(remainder.len())
        };
        // Bound at the `__` that introduces a following hop, not at an
        // arbitrary `__` inside credentials such as a password or key path.
        let next_hop_sep = remainder
            .find("://")
            .and_then(|next_scheme| remainder[..next_scheme].rfind("__"));
        let hard_end = next_hop_sep.map_or(authority_end, |sep| sep.min(authority_end));
        let authority = &remainder[..hard_end];
        if let Some(at_pos) =
            syntax::find_userinfo_separator(authority).or_else(|| authority.rfind('@'))
        {
            out.push_str("****@");
            out.push_str(&authority[at_pos + 1..]);
        } else {
            out.push_str(authority);
        }
        rest = &remainder[hard_end..];
    }
    out
}

/// Replace any fragment with `#****` so RFC 3986 userinfo / pproxy SSR
/// fragment credentials never survive redacted display, even when the caller
/// supplied no userinfo.
fn mask_uri_fragment(mut uri: String) -> String {
    if let Some(hash) = uri.find('#') {
        uri.truncate(hash);
        uri.push_str("#****");
    }
    uri
}

impl<'a> RedactedUri<'a> {
    pub fn new(chain: &'a ProxyChainSpec) -> Self {
        Self { chain }
    }
}

impl fmt::Display for RedactedUri<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let hops: Vec<String> = self
            .chain
            .hops
            .iter()
            .map(|hop| {
                let mut proto_parts: Vec<&str> =
                    hop.protocols.iter().map(|p| p.canonical_name()).collect();
                if hop.tls {
                    proto_parts.push("tls");
                }
                let proto_str = proto_parts.join("+");

                let endpoint_str = format!(
                    "{}:{}",
                    syntax::format_host(&hop.endpoint.host),
                    hop.endpoint.port
                );

                let cred_str = if hop.credentials.is_some() {
                    "****:****@"
                } else {
                    ""
                };

                let mut query_parts: Vec<String> = Vec::new();
                if let Some(rule) = &hop.rule {
                    query_parts.push(format!("rule={rule}"));
                }
                if let Some(server_name) = &hop.server_name {
                    query_parts.push(format!("sni={server_name}"));
                }
                if hop.insecure {
                    query_parts.push("insecure=true".to_string());
                }
                let query_str = if query_parts.is_empty() {
                    String::new()
                } else {
                    format!("?{}", query_parts.join("&"))
                };

                let plugin_str = if hop.plugins.is_empty() {
                    String::new()
                } else {
                    format!("/{}", hop.plugins.join(","))
                };

                let fragment_str = match &hop.auth_prefix {
                    Some(_) => "#****".to_string(),
                    None => String::new(),
                };

                let bind_str = match &hop.local_bind {
                    Some(bind) => format!("@{bind}"),
                    None => String::new(),
                };

                format!(
                    "{proto_str}://{cred_str}{endpoint_str}{query_str}{plugin_str}{fragment_str}{bind_str}"
                )
            })
            .collect();

        write!(f, "{}", hops.join("__"))
    }
}

/// Parse a proxy chain URI string into a chain specification.
///
/// Grammar:
/// - Protocol lists joined with `+` (e.g., `http+socks4+socks5`)
/// - Proxy hops joined with `__` (e.g., `socks5://hop1:1080__http://hop2:8080`)
/// - Standard URI components: scheme, host, port
/// - Bracketed IPv6 (e.g., `[::1]`)
/// - Credentials in userinfo (e.g., `user:pass@host:port`)
/// - Query parameters for rules (e.g., `?rule=regex`)
/// - Local bind modifier (e.g., `@127.0.0.1`)
pub fn parse_proxy_chain(uri: &str) -> Result<ProxyChainSpec, UriParseError> {
    if uri.is_empty() {
        return Err(UriParseError::InvalidFormat {
            message: "empty URI".to_string(),
            span: None,
        });
    }

    let hop_strings = split_hops(uri)?;

    if hop_strings.is_empty() {
        return Err(UriParseError::InvalidFormat {
            message: "no hops found".to_string(),
            span: None,
        });
    }

    let hops: Vec<ProxyHopSpec> = hop_strings
        .iter()
        .enumerate()
        .map(|(i, s)| parse_hop(s, i).map_err(|e| add_hop_context(e, i)))
        .collect::<Result<Vec<_>, _>>()?;

    Ok(ProxyChainSpec { hops })
}

fn split_hops(uri: &str) -> Result<Vec<String>, UriParseError> {
    // Compat-aligned empty-segment policy: `split_chain_hops` is a pure
    // lexical split, so leading/trailing/doubled `__` surface as empty
    // segments (e.g. `a____b` -> ["a", "", "b"]`). Only those are
    // `DuplicateHopSeparator`. A bare `___` inside a hop (e.g. `a___b` ->
    // ["a", "_b"]) is left for per-hop parsing, matching compat which only
    // rejects `____` and rejoins non-scheme segments.
    let hops = syntax::split_chain_hops(uri).map_err(|e| UriParseError::InvalidFormat {
        message: e.message,
        span: e.span,
    })?;
    if hops.iter().any(|h| h.is_empty()) {
        return Err(UriParseError::DuplicateHopSeparator);
    }
    if uri.starts_with("__") || uri.ends_with("__") {
        return Err(UriParseError::DuplicateHopSeparator);
    }
    Ok(hops.into_iter().map(str::to_string).collect())
}

fn parse_hop(hop_str: &str, _hop_index: usize) -> Result<ProxyHopSpec, UriParseError> {
    let mut remaining = hop_str;

    // Parse local bind modifier (trailing `@<bind>`)
    // We look for the LAST '@' after "://". If what follows is a bare
    // host or host:port (no scheme), it is treated as a bind address.
    // The earlier '@' (if any) is the credentials separator.
    let local_bind = if let Some(at_pos) = find_last_at_outside_scheme(remaining) {
        let after_at = &remaining[at_pos + 1..];
        let before_at = &remaining[..at_pos];
        // `find_last_at_outside_scheme` only returns `Some` when `"://"` is
        // present, so `before_at` always contains a scheme here; error
        // instead of falling back to a slicing offset that could panic.
        let Some(scheme_pos) = before_at.find("://") else {
            return Err(UriParseError::InvalidFormat {
                message: "missing scheme (expected protocol://)".to_string(),
                span: None,
            });
        };
        let scheme = &before_at[..scheme_pos];
        let before_endpoint = &before_at[scheme_pos + 3..];
        let before_authority_end = if scheme_uses_ssh(scheme) {
            before_endpoint
                .find(['?', '#'])
                .unwrap_or(before_endpoint.len())
        } else {
            before_endpoint
                .find(['/', '?', '#'])
                .unwrap_or(before_endpoint.len())
        };
        let before_authority = &before_endpoint[..before_authority_end];
        let earlier_at = find_at_outside_brackets(before_authority);
        let base_endpoint_str =
            earlier_at.map_or(before_authority, |at| &before_authority[at + 1..]);
        // Small per-hop speculative parse (1-3 hops typical); double parse is
        // bounded and keeps the @-heuristic without extra allocation.
        let base_endpoint = parse_endpoint(base_endpoint_str).ok();
        let has_earlier_userinfo = earlier_at.is_some();
        let is_trailing_bind = if has_earlier_userinfo {
            base_endpoint.is_some()
        } else {
            // Without earlier userinfo a single `@` is ambiguous:
            // `http://user:1234@127.0.0.1:8080` can be credentials (numeric
            // password) or a host:port endpoint plus an IPv4 trailing bind.
            let suffix_is_socket_addr = after_at.parse::<std::net::SocketAddr>().is_ok();
            if suffix_is_socket_addr {
                // `IP:port@IP:port` and dotted hostname endpoints are the
                // endpoint + bind form; a username-shaped left side
                // (`user:1234`) is far more likely to be credentials.
                base_endpoint.as_ref().is_some_and(|endpoint| {
                    endpoint.host.parse::<std::net::IpAddr>().is_ok() || endpoint.host.contains('.')
                }) || (base_endpoint.is_some() && base_endpoint_str.starts_with('['))
            } else {
                // Bare-IP bind suffixes (`@127.0.0.1`) remain binds.
                base_endpoint.is_some()
            }
        };
        let has_userinfo = !is_trailing_bind;
        // pproxy @<bind> only accepts IP/socket literals; hostname
        // binds are intentionally rejected here.
        let bind_is_address = after_at.parse::<std::net::IpAddr>().is_ok()
            || after_at.parse::<std::net::SocketAddr>().is_ok();
        if has_userinfo || after_at.contains('/') || after_at.contains('?') || !bind_is_address {
            // A credential separator, path/query suffix, or non-address @ is
            // not the native trailing local-bind modifier.
            None
        } else {
            let bind = after_at.to_string();
            remaining = before_at;
            Some(bind)
        }
    } else {
        None
    };

    let (protocols, tls, after_scheme) = if let Some(colon_pos) = remaining.find("://") {
        let scheme_part = &remaining[..colon_pos];
        let rest = &remaining[colon_pos + 3..];
        let (protocols, tls) = parse_protocols(scheme_part)?;
        (protocols, tls, rest)
    } else {
        return Err(UriParseError::InvalidFormat {
            message: "missing scheme (expected protocol://)".to_string(),
            span: None,
        });
    };

    let (after_scheme, auth_prefix) = after_scheme
        .split_once('#')
        .map_or((after_scheme, None), |(value, auth)| {
            (value, Some(auth.to_string()))
        });

    if after_scheme.is_empty() {
        return Err(UriParseError::MissingHost);
    }

    if protocols == [ProtocolSpec::Unix] {
        return Ok(ProxyHopSpec {
            protocols,
            endpoint: EndpointSpec {
                host: after_scheme.to_string(),
                port: 0,
            },
            credentials: None,
            rule: None,
            local_bind,
            tls,
            server_name: None,
            insecure: false,
            plugins: Vec::new(),
            auth_prefix,
        });
    }

    // The userinfo separator lives in the authority; an `@` in the query,
    // plugin path, or fragment is data, never credentials. SSH key-path
    // credentials may contain `/`, so SSH bounds only at query/fragment.
    let authority_end = if protocols.contains(&ProtocolSpec::Ssh) {
        after_scheme.find(['?', '#']).unwrap_or(after_scheme.len())
    } else {
        after_scheme
            .find(['/', '?', '#'])
            .unwrap_or(after_scheme.len())
    };
    let authority = &after_scheme[..authority_end];
    let (credentials, endpoint_and_query) =
        if let Some(at_pos) = find_at_outside_brackets(authority) {
            let userinfo = &authority[..at_pos];
            let rest = &after_scheme[at_pos + 1..];
            let creds = parse_credentials(userinfo, &protocols)?;
            (Some(creds), rest)
        } else {
            (None, after_scheme)
        };

    let (endpoint_and_query, plugin_path) = endpoint_and_query
        .split_once('/')
        .map_or((endpoint_and_query, None), |(endpoint, path)| {
            (endpoint, Some(path))
        });
    let plugins = plugin_path
        .unwrap_or_default()
        .trim_start_matches(',')
        .split(',')
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect();

    let (endpoint_str, query_str) = if let Some(q_pos) = endpoint_and_query.find('?') {
        let ep = &endpoint_and_query[..q_pos];
        let q = &endpoint_and_query[q_pos + 1..];
        (ep, Some(q))
    } else {
        (endpoint_and_query, None)
    };

    // pproxy defaults SSH's endpoint port to 22. Keep the native shorthand
    // aligned with that compatibility form while retaining strict host:port
    // parsing for every other protocol. A bracketed endpoint without `:port`
    // after `]` (e.g. `ssh://[::1]`) defaults too.
    let endpoint = if protocols == [ProtocolSpec::Ssh]
        && !endpoint_str.starts_with('[')
        && !endpoint_str.contains(':')
    {
        EndpointSpec {
            host: endpoint_str.to_string(),
            port: 22,
        }
    } else if protocols == [ProtocolSpec::Ssh]
        && endpoint_str.starts_with('[')
        && endpoint_str.ends_with(']')
    {
        EndpointSpec {
            host: endpoint_str
                .strip_prefix('[')
                .and_then(|s| s.strip_suffix(']'))
                .unwrap_or(endpoint_str)
                .to_string(),
            port: 22,
        }
    } else {
        parse_endpoint(endpoint_str)?
    };

    // Empty hosts are valid for listener bind addresses, but proxy-chain hops
    // are outbound endpoints and cannot be executed without a host.
    if endpoint.host.is_empty() {
        return Err(UriParseError::EmptyHost);
    }

    let rule = parse_query_rule(query_str);
    let server_name = parse_query_value(query_str, "sni");
    let insecure = query_str.is_some_and(|query| {
        query
            .split('&')
            .any(|param| param == "insecure" || param == "insecure=true")
    });

    if endpoint.port == 0 {
        return Err(UriParseError::InvalidPort("port cannot be 0".to_string()));
    }

    Ok(ProxyHopSpec {
        protocols,
        endpoint,
        credentials,
        rule,
        local_bind,
        tls,
        server_name,
        insecure,
        plugins,
        auth_prefix,
    })
}

fn parse_protocols(scheme: &str) -> Result<(Vec<ProtocolSpec>, bool), UriParseError> {
    // `"".split('+')` yields `[""]`, never `[]`, so check for an empty scheme
    // directly instead of an unreachable empty-parts branch.
    if scheme.is_empty() {
        return Err(UriParseError::InvalidFormat {
            message: "empty protocol list".to_string(),
            span: None,
        });
    }
    let parts: Vec<&str> = scheme.split('+').collect();

    let mut protocols = Vec::new();
    let mut tls = false;

    for p in &parts {
        // Canonical native recognition lives in `ProtocolSpec::parse_name`;
        // `tls` remains a transport modifier, not a protocol.
        if *p == "tls" {
            tls = true;
            continue;
        }
        match ProtocolSpec::parse_name(p) {
            Some(spec) => protocols.push(spec),
            None => return Err(UriParseError::UnsupportedProtocol(p.to_string())),
        }
    }

    if protocols.is_empty() {
        return Err(UriParseError::InvalidFormat {
            message: "no protocol specified".to_string(),
            span: None,
        });
    }

    Ok((protocols, tls))
}

fn parse_endpoint(endpoint: &str) -> Result<EndpointSpec, UriParseError> {
    if endpoint.is_empty() {
        return Err(UriParseError::MissingHost);
    }
    // Shared lexical split: bracketed IPv6, host:port, bare host.
    // Port-required / empty-host / port-zero policy stays native below.
    let parsed = syntax::parse_host_port(endpoint).map_err(|e| {
        let msg = e.message.clone();
        if msg.contains("port") || msg.contains("Port") {
            // Preserve historical variant: missing/invalid ports surface as
            // `InvalidPort` except bare "missing port" which was InvalidFormat.
            if msg == "missing port" {
                UriParseError::InvalidFormat {
                    message: msg,
                    span: e.span,
                }
            } else if msg.starts_with("invalid port") || msg == "empty port" {
                UriParseError::InvalidPort(msg)
            } else {
                UriParseError::InvalidFormat {
                    message: msg,
                    span: e.span,
                }
            }
        } else {
            UriParseError::InvalidFormat {
                message: msg,
                span: e.span,
            }
        }
    })?;
    let Some(port) = parsed.port else {
        return Err(UriParseError::InvalidFormat {
            message: "missing port".to_string(),
            span: None,
        });
    };
    Ok(EndpointSpec {
        host: parsed.host,
        port,
    })
}

fn parse_credentials(
    userinfo: &str,
    protocols: &[ProtocolSpec],
) -> Result<CredentialSpec, UriParseError> {
    // Shared split on first `:`; percent-decoding and Trojan password-only
    // policy remain native semantics.
    let (raw_user, raw_pass, has_colon) = syntax::split_userinfo(userinfo);
    if !has_colon {
        if protocols.contains(&ProtocolSpec::Trojan) && !userinfo.is_empty() {
            return Ok(CredentialSpec {
                username: String::new(),
                password: percent_decode(userinfo)?,
            });
        }

        return Err(UriParseError::InvalidFormat {
            message: "missing ':' in credentials".to_string(),
            span: None,
        });
    }

    let username = percent_decode(&raw_user)?;
    let password = percent_decode(&raw_pass)?;

    if username.is_empty() && password.is_empty() {
        return Err(UriParseError::InvalidFormat {
            message: "empty credentials".to_string(),
            span: None,
        });
    }

    Ok(CredentialSpec { username, password })
}

fn parse_query_rule(query: Option<&str>) -> Option<String> {
    parse_query_value(query, "rule")
}

fn parse_query_value(query: Option<&str>, wanted_key: &str) -> Option<String> {
    let query = query?;

    for param in query.split('&') {
        if let Some(eq_pos) = param.find('=') {
            let key = &param[..eq_pos];
            let value = &param[eq_pos + 1..];
            if key == wanted_key && !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }

    None
}

/// Percent-decode `input`, tolerating invalid `%` escapes as literals.
///
/// Invalid escapes (e.g. `%ZZ` or trailing `%`) are kept verbatim rather
/// than rejected. This intentionally mirrors Python `pproxy`/`urllib.parse.unquote`
/// behaviour so credential round-trips remain compatible; strict rejection
/// would cause auth mismatches for passwords containing literal `%`.
fn percent_decode(input: &str) -> Result<String, UriParseError> {
    let mut result = Vec::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = hex_val(bytes[i + 1]);
            let lo = hex_val(bytes[i + 2]);
            if let (Some(h), Some(l)) = (hi, lo) {
                result.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        result.push(bytes[i]);
        i += 1;
    }
    let decoded = String::from_utf8(result).map_err(|_| UriParseError::InvalidFormat {
        message: "invalid UTF-8 in percent-encoded sequence".to_string(),
        span: None,
    })?;
    if decoded.contains('\0') {
        return Err(UriParseError::InvalidFormat {
            message: "NUL byte in percent-decoded credentials".to_string(),
            span: None,
        });
    }
    Ok(decoded)
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Find the position of the LAST `@` that's not inside brackets.
/// The userinfo separator is the last unbracketed `@` after the
/// Shared userinfo-separator primitive (last `@` outside `[]`).
///
/// Thin wrapper over [`syntax::find_userinfo_separator`] so native call sites
/// no longer own an independent scan.
fn find_at_outside_brackets(s: &str) -> Option<usize> {
    syntax::find_userinfo_separator(s)
}

/// Find last '@' that's outside brackets and not part of a scheme.
/// Returns the position of the last '@' after `://` that could be the
/// bind separator. The caller must still check whether the part after
/// the '@' looks like a bare address (no colon → bind) vs. a
/// `user:pass` credential pair (contains colon).
fn find_last_at_outside_scheme(s: &str) -> Option<usize> {
    let scheme_end = s.find("://")?;
    let after_scheme = &s[scheme_end + 3..];
    syntax::find_userinfo_separator(after_scheme).map(|pos| scheme_end + 3 + pos)
}

fn add_hop_context(mut err: UriParseError, hop_index: usize) -> UriParseError {
    if let UriParseError::InvalidFormat {
        ref mut message, ..
    } = err
    {
        *message = format!("hop {hop_index}: {message}");
    }
    err
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_empty_uri() {
        assert!(parse_proxy_chain("").is_err());
    }

    #[test]
    fn test_protocol_spec_serialization() {
        let spec = ProtocolSpec::Socks5;
        let json = serde_json::to_string(&spec).unwrap();
        assert_eq!(json, "\"Socks5\"");
    }

    #[test]
    fn test_credential_serialization_redacts_password() {
        let creds = CredentialSpec {
            username: "alice".to_string(),
            password: "hunter2".to_string(),
        };
        let json = serde_json::to_string(&creds).unwrap();
        assert!(json.contains("alice"), "username should survive: {json}");
        assert!(
            !json.contains("hunter2"),
            "plaintext password must never be serialized: {json}"
        );
        assert!(json.contains("****"), "password should be redacted: {json}");
    }

    #[test]
    fn test_redact_proxy_uri_handles_ipv6_and_at_signs() {
        assert_eq!(
            redact_proxy_uri("http://user:p@ss@[::1]:8080"),
            "http://****@[::1]:8080"
        );
    }

    #[test]
    fn test_redact_proxy_uri_masks_fragments_in_all_forms() {
        assert_eq!(
            redact_proxy_uri("http://user:pass@proxy:8080#user:pass"),
            "http://****@proxy:8080#****"
        );
        assert_eq!(
            redact_proxy_uri("http://proxy:8080#token"),
            "http://proxy:8080#****"
        );
        assert_eq!(
            redact_proxy_uri("user:pass@proxy:8080#secret"),
            "****@proxy:8080#****"
        );
        assert_eq!(redact_proxy_uri("proxy:8080#secret"), "proxy:8080#****");
        assert_eq!(
            redact_proxy_uri("http://proxy:8080/path?x=1"),
            "http://proxy:8080/path?x=1"
        );
    }

    #[test]
    fn test_redact_proxy_uri_bounds_userinfo_to_authority() {
        assert_eq!(
            redact_proxy_uri("http://proxy:8080?rule=user@example.com"),
            "http://proxy:8080?rule=user@example.com"
        );
        assert_eq!(
            redact_proxy_uri("http://proxy:8080?rule=a@b"),
            "http://proxy:8080?rule=a@b"
        );
        assert_eq!(
            redact_proxy_uri("http://user:pass@proxy:8080?rule=a@b"),
            "http://****@proxy:8080?rule=a@b"
        );
        assert_eq!(
            redact_proxy_uri("http://proxy:8080/path?x=a@b"),
            "http://proxy:8080/path?x=a@b"
        );
    }

    #[test]
    fn test_redact_proxy_uri_masks_malformed_brackets() {
        assert_eq!(
            redact_proxy_uri("http://user:p[a@host:1080"),
            "http://****@host:1080"
        );
        assert_eq!(redact_proxy_uri("user:p[a@host:1080"), "****@host:1080");
        assert_eq!(
            redact_proxy_uri("http://user:p{a@host:1080"),
            "http://****@host:1080"
        );
    }

    #[test]
    fn test_redact_proxy_uri_redacts_each_chain_hop() {
        assert_eq!(
            redact_proxy_uri("socks5://u:p@a__http://u:p@b"),
            "socks5://****@a__http://****@b"
        );
    }

    #[test]
    fn test_redact_proxy_uri_keeps_underscore_and_ssh_key_credentials_intact() {
        assert_eq!(
            redact_proxy_uri("http://us__er:pa__ss@proxy:8080"),
            "http://****@proxy:8080"
        );
        assert_eq!(
            redact_proxy_uri("http://us__er:pa__ss@a:1__http://u:p@b:2"),
            "http://****@a:1__http://****@b:2"
        );
        assert_eq!(
            redact_proxy_uri("ssh://user::/tmp/id__ed25519@proxy.example:22"),
            "ssh://****@proxy.example:22"
        );
        assert_eq!(
            redact_proxy_uri("ssh://user::/tmp/id__ed25519@a:22__http://u:p@b:8080"),
            "ssh://****@a:22__http://****@b:8080"
        );
    }

    #[test]
    fn test_simple_http() {
        let result = parse_proxy_chain("http://host:8080").unwrap();
        assert_eq!(result.hops.len(), 1);
        assert_eq!(result.hops[0].protocols, vec![ProtocolSpec::Http]);
        assert_eq!(result.hops[0].endpoint.host, "host");
        assert_eq!(result.hops[0].endpoint.port, 8080);
        assert!(result.hops[0].credentials.is_none());
    }

    #[test]
    fn test_simple_socks4() {
        let result = parse_proxy_chain("socks4://host:1080").unwrap();
        assert_eq!(result.hops.len(), 1);
        assert_eq!(result.hops[0].protocols, vec![ProtocolSpec::Socks4]);
        assert_eq!(result.hops[0].endpoint.port, 1080);
    }

    #[test]
    fn test_simple_socks5() {
        let result = parse_proxy_chain("socks5://host:1080").unwrap();
        assert_eq!(result.hops.len(), 1);
        assert_eq!(result.hops[0].protocols, vec![ProtocolSpec::Socks5]);
    }

    #[test]
    fn test_multiple_protocols() {
        let result = parse_proxy_chain("http+socks4+socks5://host:8080").unwrap();
        assert_eq!(result.hops.len(), 1);
        assert_eq!(
            result.hops[0].protocols,
            vec![
                ProtocolSpec::Http,
                ProtocolSpec::Socks4,
                ProtocolSpec::Socks5
            ]
        );
    }

    #[test]
    fn test_credentials() {
        let result = parse_proxy_chain("http+socks5://user:pass@host:8080").unwrap();
        assert_eq!(result.hops.len(), 1);
        assert!(result.hops[0].credentials.is_some());
        let creds = result.hops[0].credentials.as_ref().unwrap();
        assert_eq!(creds.username, "user");
        assert_eq!(creds.password, "pass");
    }

    #[test]
    fn test_trojan_password_only_credentials() {
        let result = parse_proxy_chain("trojan://secret@proxy.example:443").unwrap();
        assert_eq!(result.hops.len(), 1);
        assert_eq!(result.hops[0].protocols, vec![ProtocolSpec::Trojan]);
        let creds = result.hops[0].credentials.as_ref().unwrap();
        assert_eq!(creds.username, "");
        assert_eq!(creds.password, "secret");
    }

    #[test]
    fn test_password_only_credentials_rejected_for_non_trojan() {
        let err = parse_proxy_chain("http://secret@proxy.example:8080").unwrap_err();
        assert!(matches!(err, UriParseError::InvalidFormat { .. }));
    }

    #[test]
    fn test_percent_decoded_at_in_password() {
        let result = parse_proxy_chain("http://user:p%40ss@proxy:8080").unwrap();
        assert_eq!(result.hops.len(), 1);
        let creds = result.hops[0].credentials.as_ref().unwrap();
        assert_eq!(creds.username, "user");
        assert_eq!(creds.password, "p@ss");
    }

    #[test]
    fn test_percent_decoded_colon_in_password() {
        let result = parse_proxy_chain("http://user:pass%3Aword@proxy:8080").unwrap();
        assert_eq!(result.hops.len(), 1);
        let creds = result.hops[0].credentials.as_ref().unwrap();
        assert_eq!(creds.username, "user");
        assert_eq!(creds.password, "pass:word");
    }

    #[test]
    fn test_percent_decoded_at_in_username() {
        let result = parse_proxy_chain("http://user%40name:pass@proxy:8080").unwrap();
        assert_eq!(result.hops.len(), 1);
        let creds = result.hops[0].credentials.as_ref().unwrap();
        assert_eq!(creds.username, "user@name");
        assert_eq!(creds.password, "pass");
    }

    #[test]
    fn test_percent_decoded_utf8_credentials() {
        let result = parse_proxy_chain("http://user:p%C3%A9ss@proxy:8080").unwrap();
        let creds = result.hops[0].credentials.as_ref().unwrap();
        assert_eq!(creds.password, "péss");
    }

    #[test]
    fn test_named_host() {
        let result = parse_proxy_chain("socks5://proxy.example:1080").unwrap();
        assert_eq!(result.hops.len(), 1);
        assert_eq!(result.hops[0].endpoint.host, "proxy.example");
        assert_eq!(result.hops[0].endpoint.port, 1080);
    }

    #[test]
    fn test_ssh_defaults_to_port_22() {
        let result = parse_proxy_chain("ssh://user:pass@proxy.example").unwrap();
        assert_eq!(result.hops[0].protocols, vec![ProtocolSpec::Ssh]);
        assert_eq!(result.hops[0].endpoint.host, "proxy.example");
        assert_eq!(result.hops[0].endpoint.port, 22);
        // Bracketed IPv6 without `:port` defaults too.
        let result = parse_proxy_chain("ssh://[::1]").unwrap();
        assert_eq!(result.hops[0].endpoint.host, "::1");
        assert_eq!(result.hops[0].endpoint.port, 22);
    }

    #[test]
    fn test_two_hops() {
        let result = parse_proxy_chain("socks5://hop1:1080__http://hop2:8080").unwrap();
        assert_eq!(result.hops.len(), 2);
        assert_eq!(result.hops[0].protocols, vec![ProtocolSpec::Socks5]);
        assert_eq!(result.hops[0].endpoint.host, "hop1");
        assert_eq!(result.hops[0].endpoint.port, 1080);
        assert_eq!(result.hops[1].protocols, vec![ProtocolSpec::Http]);
        assert_eq!(result.hops[1].endpoint.host, "hop2");
        assert_eq!(result.hops[1].endpoint.port, 8080);
    }

    #[test]
    fn test_triple_hop_separator_is_rejected() {
        // Compat-aligned policy: a bare `___` inside hops is not an empty
        // segment, so it reaches per-hop parsing (`_http` is not a
        // protocol) instead of `DuplicateHopSeparator`.
        assert!(parse_proxy_chain("socks5://a:1080___http://b:8080").is_err());
        // Empty-segment policy still yields `DuplicateHopSeparator`.
        assert!(matches!(
            parse_proxy_chain("socks5://a:1080____http://b:8080"),
            Err(UriParseError::DuplicateHopSeparator)
        ));
        assert!(matches!(
            parse_proxy_chain("__http://b:8080"),
            Err(UriParseError::DuplicateHopSeparator)
        ));
        assert!(matches!(
            parse_proxy_chain("http://b:8080__"),
            Err(UriParseError::DuplicateHopSeparator)
        ));
    }

    #[test]
    fn test_ipv6_bracketed() {
        let result = parse_proxy_chain("http://[::1]:8080").unwrap();
        assert_eq!(result.hops.len(), 1);
        assert_eq!(result.hops[0].endpoint.host, "::1");
        assert_eq!(result.hops[0].endpoint.port, 8080);
    }

    #[test]
    fn test_ipv6_full() {
        let result = parse_proxy_chain("http://[2001:db8::1]:1080").unwrap();
        assert_eq!(result.hops.len(), 1);
        assert_eq!(result.hops[0].endpoint.host, "2001:db8::1");
        assert_eq!(result.hops[0].endpoint.port, 1080);
    }

    #[test]
    fn test_unsupported_protocol() {
        let result = parse_proxy_chain("ftp://host:80");
        assert!(result.is_err());
        match result {
            Err(UriParseError::UnsupportedProtocol(p)) => assert_eq!(p, "ftp"),
            _ => panic!("expected UnsupportedProtocol error"),
        }
    }

    #[test]
    fn test_quic_scheme_is_accepted() {
        let result = parse_proxy_chain("quic+http://host:443").unwrap();
        assert_eq!(
            result.hops[0].protocols,
            vec![ProtocolSpec::Quic, ProtocolSpec::Http]
        );
    }

    #[test]
    fn test_h3_scheme_is_accepted() {
        let result = parse_proxy_chain("h3://host:443").unwrap();
        assert_eq!(result.hops[0].protocols, vec![ProtocolSpec::Http3]);
    }

    #[test]
    fn test_missing_scheme() {
        let result = parse_proxy_chain("host:80");
        assert!(result.is_err());
    }

    #[test]
    fn test_empty_host_with_port_is_rejected() {
        let result = parse_proxy_chain("http://:80");
        assert!(matches!(result, Err(UriParseError::EmptyHost)));
    }

    #[test]
    fn test_invalid_port() {
        let result = parse_proxy_chain("http://host:99999");
        assert!(result.is_err());
    }

    #[test]
    fn test_port_zero() {
        let result = parse_proxy_chain("http://host:0");
        assert!(result.is_err());
    }

    #[test]
    fn test_query_rule() {
        let result = parse_proxy_chain("http://host:80?rule=regex").unwrap();
        assert_eq!(result.hops[0].rule.as_deref(), Some("regex"));
    }

    #[test]
    fn test_query_no_rule() {
        let result = parse_proxy_chain("http://host:80?foo=bar").unwrap();
        assert!(result.hops[0].rule.is_none());
    }

    #[test]
    fn test_redacted_display() {
        let spec = ProxyChainSpec {
            hops: vec![ProxyHopSpec {
                protocols: vec![ProtocolSpec::Http],
                endpoint: EndpointSpec {
                    host: "proxy.example".to_string(),
                    port: 8080,
                },
                credentials: Some(CredentialSpec {
                    username: "user".to_string(),
                    password: "secret".to_string(),
                }),
                rule: None,
                local_bind: None,
                tls: false,
                server_name: None,
                insecure: false,
                plugins: Vec::new(),
                auth_prefix: None,
            }],
        };
        let redacted = RedactedUri::new(&spec);
        let display = format!("{redacted}");
        assert!(display.contains("****:****@"));
        assert!(!display.contains("secret"));
    }

    #[test]
    fn test_redacted_display_no_creds() {
        let spec = ProxyChainSpec {
            hops: vec![ProxyHopSpec {
                protocols: vec![ProtocolSpec::Socks5],
                endpoint: EndpointSpec {
                    host: "proxy.example".to_string(),
                    port: 1080,
                },
                credentials: None,
                rule: None,
                local_bind: None,
                tls: false,
                server_name: None,
                insecure: false,
                plugins: Vec::new(),
                auth_prefix: None,
            }],
        };
        let redacted = RedactedUri::new(&spec);
        let display = format!("{redacted}");
        assert_eq!(display, "socks5://proxy.example:1080");
    }

    #[test]
    fn test_redacted_display_preserves_non_secret_fields() {
        let spec = ProxyChainSpec {
            hops: vec![ProxyHopSpec {
                protocols: vec![ProtocolSpec::ShadowsocksR],
                endpoint: EndpointSpec {
                    host: "proxy.example".to_string(),
                    port: 8388,
                },
                credentials: Some(CredentialSpec {
                    username: "user".to_string(),
                    password: "secret".to_string(),
                }),
                rule: Some("regex".to_string()),
                local_bind: Some("127.0.0.1".to_string()),
                tls: true,
                server_name: Some("sni.example".to_string()),
                insecure: true,
                plugins: vec!["obfs".to_string(), "tls1.2".to_string()],
                auth_prefix: Some("tok".to_string()),
            }],
        };
        let display = RedactedUri::new(&spec).to_string();
        assert_eq!(
            display,
            "ssr+tls://****:****@proxy.example:8388?rule=regex&sni=sni.example&insecure=true/obfs,tls1.2#****@127.0.0.1"
        );
        assert!(!display.contains("secret"));
        assert!(!display.contains("tok"));

        let parsed = parse_proxy_chain(&display).unwrap();
        let hop = &parsed.hops[0];
        assert_eq!(hop.rule.as_deref(), Some("regex"));
        assert_eq!(hop.server_name.as_deref(), Some("sni.example"));
        assert!(hop.insecure);
        assert_eq!(hop.plugins, vec!["obfs", "tls1.2"]);
        assert_eq!(hop.auth_prefix.as_deref(), Some("****"));
        assert_eq!(hop.local_bind.as_deref(), Some("127.0.0.1"));
    }

    #[test]
    fn test_numeric_password_credentials_not_trailing_bind() {
        // A numeric password looks like a port; the full socket suffix after
        // the last '@' is credentials, not a trailing IPv4 local bind.
        let spec = parse_proxy_chain("http://user:1234@127.0.0.1:8080").unwrap();
        let hop = &spec.hops[0];
        assert_eq!(hop.endpoint.host, "127.0.0.1");
        assert_eq!(hop.endpoint.port, 8080);
        let creds = hop.credentials.as_ref().expect("credentials");
        assert_eq!(creds.username, "user");
        assert_eq!(creds.password, "1234");
        assert_eq!(hop.local_bind, None);
    }

    #[test]
    fn test_bare_ipv4_suffix_remains_trailing_bind() {
        // A bare IP after '@' is still a valid trailing local-bind modifier.
        let spec = parse_proxy_chain("socks5://proxy:1080@127.0.0.1").unwrap();
        let hop = &spec.hops[0];
        assert_eq!(hop.endpoint.host, "proxy");
        assert_eq!(hop.endpoint.port, 1080);
        assert!(hop.credentials.is_none());
        assert_eq!(hop.local_bind.as_deref(), Some("127.0.0.1"));
    }

    #[test]
    fn test_ip_endpoint_with_socket_trailing_bind_stays_bind() {
        // An IP-literal endpoint plus an IP:port bind suffix is the canonical
        // endpoint + local-bind form, not userinfo credentials.
        let spec = parse_proxy_chain("http://127.0.0.1:1234@127.0.0.1:5678").unwrap();
        let hop = &spec.hops[0];
        assert_eq!(hop.endpoint.host, "127.0.0.1");
        assert_eq!(hop.endpoint.port, 1234);
        assert!(hop.credentials.is_none());
        assert_eq!(hop.local_bind.as_deref(), Some("127.0.0.1:5678"));
    }

    #[test]
    fn test_hostname_endpoint_with_socket_trailing_bind_is_bind() {
        let spec = parse_proxy_chain("http://proxy.example:8080@127.0.0.1:5678").unwrap();
        let hop = &spec.hops[0];
        assert_eq!(hop.endpoint.host, "proxy.example");
        assert_eq!(hop.endpoint.port, 8080);
        assert!(hop.credentials.is_none());
        assert_eq!(hop.local_bind.as_deref(), Some("127.0.0.1:5678"));
    }

    #[test]
    fn test_query_at_sign_is_not_userinfo() {
        let spec = parse_proxy_chain("http://proxy:8080?rule=user@example.com").unwrap();
        let hop = &spec.hops[0];
        assert_eq!(hop.endpoint.host, "proxy");
        assert_eq!(hop.endpoint.port, 8080);
        assert!(hop.credentials.is_none());
        assert_eq!(hop.rule.as_deref(), Some("user@example.com"));

        let spec = parse_proxy_chain("socks5://proxy:1080?rule=a@b:1234").unwrap();
        let hop = &spec.hops[0];
        assert_eq!(hop.endpoint.host, "proxy");
        assert_eq!(hop.endpoint.port, 1080);
        assert!(hop.credentials.is_none());
        assert_eq!(hop.rule.as_deref(), Some("a@b:1234"));

        let spec = parse_proxy_chain("http://proxy:8080/?rule=user@example.com").unwrap();
        assert_eq!(spec.hops[0].endpoint.host, "proxy");
        assert_eq!(spec.hops[0].endpoint.port, 8080);
        assert!(spec.hops[0].credentials.is_none());
    }

    #[test]
    fn test_ssh_private_key_path_credentials_and_redaction() {
        let spec = parse_proxy_chain("ssh://user::/tmp/id_ed25519@proxy.example:22").unwrap();
        let hop = &spec.hops[0];
        assert_eq!(hop.endpoint.host, "proxy.example");
        assert_eq!(hop.endpoint.port, 22);
        let creds = hop.credentials.as_ref().expect("ssh key path credentials");
        assert_eq!(creds.username, "user");
        assert_eq!(creds.password, ":/tmp/id_ed25519");

        let spec =
            parse_proxy_chain("ssh://user::/tmp/id_ed25519@proxy.example:22?rule=user@example.com")
                .unwrap();
        let hop = &spec.hops[0];
        assert_eq!(hop.endpoint.host, "proxy.example");
        assert_eq!(hop.rule.as_deref(), Some("user@example.com"));
        assert!(hop.credentials.is_some());

        let spec =
            parse_proxy_chain("ssh://user::/tmp/id_ed25519@proxy.example:22@127.0.0.1").unwrap();
        let hop = &spec.hops[0];
        assert_eq!(hop.endpoint.host, "proxy.example");
        assert_eq!(hop.endpoint.port, 22);
        assert_eq!(hop.local_bind.as_deref(), Some("127.0.0.1"));
    }

    #[test]
    fn test_trailing_bind_after_query_preserved() {
        let spec =
            parse_proxy_chain("http://user:pass@proxy:8080?rule=example/@127.0.0.1").unwrap();
        let hop = &spec.hops[0];
        assert_eq!(hop.endpoint.host, "proxy");
        assert_eq!(hop.endpoint.port, 8080);
        assert_eq!(
            hop.credentials.as_ref().map(|c| c.username.as_str()),
            Some("user")
        );
        assert_eq!(hop.local_bind.as_deref(), Some("127.0.0.1"));
    }

    #[test]
    fn test_roundtrip_simple() {
        let original = "http://proxy.example:8080";
        let spec = parse_proxy_chain(original).unwrap();
        let redacted = RedactedUri::new(&spec).to_string();
        assert_eq!(redacted, original);
    }

    #[test]
    fn test_roundtrip_multi_hop() {
        let original = "socks5://hop1:1080__http://hop2:8080";
        let spec = parse_proxy_chain(original).unwrap();
        let redacted = RedactedUri::new(&spec).to_string();
        assert_eq!(redacted, original);
    }

    #[test]
    fn test_roundtrip_multi_protocol() {
        let original = "http+socks5://proxy:8080";
        let spec = parse_proxy_chain(original).unwrap();
        let redacted = RedactedUri::new(&spec).to_string();
        assert_eq!(redacted, original);
    }

    #[test]
    fn test_roundtrip_ipv6() {
        let original = "http://[::1]:8080";
        let spec = parse_proxy_chain(original).unwrap();
        let redacted = RedactedUri::new(&spec).to_string();
        assert_eq!(redacted, original);
    }

    #[test]
    fn test_roundtrip_with_rule() {
        let original = "http://proxy:8080?rule=regex";
        let spec = parse_proxy_chain(original).unwrap();
        let redacted = RedactedUri::new(&spec).to_string();
        assert_eq!(redacted, original);
    }

    #[test]
    fn test_complex_multi_hop_with_creds() {
        let original = "socks5://hop1:1080__http://user:pass@hop2:8080";
        let spec = parse_proxy_chain(original).unwrap();
        assert_eq!(spec.hops.len(), 2);
        assert!(spec.hops[1].credentials.is_some());
    }

    #[test]
    fn test_unterminated_bracket() {
        let result = parse_proxy_chain("http://[::1:8080");
        assert!(result.is_err());
    }

    #[test]
    fn test_mismatched_brackets_are_rejected() {
        // A stray ']' must not silently shift the hop-splitting grammar.
        assert!(parse_proxy_chain("]__http://host:80").is_err());
        assert!(parse_proxy_chain("http://]host:80").is_err());
    }

    #[test]
    fn test_credential_debug_is_redacted() {
        let creds = CredentialSpec {
            username: "alice".to_string(),
            password: "s3cret".to_string(),
        };
        let rendered = format!("{creds:?}");
        assert!(rendered.contains("alice"));
        assert!(
            !rendered.contains("s3cret"),
            "debug leaked password: {rendered}"
        );
    }

    #[test]
    fn test_shadowsocks_scheme() {
        let result =
            parse_proxy_chain("shadowsocks://aes-256-gcm:secret@proxy.example:8388").unwrap();
        assert_eq!(result.hops.len(), 1);
        assert_eq!(result.hops[0].protocols, vec![ProtocolSpec::Shadowsocks]);
        assert_eq!(result.hops[0].endpoint.host, "proxy.example");
        assert_eq!(result.hops[0].endpoint.port, 8388);
        let creds = result.hops[0].credentials.as_ref().unwrap();
        assert_eq!(creds.username, "aes-256-gcm");
        assert_eq!(creds.password, "secret");
    }

    #[test]
    fn test_shadowsocks_ss_scheme() {
        let result = parse_proxy_chain("ss://aes-128-gcm:pass@host:1080").unwrap();
        assert_eq!(result.hops[0].protocols, vec![ProtocolSpec::Shadowsocks]);
    }

    #[test]
    fn test_shadowsocks_roundtrip() {
        let original = "shadowsocks://aes-256-gcm:secret@proxy.example:8388";
        let spec = parse_proxy_chain(original).unwrap();
        assert_eq!(spec.hops.len(), 1);
        assert_eq!(spec.hops[0].protocols, vec![ProtocolSpec::Shadowsocks]);
        let redacted = RedactedUri::new(&spec).to_string();
        assert!(redacted.starts_with("shadowsocks://"));
        assert!(redacted.contains("****:****@"));
        assert!(redacted.contains("proxy.example:8388"));
    }

    #[test]
    fn test_tls_suffix_parses_to_tls_flag() {
        let result = parse_proxy_chain("socks5+tls://proxy.example:1080").unwrap();
        assert_eq!(result.hops.len(), 1);
        assert_eq!(result.hops[0].protocols, vec![ProtocolSpec::Socks5]);
        assert!(result.hops[0].tls);
        assert_eq!(result.hops[0].endpoint.host, "proxy.example");
        assert_eq!(result.hops[0].endpoint.port, 1080);
    }

    #[test]
    fn test_tls_only_protocol_with_other() {
        let result = parse_proxy_chain("http+tls://proxy.example:443").unwrap();
        assert_eq!(result.hops.len(), 1);
        assert_eq!(result.hops[0].protocols, vec![ProtocolSpec::Http]);
        assert!(result.hops[0].tls);
    }

    #[test]
    fn test_tls_suffix_roundtrip() {
        let original = "socks5+tls://proxy.example:1080";
        let spec = parse_proxy_chain(original).unwrap();
        let redacted = RedactedUri::new(&spec).to_string();
        assert_eq!(redacted, original);
    }

    #[test]
    fn test_socks4a_scheme() {
        let result = parse_proxy_chain("socks4a://host:1080").unwrap();
        assert_eq!(result.hops[0].protocols, vec![ProtocolSpec::Socks4]);
    }

    #[test]
    fn test_password_containing_at_sign() {
        // Regression: a raw '@' inside the password must not be treated
        // as the userinfo/host separator. The userinfo separator is the
        // LAST unbracketed '@' after the scheme.
        let result = parse_proxy_chain("http://admin:s3cret_p@ssw0rd@proxy:8080").unwrap();
        let creds = result.hops[0].credentials.as_ref().unwrap();
        assert_eq!(creds.username, "admin");
        assert_eq!(creds.password, "s3cret_p@ssw0rd");
        assert_eq!(result.hops[0].endpoint.host, "proxy");
        assert_eq!(result.hops[0].endpoint.port, 8080);
    }

    #[test]
    fn test_password_containing_at_sign_redacted() {
        // Regression: the redacted display must not leak any part of a
        // password that contains '@'.
        let result = parse_proxy_chain("http://admin:s3cret_p@ssw0rd@proxy:8080").unwrap();
        let redacted = RedactedUri::new(&result).to_string();
        assert_eq!(redacted, "http://****:****@proxy:8080");
        assert!(!redacted.contains("s3cret_p"));
        assert!(!redacted.contains("ssw0rd"));
    }

    #[test]
    fn test_password_containing_at_sign_ipv6_endpoint() {
        // Regression: bracketed IPv6 must still allow '@' inside the
        // userinfo without being confused for an endpoint '@'.
        let result = parse_proxy_chain("http://user:p@ss@[::1]:8080").unwrap();
        let creds = result.hops[0].credentials.as_ref().unwrap();
        assert_eq!(creds.username, "user");
        assert_eq!(creds.password, "p@ss");
        assert_eq!(result.hops[0].endpoint.host, "::1");
        assert_eq!(result.hops[0].endpoint.port, 8080);
    }

    #[test]
    fn test_protocol_canonical_names_roundtrip() {
        for spec in ProtocolSpec::all_variants() {
            let name = spec.canonical_name();
            assert_eq!(
                ProtocolSpec::parse_name(name),
                Some(*spec),
                "canonical name '{name}' must parse back"
            );
            assert_eq!(
                spec.to_string(),
                name,
                "Display must equal canonical name for {spec:?}"
            );
            assert_eq!(
                (*spec).to_string().parse::<ProtocolSpec>(),
                Ok(*spec),
                "FromStr must roundtrip for {spec:?}"
            );
        }
    }

    #[test]
    fn test_protocol_aliases_are_explicit() {
        assert_eq!(
            ProtocolSpec::parse_name("socks4a"),
            Some(ProtocolSpec::Socks4)
        );
        assert_eq!(
            ProtocolSpec::parse_name("ss"),
            Some(ProtocolSpec::Shadowsocks)
        );
        assert_eq!(
            ProtocolSpec::parse_name("wss"),
            Some(ProtocolSpec::WebSocket)
        );
        assert_eq!(ProtocolSpec::parse_name("tunnel"), Some(ProtocolSpec::Raw));
        // `tls` is a modifier, not a protocol.
        assert_eq!(ProtocolSpec::parse_name("tls"), None);
        // Compatibility-only pseudo-protocols stay out of the native enum.
        for compat_only in [
            "https",
            "direct",
            "redir",
            "echo",
            "bind",
            "listen",
            "backward",
            "rebind",
            "secure",
            "in",
            "websocket",
        ] {
            assert_eq!(
                ProtocolSpec::parse_name(compat_only),
                None,
                "'{compat_only}' must remain compatibility-owned"
            );
        }
    }
}

#[cfg(test)]
mod proptest_tests {
    use super::*;
    use proptest::prelude::*;

    fn arb_protocol() -> impl Strategy<Value = ProtocolSpec> {
        prop_oneof![
            Just(ProtocolSpec::Http),
            Just(ProtocolSpec::Socks4),
            Just(ProtocolSpec::Socks5),
            Just(ProtocolSpec::Shadowsocks),
            Just(ProtocolSpec::Trojan),
            Just(ProtocolSpec::Http2),
            Just(ProtocolSpec::WebSocket),
            Just(ProtocolSpec::Raw),
        ]
    }

    fn arb_host() -> impl Strategy<Value = String> {
        prop_oneof![
            // Regular hostname
            "[a-z][a-z0-9]{0,15}".prop_map(|s| format!("host-{s}")),
            // Simple IP-like
            "[0-9]{1,3}\\.[0-9]{1,3}\\.[0-9]{1,3}\\.[0-9]{1,3}",
        ]
    }

    fn arb_port() -> impl Strategy<Value = u16> {
        (1u16..65535).boxed()
    }

    fn arb_hop() -> impl Strategy<Value = ProxyHopSpec> {
        (
            prop::collection::vec(arb_protocol(), 1..4),
            arb_host(),
            arb_port(),
            prop::option::of("[a-z]{1,10}".prop_map(|s| (s.clone(), s))),
            prop::option::of("[a-z]{1,10}"),
        )
            .prop_map(|(protocols, host, port, credentials, rule)| ProxyHopSpec {
                protocols,
                endpoint: EndpointSpec { host, port },
                credentials: credentials.map(|(u, p)| CredentialSpec {
                    username: u,
                    password: p,
                }),
                rule,
                local_bind: None,
                tls: false,
                server_name: None,
                insecure: false,
                plugins: Vec::new(),
                auth_prefix: None,
            })
    }

    fn arb_chain() -> impl Strategy<Value = ProxyChainSpec> {
        prop::collection::vec(arb_hop(), 1..3).prop_map(|hops| ProxyChainSpec { hops })
    }

    proptest! {
        #[test]
        fn test_parse_never_panics(input in ".*{0,100}") {
            let _ = parse_proxy_chain(&input);
        }

        #[test]
        fn test_valid_chain_roundtrips(spec in arb_chain()) {
            let display = RedactedUri::new(&spec).to_string();
            let parsed = parse_proxy_chain(&display);
            prop_assert!(parsed.is_ok(), "Failed to parse: {}", display);
        }

        #[test]
        fn test_hop_separator_split(port in 1u16..65535u16) {
            let input = format!("http://a:{port}__http://b:{port}");
            let result = parse_proxy_chain(&input);
            prop_assert!(result.is_ok(), "Failed to parse: {}", input);
        }

        #[test]
        fn test_protocol_separator(port in 1u16..65535u16) {
            let input = format!("http+socks5://a:{port}");
            let result = parse_proxy_chain(&input);
            prop_assert!(result.is_ok(), "Failed to parse: {}", input);
        }
    }
}
