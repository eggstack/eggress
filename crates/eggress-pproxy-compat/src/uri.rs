use crate::error::CompatError;
use eggress_uri::syntax as uri_syntax;

/// Parsed pproxy-style URI.
#[derive(Clone)]
pub struct PproxyUri {
    /// Protocol scheme (e.g. "socks5", "http", "socks4", "trojan", "bind", "listen", "backward").
    pub scheme: String,
    /// Optional username.
    pub username: Option<String>,
    /// Optional password.
    pub password: Option<String>,
    /// Host (empty string means bind to all interfaces).
    pub host: String,
    /// Port number.
    pub port: u16,
    /// Whether TLS is requested (+tls suffix).
    pub tls: bool,
    /// Whether SSL modifier was used (+ssl suffix, treated as unsupported variant of +tls).
    pub ssl: bool,
    /// Whether this is a reverse/inbound URI (+in suffix).
    pub inbound: bool,
    /// Count of `+in` tokens parsed from the scheme (backward connection count).
    pub backward_num: u32,
    /// Optional rule parameter from query string.
    pub rule: Option<String>,
    /// Optional rules_file parameter from query string (pproxy URI-attached rule file).
    pub rules_file: Option<String>,
    /// Canonical pproxy rule suffix when the query is not `rule=`/`rules_file=`.
    pub rule_suffix: Option<String>,
    /// Optional path (used for unix:// scheme).
    pub path: Option<String>,
    /// Protocol tokens in the original `scheme`, excluding transport modifiers.
    pub protocol_chain: Vec<String>,
    /// Non-protocol scheme modifiers, in source order (`tls`, `ssl`, `in`, ...).
    pub transport_modifiers: Vec<String>,
    /// pproxy's optional outbound source binding (`/@localbind`).
    pub local_bind: Option<String>,
    /// Fixed destination used by tunnel-style protocols.
    pub fixed_target: Option<String>,
    /// Comma-delimited plugin metadata, retained in source order.
    pub plugins: Vec<PproxyPluginSpec>,
    /// Fragment authentication, kept separately from URL userinfo.
    pub auth_fragment: Option<String>,
    /// The raw URI, retained for diagnostics.
    ///
    /// SECRET-BEARING: retains credentials exactly as supplied. Never log
    /// or display directly; use the redacted `Debug` impl or
    /// `redact_uri_for_error`.
    pub raw: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PproxyPluginSpec {
    pub name: String,
    pub options: Option<String>,
}

impl PproxyUri {
    /// Redacting `Debug`: never emits credentials, auth fragments, or raw URIs.
    fn fmt_redacted(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PproxyUri")
            .field("scheme", &self.scheme)
            .field("username", &self.username.as_ref().map(|_| "****"))
            .field("password", &self.password.as_ref().map(|_| "****"))
            .field("host", &self.host)
            .field("port", &self.port)
            .field("tls", &self.tls)
            .field("ssl", &self.ssl)
            .field("inbound", &self.inbound)
            .field("backward_num", &self.backward_num)
            .field("rule", &self.rule)
            .field("rules_file", &self.rules_file)
            .field("rule_suffix", &self.rule_suffix)
            .field("path", &self.path.as_ref().map(|_| "****"))
            .field("protocol_chain", &self.protocol_chain)
            .field("transport_modifiers", &self.transport_modifiers)
            .field("local_bind", &self.local_bind)
            .field("fixed_target", &self.fixed_target)
            .field("plugins", &self.plugins)
            .field(
                "auth_fragment",
                &self.auth_fragment.as_ref().map(|_| "****"),
            )
            .field("raw", &"****")
            .finish()
    }
    /// Returns true if this is a reverse proxy listener URI (bind/listen/backward/rebind scheme).
    pub fn is_reverse_listener(&self) -> bool {
        matches!(
            self.scheme.as_str(),
            "bind" | "listen" | "backward" | "rebind"
        )
    }

    /// Returns true if this is a backward/upstream URI with the `+in` modifier
    /// (e.g., `socks5+in://...`).
    pub fn is_backward(&self) -> bool {
        self.inbound
    }

    /// Returns the number of `+in` tokens parsed from the scheme (the backward
    /// connection count). A single `+in` yields 1; multiple `+in+in` yields 2, etc.
    /// Returns 0 if no `+in` modifier is present.
    pub fn backward_num(&self) -> u32 {
        self.backward_num
    }

    /// Redacted display — credentials shown as `****:****`, Unix paths shown as `unix://****`.
    pub fn redacted_display(&self) -> String {
        if self.scheme == "unix" {
            if let Some(ref p) = self.path {
                let redacted_path = redact_unix_path(p);
                return format!("unix://{redacted_path}");
            }
            return "unix://****".to_string();
        }

        let cred_str = if self.username.is_some() {
            "****:****@"
        } else {
            ""
        };
        let rule_str = match &self.rule {
            Some(r) => format!("?rule={r}"),
            None => String::new(),
        };
        let rules_file_str = match &self.rules_file {
            Some(rf) => format!("?rules_file={rf}"),
            None => String::new(),
        };
        let suffix = self
            .rule_suffix
            .as_deref()
            .map(|r| format!("?{r}"))
            .unwrap_or_default();
        let bind = self
            .local_bind
            .as_deref()
            .map(|b| format!("/@{b}"))
            .unwrap_or_default();
        let plugins = if self.plugins.is_empty() {
            String::new()
        } else {
            format!(
                ",{}",
                self.plugins
                    .iter()
                    .map(|p| p.name.as_str())
                    .collect::<Vec<_>>()
                    .join(",")
            )
        };
        let target = self
            .fixed_target
            .as_deref()
            .map(|t| format!("{{{t}}}"))
            .unwrap_or_else(|| self.endpoint_display());
        format!(
            "{}://{}{}{}{}{}{}{}",
            self.scheme_with_tls(),
            cred_str,
            target,
            rule_str,
            rules_file_str,
            suffix,
            bind,
            plugins,
        )
    }

    pub(crate) fn scheme_with_tls(&self) -> String {
        let mut parts = if self.protocol_chain.is_empty() {
            vec![self.scheme.clone()]
        } else {
            self.protocol_chain.clone()
        };
        // `wss` already carries the TLS scheme semantics. Keep its stable
        // redacted display as `wss://...` while retaining `self.tls` for
        // translation and listener transport setup.
        // `+ssl`/`+secure` imply `tls` internally but must round-trip as
        // `+ssl`: only render `+tls` when it was an explicit modifier
        // (or when `tls` stands alone without `ssl`).
        let explicit_tls = self.transport_modifiers.iter().any(|p| p == "tls");
        if self.tls
            && !parts.iter().any(|p| p == "tls")
            && !parts.iter().any(|p| p == "wss")
            && (explicit_tls || !self.ssl)
        {
            parts.push("tls".to_string());
        }
        if self.ssl && !parts.iter().any(|p| p == "ssl") {
            parts.push("ssl".to_string());
        }
        if self.inbound {
            for _ in 0..self.backward_num.max(1) {
                parts.push("in".to_string());
            }
        }
        parts.join("+")
    }

    pub(crate) fn endpoint_display(&self) -> String {
        format!("{}:{}", format_host_for_uri(&self.host), self.port)
    }

    pub(crate) fn bind_display(&self) -> String {
        if self.host.is_empty() {
            format!("0.0.0.0:{}", self.port)
        } else {
            self.endpoint_display()
        }
    }
}

/// Redact a Unix socket path for display, preserving only the filename.
fn redact_unix_path(path: &str) -> String {
    match path.rfind('/') {
        Some(pos) => {
            let dir = &path[..=pos];
            format!("{dir}****")
        }
        None => "****".to_string(),
    }
}

/// Placeholder for a redacted userinfo span.
///
/// Passwords are indistinguishable from usernames once redacted, but keeping
/// the `user:pass` shape signals that both parts were present.
fn userinfo_placeholder(userinfo: &str) -> &'static str {
    if userinfo.contains(':') {
        "****:****@"
    } else {
        "****@"
    }
}

/// Whether a raw `scheme` token list includes SSH. SSH userinfo may carry an
/// absolute private-key path (`user::/path/to/key@host`), so `/` does not
/// terminate the authority for SSH hops.
fn scheme_uses_ssh(scheme: &str) -> bool {
    scheme
        .split('+')
        .any(|part| part.eq_ignore_ascii_case("ssh"))
}

