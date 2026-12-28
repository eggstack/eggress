use std::time::Duration;

use crate::error::CompatError;
use crate::uri::{PproxyChain, PproxyUri};
use crate::warnings::{CompatWarning, TranslationOutput};

fn parse_auth_duration(value: &str) -> Result<Duration, CompatError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(CompatError::InvalidArgs {
            message: "--auth requires a non-empty numeric value".to_string(),
        });
    }
    let seconds: i64 = trimmed.parse().map_err(|_| CompatError::InvalidArgs {
        message: format!(
            "--auth value '{}' is not a valid integer",
            crate::uri::redact_uri_for_error(trimmed)
        ),
    })?;
    // argparse accepts negative integers. pproxy's AuthTable then expires
    // those entries immediately, so preserve that behavior as a zero-length
    // Rust duration instead of inventing a parser-side upper/lower bound.
    Ok(Duration::from_secs(seconds.max(0) as u64))
}

/// Outcome of parsing a pproxy-compatible invocation for execution.
///
/// Unlike [`PproxyArgs::parse`], which retains the migration translation
/// surface, [`PproxyArgs::parse_for_execution`] mirrors the frozen pproxy
/// 2.7.9 argparse contract: unambiguous long-option abbreviations, clustered
/// short options, `--`, sequential value validation, and immediate
/// `--help`/`--version` actions.
#[derive(Debug, Clone)]
pub enum ExecutionArgs {
    /// Run with the parsed arguments.
    Run(Box<PproxyArgs>),
    /// Print the version and exit successfully.
    Version,
    /// Print help and exit successfully.
    Help,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OptionId {
    Local,
    Remote,
    UdpListen,
    UdpRemote,
    Block,
    Alive,
    Scheduler,
    Debug,
    Verbose,
    Help,
    Ssl,
    Pac,
    Get,
    Auth,
    Sys,
    Reuse,
    Daemon,
    Test,
    Version,
    Log,
    Rulefile,
}

#[derive(Debug, Clone, Copy)]
struct OptionSpelling {
    spelling: &'static str,
    id: OptionId,
    takes_value: bool,
    migration_alias: bool,
    /// Upstream 2.7.9 long option eligible for unambiguous abbreviation.
    long_upstream: bool,
    /// Single-character short option that accepts attached values or clusters.
    single_short: bool,
}

const OPTION_SPELLINGS: &[OptionSpelling] = &[
    OptionSpelling {
        spelling: "-l",
        id: OptionId::Local,
        takes_value: true,
        migration_alias: false,
        long_upstream: false,
        single_short: true,
    },
    OptionSpelling {
        spelling: "--listen",
        id: OptionId::Local,
        takes_value: true,
        migration_alias: true,
        long_upstream: false,
        single_short: false,
    },
    OptionSpelling {
        spelling: "-r",
        id: OptionId::Remote,
        takes_value: true,
        migration_alias: false,
        long_upstream: false,
        single_short: true,
    },
    OptionSpelling {
        spelling: "--remote",
        id: OptionId::Remote,
        takes_value: true,
        migration_alias: true,
        long_upstream: false,
        single_short: false,
    },
    OptionSpelling {
        spelling: "-ul",
        id: OptionId::UdpListen,
        takes_value: true,
        migration_alias: false,
        long_upstream: false,
        single_short: false,
    },
    OptionSpelling {
        spelling: "--udp-listen",
        id: OptionId::UdpListen,
        takes_value: true,
        migration_alias: true,
        long_upstream: false,
        single_short: false,
    },
    OptionSpelling {
        spelling: "-ur",
        id: OptionId::UdpRemote,
        takes_value: true,
        migration_alias: false,
        long_upstream: false,
        single_short: false,
    },
    OptionSpelling {
        spelling: "--udp-remote",
        id: OptionId::UdpRemote,
        takes_value: true,
        migration_alias: true,
        long_upstream: false,
        single_short: false,
    },
    OptionSpelling {
        spelling: "-b",
        id: OptionId::Block,
        takes_value: true,
        migration_alias: false,
        long_upstream: false,
        single_short: true,
    },
    OptionSpelling {
        spelling: "-a",
        id: OptionId::Alive,
        takes_value: true,
        migration_alias: false,
        long_upstream: false,
        single_short: true,
    },
    OptionSpelling {
        spelling: "-s",
        id: OptionId::Scheduler,
        takes_value: true,
        migration_alias: false,
        long_upstream: false,
        single_short: true,
    },
    OptionSpelling {
        spelling: "-d",
        id: OptionId::Debug,
        takes_value: false,
        migration_alias: false,
        long_upstream: false,
        single_short: true,
    },
    OptionSpelling {
        spelling: "-v",
        id: OptionId::Verbose,
        takes_value: false,
        migration_alias: false,
        long_upstream: false,
        single_short: true,
    },
    OptionSpelling {
        spelling: "-h",
        id: OptionId::Help,
        takes_value: false,
        migration_alias: false,
        long_upstream: false,
        single_short: true,
    },
    OptionSpelling {
        spelling: "--help",
        id: OptionId::Help,
        takes_value: false,
        migration_alias: false,
        long_upstream: true,
        single_short: false,
    },
    OptionSpelling {
        spelling: "--ssl",
        id: OptionId::Ssl,
        takes_value: true,
        migration_alias: false,
        long_upstream: true,
        single_short: false,
    },
    OptionSpelling {
        spelling: "--pac",
        id: OptionId::Pac,
        takes_value: true,
        migration_alias: false,
        long_upstream: true,
        single_short: false,
    },
    OptionSpelling {
        spelling: "--get",
        id: OptionId::Get,
        takes_value: true,
        migration_alias: false,
        long_upstream: true,
        single_short: false,
    },
    OptionSpelling {
        spelling: "--auth",
        id: OptionId::Auth,
        takes_value: true,
        migration_alias: false,
        long_upstream: true,
        single_short: false,
    },
    OptionSpelling {
        spelling: "--sys",
        id: OptionId::Sys,
        takes_value: false,
        migration_alias: false,
        long_upstream: true,
        single_short: false,
    },
    OptionSpelling {
        spelling: "--reuse",
        id: OptionId::Reuse,
        takes_value: false,
        migration_alias: false,
        long_upstream: true,
        single_short: false,
    },
    OptionSpelling {
        spelling: "--daemon",
        id: OptionId::Daemon,
        takes_value: false,
        migration_alias: false,
        long_upstream: true,
        single_short: false,
    },
    OptionSpelling {
        spelling: "--test",
        id: OptionId::Test,
        takes_value: true,
        migration_alias: false,
        long_upstream: true,
        single_short: false,
    },
    OptionSpelling {
        spelling: "--version",
        id: OptionId::Version,
        takes_value: false,
        migration_alias: false,
        long_upstream: true,
        single_short: false,
    },
    OptionSpelling {
        spelling: "--log",
        id: OptionId::Log,
        takes_value: true,
        migration_alias: true,
        long_upstream: false,
        single_short: false,
    },
    OptionSpelling {
        spelling: "-log",
        id: OptionId::Log,
        takes_value: true,
        migration_alias: true,
        long_upstream: false,
        single_short: false,
    },
    OptionSpelling {
        spelling: "--rulefile",
        id: OptionId::Rulefile,
        takes_value: true,
        migration_alias: true,
        long_upstream: false,
        single_short: false,
    },
    OptionSpelling {
        spelling: "-rulefile",
        id: OptionId::Rulefile,
        takes_value: true,
        migration_alias: true,
        long_upstream: false,
        single_short: false,
    },
];

fn option_by_spelling(spelling: &str) -> Option<&'static OptionSpelling> {
    OPTION_SPELLINGS
        .iter()
        .find(|spec| spec.spelling == spelling)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExplicitKind {
    None,
    Eq,
    Attached,
}

#[derive(Debug, Clone)]
struct ResolvedOption {
    id: OptionId,
    spelling: &'static str,
    takes_value: bool,
    migration_alias: bool,
    explicit: Option<String>,
    explicit_kind: ExplicitKind,
}

#[derive(Debug, Clone)]
enum ResolvedToken {
    EndOfOptions,
    Positional,
    Unknown,
    Option(ResolvedOption),
}

fn split_eq(token: &str) -> (&str, bool, &str) {
    match token.split_once('=') {
        Some((prefix, value)) => (prefix, true, value),
        None => (token, false, ""),
    }
}

fn resolved_from_spec(
    spec: &'static OptionSpelling,
    explicit: Option<String>,
    explicit_kind: ExplicitKind,
) -> ResolvedOption {
    ResolvedOption {
        id: spec.id,
        spelling: spec.spelling,
        takes_value: spec.takes_value,
        migration_alias: spec.migration_alias,
        explicit,
        explicit_kind,
    }
}

fn ambiguous_option(token: &str, matches: &[&str]) -> CompatError {
    let display = match token.split_once('=') {
        Some((prefix, value)) if prefix.starts_with('-') => {
            format!("{prefix}={}", crate::uri::redact_uri_for_error(value))
        }
        _ => crate::uri::redact_uri_for_error(token),
    };
    CompatError::InvalidArgs {
        message: format!(
            "ambiguous option: {display} could match {}",
            matches.join(", ")
        ),
    }
}

fn resolve_optional(token: &str) -> Result<ResolvedToken, CompatError> {
    if token == "--" {
        return Ok(ResolvedToken::EndOfOptions);
    }
    if !token.starts_with('-') || token == "-" {
        return Ok(ResolvedToken::Positional);
    }
    if let Some(spec) = option_by_spelling(token) {
        return Ok(ResolvedToken::Option(resolved_from_spec(
            spec,
            None,
            ExplicitKind::None,
        )));
    }
    if token.starts_with("--") {
        let (prefix, has_eq, explicit) = split_eq(token);
        if has_eq {
            if let Some(spec) = option_by_spelling(prefix) {
                return Ok(ResolvedToken::Option(resolved_from_spec(
                    spec,
                    Some(explicit.to_string()),
                    ExplicitKind::Eq,
                )));
            }
        }
        // Abbreviations are resolved only among upstream 2.7.9 long names;
        // migration aliases are exact-match only.
        let search_prefix = if has_eq { prefix } else { token };
        let matches: Vec<&OptionSpelling> = OPTION_SPELLINGS
            .iter()
            .filter(|spec| spec.long_upstream && spec.spelling.starts_with(search_prefix))
            .collect();
        if matches.len() > 1 {
            let names: Vec<&str> = matches.iter().map(|spec| spec.spelling).collect();
            return Err(ambiguous_option(token, &names));
        }
        if let Some(spec) = matches.first() {
            return Ok(ResolvedToken::Option(resolved_from_spec(
                spec,
                if has_eq {
                    Some(explicit.to_string())
                } else {
                    None
                },
                if has_eq {
                    ExplicitKind::Eq
                } else {
                    ExplicitKind::None
                },
            )));
        }
        return Ok(ResolvedToken::Unknown);
    }
    // Single-dash token (length > 1, not a long option). Mirrors argparse's
    // `_get_option_tuples`: exact prefix with `=` first, then a single-char
    // short option with attached tail, plus any upstream short option that
    // starts with the whole token (e.g. `-u` matches `-ul` and `-ur`).
    let (prefix, has_eq, explicit) = split_eq(token);
    if has_eq {
        if let Some(spec) = option_by_spelling(prefix) {
            return Ok(ResolvedToken::Option(resolved_from_spec(
                spec,
                Some(explicit.to_string()),
                ExplicitKind::Eq,
            )));
        }
    }
    let mut candidates: Vec<(&'static OptionSpelling, Option<String>, ExplicitKind)> = Vec::new();
    let short_prefix: String = token.chars().take(2).collect();
    if let Some(spec) = option_by_spelling(&short_prefix) {
        if spec.single_short {
            let tail: String = token.chars().skip(2).collect();
            candidates.push((spec, Some(tail), ExplicitKind::Attached));
        }
    }
    for spec in OPTION_SPELLINGS
        .iter()
        .filter(|spec| !spec.migration_alias && !spec.spelling.starts_with("--"))
    {
        if spec.spelling.starts_with(token) {
            candidates.push((spec, None, ExplicitKind::None));
        }
    }
    if candidates.len() > 1 {
        let names: Vec<&str> = candidates
            .iter()
            .map(|(spec, _, _)| spec.spelling)
            .collect();
        return Err(ambiguous_option(token, &names));
    }
    if let Some((spec, explicit, explicit_kind)) = candidates.into_iter().next() {
        return Ok(ResolvedToken::Option(resolved_from_spec(
            spec,
            explicit,
            explicit_kind,
        )));
    }
    Ok(ResolvedToken::Unknown)
}

fn prescan_ambiguities(raw: &[String]) -> Result<(), CompatError> {
    for token in raw {
        if token == "--" {
            break;
        }
        let _ = resolve_optional(token)?;
    }
    Ok(())
}

/// Match argparse's negative-number matcher: `^-\d+$|^-\d*\.\d+$`.
fn is_negative_number(value: &str) -> bool {
    let Some(rest) = value.strip_prefix('-') else {
        return false;
    };
    if !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit()) {
        return true;
    }
    if let Some((whole, fraction)) = rest.split_once('.') {
        let whole_ok = whole.is_empty() || whole.bytes().all(|byte| byte.is_ascii_digit());
        let fraction_ok =
            !fraction.is_empty() && fraction.bytes().all(|byte| byte.is_ascii_digit());
        return whole_ok && fraction_ok;
    }
    false
}

fn validate_strict_block_value(value: &str) -> Result<(), CompatError> {
    if value.starts_with('{') && value.ends_with('}') {
        let pattern = crate::translate::rules::inline_pproxy_pattern(value);
        crate::regex_compat::compile_block_pattern(&pattern)
            .map(|_| ())
            .map_err(|error| CompatError::InvalidArgs {
                message: format!("block regex is invalid: {error}"),
            })
    } else {
        let mut output = TranslationOutput::new(String::new());
        crate::translate::rules::load_pproxy_rule_file(value, &mut output)
            .map(|_| ())
            .map_err(|error| CompatError::InvalidArgs {
                message: format!("invalid -b value: {error}"),
            })
    }
}

fn invalid_udp_listen(value: &str) -> CompatError {
    CompatError::InvalidArgs {
        message: format!(
            "invalid udp-listen address '{}' (expected [host:]port or URI)",
            crate::uri::redact_uri_for_error(value)
        ),
    }
}

fn valid_udp_listen_host(host: &str) -> bool {
    !host.contains(['[', ']']) && !host.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn validate_udp_listen_value(value: &str) -> Result<(), CompatError> {
    if value.contains("://") {
        let parsed =
            crate::uri::parse_pproxy_uri(value).map_err(|error| CompatError::InvalidArgs {
                message: format!("invalid udp-listen URI: {error}"),
            })?;
        return if valid_udp_listen_host(&parsed.host) {
            Ok(())
        } else {
            Err(invalid_udp_listen(value))
        };
    }
    if value.is_empty() || value == ":" {
        return Ok(());
    }
    if let Some(rest) = value.strip_prefix(':') {
        return if !rest.is_empty() && !rest.contains(':') && rest.parse::<u16>().is_ok() {
            Ok(())
        } else {
            Err(invalid_udp_listen(value))
        };
    }
    if let Some(inner) = value.strip_prefix('[') {
        let Some((host, port)) = inner.split_once("]:") else {
            return Err(invalid_udp_listen(value));
        };
        return if host.parse::<std::net::Ipv6Addr>().is_ok()
            && !port.contains(':')
            && port.parse::<u16>().is_ok()
        {
            Ok(())
        } else {
            Err(invalid_udp_listen(value))
        };
    }
    if let Some((host, port)) = value.split_once(':') {
        if host.is_empty()
            || !valid_udp_listen_host(host)
            || host.contains(':')
            || port.is_empty()
            || port.contains(':')
            || port.parse::<u16>().is_err()
        {
            return Err(invalid_udp_listen(value));
        }
        return Ok(());
    }
    if value.parse::<u16>().is_ok() {
        Ok(())
    } else {
        Err(invalid_udp_listen(value))
    }
}

fn validate_strict_value(id: OptionId, value: &str) -> Result<(), CompatError> {
    match id {
        OptionId::Local => crate::uri::parse_pproxy_chain(value)
            .map(|_| ())
            .map_err(|error| CompatError::InvalidArgs {
                message: format!("invalid -l URI: {error}"),
            }),
        OptionId::Remote => crate::uri::parse_pproxy_chain(value)
            .map(|_| ())
            .map_err(|error| CompatError::InvalidArgs {
                message: format!("invalid -r URI: {error}"),
            }),
        OptionId::UdpListen => validate_udp_listen_value(value),
        OptionId::UdpRemote => crate::uri::parse_pproxy_uri(value)
            .map(|_| ())
            .map_err(|error| CompatError::InvalidArgs {
                message: format!("invalid udp-remote URI: {error}"),
            }),
        OptionId::Scheduler => {
            if matches!(value, "fa" | "rr" | "rc" | "lc") {
                Ok(())
            } else {
                Err(CompatError::InvalidArgs {
                    message: format!(
                        "invalid choice: '{}' (choose from fa, rr, rc, lc)",
                        crate::uri::redact_uri_for_error(value)
                    ),
                })
            }
        }
        OptionId::Alive => value
            .parse::<i64>()
            .map(|_| ())
            .map_err(|_| CompatError::InvalidArgs {
                message: format!(
                    "argument -a: invalid int value: '{}' (not a valid integer)",
                    crate::uri::redact_uri_for_error(value)
                ),
            }),
        OptionId::Block => validate_strict_block_value(value),
        _ => Ok(()),
    }
}

struct ParseState {
    local: Vec<String>,
    remotes: Vec<String>,
    verbose_level: u8,
    debug: bool,
    debug_level: u8,
    daemon: bool,
    reuse_port: bool,
    auth_timeout: Option<Duration>,
    system_proxy: bool,
    help: bool,
    version: bool,
    known_unsupported: Vec<String>,
    ssl: Option<String>,
    pac: Option<String>,
    test_value: Option<String>,
    udp_listen: Vec<String>,
    udp_remote: Vec<String>,
    scheduler: Option<String>,
    alive: Option<String>,
    block_values: Vec<String>,
    log_values: Vec<String>,
    rulefile_values: Vec<String>,
    get_values: Vec<String>,
    unknown_flags: Vec<String>,
    strict_violations: Vec<String>,
}

impl ParseState {
    fn new() -> Self {
        Self {
            local: Vec::new(),
            remotes: Vec::new(),
            verbose_level: 0,
            debug: false,
            debug_level: 0,
            daemon: false,
            reuse_port: false,
            auth_timeout: None,
            system_proxy: false,
            help: false,
            version: false,
            known_unsupported: Vec::new(),
            ssl: None,
            pac: None,
            test_value: None,
            udp_listen: Vec::new(),
            udp_remote: Vec::new(),
            scheduler: None,
            alive: None,
            block_values: Vec::new(),
            log_values: Vec::new(),
            rulefile_values: Vec::new(),
            get_values: Vec::new(),
            unknown_flags: Vec::new(),
            strict_violations: Vec::new(),
        }
    }

    fn finish(self) -> PproxyArgs {
        PproxyArgs {
            local: self.local,
            remotes: self.remotes,
            verbose_level: self.verbose_level,
            debug: self.debug,
            debug_level: self.debug_level,
            daemon: self.daemon,
            reuse_port: self.reuse_port,
            auth_timeout: self.auth_timeout,
            system_proxy: self.system_proxy,
            help: self.help,
            version: self.version,
            known_unsupported: self.known_unsupported,
            ssl: self.ssl,
            pac: self.pac,
            test_value: self.test_value,
            udp_listen: self.udp_listen,
            udp_remote: self.udp_remote,
            scheduler: self.scheduler,
            alive: self.alive,
            block_values: self.block_values,
            log_values: self.log_values,
            rulefile_values: self.rulefile_values,
            get_values: self.get_values,
            unknown_flags: self.unknown_flags,
            strict_violations: self.strict_violations,
        }
    }
}

fn apply_value_option(
    state: &mut ParseState,
    id: OptionId,
    value: String,
) -> Result<(), CompatError> {
    match id {
        OptionId::Local => state.local.push(value),
        OptionId::Remote => state.remotes.push(value),
        OptionId::UdpListen => {
            state.known_unsupported.push(format!("udp-listen={value}"));
            state.udp_listen.push(value);
        }
        OptionId::UdpRemote => {
            state.known_unsupported.push(format!("udp-remote={value}"));
            state.udp_remote.push(value);
        }
        OptionId::Block => {
            state.known_unsupported.push(format!("block={value}"));
            state.block_values.push(value);
        }
        OptionId::Alive => {
            state.known_unsupported.push(format!("alive={value}"));
            state.alive = Some(value);
        }
        OptionId::Scheduler => {
            state.known_unsupported.push(format!("scheduler={value}"));
            state.scheduler = Some(value);
        }
        OptionId::Ssl => {
            state.known_unsupported.push(format!("ssl={value}"));
            state.ssl = Some(value);
        }
        OptionId::Pac => {
            state.known_unsupported.push(format!("pac={value}"));
            state.pac = Some(value);
        }
        OptionId::Get => {
            state.known_unsupported.push(format!("get={value}"));
            state.get_values.push(value);
        }
        OptionId::Auth => {
            state.auth_timeout = Some(parse_auth_duration(&value)?);
        }
        OptionId::Test => {
            state.known_unsupported.push(format!("test={value}"));
            state.test_value = Some(value);
        }
        OptionId::Log => {
            state.known_unsupported.push(format!("log={value}"));
            state.log_values.push(value);
        }
        OptionId::Rulefile => {
            state.known_unsupported.push(format!("rulefile={value}"));
            state.rulefile_values.push(value);
        }
        _ => {}
    }
    Ok(())
}

fn apply_flag_option(state: &mut ParseState, id: OptionId) {
    match id {
        OptionId::Debug => {
            state.debug = true;
            state.debug_level = state.debug_level.saturating_add(1);
        }
        OptionId::Verbose => {
            state.verbose_level = state.verbose_level.saturating_add(1);
        }
        OptionId::Help => state.help = true,
        OptionId::Version => state.version = true,
        OptionId::Sys => state.system_proxy = true,
        OptionId::Reuse => state.reuse_port = true,
        OptionId::Daemon => state.daemon = true,
        _ => {}
    }
}

fn record_strict_violation(first_violation: &mut Option<String>, token: String) {
    if first_violation.is_none() {
        *first_violation = Some(token);
    }
}

fn record_positional(
    state: &mut ParseState,
    token: String,
    strict: bool,
    first_violation: &mut Option<String>,
) {
    if strict {
        record_strict_violation(first_violation, token);
    } else {
        if state.local.is_empty() {
            state.local.push(token.clone());
        } else {
            state.remotes.push(token.clone());
        }
        state.strict_violations.push(token);
    }
}

fn record_unknown_option(
    state: &mut ParseState,
    token: String,
    strict: bool,
    first_violation: &mut Option<String>,
) {
    if strict {
        record_strict_violation(first_violation, token);
    } else {
        state.unknown_flags.push(token);
    }
}

enum ParseOutcome {
    Args(Box<PproxyArgs>),
    Version,
    Help,
}

fn parse_arguments(raw: &[String], strict: bool) -> Result<ParseOutcome, CompatError> {
    if strict && raw.is_empty() {
        return Ok(ParseOutcome::Args(Box::new(PproxyArgs::default_args())));
    }
    // argparse resolves every option-looking token before executing actions,
    // so ambiguous abbreviations fail even when an earlier --help/--version
    // would otherwise exit first.
    prescan_ambiguities(raw)?;

    let mut state = ParseState::new();
    let mut first_violation: Option<String> = None;
    let mut after_double_dash = false;
    let mut i = 0usize;
    while i < raw.len() {
        let token = raw[i].clone();
        if after_double_dash {
            record_positional(&mut state, token, strict, &mut first_violation);
            i += 1;
            continue;
        }
        if token == "--" {
            after_double_dash = true;
            i += 1;
            continue;
        }
        let resolved = resolve_optional(&token)?;
        let mut next_consumed = false;
        match resolved {
            ResolvedToken::EndOfOptions => {
                after_double_dash = true;
            }
            ResolvedToken::Positional => {
                record_positional(&mut state, token, strict, &mut first_violation);
            }
            ResolvedToken::Unknown => {
                record_unknown_option(&mut state, token, strict, &mut first_violation);
            }
            ResolvedToken::Option(opt) => {
                if opt.migration_alias {
                    if strict {
                        record_strict_violation(&mut first_violation, opt.spelling.to_string());
                    } else {
                        state.strict_violations.push(opt.spelling.to_string());
                    }
                }
                if opt.takes_value {
                    let value = if let Some(explicit) = opt.explicit.clone() {
                        explicit
                    } else {
                        match raw.get(i + 1) {
                            Some(next) if !next.starts_with('-') || is_negative_number(next) => {
                                next_consumed = true;
                                next.clone()
                            }
                            _ => {
                                return Err(CompatError::MissingArgument(format!(
                                    "{} requires a value",
                                    opt.spelling
                                )));
                            }
                        }
                    };
                    if opt.id == OptionId::Scheduler && !strict {
                        if !matches!(
                            value.as_str(),
                            "fa" | "rr"
                                | "rc"
                                | "lc"
                                | "first_available"
                                | "round_robin"
                                | "random_choice"
                                | "least_connection"
                        ) {
                            return Err(CompatError::InvalidArgs {
                                message: format!(
                                    "invalid choice: '{}' (choose from fa, rr, rc, lc)",
                                    crate::uri::redact_uri_for_error(&value)
                                ),
                            });
                        }
                        if !matches!(value.as_str(), "fa" | "rr" | "rc" | "lc") {
                            state
                                .strict_violations
                                .push(format!("-s {}", crate::uri::redact_uri_for_error(&value)));
                        }
                    } else if strict && !opt.migration_alias {
                        validate_strict_value(opt.id, &value)?;
                    }
                    apply_value_option(&mut state, opt.id, value)?;
                } else {
                    match (&opt.explicit, opt.explicit_kind) {
                        (Some(explicit), ExplicitKind::Eq) => {
                            return Err(CompatError::InvalidArgs {
                                message: format!(
                                    "argument {}: ignored explicit argument '{}'",
                                    opt.spelling,
                                    crate::uri::redact_uri_for_error(explicit)
                                ),
                            });
                        }
                        (Some(tail), ExplicitKind::Attached) => {
                            if tail.starts_with('-') {
                                return Err(CompatError::InvalidArgs {
                                    message: format!(
                                        "argument {}: ignored explicit argument '{}'",
                                        opt.spelling,
                                        crate::uri::redact_uri_for_error(tail)
                                    ),
                                });
                            }
                            if strict && opt.id == OptionId::Help {
                                return Ok(ParseOutcome::Help);
                            }
                            apply_flag_option(&mut state, opt.id);
                            let mut rest = tail.clone();
                            while !rest.is_empty() {
                                let mut chars = rest.chars();
                                let ch = chars.next().expect("non-empty rest");
                                let after = chars.as_str();
                                let candidate = format!("-{ch}");
                                let matched =
                                    option_by_spelling(&candidate).filter(|spec| spec.single_short);
                                match matched {
                                    Some(spec) if spec.takes_value => {
                                        let explicit = if after.is_empty() {
                                            None
                                        } else {
                                            Some(after.to_string())
                                        };
                                        let value = if let Some(explicit) = explicit {
                                            explicit
                                        } else {
                                            match raw.get(i + 1) {
                                                Some(next)
                                                    if !next.starts_with('-')
                                                        || is_negative_number(next) =>
                                                {
                                                    next_consumed = true;
                                                    next.clone()
                                                }
                                                _ => {
                                                    return Err(CompatError::MissingArgument(
                                                        format!(
                                                            "{} requires a value",
                                                            spec.spelling
                                                        ),
                                                    ));
                                                }
                                            }
                                        };
                                        if strict {
                                            validate_strict_value(spec.id, &value)?;
                                        }
                                        apply_value_option(&mut state, spec.id, value)?;
                                        break;
                                    }
                                    Some(spec) => {
                                        if strict && spec.id == OptionId::Help {
                                            return Ok(ParseOutcome::Help);
                                        }
                                        apply_flag_option(&mut state, spec.id);
                                        rest = after.to_string();
                                    }
                                    None => {
                                        let extra = format!("-{ch}{after}");
                                        record_unknown_option(
                                            &mut state,
                                            extra,
                                            strict,
                                            &mut first_violation,
                                        );
                                        break;
                                    }
                                }
                            }
                        }
                        _ => {
                            if strict && opt.id == OptionId::Help {
                                return Ok(ParseOutcome::Help);
                            }
                            if strict && opt.id == OptionId::Version {
                                return Ok(ParseOutcome::Version);
                            }
                            apply_flag_option(&mut state, opt.id);
                        }
                    }
                }
            }
        }
        i += 1 + usize::from(next_consumed);
    }

    if strict {
        if let Some(violation) = first_violation {
            return Err(CompatError::InvalidArgs {
                message: format!(
                    "unknown option or positional argument '{}'",
                    crate::uri::redact_uri_for_error(&violation)
                ),
            });
        }
    }
    Ok(ParseOutcome::Args(Box::new(state.finish())))
}

/// Parsed pproxy-compatible CLI arguments.
#[derive(Debug, Clone)]
pub struct PproxyArgs {
    /// Local listener URIs (from `-l` flags).
    pub local: Vec<String>,
    /// Remote/upstream URIs (from `-r` flags).
    pub remotes: Vec<String>,
    /// Verbosity level derived from `-v`/`-vv`/`-vvv` flags.
    pub verbose_level: u8,
    /// `-d` flag: debug-level compatibility diagnostics.
    pub debug: bool,
    /// Number of `-d` occurrences, including clustered short options.
    pub debug_level: u8,
    /// `--daemon` flag: daemon mode request (unsupported).
    pub daemon: bool,
    /// `--reuse` flag: listener SO_REUSEPORT.
    pub reuse_port: bool,
    /// `--auth <seconds>`: per-client authentication reuse interval.
    pub auth_timeout: Option<Duration>,
    /// `--sys` flag: apply the selected compatibility listener as the system proxy.
    pub system_proxy: bool,
    /// `-h`/`--help` was requested.
    pub help: bool,
    /// `--version` was requested.
    pub version: bool,
    /// Known pproxy flags that require a translation decision, kept as raw
    /// `key=value` strings for back-compat.
    ///
    /// Legacy name: despite `unsupported` in the name, this bucket carries
    /// supported/native-equivalent options too (`ssl=`, `pac=`,
    /// `udp-listen=`, ...). It stays populated so existing API readers keep
    /// working, but authoritative state lives in the structured fields
    /// below. Internal translation and presentation code must consume the
    /// structured fields/accessors, never scan these strings.
    pub known_unsupported: Vec<String>,
    /// `--ssl CERT,KEY` raw value, if requested. Structured owner of the
    /// `ssl=` legacy bucket entry; drives TLS translation and the startup
    /// banner.
    pub ssl: Option<String>,
    /// `--pac PATH` raw value, if requested. Structured owner of the `pac=`
    /// legacy bucket entry; drives admin PAC translation and the banner.
    pub pac: Option<String>,
    /// `--test URL` raw value, if this invocation is a diagnostic probe.
    /// Structured owner of the `test=` legacy bucket entry.
    pub test_value: Option<String>,
    /// `-ul` UDP listener values in declaration order. Structured owner of
    /// the `udp-listen=` legacy bucket entries.
    pub udp_listen: Vec<String>,
    /// `-ur` UDP upstream values in declaration order. Structured owner of
    /// the `udp-remote=` legacy bucket entries.
    pub udp_remote: Vec<String>,
    /// `-s` scheduler value, if given. Structured owner of the `scheduler=`
    /// legacy bucket entry.
    pub scheduler: Option<String>,
    /// `-a` alive/health-check interval value, if given. Structured owner of
    /// the `alive=` legacy bucket entry.
    pub alive: Option<String>,
    /// `-b` block pattern values in declaration order. Structured owner of
    /// the `block=` legacy bucket entries.
    pub block_values: Vec<String>,
    /// `--log` values in declaration order. Structured owner of the `log=`
    /// legacy bucket entries.
    pub log_values: Vec<String>,
    /// `--rulefile` values in declaration order. Structured owner of the
    /// `rulefile=` legacy bucket entries.
    pub rulefile_values: Vec<String>,
    /// `--get PATH,FILE` values in declaration order. Structured owner of
    /// the `get=` legacy bucket entries.
    pub get_values: Vec<String>,
    /// Unknown flags that are not recognized.
    pub unknown_flags: Vec<String>,
    /// Options accepted by the migration translator but not by the frozen
    /// pproxy 2.7.9 parser, plus positional arguments and long aliases.
    /// Compatibility execution treats these as parser errors.
    pub strict_violations: Vec<String>,
}

impl PproxyArgs {
    /// Check whether any arguments were provided.
    pub fn has_args(raw: &[String]) -> bool {
        !raw.is_empty()
    }

    /// Return the target supplied to `--test`, preserving the parser's
    /// value-taking semantics for both compatibility execution entry points.
    /// Reads the structured `--test` field, not the legacy string bucket.
    pub fn test_target(&self) -> Option<&str> {
        self.test_value.as_deref()
    }

    /// Authoritative inventory of every option the frozen 2.7.9 parser
    /// recognizes, adjacent to the parser itself. The standalone help text
    /// and the help/parser drift test consume this metadata so recognized
    /// options cannot silently drift away from documented ones.
    pub fn recognized_option_names() -> &'static [&'static str] {
        &[
            "-l",
            "-r",
            "-ul",
            "-ur",
            "-b",
            "-a",
            "-s",
            "-d",
            "-v",
            "--ssl",
            "--pac",
            "--test",
            "--sys",
            "--reuse",
            "--auth",
            "--get",
            "--daemon",
            "--version",
            "-h",
            "--help",
        ]
    }

    /// Structured presentation state for the startup banner and diagnostics.
    ///
    /// These accessors read the typed parser fields. The legacy
    /// `known_unsupported` string bucket stays populated for back-compat but
    /// must not be scanned by internal code.
    ///
    /// Whether each entry blocks startup is decided separately by the
    /// execution gate over the translation output, never by these
    /// presentation helpers.
    ///
    /// UDP listener addresses from `-ul`, in declaration order.
    pub fn udp_listen_addrs(&self) -> Vec<&str> {
        self.udp_listen.iter().map(String::as_str).collect()
    }

    /// UDP upstream values from `-ur`, in declaration order.
    pub fn udp_remote_addrs(&self) -> Vec<&str> {
        self.udp_remote.iter().map(String::as_str).collect()
    }

    /// Whether TLS was requested on listeners via `--ssl`.
    pub fn tls_requested(&self) -> bool {
        self.ssl.is_some()
    }

    /// Raw `--ssl CERT,KEY` value, if requested.
    pub fn tls_value(&self) -> Option<&str> {
        self.ssl.as_deref()
    }

    /// Whether PAC serving was requested via `--pac`.
    pub fn pac_requested(&self) -> bool {
        self.pac.is_some()
    }

    /// Raw `--pac` value, if requested.
    pub fn pac_value(&self) -> Option<&str> {
        self.pac.as_deref()
    }

    /// Raw `-s` scheduler value, if given.
    pub fn scheduler_value(&self) -> Option<&str> {
        self.scheduler.as_deref()
    }

    /// Raw `-a` alive interval value, if given.
    pub fn alive_value(&self) -> Option<&str> {
        self.alive.as_deref()
    }

    /// Create default pproxy args equivalent to running `pproxy` with no arguments.
    ///
    /// Real pproxy defaults to a mixed HTTP/SOCKS4/SOCKS5 listener on `:8080`
    /// with direct routing.
    pub fn default_args() -> Self {
        Self {
            local: vec!["http+socks4+socks5://:8080".to_string()],
            remotes: vec![],
            verbose_level: 0,
            debug: false,
            debug_level: 0,
            daemon: false,
            reuse_port: false,
            auth_timeout: None,
            system_proxy: false,
            help: false,
            version: false,
            known_unsupported: vec![],
            ssl: None,
            pac: None,
            test_value: None,
            udp_listen: vec![],
            udp_remote: vec![],
            scheduler: None,
            alive: None,
            block_values: vec![],
            log_values: vec![],
            rulefile_values: vec![],
            get_values: vec![],
            unknown_flags: vec![],
            strict_violations: vec![],
        }
    }

    /// Apply pproxy 2.7.9's implicit mixed listener when neither `-l` nor
    /// `-ul` was supplied.
    ///
    /// Upstream pproxy injects `http+socks4+socks5://:8080/` whenever no
    /// listener option is present, regardless of other flags. Execution
    /// entry points apply this after parsing; lenient translation helpers
    /// keep their explicit no-listener error unless the caller opts in.
    pub fn with_default_listener_if_missing(mut self) -> Self {
        if self.local.is_empty() && self.udp_listen.is_empty() {
            self.local.push("http+socks4+socks5://:8080".to_string());
        }
        self
    }

    /// Parse from raw argument list (excluding argv[0]).
    ///
    /// This lenient entry point keeps the broader migration translation
    /// surface (positional URIs, extension aliases, unknown flags). Use
    /// [`PproxyArgs::parse_for_execution`] for the strict executable contract.
    pub fn parse(raw: &[String]) -> Result<Self, CompatError> {
        match parse_arguments(raw, false)? {
            ParseOutcome::Args(args) => Ok(*args),
            ParseOutcome::Version | ParseOutcome::Help => {
                unreachable!("lenient parsing never returns an immediate action")
            }
        }
    }

    /// Parse an invocation under the frozen pproxy 2.7.9 executable contract.
    ///
    /// Empty argv resolves to [`PproxyArgs::default_args`]. Parsing is
    /// sequential like argparse: value/choice/type errors and ignored
    /// explicit arguments fail at consumption, `--help`/`-h` and `--version`
    /// trigger immediately when consumed, ambiguous long-option abbreviations
    /// fail before any action, and migration aliases/unknown tokens/positional
    /// arguments fail at the end unless an earlier action exited.
    pub fn parse_for_execution(raw: &[String]) -> Result<ExecutionArgs, CompatError> {
        match parse_arguments(raw, true)? {
            ParseOutcome::Args(args) => Ok(ExecutionArgs::Run(Box::new(
                args.with_default_listener_if_missing(),
            ))),
            ParseOutcome::Version => Ok(ExecutionArgs::Version),
            ParseOutcome::Help => Ok(ExecutionArgs::Help),
        }
    }

    /// Identify unrecognized flags and return diagnostics for them.
    pub fn unknown_flag_diagnostics(&self) -> Vec<CompatWarning> {
        let mut warnings = Vec::new();
        for flag in &self.unknown_flags {
            warnings.push(CompatWarning {
                category: "unknown-flag",
                message: format!(
                    "unrecognized option '{}'",
                    crate::uri::redact_uri_for_error(flag)
                ),
            });
        }
        warnings
    }

    /// Return a TranslationOutput containing the unknown-flag diagnostics.
    pub fn unknown_flag_translation_output(&self) -> TranslationOutput {
        let warnings = self.unknown_flag_diagnostics();
        TranslationOutput::new(String::new()).with_warnings(warnings)
    }

    /// Check if there are any unknown or translation-decision flags.
    ///
    /// Legacy parser-bucket check: true when unknown flags, the legacy
    /// `known_unsupported` translation bucket, or `--daemon` are present.
    /// This is not the execution decision — startup blocking is owned by
    /// [`crate::gate::evaluate`] over the translation output.
    pub fn has_unknown_or_unsupported(&self) -> bool {
        !self.unknown_flags.is_empty() || !self.known_unsupported.is_empty() || self.daemon
    }

    /// Return parser violations against the exact 2.7.9 command surface.
    pub fn strict_parser_violations(&self) -> Vec<String> {
        self.unknown_flags
            .iter()
            .cloned()
            .chain(self.strict_violations.iter().cloned())
            .collect()
    }

    /// Version string used by all compatibility entry points.
    pub fn version_string() -> String {
        format!("eggress-pproxy-compat {}", env!("CARGO_PKG_VERSION"))
    }

    /// Validate values whose upstream argparse `type=` callbacks run during
    /// parsing. URI failures therefore stay in the CLI-parse category rather
    /// than being reported as a later runtime/configuration failure.
    /// Reads the structured parser fields, not the legacy string bucket.
    pub fn validate_strict_values(&self) -> Result<(), CompatError> {
        for value in &self.local {
            crate::uri::parse_pproxy_chain(value).map_err(|error| CompatError::InvalidArgs {
                message: format!("invalid -l URI: {error}"),
            })?;
        }
        self.parse_remote_chains()
            .map_err(|error| CompatError::InvalidArgs {
                message: format!("invalid -r URI: {error}"),
            })?;
        if let Some(scheduler) = self.scheduler.as_deref() {
            if !matches!(scheduler, "fa" | "rr" | "rc" | "lc") {
                return Err(CompatError::InvalidArgs {
                    message: format!(
                        "invalid choice: '{}' (choose from fa, rr, rc, lc)",
                        crate::uri::redact_uri_for_error(scheduler)
                    ),
                });
            }
        }
        if let Some(interval) = self.alive.as_deref() {
            interval
                .parse::<i64>()
                .map_err(|_| CompatError::InvalidArgs {
                    message: format!(
                        "-a value '{}' is not a valid integer",
                        crate::uri::redact_uri_for_error(interval)
                    ),
                })?;
        }
        for value in &self.udp_listen {
            validate_udp_listen_value(value)?;
        }
        for value in &self.udp_remote {
            crate::uri::parse_pproxy_uri(value).map_err(|error| CompatError::InvalidArgs {
                message: format!("invalid udp-remote URI: {error}"),
            })?;
        }
        Ok(())
    }

    /// Return the pproxy default re-authentication interval when `--auth` was
    /// omitted. The field remains optional so translation/API callers can
    /// distinguish an explicit compatibility option from the parser default.
    pub fn effective_auth_timeout(&self) -> Duration {
        self.auth_timeout
            .unwrap_or_else(|| Duration::from_secs(86_400 * 30))
    }

    /// Startup advisory describing the pproxy-compatible auth-reuse cache.
    ///
    /// Callers emit this once before serving, and only when at least one
    /// translated listener actually carries `[listeners.auth]`. The text names
    /// the pproxy default (30 days / `2592000` s), the source-IP-only key, the
    /// cross-listener sharing, and the escape hatches. It never includes a
    /// listener URI or credential, so it is safe at the default log level.
    pub fn auth_reuse_advisory(&self) -> String {
        format!(
            "pproxy-compatible authentication reuse is active for listener credentials: \
             the reuse cache is process-global, keyed only by source IP, and shared across \
             credentialed compatibility listeners (bounded, monotonic expiry). Reuse interval: \
             2592000s (30 days) when --auth is omitted; effective for this process: {}s. \
             Set --auth 0 to disable practical reuse, or use native [listeners.auth] for \
             per-connection checks with no reuse cache.",
            self.effective_auth_timeout().as_secs()
        )
    }

    /// Default tracing log level chosen from `-d` and `-v` verbosity flags.
    ///
    /// Resolution order (highest precedence first):
    ///
    /// 1. `-vvv` -> `trace`
    /// 2. `-v` / `-vv` / `-d` -> `debug`
    /// 3. otherwise -> `info`
    ///
    /// `-d` is independent of `-v` and of `--daemon`. This helper is the
    /// single source of truth used by the standalone compatibility binary
    /// (and tests) so the observable behavior of `-d` is testable without
    /// depending on tracing internals.
    ///
    /// An explicit `RUST_LOG` environment variable remains authoritative
    /// at the `tracing_subscriber` layer; this helper is only consulted when
    /// `RUST_LOG` is unset or invalid.
    pub fn default_log_level(&self) -> &'static str {
        if self.verbose_level >= 3 {
            "trace"
        } else if self.verbose_level >= 1 || self.debug {
            "debug"
        } else {
            "info"
        }
    }

