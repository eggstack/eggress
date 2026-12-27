# Migrating from pproxy to Eggress

Eggress provides a pproxy compatibility layer that translates common pproxy invocations and URI shapes into native Eggress configuration. It is a migration surface, not strict full drop-in parity.

The compatibility oracle is pinned to `pproxy==2.7.9` at commit
`09d4752f17ed6787e1a073c93980eec019887ee3`. Per-feature compatibility truth
lives in the canonical manifest
(`docs/parity/pproxy_capability_manifest.toml`) and the maintained human
matrix (`docs/parity/PPROXY_PRACTICAL_COMPATIBILITY_MATRIX.md`). This guide
describes migration mechanics and important boundaries only; it does not
maintain a second exhaustive supported/unsupported inventory. Where a feature
example is needed below, consult the matrix/manifest for the authoritative
status.

### Python migration

Install the `eggress` distribution from PyPI (the primary Python path).
`from eggress import pproxy` is the explicit migration-helper path. For a
bounded top-level `pproxy` import, additionally install the optional
`eggress-pproxy-compat` distribution from a repository checkout
(`pip install ./python-pproxy-compat`). Uninstall upstream `pproxy` first
because it owns the same import namespace as the compatibility distribution.

### CLI-only migration

Users replacing a `pproxy` command on a host can install the standalone
release binaries and receive both executables at one version (see
[INSTALLATION.md](INSTALLATION.md)):

```bash
curl -fsSL https://github.com/eggstack/eggress/releases/latest/download/install.sh | bash
```

```text
eggress
pproxy
```

The direct `pproxy` facade (`pproxy -l ... -r ...`) remains the closest
command-line replacement path; it stays flat and never gains nested
Eggress-native subcommands. The nested native migration tooling lives only
under `eggress`:

```bash
eggress pproxy translate -- ...
eggress pproxy check -- ...
eggress pproxy run -- ...
```

## Quick Start

### Translate pproxy arguments to Eggress TOML

```bash
eggress pproxy translate -- -l socks5://127.0.0.1:1080 -r http://proxy:8080
```

### Check compatibility of pproxy arguments

```bash
eggress pproxy check -- -l socks5://127.0.0.1:1080 -r http://proxy:8080
```

### Run directly from pproxy-style arguments

```bash
eggress pproxy run -- -l socks5://127.0.0.1:1080 -r http://proxy:8080
```

## URI and chain mechanics

pproxy URIs follow `scheme://[user:pass@]host:port[+tls][?rule=regex]`, and
multi-hop chains join hops with `__` (double underscore, left-to-right with
the first hop nearest). Semicolon and comma are rejected with a structured
diagnostic suggesting `__`.

The translator accepts the common listener/upstream URI shapes (HTTP,
SOCKS4/4a, SOCKS5, Shadowsocks, Trojan, direct, H2/WS/raw fixed-target forms,
and reverse `bind`/`listen`/`backward`/`rebind` with `+in`) and lowers them to
native `[[listeners]]` / `[[upstreams]]` TOML. Role support (listener vs
upstream), TLS modifiers, and optional transports differ per scheme; see the
[compatibility matrix](parity/PPROXY_PRACTICAL_COMPATIBILITY_MATRIX.md) and
the [capability manifest](parity/pproxy_capability_manifest.toml) for the
authoritative per-scheme status rather than a duplicated table here.

### Examples

```bash
# Local SOCKS5 proxy on port 1080
-l socks5://127.0.0.1:1080

# Local HTTP proxy with authentication
-l http://admin:secret@0.0.0.0:8080

# Upstream through HTTP proxy
-r http://proxy.example:8080

# Upstream through SOCKS5 with TLS
-r socks5+tls://secure-proxy:1080

# Trojan upstream
-r trojan://password@server:443

# Chain: SOCKS5 through HTTP then SOCKS5
-r http://proxy1:8080 -r socks5://proxy2:1080
```

### Listener credentials and `--auth`

Listener credentials belong to the listener URI. pproxy's documented form is the
fragment (`-l http://0.0.0.0:8080#user:pass`); Eggress also accepts userinfo
(`-l http://user:pass@0.0.0.0:8080`). The translator emits `[listeners.auth]`
from those credentials whether or not `--auth` is present, so `--auth` is **not**
what turns authentication on.

`--auth SECONDS` is the source-IP re-authentication **reuse interval** for
credentials that came from the listener URI. The pproxy default is `2592000`
seconds (30 days), including when the flag is omitted. Reuse is process-global,
keyed only by client IP, and shared across every credentialed compatibility
listener; compatibility startup prints one warning that names the default, the
IP-only key, and the shared cache.