/// Replace userinfo (`user:pass@`) with a placeholder on every `scheme://` hop.
///
/// Hop-aware so chained input (`socks5://u:p@a__http://u:p@b`) redacts both
/// hops instead of collapsing the first one. The scan is bounded to each
/// hop's authority so an `@` in a query/path is never treated as userinfo.
/// Uses the canonical bracket-aware last-`@` separator so an `@` inside the
/// password stays inside the redacted span; an unmatched `[`/`{` falls back
/// to the last raw `@` so malformed input can never echo credentials.
fn redact_userinfo_in_hops(input: &str) -> String {
    let mut out = String::with_capacity(input.len().min(288));
    let mut rest = input;
    loop {
        let Some(scheme_end) = rest.find("://") else {
            out.push_str(rest);
            break;
        };
        let after = scheme_end + 3;
        let scheme = &rest[..scheme_end];
        out.push_str(&rest[..after]);
        let remainder = &rest[after..];
        // Authority ends at the first path/query/fragment delimiter. SSH
        // key-path credentials may contain `/`, so SSH bounds only at
        // query/fragment.
        let authority_end = if scheme_uses_ssh(scheme) {
            remainder.find(['?', '#']).unwrap_or(remainder.len())
        } else {
            remainder.find(['/', '?', '#']).unwrap_or(remainder.len())
        };
        // Bound at the `__` that introduces a following hop, not at an
        // arbitrary `__` inside credentials.
        let next_hop_sep = remainder
            .find("://")
            .and_then(|next_scheme| remainder[..next_scheme].rfind("__"));
        let hard_end = next_hop_sep.map_or(authority_end, |sep| sep.min(authority_end));
        let authority = &remainder[..hard_end];
        let Some(at) =
            uri_syntax::find_userinfo_separator(authority).or_else(|| authority.rfind('@'))
        else {
            // No credentials in this hop; re-emit the authority verbatim.
            out.push_str(authority);
            rest = &remainder[hard_end..];
            continue;
        };
        // A `__` after the userinfo separator starts the next chained hop
        // (or is part of a hostname). Splitting there is safe because the
        // host/tail is re-emitted verbatim, and it lets the next iteration
        // redact the following hop's userinfo.
        let host_end = authority[at + 1..]
            .find("__")
            .map(|idx| at + 1 + idx)
            .unwrap_or(authority.len());
        out.push_str(userinfo_placeholder(&authority[..at]));
        out.push_str(&authority[at + 1..host_end]);
        rest = &remainder[host_end..];
    }
    out
}

/// Redact credentials in a single URI token.
///
/// Userinfo becomes `****:****@` / `****@` on every hop and on schemeless
/// `user:pass@host` tokens; fragment auth (`#user:pass`) becomes `#****` and
/// everything after the first `#` is dropped so a fragment can never leak.
/// Everything else (scheme, host, port, query, `__` chain separators) is
/// preserved byte-for-byte.
pub(crate) fn redact_uri_token(token: &str) -> String {
    let mut out = if token.contains("://") {
        redact_userinfo_in_hops(token)
    } else {
        // Bound the scan to the authority (before '/', '?', '#') so an `@`
        // in a query/path is preserved; the raw last-`@` fallback still
        // masks malformed brackets/braces that hide the separator.
        let authority_end = token.find(['/', '?', '#']).unwrap_or(token.len());
        let authority = &token[..authority_end];
        match uri_syntax::find_userinfo_separator(authority).or_else(|| authority.rfind('@')) {
            Some(at) => format!(
                "{}{}{}",
                userinfo_placeholder(&authority[..at]),
                &authority[at + 1..],
                &token[authority_end..]
            ),
            None => token.to_string(),
        }
    };
    if let Some(hash) = out.find('#') {
        out.truncate(hash);
        out.push_str("#****");
    }
    out
}

/// Redact secret-bearing URI input before embedding it in error messages.
pub(crate) fn redact_uri_for_error(uri: &str) -> String {
    // Strip userinfo (`user:pass@`) and fragment auth; keep the remainder for
    // diagnostics. Bound length so huge inputs cannot blow up logs, cutting on
    // a UTF-8 character boundary so non-ASCII input cannot panic.
    let mut out = redact_uri_token(uri);
    if out.len() > 256 {
        let mut cut = 256;
        while cut > 0 && !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
        out.push_str("...");
    }
    out
}

fn split_attached_uri_option(arg: &str) -> Option<(&str, &str)> {
    if !arg.starts_with('-') || arg.starts_with("--") {
        return None;
    }
    for prefix in ["-ul", "-ur", "-l", "-r"] {
        if let Some(tail) = arg.strip_prefix(prefix) {
            if !tail.is_empty() && !tail.starts_with('=') {
                return Some((prefix, tail));
            }
        }
    }
    // Boolean short-option clusters (`-v`, `-d`) may end with an attached
    // value-taking `-l` or `-r`.
    for (offset, ch) in arg[1..].char_indices() {
        if ch == 'v' || ch == 'd' {
            continue;
        }
        if ch == 'l' || ch == 'r' {
            let prefix_end = 1 + offset + ch.len_utf8();
            if prefix_end < arg.len() {
                return Some((&arg[..prefix_end], &arg[prefix_end..]));
            }
        }
        break;
    }
    None
}

/// Redact credentials from a raw compatibility argv slice for annotation.
///
/// Flags and non-URI tokens are preserved verbatim. Tokens containing a
/// `scheme://` hop are redacted per [`redact_uri_token`], so a reproduction
/// line keeps its flags, `__` chain separators, and query strings while
/// never echoing a username, password, or fragment credential.
pub fn redact_argv_tokens(args: &[String]) -> Vec<String> {
    args.iter()
        .map(|arg| {
            if arg.contains("://") {
                return redact_uri_token(arg);
            }
            let flag_with_value = arg
                .split_once('=')
                .filter(|(prefix, _)| prefix.starts_with('-'));
            if let Some((prefix, value)) = flag_with_value {
                return if value.contains('@') {
                    format!("{prefix}={}", redact_uri_token(value))
                } else {
                    arg.clone()
                };
            }
            if let Some((prefix, tail)) = split_attached_uri_option(arg) {
                return if tail.contains('@') || tail.contains('#') {
                    format!("{prefix}{}", redact_uri_token(tail))
                } else {
                    arg.clone()
                };
            }
            if !arg.starts_with('-')
                && (uri_syntax::find_userinfo_separator(arg).is_some() || arg.rfind('@').is_some())
            {
                return redact_uri_token(arg);
            }
            arg.clone()
        })
        .collect()
}

/// Redact credentials from a raw compatibility argv slice for annotation.
///
/// Flags and non-URI tokens are preserved verbatim. Tokens containing a
/// `scheme://` hop are redacted per [`redact_uri_token`], so a reproduction
/// line keeps its flags, `__` chain separators, and query strings while
/// never echoing a username, password, or fragment credential.
pub fn redact_argv_for_annotation(args: &[String]) -> String {
    redact_argv_tokens(args).join(" ")
}

/// Shared host formatting (bracket IPv6 literals).
///
/// Delegates to [`eggress_uri::syntax::format_host`] so native and
/// compatibility displays cannot drift.
fn format_host_for_uri(host: &str) -> String {
    uri_syntax::format_host(host)
}