    /// Parse all local URIs into typed representations.
    pub fn parse_local_uris(&self) -> Result<Vec<PproxyUri>, CompatError> {
        self.local
            .iter()
            .map(|s| crate::uri::parse_pproxy_uri(s))
            .collect()
    }

    /// Parse all remote URIs into typed representations.
    pub fn parse_remote_uris(&self) -> Result<Vec<PproxyUri>, CompatError> {
        self.remotes
            .iter()
            .map(|s| crate::uri::parse_pproxy_uri(s))
            .collect()
    }

    /// Parse all local URIs into chain representations (supports `__` separators).
    pub fn parse_remote_chains(&self) -> Result<Vec<PproxyChain>, CompatError> {
        self.remotes
            .iter()
            .map(|s| crate::uri::parse_pproxy_chain(s))
            .collect()
    }

    /// Parse local URIs as chains, matching pproxy (which applies
    /// `proxies_by_uri` chain splitting to `-l` as well as `-r`).
    ///
    /// Returns `(listeners, chained_remotes)`: the head hop of each local
    /// chain is the listener; non-empty tail hops become leading remote
    /// chains, so `-l a__b` behaves like `-l a -r b`.
    pub fn parse_local_chains_split(
        &self,
    ) -> Result<(Vec<PproxyUri>, Vec<PproxyChain>), CompatError> {
        let mut listeners = Vec::new();
        let mut chained_remotes = Vec::new();
        for raw in &self.local {
            let chain = crate::uri::parse_pproxy_chain(raw)?;
            let mut hops = chain.hops.into_iter();
            let Some(head) = hops.next() else {
                return Err(CompatError::InvalidUri {
                    message: "empty local chain in '-l' argument".to_string(),
                });
            };
            listeners.push(head);
            let tail: Vec<PproxyUri> = hops.collect();
            if !tail.is_empty() {
                // `raw` is redacted display by construction (hop displays
                // never carry secrets), so joining it leaks nothing.
                let raw = tail
                    .iter()
                    .map(super::uri::PproxyUri::redacted_display)
                    .collect::<Vec<_>>()
                    .join("__");
                chained_remotes.push(PproxyChain { raw, hops: tail });
            }
        }
        Ok((listeners, chained_remotes))
    }