Migration choices:

- keep pproxy behavior: rely on the URI credentials and the default 30-day
  reuse interval, and bind to loopback or a trusted network;
- tighten reuse: pass `--auth 0` so clients re-authenticate per connection;
- remove reuse entirely: migrate to native `[listeners.auth]`, which verifies
  every connection and has no IP-keyed cache.

## Common pproxy Commands -> Eggress Equivalents

### pproxy

```bash
python3 -m pproxy -l socks5://127.0.0.1:1080 -r http://proxy:8080
```

### Eggress (pproxy-compatible)

```bash
eggress pproxy run -- -l socks5://127.0.0.1:1080 -r http://proxy:8080
```

### Eggress (native TOML)

```toml
version = 1

[[listeners]]
name = "local"
bind = "127.0.0.1:1080"
protocols = ["socks5"]

[[upstreams]]
id = "upstream"
uri = "http://proxy:8080"

[[upstream_groups]]
id = "chain"
scheduler = "first-available"
members = ["upstream"]
fallback = "reject"

[[rules]]
id = "default"
any = true
upstream_group = "chain"
```

## Compatibility boundaries (summary)

Native Eggress capability does not automatically imply exact pproxy
compatibility. The matrix/manifest record the authoritative per-feature tier;
the notes below call out the boundaries users most often misread:

- **Trojan** — client (upstream) and server (listener) roles are both
  implemented; see `uri.scheme_trojan` in the manifest.
- **`--daemon`** — supported with a warning on Linux (safe re-exec after
  validation); the `pproxy-daemon` feature is compiled into the default build.
  Reduced and non-Linux builds fail closed with a structured diagnostic. It is
  distinct from `-d`/debug.
- **`--sys`** — supported with a warning in compatibility mode: after
  listeners bind, the runtime applies the selected local SOCKS5 (or HTTP
  fallback) listener through the existing system-proxy backend and restores
  prior settings on shutdown or failed startup.
- **`-d`, `-v`, `--ssl`, `-b`, `--reuse`, `--pac`, `--get`, `--auth`,
  `--test`** — parsed with compatibility or native-equivalent semantics
  (tracing defaults, TLS config, reject rules, `SO_REUSEPORT`, admin
  PAC/static content, bounded source-IP auth reuse with a 30-day default,
  in-process upstream test). `--auth` changes only the reuse interval, not
  whether authentication happens. See `cli.*` entries in the manifest for the
  exact tier.
- **SSH** — upstream-only; listeners are refused. Compiled into the default
  build via `ssh`. Host-key acceptance is warning-bearing to match pproxy's
  permissive behavior.
- **H3/QUIC** — compiled into the default build via `quic`; `h3://` is HTTP/3
  CONNECT and `quic+http://` is raw QUIC streams. Listeners require
  certificate/key material; UDP association mode is an explicit unsupported
  composition.
- **Shadowsocks legacy/SSR** — modern AEAD remains the recommended path and
  the native default. Legacy stream ciphers and OTA are compiled in via
  `legacy-crypto`, now covering the full 2.7.9 inventory including
  `cast5-cfb`, `idea-cfb`, `rc2-cfb` and `seed-cfb`; SSR TCP framing plus the
  six built-in plugins are compiled in via `pproxy-legacy`. pproxy 2.7.9 has
  no SSR-over-UDP path and loads no external or SIP003 plugins, so the closed
  built-in set is the entire surface: those were withdrawn as claimed gaps
  from the pinned source, not excluded.
- **Platform boundaries** — Linux `redir://` and Unix `unix://` apply where
  the OS facility exists; macOS `pf://` original-destination recovery is
  implemented through `DIOCNATLOOK` and gated on privileged `/dev/pf` access,
  with macOS-hardware verification outstanding (`platform_limited`). Listener
  topology is not hot-reloaded; routing/upstreams may be replaced atomically.

The default `full` feature group is the parity build: it enables every
protocol family above. `--no-default-features --features slim` drops ssh,
quic, SSR framing, legacy ciphers and daemonization when a smaller binary
matters more than parity.

Unsupported transports or roles fail with structured, actionable diagnostics
rather than silent fallback.

## Exit Codes

Eggress pproxy subcommands use granular exit codes to indicate failure classes:

| Code | Name | Meaning |
|------|------|---------|
| 0 | `success` | Command succeeded |
| 1 | `runtime_failure` | Runtime error (e.g. JSON serialization failure) |
| 2 | `cli_parse_error` | CLI argument parsing failed (unknown flags, bad syntax) |
| 3 | `config_validation` | Translated config failed validation |
| 4 | `bind_failure` | Could not bind to listen address |
| 5 | `unsupported_feature` | An unsupported pproxy feature was encountered |
| 6 | `platform_missing` | Required OS capability not available (e.g. Linux-only feature) |
| 7 | `external_dependency` | External dependency required but unavailable |
| 130 | `interrupted_by_sigint` | Process interrupted by SIGINT |
| 143 | `terminated_by_sigterm` | Process terminated by SIGTERM |

pproxy uses a generic exit code of `1` for all failures. Eggress provides
differentiated codes to enable scripted error handling.

`eggress pproxy check` exits 0 when it produces a compatibility report
(including findings and unsupported features), 2 for a parser/validation
error, 3 when translation fails, 5 when the execution gate is blocked, and 1
when JSON serialization fails.

## The `--json` Flag

The `pproxy check` subcommand accepts `--json` for machine-readable output:

```bash
eggress pproxy check --json -- -l socks5://127.0.0.1:1080 -r http://proxy:8080
```

The JSON output includes:

- `tier` — overall compatibility tier using the canonical five-level
  vocabulary (`drop_in`, `compatible_with_warning`, `native_equivalent`,
  `intentional_non_parity`, `unsupported`; see
  `docs/parity/README.md`)
- `diagnostics` — array of structured diagnostic objects (see below)
- `features` — per-feature info with name, tier, and diagnostic code
- `raw_args` — the original pproxy-style arguments
- `parsed_uris` — parsed listener and remote URIs (redacted)

The `route explain` and `upstream test` subcommands also support `--json`.

## Structured Diagnostics

When pproxy features are encountered during translation, eggress produces
structured diagnostics with stable codes, optional tier classification, and
actionable suggestions. Each diagnostic carries:

- `code` — stable `DiagnosticCode` (e.g. `unsupported_protocol`, `invalid_cipher_method`)
- `feature_id` — the pproxy feature name, if applicable
- `tier` — compatibility tier from the canonical five-level vocabulary
- `message` — human-readable description
- `suggestion` — eggress-native alternative, if one exists

Example diagnostic codes (non-exhaustive; the manifest is authoritative):

| Code | Example trigger |
|------|----------------|
| `unsupported_protocol` | `ssh://` as listener, or unrecognized scheme |
| `unsupported_flag` | `--daemon` in a build without the feature, unknown flags |
| `unsupported_security_sensitive_legacy_feature` | SSR URIs (`ssr://`) in a build without `pproxy-legacy` |
| `invalid_cipher_method` | Legacy stream cipher without `legacy-crypto` |
| `invalid_uri_syntax` | Malformed URI or argument list |
| `invalid_chainComposition` | Conflicting protocol chain |
| `missing_target` | No `-l` argument provided |
| `missing_credential` | URI requires password but none given |
| `bind_failure` | Could not bind to address (port in use) |
| `privilege_capability_missing` | Linux-only feature on macOS |
| `external_dependency_missing` | Required external tool not found |

Diagnostics are produced by the `StructuredDiagnostic` type in the internal
`eggress-pproxy-compat` crate and are serializable to JSON. The Rust crate is
not a separate Python distribution.

The pproxy 2.7.9 CLI argument shapes are preserved: `--pac` takes a path,
`--test` takes a URL, and repeatable `--get` takes `PATH,FILE` values. The
translator consumes these values before processing positional arguments.
`--get` serves the supplied file as native admin static content; malformed or
unreadable values fail closed.

## Parity Tiers

When you run `eggress pproxy check`, it reports a tier from the canonical
five-level vocabulary (`drop_in`, `compatible_with_warning`,
`native_equivalent`, `intentional_non_parity`, `unsupported`). Tier
semantics are defined in `docs/parity/README.md` and enforced by
`eggress-pproxy-compat::tier`; this guide does not maintain a separate tier
table.

## Credential Handling

- Credentials in generated TOML are stored in plaintext (config file only)
- Credentials are **never** printed in warnings or error messages
- The `--annotate` flag adds comments but still redacts credentials in warnings

## Troubleshooting

### "unsupported protocol" error

Check the [compatibility matrix](parity/PPROXY_PRACTICAL_COMPATIBILITY_MATRIX.md)
for the scheme/role inventory; common listener/upstream schemes include
`http`, `socks4`, `socks5`, `trojan`, Shadowsocks AEAD, direct, and the
H2/WS/raw/SSH/SSR forms, all compiled into the default build.

### "no local listener specified"

You must provide at least one `-l` argument.

### Generated TOML doesn't validate

Run `eggress pproxy translate` and pipe to `eggress --config /dev/stdin` to test.