/// Parse a single pproxy-style URI into our typed representation.
///
/// Supports:
/// - `scheme://host:port`
/// - `scheme://user:pass@host:port`
/// - `scheme+tls://host:port`
/// - `scheme://host:port?rule=regex`
/// - `unix:///path/to/socket`
/// - `redir://:12345`
/// - `redir://127.0.0.1:12345`
pub fn parse_pproxy_uri(uri: &str) -> Result<PproxyUri, CompatError> {
    // Fail closed on multi-hop input: silently keeping only the first hop
    // drops hops 1..n. Callers that need every hop must use
    // `parse_pproxy_chain`. `__` that stays inside one hop's query/path
    // (no additional `://` segment) is data, not a separator.
    // The legacy `;` listener+remote suffix keeps its historical head-parse.
    if uri.contains("__") {
        let parts = split_chain_hops(uri)?;
        if parts.len() > 1 && parts[1..].iter().any(|s| s.contains("://")) {
            return Err(CompatError::InvalidUri {
                message: format!(
                    "single URI contains a '__' chain separator; use parse_pproxy_chain: {}",
                    redact_uri_for_error(uri)
                ),
            });
        }
    }
    let parse_uri = uri.split_once(';').map_or(uri, |(head, _)| head);
    let (without_fragment, auth_fragment) = split_top_level(parse_uri, '#');
    let (before_query, query) = split_top_level(without_fragment, '?');

    // Extract scheme
    let (scheme_part, after_scheme) = if let Some(colon_pos) = before_query.find("://") {
        let scheme = &before_query[..colon_pos];
        let rest = &before_query[colon_pos + 3..];
        (scheme.to_string(), rest)
    } else {
        return Err(CompatError::InvalidUri {
            message: format!("missing scheme in URI: {}", redact_uri_for_error(uri)),
        });
    };

    // Parse protocol tokens and transport modifiers. Keeping both lists avoids
    // treating a combined listener as one protocol during translation.
    let mut tls = false;
    let mut ssl = false;
    let mut inbound = false;
    let mut backward_num: u32 = 0;
    let mut protocol_chain = Vec::new();
    let mut transport_modifiers = Vec::new();
    let mut fixed_target = None;
    for token in split_scheme_tokens(&scheme_part)? {
        let (token, token_target) = parse_protocol_token(token)?;
        if let Some(target) = token_target {
            if !matches!(token, "tunnel" | "raw" | "ws" | "wss" | "h2") {
                return Err(CompatError::InvalidUri {
                    message: format!("fixed target is not supported on '{token}'"),
                });
            }
            if fixed_target.replace(target).is_some() {
                return Err(CompatError::InvalidUri {
                    message: "URI contains more than one fixed-target protocol token".to_string(),
                });
            }
        }
        match token {
            "tls" => {
                tls = true;
                transport_modifiers.push(token.to_string());
            }
            "ssl" | "secure" => {
                ssl = true;
                tls = true;
                transport_modifiers.push(token.to_string());
            }
            "in" => {
                inbound = true;
                backward_num += 1;
                transport_modifiers.push(token.to_string());
            }
            "" => {
                return Err(CompatError::InvalidUri {
                    message: "empty protocol or modifier in scheme".to_string(),
                })
            }
            token => protocol_chain.push(token.to_string()),
        }
    }
    if protocol_chain.is_empty() {
        return Err(CompatError::InvalidUri {
            message: "URI scheme has no protocol".to_string(),
        });
    }
    let scheme = protocol_chain.join("+");

    if protocol_chain.iter().any(|token| token == "wss") {
        tls = true;
    }

    // Validate known schemes: native-capable tokens delegate to the canonical
    // `ProtocolSpec::parse_name` path; only pproxy-specific pseudo-protocols
    // stay in the explicit compat table. pproxy-only reverse words are never
    // added to the native enum merely for exhaustiveness.
    for protocol in &protocol_chain {
        if eggress_uri::ProtocolSpec::parse_name(protocol).is_some() {
            continue;
        }
        match protocol.as_str() {
            "https" | "direct" | "redir" | "echo" | "bind" | "listen" | "backward" | "rebind" => {}
            other => {
                return Err(CompatError::UnsupportedProtocol(other.to_string()));
            }
        }
    }

    // Handle unix:// scheme — path-based, not host:port
    if scheme == "unix" {
        let path = if after_scheme.starts_with('/') {
            after_scheme.to_string()
        } else if after_scheme.is_empty() {
            return Err(CompatError::InvalidUri {
                message: "unix:// URI requires a path (e.g. unix:///tmp/socket)".to_string(),
            });
        } else {
            // Treat bare content as a relative path
            format!("/{after_scheme}")
        };
        let (rule, rules_file, rule_suffix) = query
            .map(extract_query_params)
            .unwrap_or((None, None, None));
        return Ok(PproxyUri {
            scheme,
            username: None,
            password: None,
            host: String::new(),
            port: 0,
            tls,
            ssl,
            inbound,
            backward_num,
            rule,
            rules_file,
            rule_suffix,
            path: Some(path),
            protocol_chain,
            transport_modifiers,
            local_bind: None,
            fixed_target: None,
            plugins: Vec::new(),
            auth_fragment: auth_fragment.map(str::to_string),
            raw: uri.to_string(),
        });
    }

    // A pproxy SSH private-key credential uses `user::/path/to/key@host`.
    // The slash belongs to the credential, not to pproxy's optional path
    // metadata, so defer endpoint/path splitting until after userinfo has
    // been separated. Native compilation percent-encodes this path before
    // handing it to the strict URI parser.
    let ssh_private_key = scheme == "ssh"
        && find_last_at_outside_brackets(after_scheme)
            .is_some_and(|at_pos| after_scheme[..at_pos].contains("::"));
    let (endpoint_part, path_part) = if ssh_private_key {
        (after_scheme, None)
    } else {
        split_top_level(after_scheme, '/')
    };
    let (credentials, endpoint_str) =
        if let Some(at_pos) = find_last_at_outside_brackets(endpoint_part) {
            let (user, pass) = parse_userinfo(&endpoint_part[..at_pos])?;
            (Some((user, pass)), &endpoint_part[at_pos + 1..])
        } else {
            (None, endpoint_part)
        };
    let endpoint_fixed_target = if endpoint_str.starts_with('{') {
        if !endpoint_str.ends_with('}') || endpoint_str.len() <= 2 {
            return Err(CompatError::InvalidUri {
                message: "fixed target braces are malformed or empty".to_string(),
            });
        }
        Some(endpoint_str[1..endpoint_str.len() - 1].to_string())
    } else if endpoint_str.contains('{') || endpoint_str.contains('}') {
        return Err(CompatError::InvalidUri {
            message: "fixed target braces are malformed".to_string(),
        });
    } else {
        None
    };
    if let Some(ref target) = endpoint_fixed_target {
        if fixed_target.is_some() {
            return Err(CompatError::InvalidUri {
                message: "fixed target is specified both in the protocol and endpoint".to_string(),
            });
        }
        fixed_target = Some(target.clone());
    }
    if let Some(target) = fixed_target.as_deref() {
        let (target_host, _, target_port_specified) = parse_endpoint(target)?;
        if target_host.is_empty() || !target_port_specified {
            return Err(CompatError::InvalidUri {
                message: "fixed target must contain a non-empty host and port".to_string(),
            });
        }
    }
    // A canonical token target and the URI endpoint have independent roles:
    // `tunnel{target}://listener` and `ws{target}://listener` bind the
    // listener endpoint while fixing the relay destination. The legacy
    // `raw://{target}` form uses the endpoint extension itself as the target.
    let endpoint_for_parse = endpoint_fixed_target.as_deref().unwrap_or(endpoint_str);
    let (host, mut port, port_specified) = parse_endpoint(endpoint_for_parse)?;
    if !port_specified && !host.is_empty() {
        if let Some(default) = default_port_for_scheme(&scheme) {
            port = default;
        }
    }

    let (local_bind, plugins) = parse_path_metadata(path_part);
    for plugin in &plugins {
        if !matches!(
            plugin.name.as_str(),
            "plain"
                | "origin"
                | "http_simple"
                | "tls1.2_ticket_auth"
                | "verify_simple"
                | "verify_deflate"
        ) {
            return Err(CompatError::InvalidUri {
                message: format!(
                    "unknown pproxy plugin '{}'; existing plugins: plain, origin, http_simple, tls1.2_ticket_auth, verify_simple, verify_deflate",
                    plugin.name
                ),
            });
        }
    }
    let (rule, rules_file, rule_suffix) = query
        .map(extract_query_params)
        .unwrap_or((None, None, None));
    let (fragment_user, fragment_password) = auth_fragment
        .filter(|a| !a.is_empty())
        .map(parse_userinfo)
        .transpose()?
        .map_or((None, None), |(u, p)| (Some(u), Some(p)));
    let credentials = credentials.or_else(|| fragment_user.zip(fragment_password));

    Ok(PproxyUri {
        scheme,
        username: credentials.as_ref().map(|c| c.0.clone()),
        password: credentials.as_ref().map(|c| c.1.clone()),
        host,
        port,
        tls,
        ssl,
        inbound,
        backward_num,
        rule,
        rules_file,
        path: None,
        rule_suffix,
        protocol_chain,
        transport_modifiers,
        local_bind,
        fixed_target,
        plugins,
        auth_fragment: auth_fragment.map(str::to_string),
        raw: uri.to_string(),
    })
}

/// Split at the first top-level `delimiter` (outside `[]`/`{}`).
///
/// Shared lexical primitive from `eggress-uri`; compat fixed-target braces
/// are tracked so `{host:port}` never splits early.
fn split_top_level(input: &str, delimiter: char) -> (&str, Option<&str>) {
    uri_syntax::split_once_outside_brackets(input, delimiter)
}