    /// Parse effective remote chains: local `-l` chain tails first, then
    /// `-r` chains. Surfaces that display or consume the post-translation
    /// remote set should use this so `-l a__b` shows `b` as a remote.
    pub fn parse_effective_remote_chains(&self) -> Result<Vec<PproxyChain>, CompatError> {
        let (_, mut tails) = self.parse_local_chains_split()?;
        tails.extend(self.parse_remote_chains()?);
        Ok(tails)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_basic() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "-r".into(),
            "http://proxy:8080".into(),
        ])
        .unwrap();
        assert_eq!(args.local.len(), 1);
        assert_eq!(args.remotes.len(), 1);
        assert_eq!(args.local[0], "socks5://127.0.0.1:1080");
        assert_eq!(args.remotes[0], "http://proxy:8080");
    }

    #[test]
    fn test_parse_help_and_version_actions() {
        let help = PproxyArgs::parse(&["--help".into()]).unwrap();
        assert!(help.help);
        assert!(!help.version);
        assert!(help.strict_parser_violations().is_empty());

        let version = PproxyArgs::parse(&["--version".into()]).unwrap();
        assert!(version.version);
        assert!(!version.help);
        assert_eq!(
            PproxyArgs::version_string(),
            format!("eggress-pproxy-compat {}", env!("CARGO_PKG_VERSION"))
        );
    }

    #[test]
    fn test_parse_positional() {
        let args =
            PproxyArgs::parse(&["socks5://127.0.0.1:1080".into(), "http://proxy:8080".into()])
                .unwrap();
        assert_eq!(args.local.len(), 1);
        assert_eq!(args.remotes.len(), 1);
    }

    #[test]
    fn test_parse_multiple_remotes() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "-r".into(),
            "http://proxy1:8080".into(),
            "-r".into(),
            "socks5://proxy2:1080".into(),
        ])
        .unwrap();
        assert_eq!(args.remotes.len(), 2);
    }

    #[test]
    fn test_parse_missing_value() {
        let result = PproxyArgs::parse(&["-l".into()]);
        assert!(result.is_err());
    }

    #[test]
    fn test_parse_daemon_flag() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "--daemon".into(),
        ])
        .unwrap();
        assert!(args.daemon);
        assert!(!args.debug);
    }

    #[test]
    fn test_parse_debug_flag() {
        let args = PproxyArgs::parse(&["-l".into(), "socks5://127.0.0.1:1080".into(), "-d".into()])
            .unwrap();
        assert!(args.debug);
        assert_eq!(args.debug_level, 1);
        assert!(!args.daemon);
    }

    #[test]
    fn test_count_actions_and_short_clusters() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "http://:8080".into(),
            "-dd".into(),
            "-v".into(),
            "-vv".into(),
        ])
        .unwrap();
        assert_eq!(args.debug_level, 2);
        assert_eq!(args.verbose_level, 3);

        let clustered =
            PproxyArgs::parse(&["-l".into(), "http://:8080".into(), "-dv".into()]).unwrap();
        assert_eq!(clustered.debug_level, 1);
        assert_eq!(clustered.verbose_level, 1);
    }

    #[test]
    fn test_strict_parser_rejects_extensions_and_positionals() {
        let args = PproxyArgs::parse(&[
            "--log".into(),
            "access.log".into(),
            "proxy://listener".into(),
        ])
        .unwrap();
        assert!(args
            .strict_parser_violations()
            .iter()
            .any(|value| value == "--log"));
        assert!(args
            .strict_parser_violations()
            .iter()
            .any(|value| value == "proxy://listener"));
    }

    #[test]
    fn test_target_preserves_value_taking_option() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "http://:8080".into(),
            "--test".into(),
            "https://example.invalid/health".into(),
        ])
        .unwrap();
        assert_eq!(args.test_target(), Some("https://example.invalid/health"));
        assert_eq!(
            args.test_value.as_deref(),
            Some("https://example.invalid/health")
        );
    }

    #[test]
    fn structured_fields_match_legacy_bucket() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "http://:8080".into(),
            "--ssl".into(),
            "cert.pem,key.pem".into(),
            "--pac".into(),
            "/proxy.pac".into(),
            "--test".into(),
            "http://example.com".into(),
            "-ul".into(),
            "socks5://:1081".into(),
            "-ur".into(),
            "socks5://proxy:1080".into(),
            "-s".into(),
            "rr".into(),
            "-a".into(),
            "10".into(),
            "-b".into(),
            ".*\\.example\\.com".into(),
            "--log".into(),
            "access.log".into(),
            "--rulefile".into(),
            "rules.txt".into(),
            "--get".into(),
            "/index.html,body.txt".into(),
        ])
        .unwrap();
        // Structured state is authoritative; the banner and translation
        // consume these accessors, never string scans.
        assert!(args.tls_requested());
        assert_eq!(args.tls_value(), Some("cert.pem,key.pem"));
        assert!(args.pac_requested());
        assert_eq!(args.pac_value(), Some("/proxy.pac"));
        assert_eq!(args.test_target(), Some("http://example.com"));
        assert_eq!(args.udp_listen_addrs(), vec!["socks5://:1081"]);
        assert_eq!(args.udp_remote_addrs(), vec!["socks5://proxy:1080"]);
        assert_eq!(args.scheduler_value(), Some("rr"));
        assert_eq!(args.alive_value(), Some("10"));
        assert_eq!(args.block_values, vec![".*\\.example\\.com".to_string()]);
        assert_eq!(args.log_values, vec!["access.log".to_string()]);
        assert_eq!(args.rulefile_values, vec!["rules.txt".to_string()]);
        assert_eq!(args.get_values, vec!["/index.html,body.txt".to_string()]);
        // The legacy bucket stays populated for back-compat readers.
        for entry in [
            "ssl=cert.pem,key.pem",
            "pac=/proxy.pac",
            "test=http://example.com",
            "udp-listen=socks5://:1081",
            "udp-remote=socks5://proxy:1080",
            "scheduler=rr",
            "alive=10",
        ] {
            assert!(
                args.known_unsupported.contains(&entry.to_string()),
                "legacy bucket must still carry '{entry}'"
            );
        }
    }

    #[test]
    fn test_d_and_daemon_independent() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "-d".into(),
            "--daemon".into(),
        ])
        .unwrap();
        assert!(args.debug);
        assert!(args.daemon);
    }

    #[test]
    fn test_d_never_sets_daemon() {
        let args = PproxyArgs::parse(&["-l".into(), "http://:8080".into(), "-d".into()]).unwrap();
        assert!(args.debug);
        assert!(!args.daemon);
    }

    #[test]
    fn test_daemon_never_sets_debug() {
        let args =
            PproxyArgs::parse(&["-l".into(), "http://:8080".into(), "--daemon".into()]).unwrap();
        assert!(!args.debug);
        assert!(args.daemon);
    }

    #[test]
    fn test_parse_verbose_flag() {
        let args = PproxyArgs::parse(&["-l".into(), "socks5://127.0.0.1:1080".into(), "-v".into()])
            .unwrap();
        assert_eq!(args.verbose_level, 1);
    }

    #[test]
    fn test_parse_scheduler_flag() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "-s".into(),
            "rr".into(),
        ])
        .unwrap();
        assert!(args.known_unsupported.contains(&"scheduler=rr".to_string()));
    }

    #[test]
    fn test_scheduler_migration_alias_is_not_strict_executable_surface() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "-s".into(),
            "round_robin".into(),
        ])
        .unwrap();
        assert!(args
            .strict_parser_violations()
            .iter()
            .any(|value| value == "-s round_robin"));
        assert!(args.validate_strict_values().is_err());
    }

    #[test]
    fn test_strict_validation_accepts_local_chain() {
        let args =
            PproxyArgs::parse(&["-l".into(), "socks5://:1080__http://proxy:8080".into()]).unwrap();
        args.validate_strict_values()
            .expect("a local __ chain URI must pass strict validation");
    }

    #[test]
    fn test_parse_alive_flag() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "-a".into(),
            "10".into(),
        ])
        .unwrap();
        assert!(args.known_unsupported.contains(&"alive=10".to_string()));
    }

    #[test]
    fn test_parse_ssl_flag() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "--ssl".into(),
            "cert.pem,key.pem".into(),
        ])
        .unwrap();
        assert!(args
            .known_unsupported
            .contains(&"ssl=cert.pem,key.pem".to_string()));
    }

    #[test]
    fn test_parse_block_flag() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "-b".into(),
            ".*\\.example\\.com".into(),
        ])
        .unwrap();
        assert!(args
            .known_unsupported
            .contains(&"block=.*\\.example\\.com".to_string()));
    }

    #[test]
    fn test_parse_log_flag() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "--log".into(),
            "access.log".into(),
        ])
        .unwrap();
        assert!(args
            .known_unsupported
            .contains(&"log=access.log".to_string()));
    }

    #[test]
    fn test_parse_udp_flags() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "-ul".into(),
            "socks5://:1081".into(),
            "-ur".into(),
            "socks5://proxy:1080".into(),
        ])
        .unwrap();
        assert!(args
            .known_unsupported
            .contains(&"udp-listen=socks5://:1081".to_string()));
        assert!(args
            .known_unsupported
            .contains(&"udp-remote=socks5://proxy:1080".to_string()));
    }

    #[test]
    fn test_parse_rulefile_flag() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "--rulefile".into(),
            "rules.txt".into(),
        ])
        .unwrap();
        assert!(args
            .known_unsupported
            .contains(&"rulefile=rules.txt".to_string()));
    }

    #[test]
    fn test_unknown_flag_diagnostics() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "--unknown-flag".into(),
            "-x".into(),
        ])
        .unwrap();
        let warnings = args.unknown_flag_diagnostics();
        assert_eq!(warnings.len(), 2);
        assert!(warnings
            .iter()
            .any(|w| w.message.contains("--unknown-flag")));
        assert!(warnings.iter().any(|w| w.message.contains("-x")));
    }

    #[test]
    fn test_unknown_flag_diagnostics_redacts_credentials() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "--bogus=user:pass@proxy:1080".into(),
        ])
        .unwrap();
        let warnings = args.unknown_flag_diagnostics();
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings[0].message.contains("****"),
            "{}",
            warnings[0].message
        );
        assert!(
            !warnings[0].message.contains("user"),
            "{}",
            warnings[0].message
        );
        assert!(
            !warnings[0].message.contains("pass"),
            "{}",
            warnings[0].message
        );
        assert_eq!(
            args.unknown_flags,
            vec!["--bogus=user:pass@proxy:1080".to_string()]
        );
    }

    #[test]
    fn test_known_flags_no_unknown_warnings() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "-v".into(),
            "-s".into(),
            "rr".into(),
            "-a".into(),
            "10".into(),
            "--daemon".into(),
            "--log".into(),
            "access.log".into(),
            "-ul".into(),
            "socks5://:1081".into(),
            "-ur".into(),
            "socks5://proxy:1080".into(),
            "--rulefile".into(),
            "rules.txt".into(),
            "--ssl".into(),
            "cert.pem,key.pem".into(),
            "-b".into(),
            ".*\\.example\\.com".into(),
        ])
        .unwrap();
        let warnings = args.unknown_flag_diagnostics();
        assert!(warnings.is_empty());
    }

    #[test]
    fn test_scheduler_missing_value() {
        let result =
            PproxyArgs::parse(&["-l".into(), "socks5://127.0.0.1:1080".into(), "-s".into()]);
        assert!(result.is_err());
    }

    #[test]
    fn test_log_missing_value() {
        let result = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "--log".into(),
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn test_udp_listen_missing_value() {
        let result =
            PproxyArgs::parse(&["-l".into(), "socks5://127.0.0.1:1080".into(), "-ul".into()]);
        assert!(result.is_err());
    }

    #[test]
    fn test_udp_remote_missing_value() {
        let result =
            PproxyArgs::parse(&["-l".into(), "socks5://127.0.0.1:1080".into(), "-ur".into()]);
        assert!(result.is_err());
    }

    #[test]
    fn test_rulefile_missing_value() {
        let result = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "--rulefile".into(),
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn test_alive_missing_value() {
        let result =
            PproxyArgs::parse(&["-l".into(), "socks5://127.0.0.1:1080".into(), "-a".into()]);
        assert!(result.is_err());
    }

    #[test]
    fn test_ssl_missing_value() {
        let result = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "--ssl".into(),
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn test_block_missing_value() {
        let result =
            PproxyArgs::parse(&["-l".into(), "socks5://127.0.0.1:1080".into(), "-b".into()]);
        assert!(result.is_err());
    }

    #[test]
    fn test_parse_known_flags_pac_test_sys_reuse_get() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "--pac".into(),
            "/proxy.pac".into(),
            "--test".into(),
            "http://example.com".into(),
            "--sys".into(),
            "--reuse".into(),
            "--get".into(),
            "/index.html,body.txt".into(),
        ])
        .unwrap();
        assert!(args.system_proxy);
        assert!(args.reuse_port);
        let warnings = args.unknown_flag_diagnostics();
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    }

    #[test]
    fn test_verbose_level_single() {
        let args = PproxyArgs::parse(&["-l".into(), "http://:8080".into(), "-v".into()]).unwrap();
        assert_eq!(args.verbose_level, 1);
    }

    #[test]
    fn test_verbose_level_double() {
        let args = PproxyArgs::parse(&["-l".into(), "http://:8080".into(), "-vv".into()]).unwrap();
        assert_eq!(args.verbose_level, 2);
    }

    #[test]
    fn test_verbose_level_triple() {
        let args = PproxyArgs::parse(&["-l".into(), "http://:8080".into(), "-vvv".into()]).unwrap();
        assert_eq!(args.verbose_level, 3);
    }

    #[test]
    fn test_verbose_level_default_zero() {
        let args = PproxyArgs::parse(&["-l".into(), "http://:8080".into()]).unwrap();
        assert_eq!(args.verbose_level, 0);
    }

    #[test]
    fn test_verbose_level_max_of_multiple() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "http://:8080".into(),
            "-v".into(),
            "-vvv".into(),
        ])
        .unwrap();
        assert_eq!(args.verbose_level, 4);
    }

    #[test]
    fn test_has_args_true() {
        assert!(PproxyArgs::has_args(&["-l".into(), "http://:8080".into()]));
    }

    #[test]
    fn test_has_args_false_empty() {
        assert!(!PproxyArgs::has_args(&[]));
    }

    #[test]
    fn test_default_args() {
        let args = PproxyArgs::default_args();
        assert_eq!(args.local, vec!["http+socks4+socks5://:8080"]);
        assert!(args.remotes.is_empty());
        assert_eq!(args.verbose_level, 0);
        assert!(!args.debug);
        assert!(!args.daemon);
        assert!(!args.reuse_port);
        assert!(args.auth_timeout.is_none());
        assert!(!args.system_proxy);
    }

    #[test]
    fn test_default_args_translates() {
        let args = PproxyArgs::default_args();
        let output = super::super::translate::translate_pproxy_args(&args).unwrap();
        assert!(output.toml.contains("8080"));
        assert!(output.toml.contains("socks5") || output.toml.contains("http"));
        assert!(!output.has_unsupported());
    }

    #[test]
    fn test_parse_reuse_flag() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "--reuse".into(),
        ])
        .unwrap();
        assert!(args.reuse_port);
    }

    #[test]
    fn test_parse_auth_valid() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "--auth".into(),
            "3600".into(),
        ])
        .unwrap();
        assert_eq!(args.auth_timeout, Some(Duration::from_secs(3600)));
    }

    #[test]
    fn test_parse_auth_zero() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "--auth".into(),
            "0".into(),
        ])
        .unwrap();
        assert_eq!(args.auth_timeout, Some(Duration::from_secs(0)));
    }

    #[test]
    fn test_parse_auth_invalid_non_numeric() {
        let result = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "--auth".into(),
            "abc".into(),
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn test_parse_auth_overflow() {
        let result = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "--auth".into(),
            "9223372036854775808".into(),
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn test_parse_auth_negative_matches_argparse_integer() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "http://127.0.0.1:0".into(),
            "--auth".into(),
            "-1".into(),
        ])
        .unwrap();
        assert_eq!(args.auth_timeout, Some(Duration::ZERO));
    }

    #[test]
    fn test_parse_auth_missing_value() {
        let result = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "--auth".into(),
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn test_parse_sys_flag() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "socks5://127.0.0.1:1080".into(),
            "--sys".into(),
        ])
        .unwrap();
        assert!(args.system_proxy);
    }

    #[test]
    fn test_has_unknown_or_unsupported_with_unknown() {
        let args =
            PproxyArgs::parse(&["-l".into(), "http://:8080".into(), "--bogus".into()]).unwrap();
        assert!(args.has_unknown_or_unsupported());
    }

    #[test]
    fn test_has_unknown_or_unsupported_with_daemon() {
        let args =
            PproxyArgs::parse(&["-l".into(), "http://:8080".into(), "--daemon".into()]).unwrap();
        assert!(args.has_unknown_or_unsupported());
    }

    #[test]
    fn test_no_raw_flags_field() {
        let args = PproxyArgs::parse(&["-l".into(), "http://:8080".into()]).unwrap();
        assert!(args.known_unsupported.is_empty());
        assert!(args.unknown_flags.is_empty());
    }

    #[test]
    fn test_default_log_level_no_flags() {
        let args = PproxyArgs::parse(&["-l".into(), "http://:8080".into()]).unwrap();
        assert_eq!(args.default_log_level(), "info");
    }

    #[test]
    fn test_default_log_level_d_flag() {
        let args = PproxyArgs::parse(&["-l".into(), "http://:8080".into(), "-d".into()]).unwrap();
        assert_eq!(args.default_log_level(), "debug");
    }

    #[test]
    fn test_default_log_level_v_flag() {
        let args = PproxyArgs::parse(&["-l".into(), "http://:8080".into(), "-v".into()]).unwrap();
        assert_eq!(args.default_log_level(), "debug");
    }

    #[test]
    fn test_default_log_level_vv_flag() {
        let args = PproxyArgs::parse(&["-l".into(), "http://:8080".into(), "-vv".into()]).unwrap();
        assert_eq!(args.default_log_level(), "debug");
    }

    #[test]
    fn test_default_log_level_vvv_flag() {
        let args = PproxyArgs::parse(&["-l".into(), "http://:8080".into(), "-vvv".into()]).unwrap();
        assert_eq!(args.default_log_level(), "trace");
    }

    #[test]
    fn test_default_log_level_d_and_vv() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "http://:8080".into(),
            "-d".into(),
            "-vv".into(),
        ])
        .unwrap();
        assert_eq!(args.default_log_level(), "debug");
    }

    #[test]
    fn test_default_log_level_d_and_vvv() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "http://:8080".into(),
            "-d".into(),
            "-vvv".into(),
        ])
        .unwrap();
        assert_eq!(args.default_log_level(), "trace");
    }

    #[test]
    fn test_default_log_level_daemon_only_keeps_daemon_separate() {
        let args =
            PproxyArgs::parse(&["-l".into(), "http://:8080".into(), "--daemon".into()]).unwrap();
        assert!(args.daemon);
        assert!(!args.debug);
        assert_eq!(args.default_log_level(), "info");
    }

    #[test]
    fn test_default_log_level_d_still_works_with_daemon() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "http://:8080".into(),
            "-d".into(),
            "--daemon".into(),
        ])
        .unwrap();
        assert!(args.debug);
        assert_eq!(args.default_log_level(), "debug");
    }

    #[test]
    fn test_default_log_level_default_args() {
        let args = PproxyArgs::default_args();
        assert_eq!(args.default_log_level(), "info");
    }

    #[test]
    fn test_default_log_level_vvvv_saturates_to_trace() {
        for flag in ["-vvvv", "-vvvvv", "-vvvvvvvv"] {
            let args =
                PproxyArgs::parse(&["-l".into(), "http://:8080".into(), flag.into()]).unwrap();
            assert_eq!(
                args.default_log_level(),
                "trace",
                "flag {flag} should saturate to trace"
            );
        }
    }

    #[test]
    fn test_default_log_level_clustered_mixed_forms() {
        // `-dv` / `-vd` carry one debug + one verbose count -> debug.
        for flag in ["-dv", "-vd", "-ddv", "-vvd", "-dvv"] {
            let args =
                PproxyArgs::parse(&["-l".into(), "http://:8080".into(), flag.into()]).unwrap();
            assert!(args.debug, "flag {flag} should set debug");
            assert!(args.verbose_level >= 1, "flag {flag} should count verbose");
        }
        let dv = PproxyArgs::parse(&["-l".into(), "http://:8080".into(), "-dv".into()]).unwrap();
        assert_eq!(dv.default_log_level(), "debug");
        let vd = PproxyArgs::parse(&["-l".into(), "http://:8080".into(), "-vd".into()]).unwrap();
        assert_eq!(vd.default_log_level(), "debug");
        let dvv = PproxyArgs::parse(&["-l".into(), "http://:8080".into(), "-dvv".into()]).unwrap();
        assert_eq!(dvv.verbose_level, 2);
        assert_eq!(dvv.default_log_level(), "debug");
    }

    #[test]
    fn test_default_log_level_clustered_trace_forms() {
        // Three or more verbose counts via clustered/mixed flags -> trace.
        let dvvv =
            PproxyArgs::parse(&["-l".into(), "http://:8080".into(), "-dvvv".into()]).unwrap();
        assert_eq!(dvvv.verbose_level, 3);
        assert_eq!(dvvv.default_log_level(), "trace");

        let mixed = PproxyArgs::parse(&[
            "-l".into(),
            "http://:8080".into(),
            "-dv".into(),
            "-vv".into(),
        ])
        .unwrap();
        assert_eq!(mixed.verbose_level, 3);
        assert_eq!(mixed.default_log_level(), "trace");
    }

    #[test]
    fn test_default_log_level_repeated_flags_accumulate() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "http://:8080".into(),
            "-v".into(),
            "-v".into(),
            "-v".into(),
        ])
        .unwrap();
        assert_eq!(args.verbose_level, 3);
        assert_eq!(args.default_log_level(), "trace");

        let dd = PproxyArgs::parse(&["-l".into(), "http://:8080".into(), "-d".into(), "-d".into()])
            .unwrap();
        assert!(dd.debug);
        assert_eq!(dd.debug_level, 2);
        assert_eq!(dd.default_log_level(), "debug");
    }

    /// Table-driven arity test sourced from the checked-in baseline.
    /// Ensures that every value-taking option in the baseline correctly
    /// requires a value and fails when missing.
    #[test]
    fn test_baseline_value_arity() {
        // Each entry: (flag, expects_value)
        // "value" means the flag requires a following argument.
        let cases: &[(&[&str], bool)] = &[
            // Value-taking options (must have next arg)
            (&["-l", "http://:8080"], true),
            (&["-r", "http://proxy:8080"], true),
            (&["-ul", "socks5://:1081"], true),
            (&["-ur", "socks5://proxy:1080"], true),
            (&["--ssl", "cert.pem,key.pem"], true),
            (&["--pac", "/proxy.pac"], true),
            (&["--test", "http://example.com"], true),
            (&["--auth", "3600"], true),
            (&["--get", "/index.html,body.txt"], true),
            (&["-s", "rr"], true),
            (&["-a", "10"], true),
            (&["-b", ".*\\.example\\.com"], true),
            (&["--rulefile", "rules.txt"], true),
            (&["--log", "access.log"], true),
            // Boolean flags (no value needed)
            (&["-v"], false),
            (&["-d"], false),
            (&["--daemon"], false),
            (&["--sys"], false),
            (&["--reuse"], false),
        ];

        for (args_slice, expects_value) in cases {
            let raw: Vec<String> = args_slice
                .iter()
                .map(std::string::ToString::to_string)
                .collect();
            let result = PproxyArgs::parse(&raw);
            if *expects_value && raw.len() == 1 {
                // Single value-taking flag with no value should fail
                assert!(
                    result.is_err(),
                    "expected error for {args_slice:?} (missing value), got Ok"
                );
            } else {
                // Complete flag+value or boolean flag should succeed
                assert!(
                    result.is_ok(),
                    "expected Ok for {:?}, got Err: {:?}",
                    args_slice,
                    result.err()
                );
            }
        }
    }
}

