# eggress-uri

`crates/eggress-uri/`

URI parser for native proxy chains. The pproxy compatibility crate has its own
typed AST because pproxy's grammar deliberately differs from native URI
configuration.

## Key Types

| Type | Description |
|---|---|
| `ProxyChainSpec` | A complete proxy chain: one or more `ProxyHopSpec` entries joined by `__` |
| `ProxyHopSpec` | A single hop: protocol(s), endpoint, credentials, TLS flag, rule, local bind |
| `ProtocolSpec` | Protocol identifier within a hop (e.g., `socks5`, `http`, `ss`) |
| `EndpointSpec` | `host:port` endpoint specification (`ssh://host` defaults to port 22) |
| `CredentialSpec` | `user:password` credentials (may be absent) |
| `RedactedUri` | Wrapper that redacts credentials in `Display` output |

## Native URI Grammar

```
protocol+protocol://user:password@host:port?rule#local
    hop1    __    hop2://...
```

- `+` separates multiple protocols within a single hop (e.g., `socks5+tls`)
- `h3` selects HTTP/3 CONNECT over QUIC; `quic+http` selects raw QUIC carrying
  HTTP. These protocols are compiled into the default build (`quic`).
- `__` separates proxy hops in a chain
- A hop separator must contain exactly two underscores; repeated separators
  such as `___` are rejected.
- URI endpoint ports must be in `1..=65535`. Port `0` is reserved for TOML
  listener binds where the operating system assigns a port.
- SSH upstreams accept the pproxy-compatible shorthand `ssh://host` and use
  port 22; explicit ports remain preferred in configuration.
- `?` introduces route rule expressions
- `#` introduces local bind address

## pproxy compatibility grammar

```text
scheme[+scheme...][+tls|+ssl|+in...]://[cipher-or-userinfo@]netloc[/@localbind][,plugin...][?rules][#auth]
```

The compatibility parser retains protocol tokens, modifiers, raw input,
fragment authentication, local binding, brace-delimited fixed targets, ordered
plugin metadata, and raw rule suffixes. Unknown plugin names fail parsing;
the six pproxy SSR plugins execute only in the feature-gated compatibility
path. Combined
`http+socks4+socks5://:8080` listeners translate to one listener with three
protocol detectors. Unsupported fields produce explicit diagnostics after
parsing.

## Key Functions

| Function | Description |
|---|---|
| `parse_proxy_chain(uri)` | Parse a full chain URI into `ProxyChainSpec` |

## Security

- `RedactedUri` replaces credentials with `****` in display output
- Credentials are never logged by any crate that holds a `ProxyChainSpec`
- SSH credentials use `user:password@host[:port]`; a password beginning with
  `:` denotes a private-key path in the optional compatibility transport.

## Dependencies

None — this is a foundational crate.

See [overview.md](overview.md) for context.