/// Split a protocol expression without treating a brace-delimited tunnel
/// target as a protocol separator.
fn split_scheme_tokens(scheme: &str) -> Result<Vec<&str>, CompatError> {
    let mut tokens = Vec::new();
    let mut start = 0;
    let mut brace_depth = 0u32;
    for (idx, ch) in scheme.char_indices() {
        match ch {
            '{' => {
                if brace_depth != 0 {
                    return Err(CompatError::InvalidUri {
                        message: "nested fixed-target braces are not valid".to_string(),
                    });
                }
                brace_depth = 1;
            }
            '}' => {
                if brace_depth == 0 {
                    return Err(CompatError::InvalidUri {
                        message: "unmatched fixed-target brace".to_string(),
                    });
                }
                brace_depth = 0;
            }
            '+' if brace_depth == 0 => {
                tokens.push(&scheme[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    if brace_depth != 0 {
        return Err(CompatError::InvalidUri {
            message: "unterminated fixed-target brace".to_string(),
        });
    }
    tokens.push(&scheme[start..]);
    Ok(tokens)
}

fn parse_protocol_token(token: &str) -> Result<(&str, Option<String>), CompatError> {
    let Some(open) = token.find('{') else {
        if token.contains('}') {
            return Err(CompatError::InvalidUri {
                message: "unmatched fixed-target brace".to_string(),
            });
        }
        return Ok((token, None));
    };
    if open == 0 || !token.ends_with('}') {
        return Err(CompatError::InvalidUri {
            message: "malformed fixed-target protocol token".to_string(),
        });
    }
    let target = &token[open + 1..token.len() - 1];
    if target.is_empty() || target.contains('{') || target.contains('}') {
        return Err(CompatError::InvalidUri {
            message: "fixed-target protocol token has an empty or malformed target".to_string(),
        });
    }
    Ok((&token[..open], Some(target.to_string())))
}

fn parse_path_metadata(path: Option<&str>) -> (Option<String>, Vec<PproxyPluginSpec>) {
    let Some(path) = path else {
        return (None, Vec::new());
    };
    let (bind, plugin_text) = if let Some(rest) = path.strip_prefix("@") {
        (Some(rest), None)
    } else if let Some(pos) = path.find("/@") {
        (Some(&path[pos + 2..]), None)
    } else {
        (None, Some(path.trim_start_matches('/')))
    };
    let (bind, plugin_text) = if let Some(bind) = bind {
        let (b, p) = bind
            .split_once(',')
            .map_or((bind, None), |(b, p)| (b, Some(p)));
        (Some(b.to_string()), p)
    } else {
        (bind.map(str::to_string), plugin_text)
    };
    let plugins = plugin_text
        .unwrap_or_default()
        .split(',')
        .filter(|s| !s.is_empty())
        .map(|spec| {
            let (name, options) = spec
                .split_once('=')
                .map_or((spec, None), |(n, o)| (n, Some(o.to_string())));
            PproxyPluginSpec {
                name: name.to_string(),
                options,
            }
        })
        .collect();
    (bind, plugins)
}

/// Shared userinfo-separator primitive (last `@` outside `[]`).
///
/// Delegates to `eggress-uri` so both grammars agree on passwords containing
/// `@` and bracketed IPv6 endpoints.
fn find_last_at_outside_brackets(s: &str) -> Option<usize> {
    uri_syntax::find_userinfo_separator(s)
}

fn parse_userinfo(userinfo: &str) -> Result<(String, String), CompatError> {
    // Shared split on first `:`; compat keeps values verbatim (no
    // percent-decoding — that stays a native-only semantic). No colon means
    // password-only (e.g. Trojan: trojan://password@host:port).
    let (user, pass, _) = uri_syntax::split_userinfo(userinfo);
    Ok((user, pass))
}

fn parse_endpoint(endpoint: &str) -> Result<(String, u16, bool), CompatError> {
    // Shared lexical host/port split; compat policy (empty host allowed,
    // missing port allowed with `port_specified=false`, port 0 preserved)
    // is applied by the caller.
    uri_syntax::parse_host_port(endpoint)
        .map(|hp| (hp.host, hp.port.unwrap_or(0), hp.port_specified))
        .map_err(|e| CompatError::InvalidUri { message: e.message })
}

fn default_port_for_scheme(scheme: &str) -> Option<u16> {
    match scheme {
        // pproxy's proxy_by_uri() uses 8080 for every non-SSH endpoint when
        // the port is omitted. Keep conventional native defaults out of this
        // compatibility parser.
        "ssh" => Some(22),
        "unix" | "direct" => None,
        _ => Some(8080),
    }
}

fn extract_query_params(query: &str) -> (Option<String>, Option<String>, Option<String>) {
    let mut rule = None;
    let mut rules_file = None;
    for param in query.split('&') {
        if let Some(eq_pos) = param.find('=') {
            let key = &param[..eq_pos];
            let value = &param[eq_pos + 1..];
            if !value.is_empty() {
                match key {
                    "rule" => rule = Some(value.to_string()),
                    "rules_file" => rules_file = Some(value.to_string()),
                    _ => {}
                }
            }
        }
    }
    let suffix = if rule.is_none() && rules_file.is_none() && !query.is_empty() {
        Some(query.to_string())
    } else {
        None
    };
    (rule, rules_file, suffix)
}

/// A parsed pproxy chain (one or more hops separated by `__`).
#[derive(Clone)]
pub struct PproxyChain {
    /// The raw input string.
    pub raw: String,
    /// Parsed hops in order (left = first hop, right = the last hop).
    pub hops: Vec<PproxyUri>,
}

impl std::fmt::Debug for PproxyUri {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.fmt_redacted(f)
    }
}

impl std::fmt::Debug for PproxyChain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PproxyChain")
            .field("raw", &"****")
            .field("hops", &self.hops)
            .finish()
    }
}

impl PproxyChain {
    /// Redacted display showing all hops separated by `__`.
    pub fn redacted_display(&self) -> String {
        self.hops
            .iter()
            .map(PproxyUri::redacted_display)
            .collect::<Vec<_>>()
            .join("__")
    }
}

/// Parse a pproxy chain URI (one or more hops separated by `__`).
///
/// Single-hop URIs without `__` are valid chains with one hop.
/// Returns an error for:
/// - Leading, trailing, or doubled `__` separators
/// - Empty hop segments
/// - Semicolon or comma separators (not supported in pproxy)
pub fn parse_pproxy_chain(uri: &str) -> Result<PproxyChain, CompatError> {
    // Semicolons are never pproxy chain separators. Commas belong to plugin
    // metadata and must remain inside their hop.
    if uri.contains(';') {
        return Err(CompatError::InvalidUri {
            message: format!(
                "semicolon and comma are not chain separators in pproxy; use '__' (double underscore) to separate hops: {}",
                redact_uri_for_error(uri)
            ),
        });
    }

    // Check for leading/trailing __
    if uri.starts_with("__") || uri.ends_with("__") {
        return Err(CompatError::InvalidUri {
            message: format!(
                "chain URI has leading or trailing '__' separator: {}",
                redact_uri_for_error(uri)
            ),
        });
    }

    // NOTE: no raw `contains("____")` pre-check here: `____` inside a
    // `?rule=`/`?suffix` query value is data (rejoined below), not a
    // separator. Top-level doubled separators surface as empty hop
    // segments after the query-aware rejoin.

    let mut hops = Vec::new();
    // `__` inside `?rule=`/`?suffix` query values is data, not a hop
    // separator. Rejoin split segments that do not start a new hop (no
    // `://`), so `http://h:80?rule=a__b` stays one hop.
    let mut segments: Vec<String> = Vec::new();
    for segment in split_chain_hops(uri)? {
        if segment.contains("://") || segments.is_empty() {
            // An empty first segment cannot occur: leading `__` is rejected
            // above, so `segments` is non-empty for every continuation.
            if segment.is_empty() {
                return Err(CompatError::InvalidUri {
                    message: format!(
                        "chain URI has doubled '____' separator: {}",
                        redact_uri_for_error(uri)
                    ),
                });
            }
            segments.push(segment.to_string());
        } else {
            // Query/fragment data (`?rule=a__b`, including `____` and empty
            // continuations from `____` inside a query) rejoins verbatim.
            let last = segments.len() - 1;
            segments[last].push_str("__");
            segments[last].push_str(segment);
        }
    }
    for segment in &segments {
        // Doubled `____` at hop level (outside `?query`/`#fragment`, which
        // are data) is a separator typo; `____` inside query values was
        // already rejoined above and is not rejected here. A top-level
        // `____` splits into an empty continuation that rejoins as a
        // trailing/leading `__` on the head, so all three shapes are checked.
        let head = segment.split(['?', '#']).next().unwrap_or(segment);
        if head.contains("____") || head.ends_with("__") || head.starts_with("__") {
            return Err(CompatError::InvalidUri {
                message: format!(
                    "chain URI has doubled '____' separator: {}",
                    redact_uri_for_error(uri)
                ),
            });
        }
        let hop = parse_pproxy_uri(segment)?;
        hops.push(hop);
    }

    Ok(PproxyChain {
        raw: uri.to_string(),
        hops,
    })
}

/// Shared chain splitting (bracket/brace-aware) with compat diagnostics.
///
/// The lexical split lives in `eggress-uri`; empty/duplicate-separator policy
/// stays compat-owned in [`parse_pproxy_chain`].
fn split_chain_hops(uri: &str) -> Result<Vec<&str>, CompatError> {
    let redacted = redact_uri_for_error(uri);
    uri_syntax::split_chain_hops(uri).map_err(|e| {
        let detail = if e.message.contains(']') {
            format!("chain URI has unmatched ']': {redacted}")
        } else if e.message.contains('}') {
            format!("chain URI has unmatched '}}': {redacted}")
        } else if e.message.contains('[') {
            format!("chain URI has unmatched '[': {redacted}")
        } else if e.message.contains('{') {
            format!("chain URI has unmatched '{{': {redacted}")
        } else {
            format!("chain URI split failed for '{redacted}': {}", e.message)
        };
        CompatError::InvalidUri { message: detail }
    })
}

/// Check if any hop in a chain uses an unsupported protocol for chaining.
///
/// Returns a list of (hop_index, protocol_name) for unsupported hops.
pub fn validate_chain_hops(chain: &PproxyChain) -> Vec<(usize, String)> {
    let mut unsupported = Vec::new();
    for (idx, hop) in chain.hops.iter().enumerate() {
        match hop.scheme.as_str() {
            "ssh" if cfg!(feature = "ssh") => {}
            "quic" | "h3" if cfg!(feature = "quic") => {}
            "ssh" | "redir" | "direct" | "quic" | "h3" => {
                unsupported.push((idx, hop.scheme.clone()));
            }
            // http, https, socks4, socks4a, socks5, trojan, ss, ssr,
            // shadowsocks, h2, ws, wss are native-capable: executor-gated
            // (outbound `extended`/`quic`) and diagnosed at translation.
            _ => {}
        }
    }
    unsupported
}

/// Check if a Shadowsocks method name is a known legacy stream cipher.
///
/// Legacy stream ciphers lack authentication and are not supported by eggress.
/// This function is used for diagnostic purposes in the pproxy compat layer.
pub fn is_legacy_ss_method(method: &str) -> bool {
    let method = method.to_ascii_lowercase();
    let method = method.strip_suffix('!').unwrap_or(&method);
    let method = method.strip_suffix("-py").unwrap_or(method);
    matches!(
        method,
        "table"
            | "aes-128-cfb1"
            | "aes-192-cfb1"
            | "aes-256-cfb1"
            | "aes-128-cfb8"
            | "aes-192-cfb8"
            | "aes-256-cfb8"
            | "aes-128-ctr"
            | "aes-192-ctr"
            | "aes-256-ctr"
            | "aes-128-cfb"
            | "aes-192-cfb"
            | "aes-256-cfb"
            | "aes-128-ofb"
            | "aes-192-ofb"
            | "aes-256-ofb"
            | "rc4"
            | "rc4-md5"
            | "bf-cfb"
            | "cast5-cfb"
            | "des-cfb"
            | "camellia-128-cfb"
            | "camellia-192-cfb"
            | "camellia-256-cfb"
            | "idea-cfb"
            | "rc2-cfb"
            | "seed-cfb"
            | "chacha20-ietf"
            | "chacha20"
            | "xchacha20"
            | "xchacha20-ietf"
            | "salsa20"
            | "xsalsa20"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_simple_socks5() {
        let uri = parse_pproxy_uri("socks5://127.0.0.1:1080").unwrap();
        assert_eq!(uri.scheme, "socks5");
        assert_eq!(uri.host, "127.0.0.1");
        assert_eq!(uri.port, 1080);
        assert!(uri.username.is_none());
        assert!(!uri.tls);
    }

    #[test]
    fn test_http_with_auth() {
        let uri = parse_pproxy_uri("http://user:pass@proxy:8080").unwrap();
        assert_eq!(uri.scheme, "http");
        assert_eq!(uri.username.as_deref(), Some("user"));
        assert_eq!(uri.password.as_deref(), Some("pass"));
        assert_eq!(uri.host, "proxy");
        assert_eq!(uri.port, 8080);
    }

    #[test]
    fn test_ssh_private_key_path_stays_in_credentials() {
        let uri = parse_pproxy_uri("ssh://user::/tmp/id_ed25519@proxy.example:22").unwrap();
        assert_eq!(uri.username.as_deref(), Some("user"));
        assert_eq!(uri.password.as_deref(), Some(":/tmp/id_ed25519"));
        assert_eq!(uri.host, "proxy.example");
        assert_eq!(uri.port, 22);
    }

    #[test]
    fn test_socks4() {
        let uri = parse_pproxy_uri("socks4://0.0.0.0:1080").unwrap();
        assert_eq!(uri.scheme, "socks4");
        assert_eq!(uri.host, "0.0.0.0");
        assert_eq!(uri.port, 1080);
    }

    #[test]
    fn test_tls_suffix() {
        let uri = parse_pproxy_uri("socks5+tls://proxy:1080").unwrap();
        assert!(uri.tls);
        assert_eq!(uri.scheme, "socks5");
    }

    #[test]
    fn test_with_rule() {
        let uri = parse_pproxy_uri("socks5://127.0.0.1:1080?rule=.*\\.com").unwrap();
        assert_eq!(uri.rule.as_deref(), Some(".*\\.com"));
    }

    #[test]
    fn test_trojan() {
        let uri = parse_pproxy_uri("trojan://password@server:443").unwrap();
        assert_eq!(uri.scheme, "trojan");
        assert_eq!(uri.password.as_deref(), Some("password"));
    }

    #[test]
    fn test_empty_host() {
        let uri = parse_pproxy_uri("socks5://:1080").unwrap();
        assert_eq!(uri.host, "");
        assert_eq!(uri.port, 1080);
    }

    #[test]
    fn test_ipv6() {
        let uri = parse_pproxy_uri("socks5://[::1]:1080").unwrap();
        assert_eq!(uri.host, "::1");
        assert_eq!(uri.port, 1080);
    }

    #[test]
    fn test_unsupported_scheme() {
        let err = parse_pproxy_uri("ftp://host:22").unwrap_err();
        match err {
            CompatError::UnsupportedProtocol(p) => assert_eq!(p, "ftp"),
            _ => panic!("expected UnsupportedProtocol"),
        }
    }

    #[test]
    fn test_missing_scheme() {
        let err = parse_pproxy_uri("host:8080").unwrap_err();
        match err {
            CompatError::InvalidUri { .. } => {}
            _ => panic!("expected InvalidUri"),
        }
    }

    #[test]
    fn test_redacted_display() {
        let uri = parse_pproxy_uri("http://user:pass@proxy:8080").unwrap();
        let display = uri.redacted_display();
        assert!(display.contains("****:****@"));
        assert!(!display.contains("pass"));
    }

    #[test]
    fn test_redacted_display_no_creds() {
        let uri = parse_pproxy_uri("socks5://127.0.0.1:1080").unwrap();
        let display = uri.redacted_display();
        assert_eq!(display, "socks5://127.0.0.1:1080");
    }

    #[test]
    fn test_redacted_display_tls_suffix_in_scheme() {
        let uri = parse_pproxy_uri("socks5+tls://proxy:1080").unwrap();
        assert_eq!(uri.redacted_display(), "socks5+tls://proxy:1080");
    }

    #[test]
    fn test_redacted_display_explicit_zero_port() {
        let uri = parse_pproxy_uri("socks5://host:0").unwrap();
        assert_eq!(uri.redacted_display(), "socks5://host:0");
    }

    #[test]
    fn test_endpoint_display_brackets_ipv6() {
        let uri = parse_pproxy_uri("socks5://[::1]:1080").unwrap();
        assert_eq!(uri.endpoint_display(), "[::1]:1080");
    }

    #[test]
    fn test_unix_socket_path() {
        let uri = parse_pproxy_uri("unix:///tmp/eggress.sock").unwrap();
        assert_eq!(uri.scheme, "unix");
        assert_eq!(uri.path.as_deref(), Some("/tmp/eggress.sock"));
        assert!(uri.host.is_empty());
        assert_eq!(uri.port, 0);
    }

    #[test]
    fn test_unix_socket_relative_path() {
        let uri = parse_pproxy_uri("unix://var/run/proxy.sock").unwrap();
        assert_eq!(uri.scheme, "unix");
        assert_eq!(uri.path.as_deref(), Some("/var/run/proxy.sock"));
    }

    #[test]
    fn test_unix_socket_empty_path_errors() {
        let err = parse_pproxy_uri("unix://").unwrap_err();
        match err {
            CompatError::InvalidUri { message } => {
                assert!(message.contains("requires a path"));
            }
            _ => panic!("expected InvalidUri for empty unix path"),
        }
    }

    #[test]
    fn test_unix_redacted_display() {
        let uri = parse_pproxy_uri("unix:///tmp/secret.sock").unwrap();
        let display = uri.redacted_display();
        assert_eq!(display, "unix:///tmp/****");
        assert!(!display.contains("secret"));
    }

    #[test]
    fn test_unix_redacted_display_nested() {
        let uri = parse_pproxy_uri("unix:///var/run/myapp/secret.sock").unwrap();
        let display = uri.redacted_display();
        assert_eq!(display, "unix:///var/run/myapp/****");
    }

    #[test]
    fn test_redir_colon_port() {
        let uri = parse_pproxy_uri("redir://:12345").unwrap();
        assert_eq!(uri.scheme, "redir");
        assert_eq!(uri.host, "");
        assert_eq!(uri.port, 12345);
        assert!(uri.path.is_none());
    }

    #[test]
    fn test_redir_host_port() {
        let uri = parse_pproxy_uri("redir://127.0.0.1:12345").unwrap();
        assert_eq!(uri.scheme, "redir");
        assert_eq!(uri.host, "127.0.0.1");
        assert_eq!(uri.port, 12345);
    }

    #[test]
    fn test_redir_bind_display() {
        let uri = parse_pproxy_uri("redir://:12345").unwrap();
        assert_eq!(uri.bind_display(), "0.0.0.0:12345");
    }

    #[test]
    fn test_redir_specific_bind_display() {
        let uri = parse_pproxy_uri("redir://127.0.0.1:12345").unwrap();
        assert_eq!(uri.bind_display(), "127.0.0.1:12345");
    }

    #[test]
    fn test_redir_redacted_display() {
        let uri = parse_pproxy_uri("redir://:12345").unwrap();
        assert_eq!(uri.redacted_display(), "redir://:12345");
    }

    #[test]
    fn test_bind_uri() {
        let uri = parse_pproxy_uri("bind://0.0.0.0:8080").unwrap();
        assert_eq!(uri.scheme, "bind");
        assert_eq!(uri.host, "0.0.0.0");
        assert_eq!(uri.port, 8080);
        assert!(uri.is_reverse_listener());
        assert!(!uri.inbound);
    }

    #[test]
    fn test_listen_uri() {
        let uri = parse_pproxy_uri("listen://127.0.0.1:9090").unwrap();
        assert_eq!(uri.scheme, "listen");
        assert!(uri.is_reverse_listener());
    }

    #[test]
    fn test_backward_uri() {
        let uri = parse_pproxy_uri("backward://0.0.0.0:8080").unwrap();
        assert_eq!(uri.scheme, "backward");
        assert!(uri.is_reverse_listener());
    }

    #[test]
    fn test_rebind_uri() {
        let uri = parse_pproxy_uri("rebind://0.0.0.0:8080").unwrap();
        assert_eq!(uri.scheme, "rebind");
        assert!(uri.is_reverse_listener());
    }

    #[test]
    fn test_bind_with_auth() {
        let uri = parse_pproxy_uri("bind://user:pass@0.0.0.0:8080").unwrap();
        assert_eq!(uri.scheme, "bind");
        assert_eq!(uri.username.as_deref(), Some("user"));
        assert_eq!(uri.password.as_deref(), Some("pass"));
        assert!(uri.is_reverse_listener());
    }

    #[test]
    fn test_bind_with_tls() {
        let uri = parse_pproxy_uri("bind+tls://0.0.0.0:8443").unwrap();
        assert_eq!(uri.scheme, "bind");
        assert!(uri.tls);
        assert!(uri.is_reverse_listener());
    }

    #[test]
    fn test_bind_with_inbound_modifier() {
        let uri = parse_pproxy_uri("socks5+in://0.0.0.0:1080").unwrap();
        assert_eq!(uri.scheme, "socks5");
        assert!(uri.inbound);
    }

    #[test]
    fn test_bind_redacted_display() {
        let uri = parse_pproxy_uri("bind://user:pass@0.0.0.0:8080").unwrap();
        let display = uri.redacted_display();
        assert!(display.contains("****:****@"));
        assert!(!display.contains("pass"));
    }

    #[test]
    fn test_bind_tls_in_redacted_display() {
        let uri = parse_pproxy_uri("bind+tls://0.0.0.0:8443").unwrap();
        assert_eq!(uri.redacted_display(), "bind+tls://0.0.0.0:8443");
    }

    #[test]
    fn test_not_reverse_schemes() {
        let uri = parse_pproxy_uri("socks5://127.0.0.1:1080").unwrap();
        assert!(!uri.is_reverse_listener());

        let uri = parse_pproxy_uri("http://proxy:8080").unwrap();
        assert!(!uri.is_reverse_listener());
    }

    #[test]
    fn test_inbound_modifier() {
        let uri = parse_pproxy_uri("socks5+in://acceptor:1080").unwrap();
        assert!(uri.is_backward());
        assert!(!uri.is_reverse_listener());
        assert_eq!(uri.backward_num(), 1);
    }

    #[test]
    fn test_multiple_inbound_tokens() {
        let uri = parse_pproxy_uri("socks5+in+in://acceptor:1080").unwrap();
        assert!(uri.is_backward());
        assert_eq!(uri.backward_num(), 2);
    }

    #[test]
    fn test_backward_num_zero_without_in() {
        let uri = parse_pproxy_uri("socks5://proxy:1080").unwrap();
        assert!(!uri.is_backward());
        assert_eq!(uri.backward_num(), 0);
    }

    #[test]
    fn test_parse_two_hop_chain() {
        let chain = parse_pproxy_chain("http://hop1:8080__socks5://hop2:1080").unwrap();
        assert_eq!(chain.hops.len(), 2);
        assert_eq!(chain.hops[0].scheme, "http");
        assert_eq!(chain.hops[0].host, "hop1");
        assert_eq!(chain.hops[0].port, 8080);
        assert_eq!(chain.hops[1].scheme, "socks5");
        assert_eq!(chain.hops[1].host, "hop2");
        assert_eq!(chain.hops[1].port, 1080);
    }

    #[test]
    fn test_parse_three_hop_chain() {
        let chain = parse_pproxy_chain("http://h1:80__socks5://h2:1080__socks4://h3:1080").unwrap();
        assert_eq!(chain.hops.len(), 3);
    }

    #[test]
    fn test_parse_single_hop_chain() {
        let chain = parse_pproxy_chain("socks5://proxy:1080").unwrap();
        assert_eq!(chain.hops.len(), 1);
        assert_eq!(chain.hops[0].scheme, "socks5");
    }

    #[test]
    fn test_parse_chain_with_creds() {
        let chain = parse_pproxy_chain("http://user:pass@h1:80__socks5://h2:1080").unwrap();
        assert_eq!(chain.hops.len(), 2);
        assert_eq!(chain.hops[0].username.as_deref(), Some("user"));
        assert_eq!(chain.hops[0].password.as_deref(), Some("pass"));
    }

    #[test]
    fn test_parse_chain_with_tls_modifier() {
        let chain = parse_pproxy_chain("socks5+tls://h1:1080__http://h2:80").unwrap();
        assert!(chain.hops[0].tls);
        assert!(!chain.hops[1].tls);
    }

    #[test]
    fn test_parse_chain_semicolon_rejected() {
        let err = parse_pproxy_chain("http://h1:80;socks5://h2:1080").unwrap_err();
        match err {
            CompatError::InvalidUri { message } => {
                assert!(message.contains("semicolon"));
            }
            _ => panic!("expected InvalidUri for semicolon"),
        }
    }

    #[test]
    fn test_parse_chain_plugin_comma_preserved() {
        let chain = parse_pproxy_chain("http://h1:80/,verify_simple").unwrap();
        assert_eq!(chain.hops[0].plugins[0].name, "verify_simple");
    }

    #[test]
    fn test_parse_chain_leading_separator() {
        let err = parse_pproxy_chain("__http://h1:80").unwrap_err();
        match err {
            CompatError::InvalidUri { message } => {
                assert!(message.contains("leading"));
            }
            _ => panic!("expected InvalidUri for leading separator"),
        }
    }

    #[test]
    fn test_parse_chain_trailing_separator() {
        let err = parse_pproxy_chain("http://h1:80__").unwrap_err();
        match err {
            CompatError::InvalidUri { message } => {
                assert!(message.contains("trailing"));
            }
            _ => panic!("expected InvalidUri for trailing separator"),
        }
    }

    #[test]
    fn test_parse_chain_empty_segment() {
        let err = parse_pproxy_chain("http://h1:80____socks5://h2:1080").unwrap_err();
        match err {
            CompatError::InvalidUri { message } => {
                assert!(message.contains("doubled"));
            }
            _ => panic!("expected InvalidUri for doubled separator"),
        }
    }

    #[test]
    fn test_chain_redacted_display() {
        let chain = parse_pproxy_chain("http://user:pass@h1:80__socks5://h2:1080").unwrap();
        let display = chain.redacted_display();
        assert!(display.contains("****"));
        assert!(!display.contains("pass"));
        assert!(display.contains("__"));
    }

    #[test]
    fn test_validate_chain_hops_all_supported() {
        let chain = parse_pproxy_chain("http://h1:80__socks5://h2:1080").unwrap();
        let unsupported = validate_chain_hops(&chain);
        assert!(unsupported.is_empty());
    }

    #[test]
    fn test_validate_chain_hops_ssh_follows_feature() {
        let chain = parse_pproxy_chain("http://h1:80__ssh://h2:22").unwrap();
        let unsupported = validate_chain_hops(&chain);
        #[cfg(feature = "ssh")]
        assert!(unsupported.is_empty());
        #[cfg(not(feature = "ssh"))]
        {
            assert_eq!(unsupported.len(), 1);
            assert_eq!(unsupported[0], (1, "ssh".to_string()));
        }
    }

    #[test]
    fn test_validate_chain_hops_ssr_supported() {
        let chain = parse_pproxy_chain("http://h1:80__ssr://h2:8388").unwrap();
        let unsupported = validate_chain_hops(&chain);
        assert!(unsupported.is_empty());
    }

    #[test]
    fn test_default_port_socks5() {
        let uri = parse_pproxy_uri("socks5://host").unwrap();
        assert_eq!(uri.host, "host");
        assert_eq!(uri.port, 8080);
    }

    #[test]
    fn test_default_port_http() {
        let uri = parse_pproxy_uri("http://host").unwrap();
        assert_eq!(uri.host, "host");
        assert_eq!(uri.port, 8080);
    }

    #[test]
    fn test_default_port_https() {
        let uri = parse_pproxy_uri("https://host").unwrap();
        assert_eq!(uri.host, "host");
        assert_eq!(uri.port, 8080);
    }

    #[test]
    fn test_default_port_trojan() {
        let uri = parse_pproxy_uri("trojan://password@host").unwrap();
        assert_eq!(uri.host, "host");
        assert_eq!(uri.port, 8080);
    }

    #[test]
    fn test_default_port_shadowsocks() {
        let uri = parse_pproxy_uri("ss://method:pass@host").unwrap();
        assert_eq!(uri.host, "host");
        assert_eq!(uri.port, 8080);
    }

    #[test]
    fn test_explicit_port_overrides_default() {
        let uri = parse_pproxy_uri("socks5://host:9090").unwrap();
        assert_eq!(uri.host, "host");
        assert_eq!(uri.port, 9090);
    }

    #[test]
    fn test_empty_port_with_colon() {
        let uri = parse_pproxy_uri("socks5://:1080").unwrap();
        assert_eq!(uri.host, "");
        assert_eq!(uri.port, 1080);
    }

    #[test]
    fn test_chain_default_ports() {
        let chain = parse_pproxy_chain("socks5://h1__http://h2").unwrap();
        assert_eq!(chain.hops[0].port, 8080);
        assert_eq!(chain.hops[1].port, 8080);
    }

    #[test]
    fn test_explicit_zero_port_preserved_socks5() {
        let uri = parse_pproxy_uri("socks5://127.0.0.1:0").unwrap();
        assert_eq!(uri.host, "127.0.0.1");
        assert_eq!(uri.port, 0);
    }

    #[test]
    fn test_explicit_zero_port_preserved_http() {
        let uri = parse_pproxy_uri("http://example.com:0").unwrap();
        assert_eq!(uri.host, "example.com");
        assert_eq!(uri.port, 0);
    }

    #[test]
    fn test_explicit_zero_port_preserved_https() {
        let uri = parse_pproxy_uri("https://example.com:0").unwrap();
        assert_eq!(uri.host, "example.com");
        assert_eq!(uri.port, 0);
    }

    #[test]
    fn test_explicit_zero_port_preserved_trojan() {
        let uri = parse_pproxy_uri("trojan://password@example.com:0").unwrap();
        assert_eq!(uri.host, "example.com");
        assert_eq!(uri.port, 0);
    }

    #[test]
    fn test_password_containing_at_sign() {
        // Regression: raw '@' inside the password must not be treated as
        // the userinfo/host separator. The userinfo separator is the LAST
        // unbracketed '@' after the scheme.
        let uri = parse_pproxy_uri("socks5://admin:s3cret_p@ssw0rd@127.0.0.1:1080").unwrap();
        assert_eq!(uri.scheme, "socks5");
        assert_eq!(uri.username.as_deref(), Some("admin"));
        assert_eq!(uri.password.as_deref(), Some("s3cret_p@ssw0rd"));
        assert_eq!(uri.host, "127.0.0.1");
        assert_eq!(uri.port, 1080);
    }

    #[test]
    fn test_password_containing_at_sign_redacted_display() {
        // Regression: redacted display must not leak any part of the
        // password even when the password contains '@'.
        let uri = parse_pproxy_uri("socks5://admin:s3cret_p@ssw0rd@127.0.0.1:1080").unwrap();
        let display = uri.redacted_display();
        assert_eq!(display, "socks5://****:****@127.0.0.1:1080");
        assert!(!display.contains("s3cret_p"));
        assert!(!display.contains("ssw0rd"));
        assert!(!display.contains("admin"));
    }

    #[test]
    fn test_password_containing_at_sign_chain() {
        // Regression: last '@' must also be honored inside chain hops.
        let chain = parse_pproxy_chain("socks5://user:p@ss@proxy1:1080__http://h2:8080").unwrap();
        assert_eq!(chain.hops.len(), 2);
        assert_eq!(chain.hops[0].username.as_deref(), Some("user"));
        assert_eq!(chain.hops[0].password.as_deref(), Some("p@ss"));
        assert_eq!(chain.hops[0].host, "proxy1");
        assert_eq!(chain.hops[0].port, 1080);
    }

    #[test]
    fn test_password_containing_at_sign_redir() {
        // Regression: redir:// must also use the LAST unbracketed '@'.
        let uri = parse_pproxy_uri("redir://admin:s3cret_p@ssw0rd@127.0.0.1:12345").unwrap();
        assert_eq!(uri.scheme, "redir");
        assert_eq!(uri.username.as_deref(), Some("admin"));
        assert_eq!(uri.password.as_deref(), Some("s3cret_p@ssw0rd"));
        assert_eq!(uri.host, "127.0.0.1");
        assert_eq!(uri.port, 12345);
        assert_eq!(uri.redacted_display(), "redir://****:****@127.0.0.1:12345");
    }

    #[test]
    fn test_password_containing_at_sign_shadowsocks() {
        // Regression: ss:// userinfo "method:password@host:port" with '@' in
        // the password must keep the full password.
        let uri = parse_pproxy_uri("ss://aes-256-gcm:p@ssw0rd@proxy:8388").unwrap();
        assert_eq!(uri.scheme, "ss");
        assert_eq!(uri.username.as_deref(), Some("aes-256-gcm"));
        assert_eq!(uri.password.as_deref(), Some("p@ssw0rd"));
        assert_eq!(uri.host, "proxy");
        assert_eq!(uri.port, 8388);
    }

    #[test]
    fn test_password_containing_at_sign_trojan() {
        // Regression: trojan:// accepts password-only creds; '@' in the
        // password must be preserved.
        let uri = parse_pproxy_uri("trojan://my_p@ssw0rd@server:443").unwrap();
        assert_eq!(uri.scheme, "trojan");
        assert_eq!(uri.username.as_deref(), Some(""));
        assert_eq!(uri.password.as_deref(), Some("my_p@ssw0rd"));
        assert_eq!(uri.host, "server");
        assert_eq!(uri.port, 443);
    }

    #[test]
    fn test_with_rules_file() {
        let uri =
            parse_pproxy_uri("socks5://127.0.0.1:1080?rules_file=/path/to/rules.txt").unwrap();
        assert_eq!(uri.rules_file.as_deref(), Some("/path/to/rules.txt"));
    }

    #[test]
    fn test_with_rules_file_and_rule() {
        let uri =
            parse_pproxy_uri("socks5://127.0.0.1:1080?rule=.*\\.com&rules_file=/path/to/rules.txt")
                .unwrap();
        assert_eq!(uri.rule.as_deref(), Some(".*\\.com"));
        assert_eq!(uri.rules_file.as_deref(), Some("/path/to/rules.txt"));
    }

    #[test]
    fn test_combined_listener_tokens_and_modifiers() {
        let uri = parse_pproxy_uri("http+socks4+socks5+tls+in+in://:8080").unwrap();
        assert_eq!(uri.protocol_chain, ["http", "socks4", "socks5"]);
        assert_eq!(uri.backward_num(), 2);
        assert!(uri.tls);
        assert_eq!(uri.scheme, "http+socks4+socks5");
    }

    #[test]
    fn test_fragment_auth_local_bind_and_plugins() {
        let uri =
            parse_pproxy_uri("http://proxy:8080/@192.0.2.1,verify_simple,plain#user:pass").unwrap();
        assert_eq!(uri.local_bind.as_deref(), Some("192.0.2.1"));
        assert_eq!(uri.plugins.len(), 2);
        assert_eq!(uri.plugins[0].name, "verify_simple");
        assert_eq!(uri.auth_fragment.as_deref(), Some("user:pass"));
        assert_eq!(uri.username.as_deref(), Some("user"));
        assert!(!uri.redacted_display().contains("secret"));
        assert!(!uri.redacted_display().contains("pass"));
    }

    #[test]
    fn test_fixed_target_and_raw_rule_suffix() {
        let uri = parse_pproxy_uri("tunnel://{example.com:443}?example\\.com$").unwrap();
        assert_eq!(uri.fixed_target.as_deref(), Some("example.com:443"));
        assert_eq!(uri.rule_suffix.as_deref(), Some("example\\.com$"));
    }

    #[test]
    fn test_chain_split_does_not_split_fixed_target() {
        let chain = parse_pproxy_chain("tunnel://{example.com:443}__socks5://proxy:1080").unwrap();
        assert_eq!(chain.hops.len(), 2);
        assert_eq!(
            chain.hops[0].fixed_target.as_deref(),
            Some("example.com:443")
        );
    }

    #[test]
    fn test_redact_uri_for_error_hides_credentials() {
        assert_eq!(
            redact_uri_for_error("socks5://user:pass@127.0.0.1:1080"),
            "socks5://****:****@127.0.0.1:1080"
        );
        // Last-`@` separator keeps a password containing `@` inside the span.
        assert_eq!(
            redact_uri_for_error("http://user:p@ss@proxy:8080"),
            "http://****:****@proxy:8080"
        );
        // Bracketed password + IPv6 host.
        assert_eq!(
            redact_uri_for_error("socks5://user:p[a]ss@[::1]:1080"),
            "socks5://****:****@[::1]:1080"
        );
        // Unmatched bracket falls back to the last raw `@` (never leaks).
        assert_eq!(
            redact_uri_for_error("socks5://user:p[a@host:1080"),
            "socks5://****:****@host:1080"
        );
        // Percent-escaped delimiter bytes stay inside the redacted span.
        assert_eq!(
            redact_uri_for_error("http://us%40er:pa%3Ass@proxy:8080"),
            "http://****:****@proxy:8080"
        );
        // Username-only userinfo keeps the short placeholder.
        assert_eq!(
            redact_uri_for_error("socks5://user@proxy:1080"),
            "socks5://****@proxy:1080"
        );
        // Chained hops and query strings survive redaction.
        assert_eq!(
            redact_uri_for_error("socks5://u:p@a:1__http://x:y@b:2?rule=a__b"),
            "socks5://****:****@a:1__http://****:****@b:2?rule=a__b"
        );
        // Fragment auth is replaced wholesale.
        assert_eq!(
            redact_uri_for_error("http://proxy:8080#user:pass"),
            "http://proxy:8080#****"
        );
        // Non-credential and non-URI input are unchanged.
        assert_eq!(redact_uri_for_error("file:///tmp/x"), "file:///tmp/x");
        assert_eq!(redact_uri_for_error("not a uri"), "not a uri");
        assert_eq!(
            redact_uri_for_error("socks5://[::1]:1080"),
            "socks5://[::1]:1080"
        );
        // Oversized input is bounded and still hides the secret.
        let long = format!("socks5://user:{}@host:1080", "s".repeat(400));
        let redacted = redact_uri_for_error(&long);
        assert!(redacted.len() <= 259, "redaction must bound length");
        assert!(!redacted.contains(&"s".repeat(16)));
        // Schemeless userinfo and fragments are masked too.
        assert_eq!(
            redact_uri_for_error("user:pass@proxy:8080#secret"),
            "****:****@proxy:8080#****"
        );
        assert_eq!(
            redact_uri_for_error("http://proxy:8080#user:pass"),
            "http://proxy:8080#****"
        );
        // Schemeless tokens with unmatched brackets/braces still fall back to
        // the last raw '@' so malformed input cannot leak credentials.
        assert_eq!(
            redact_uri_for_error("user:p[a@host:1:2"),
            "****:****@host:1:2"
        );
        assert_eq!(redact_uri_for_error("user:p{a@host:1"), "****:****@host:1");
        assert_eq!(
            redact_uri_for_error("user:p[a@host:80#frag"),
            "****:****@host:80#****"
        );
        // Non-ASCII input must truncate on a character boundary without
        // panicking.
        let long_unicode = format!("user:pass@{}", "é".repeat(400));
        let redacted = redact_uri_for_error(&long_unicode);
        assert!(redacted.len() <= 259, "redaction must bound length");
        assert!(!redacted.contains("pass"));
    }

    #[test]
    fn test_redact_argv_for_annotation_preserves_flags_and_chains() {
        let args: Vec<String> = [
            "-l",
            "socks5://user:pass@127.0.0.1:1080",
            "-r",
            "http://user:pass@a:8080__socks5://b:1080?rule=x__y",
            "--auth",
            "30",
        ]
        .iter()
        .map(std::string::ToString::to_string)
        .collect();
        let redacted = redact_argv_for_annotation(&args);
        assert_eq!(
            redacted,
            "-l socks5://****:****@127.0.0.1:1080 \
             -r http://****:****@a:8080__socks5://b:1080?rule=x__y --auth 30"
        );
        assert!(!redacted.contains("user"));
        assert!(!redacted.contains("pass"));
    }

    #[test]
    fn test_redact_argv_for_annotation_username_only_and_fragments() {
        let args: Vec<String> = ["-l", "socks5://user@proxy:1080#u:p", "-r", "direct://"]
            .iter()
            .map(std::string::ToString::to_string)
            .collect();
        let redacted = redact_argv_for_annotation(&args);
        assert_eq!(redacted, "-l socks5://****@proxy:1080#**** -r direct://");
        assert!(!redacted.contains("user"));
        assert!(!redacted.contains("u:p"));
    }

    #[test]
    fn test_redact_argv_for_annotation_schemeless_userinfo() {
        let args: Vec<String> = ["-l", "user:pass@proxy:1080", "--unknown"]
            .iter()
            .map(std::string::ToString::to_string)
            .collect();
        let redacted = redact_argv_for_annotation(&args);
        assert_eq!(redacted, "-l ****:****@proxy:1080 --unknown");
        assert!(!redacted.contains("user"));
        assert!(!redacted.contains("pass"));
    }

    #[test]
    fn test_redact_argv_for_annotation_malformed_schemeless_userinfo() {
        let args: Vec<String> = [
            "-a=user:p[a@host:1:2",
            "user:p{a@host:1",
            "socks5://user:p[a@host:1080",
        ]
        .iter()
        .map(std::string::ToString::to_string)
        .collect();
        let redacted = redact_argv_for_annotation(&args);
        assert_eq!(
            redacted,
            "-a=****:****@host:1:2 ****:****@host:1 socks5://****:****@host:1080"
        );
        assert!(!redacted.contains("user"));
        assert!(!redacted.contains("p["));
        assert!(!redacted.contains("p{"));
    }

    #[test]
    fn test_redact_schemeless_bounds_userinfo_to_authority() {
        assert_eq!(
            redact_uri_for_error("host:8080?rule=a@b"),
            "host:8080?rule=a@b"
        );
        assert_eq!(
            redact_uri_for_error("user:pass@host:8080?rule=a@b"),
            "****:****@host:8080?rule=a@b"
        );
        assert_eq!(
            redact_uri_for_error("user:pass@host:8080/path?x=a@b"),
            "****:****@host:8080/path?x=a@b"
        );
    }

    #[test]
    fn test_redact_ssh_private_key_path_credentials() {
        assert_eq!(
            redact_uri_for_error("ssh://user::/tmp/id_ed25519@proxy.example:22"),
            "ssh://****:****@proxy.example:22"
        );
        assert_eq!(
            redact_uri_for_error(
                "ssh://user::/tmp/id_ed25519@proxy.example:22?rule=user@example.com"
            ),
            "ssh://****:****@proxy.example:22?rule=user@example.com"
        );
        assert_eq!(
            redact_uri_for_error("ssh://user::/tmp/id__ed25519@a:22__http://u:p@b:8080"),
            "ssh://****:****@a:22__http://****:****@b:8080"
        );
    }

    #[test]
    fn test_redact_argv_attached_short_uri_options() {
        let args: Vec<String> = [
            "-ruser:pass@proxy:1080",
            "-vluser:pass@proxy:1080#frag",
            "-vdhttp://user:pass@proxy:1080",
            "-a=user:pass@proxy:1080",
        ]
        .iter()
        .map(std::string::ToString::to_string)
        .collect();
        let redacted = redact_argv_for_annotation(&args);
        assert_eq!(
            redacted,
            "-r****:****@proxy:1080 -vl****:****@proxy:1080#**** -vdhttp://****:****@proxy:1080 -a=****:****@proxy:1080"
        );
        assert!(!redacted.contains("user"));
        assert!(!redacted.contains("pass"));
        assert!(!redacted.contains("frag"));
    }
}