#[cfg(test)]
mod strict_execution_parser_tests {
    use super::*;

    fn exec(raw: &[&str]) -> Result<ExecutionArgs, CompatError> {
        let args: Vec<String> = raw.iter().map(|s| (*s).to_string()).collect();
        PproxyArgs::parse_for_execution(&args)
    }

    fn lenient(raw: &[&str]) -> PproxyArgs {
        let args: Vec<String> = raw.iter().map(|s| (*s).to_string()).collect();
        PproxyArgs::parse(&args).expect("lenient parse must succeed")
    }

    fn run(raw: &[&str]) -> PproxyArgs {
        match exec(raw).expect("strict parse must succeed") {
            ExecutionArgs::Run(args) => *args,
            other => panic!("expected Run, got {other:?}"),
        }
    }

    fn err(raw: &[&str]) -> String {
        match exec(raw) {
            Err(error) => error.to_string(),
            Ok(other) => panic!("expected parse error for {raw:?}, got {other:?}"),
        }
    }

    #[test]
    fn unambiguous_long_abbreviations_match_upstream_names_only() {
        assert!(matches!(exec(&["--ver"]).unwrap(), ExecutionArgs::Version));
        assert!(matches!(exec(&["--v"]).unwrap(), ExecutionArgs::Version));
        assert!(matches!(exec(&["--h"]).unwrap(), ExecutionArgs::Help));

        assert!(run(&["--sy"]).system_proxy);
        assert!(run(&["--re"]).reuse_port);
        assert!(run(&["--r"]).reuse_port);
        assert_eq!(
            run(&["--a", "1"]).effective_auth_timeout(),
            std::time::Duration::from_secs(1)
        );
        assert_eq!(run(&["--te", "http://e/"]).test_target(), Some("http://e/"));
        assert_eq!(run(&["--test=http://e/"]).test_target(), Some("http://e/"));

        assert!(err(&["--l"]).contains("unknown option or positional argument '--l'"));
        assert!(!lenient(&["--l"]).unknown_flags.is_empty());
    }

    #[test]
    fn ambiguous_abbreviations_fail_before_actions() {
        for raw in [
            &["--s"][..],
            &["--s=x"][..],
            &["-h", "--s"][..],
            &["--version", "--s"][..],
            &["-h", "--s=x"][..],
            &["-s", "invalid", "--s"][..],
        ] {
            let message = err(raw);
            assert!(
                message.contains("ambiguous option"),
                "expected ambiguity for {raw:?}: {message}"
            );
        }
        let message = err(&["--s"]);
        assert!(message.contains("--ssl"), "{message}");
        assert!(message.contains("--sys"), "{message}");
    }

    #[test]
    fn ambiguous_option_redacts_explicit_value() {
        let message = err(&["--s=user:secret@proxy:1080"]);
        assert!(
            message.contains("ambiguous option: --s=****:****@proxy:1080"),
            "{message}"
        );
        assert!(!message.contains("user"), "leaked username in {message}");
        assert!(!message.contains("secret"), "leaked password in {message}");
    }

    #[test]
    fn strict_udp_listen_validates_host_shape() {
        for value in [
            "[a b]:80",
            "[::1]]:80",
            "[[::1]:80",
            "socks5://[a b]:80",
            "[proxy]:80",
        ] {
            let message = err(&["-l", "socks5://127.0.0.1:1080", "-ul", value]);
            assert!(
                message.contains("invalid udp-listen address"),
                "expected invalid udp-listen for {value:?}: {message}"
            );
        }

        let malformed_uri = err(&[
            "-l",
            "socks5://127.0.0.1:1080",
            "-ul",
            "socks5://user:p[a@host:1:2",
        ]);
        assert!(
            malformed_uri.contains("invalid udp-listen URI"),
            "{malformed_uri}"
        );
        assert!(!malformed_uri.contains("user:"), "{malformed_uri}");
        assert!(!malformed_uri.contains("p["), "{malformed_uri}");

        for value in [
            "",
            ":",
            ":0",
            "1081",
            "host:1081",
            "[::1]:1081",
            "socks5://:1081",
            "socks5://[::1]:1081",
        ] {
            assert!(
                exec(&["-l", "socks5://127.0.0.1:1080", "-ul", value]).is_ok(),
                "expected {value:?} to pass strict -ul validation"
            );
        }
    }

    #[test]
    fn explicit_arguments_are_rejected_on_no_value_options() {
        for raw in [
            &["--version=x"][..],
            &["--version=x", "-h"][..],
            &["-v=x"][..],
            &["-v="][..],
            &["--sys=x"][..],
            &["--re=x"][..],
        ] {
            let message = err(raw);
            assert!(
                message.contains("ignored explicit argument"),
                "expected ignored explicit argument for {raw:?}: {message}"
            );
        }
        assert!(err(&["--version=x"]).contains("'x'"));
        assert!(err(&["-v="]).contains("''"));
        // The earlier help action wins over a later ignored explicit arg.
        assert!(matches!(
            exec(&["-h", "--version=x"]).unwrap(),
            ExecutionArgs::Help
        ));
    }

    #[test]
    fn deferred_extras_do_not_preempt_actions() {
        assert!(matches!(
            exec(&["--version", "--bogus"]).unwrap(),
            ExecutionArgs::Version
        ));
        assert!(matches!(
            exec(&["--bogus", "--version"]).unwrap(),
            ExecutionArgs::Version
        ));
        assert!(matches!(
            exec(&["--help", "--bogus"]).unwrap(),
            ExecutionArgs::Help
        ));
        assert!(matches!(
            exec(&["-h", "--bogus"]).unwrap(),
            ExecutionArgs::Help
        ));
        assert!(matches!(exec(&["-h", "--"]).unwrap(), ExecutionArgs::Help));
        assert!(err(&["--", "-h"]).contains("unknown option or positional argument '-h'"));
        assert!(matches!(
            exec(&["--version", "-l"]).unwrap(),
            ExecutionArgs::Version
        ));
        assert!(matches!(
            exec(&["--version", "-s", "invalid"]).unwrap(),
            ExecutionArgs::Version
        ));
        assert!(matches!(
            exec(&["-h", "-s", "invalid"]).unwrap(),
            ExecutionArgs::Help
        ));
        assert!(matches!(
            exec(&["--version", "-l", "http://:0"]).unwrap(),
            ExecutionArgs::Version
        ));
    }

    #[test]
    fn sequential_validation_errors_preempt_later_actions() {
        assert!(err(&["-s", "invalid", "--version"]).contains("invalid choice"));
        assert!(err(&["-s", "invalid", "--help"]).contains("invalid choice"));
        assert!(err(&["-a", "x", "--version"]).contains("invalid int value"));
        assert!(err(&["-b", "[", "--version"]).contains("invalid -b value"));
        assert!(err(&["-b", "{[}", "--version"]).contains("block regex is invalid"));
        assert!(err(&["--auth", "abc", "--version"]).contains("not a valid integer"));
        assert!(err(&["-l", "bad", "--version"]).contains("invalid -l URI"));
    }

    #[test]
    fn short_forms_and_clusters_follow_argparse() {
        assert_eq!(run(&["-l=http://:0"]).local, vec!["http://:0".to_string()]);
        assert_eq!(run(&["-lhttp://:0"]).local, vec!["http://:0".to_string()]);
        assert_eq!(lenient(&["-l="]).local, vec![String::new()]);
        assert_eq!(run(&["-ul=1081"]).udp_listen, vec!["1081".to_string()]);
        assert!(err(&["-ul=%%garbage%%"]).contains("invalid udp-listen address"));
        for value in [
            "",
            ":",
            ":0",
            "1081",
            "host:1081",
            "[::1]:1081",
            "socks5://:1081",
        ] {
            assert_eq!(run(&["-ul", value]).udp_listen, vec![value.to_string()]);
        }
        for value in ["x", "host:bad", "::1", "[::1]", "65536"] {
            assert!(
                err(&["-ul", value]).contains("invalid udp-listen address"),
                "expected -ul rejection for {value:?}"
            );
        }
        assert!(err(&["-ulx"]).contains("unknown option or positional argument '-ulx'"));

        let parsed = run(&["-vd"]);
        assert!(parsed.debug);
        assert_eq!(parsed.verbose_level, 1);
        assert_eq!(parsed.debug_level, 1);

        let parsed = run(&["-vl", "http://:0"]);
        assert_eq!(parsed.verbose_level, 1);
        assert_eq!(parsed.local, vec!["http://:0".to_string()]);

        let parsed = run(&["-vdl", "http://:0"]);
        assert_eq!(parsed.verbose_level, 1);
        assert!(parsed.debug);
        assert_eq!(parsed.local, vec!["http://:0".to_string()]);

        let parsed = run(&["-vlhttp://:0"]);
        assert_eq!(parsed.verbose_level, 1);
        assert_eq!(parsed.local, vec!["http://:0".to_string()]);

        let parsed = run(&["-dl", "http://:0"]);
        assert!(parsed.debug);
        assert_eq!(parsed.local, vec!["http://:0".to_string()]);

        assert!(matches!(exec(&["-vh"]).unwrap(), ExecutionArgs::Help));
        assert!(matches!(exec(&["-hv"]).unwrap(), ExecutionArgs::Help));
        assert_eq!(run(&["-vvv"]).verbose_level, 3);
        assert_eq!(run(&["-vvvv"]).verbose_level, 4);

        let message = err(&["-u"]);
        assert!(message.contains("ambiguous option"), "{message}");
        assert!(message.contains("-ul"), "{message}");
        assert!(message.contains("-ur"), "{message}");

        // -ld x: the value option consumes the attached remainder as its
        // value, leaving the next token as a deferred positional extra.
        let parsed = lenient(&["-ld", "x"]);
        assert_eq!(parsed.local, vec!["d".to_string()]);
        assert_eq!(parsed.remotes, vec!["x".to_string()]);
        assert_eq!(parsed.strict_violations, vec!["x".to_string()]);
    }

    #[test]
    fn negative_numbers_are_values_but_other_dash_tokens_are_missing_values() {
        assert!(err(&["-l", "-1"]).contains("invalid -l URI"));
        assert!(err(&["-l", "-.5"]).contains("invalid -l URI"));
        assert_eq!(lenient(&["-l", "-1"]).local, vec!["-1".to_string()]);
        assert_eq!(lenient(&["-l", "-.5"]).local, vec!["-.5".to_string()]);
        assert_eq!(run(&["-a", "-1"]).alive.as_deref(), Some("-1"));
        assert!(run(&["--auth", "-1"]).effective_auth_timeout().is_zero());

        for raw in [&["-l", "-x"][..], &["-l", "-1."][..], &["-l", "--"][..]] {
            let message = err(raw);
            assert!(
                message.contains("-l requires a value"),
                "expected missing value for {raw:?}: {message}"
            );
        }
    }

    #[test]
    fn strict_execution_injects_default_listener_when_missing() {
        assert_eq!(
            run(&["-v"]).local,
            vec!["http+socks4+socks5://:8080".to_string()]
        );
        assert_eq!(
            run(&["-r", "socks5://proxy:1080"]).local,
            vec!["http+socks4+socks5://:8080".to_string()]
        );
        assert!(run(&["-ul", "1081"]).local.is_empty());
        assert_eq!(
            run(&["-l", "http://:0"]).local,
            vec!["http://:0".to_string()]
        );
    }

    #[test]
    fn migration_aliases_parse_leniently_but_fail_strict_execution() {
        let parsed = lenient(&[
            "--listen",
            "http://:0",
            "--remote",
            "socks5://127.0.0.1:1080",
            "--udp-listen",
            ":1081",
            "--udp-remote",
            "socks5://127.0.0.1:1080",
            "--log",
            "access.log",
            "-log",
            "second.log",
            "--rulefile",
            "rules.txt",
            "-rulefile",
            "other-rules.txt",
        ]);
        assert_eq!(parsed.local, vec!["http://:0".to_string()]);
        assert_eq!(parsed.remotes, vec!["socks5://127.0.0.1:1080".to_string()]);
        assert_eq!(parsed.udp_listen, vec![":1081".to_string()]);
        assert_eq!(parsed.log_values, vec!["access.log", "second.log"]);
        assert_eq!(parsed.rulefile_values, vec!["rules.txt", "other-rules.txt"]);
        assert!(parsed.strict_violations.contains(&"--listen".to_string()));

        for raw in [
            &["--listen", "http://:0"][..],
            &["--remote", "socks5://127.0.0.1:1080"][..],
            &["--udp-listen", ":1081"][..],
            &["--udp-remote", "socks5://127.0.0.1:1080"][..],
            &["--log", "access.log"][..],
            &["-log", "access.log"][..],
            &["--rulefile", "rules.txt"][..],
            &["-rulefile", "rules.txt"][..],
            &["--listen=http://:0"][..],
        ] {
            let message = err(raw);
            let token = raw[0].split('=').next().expect("token prefix");
            assert!(
                message.contains(token),
                "expected alias {token} in {message}"
            );
        }

        // Migration aliases match exactly; abbreviations are not resolved.
        assert!(
            err(&["--lis", "http://:0"]).contains("unknown option or positional argument '--lis'")
        );
        // An earlier action wins before deferred alias violations.
        assert!(matches!(
            exec(&["--listen", "baduri", "--version"]).unwrap(),
            ExecutionArgs::Version
        ));
    }

    #[test]
    fn strict_scheduler_rejects_migration_choices() {
        assert_eq!(run(&["-s", "fa"]).scheduler.as_deref(), Some("fa"));
        assert!(err(&["-s", "first_available"]).contains("invalid choice"));
        let parsed = lenient(&["-s", "first_available"]);
        assert_eq!(parsed.scheduler.as_deref(), Some("first_available"));
        assert_eq!(
            parsed.strict_violations,
            vec!["-s first_available".to_string()]
        );
    }

    #[test]
    fn strict_errors_redact_credentials() {
        let messages = [
            err(&["--sys=user:secret@proxy:1080"]),
            err(&["--auth", "user:secret@proxy:1080"]),
            err(&["-s", "user:secret@proxy:1080"]),
            err(&["-a", "user:secret@proxy:1080"]),
        ];
        for message in messages {
            assert!(message.contains("****"), "expected redaction in {message}");
            assert!(!message.contains("user"), "leaked username in {message}");
            assert!(!message.contains("secret"), "leaked password in {message}");
        }
    }
}

#[cfg(test)]
mod auth_reuse_advisory_tests {
    use super::*;

    #[test]
    fn advisory_names_default_scope_and_escape_hatches() {
        let args = PproxyArgs::parse(&["-l".into(), "socks5://127.0.0.1:1080".into()]).unwrap();
        let advisory = args.auth_reuse_advisory();
        assert!(advisory.contains("30 days"), "{advisory}");
        assert!(advisory.contains("2592000"), "{advisory}");
        assert!(advisory.contains("source IP"), "{advisory}");
        assert!(
            advisory.contains("shared across"),
            "must name cross-listener sharing: {advisory}"
        );
        assert!(advisory.contains("process-global"), "{advisory}");
        assert!(advisory.contains("--auth 0"), "{advisory}");
        assert!(advisory.contains("[listeners.auth]"), "{advisory}");
        assert!(
            advisory.contains("effective for this process: 2592000s"),
            "omitted --auth must report the 30-day default: {advisory}"
        );
        // The advisory is static text: it never echoes listener URIs or
        // credentials.
        assert!(!advisory.contains("socks5://"), "{advisory}");
        assert!(!advisory.contains(":1080"), "{advisory}");
    }

    #[test]
    fn advisory_reports_explicit_auth_interval() {
        let args = PproxyArgs::parse(&[
            "-l".into(),
            "http://user:secret@127.0.0.1:8080".into(),
            "--auth".into(),
            "0".into(),
        ])
        .unwrap();
        let advisory = args.auth_reuse_advisory();
        assert!(
            advisory.contains("effective for this process: 0s"),
            "--auth 0 must be reported as the effective interval: {advisory}"
        );
        assert!(!advisory.contains("secret"), "{advisory}");
        assert!(!advisory.contains("user"), "{advisory}");
        assert!(!advisory.contains("127.0.0.1"), "{advisory}");
    }
}
