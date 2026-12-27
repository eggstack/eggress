# Eggress URI Grammar

> Status: Native grammar. Shared lexical primitives (`eggress-uri::syntax`)
> are reused by the pproxy compatibility grammar, but the grammars stay
> separate: `shared lexical primitives != shared grammar`. Compatibility-only
> constructs (`+in`, `bind`/`listen`/`backward`/`rebind`, `https`, `direct`,
> `redir`, `echo`, plugins, fragments, fixed targets, rule files) never enter
> the native AST.

## Grammar

```
proxy_chain = hop ( '__' hop )*
hop = protocols '://' [credentials '@'] endpoint [ '?' query ] [ '/' plugins ] [ '#' auth_prefix ] [ '@' local_bind ]
protocols = protocol ( '+' protocol )*   -- 'tls' in the list sets hop.tls; Trojan and QUIC/H3 own TLS
protocol = 'http' | 'httponly' | 'socks4' | 'socks4a' | 'socks5'
         | 'shadowsocks' | 'ss' | 'ssr' | 'trojan'
         | 'h2' | 'h3' | 'quic' | 'ws' | 'wss'
         | 'raw' | 'tunnel' | 'ssh' | 'unix'
endpoint = host ':' port | '[' ipv6 ']' ':' port
host = hostname | ipv4 | ipv6-literal (bracketed)   -- empty hosts rejected for proxy hops
credentials = username ':' password
trojan_credentials = password
query = param ( '&' param )*
param = 'rule' '=' value | 'sni' '=' value | 'insecure' | 'insecure=true'
plugins = name ( ',' name )*
```

Canonical names (`ProtocolSpec::canonical_name`): `http`, `httponly`,
`socks4`, `socks5`, `shadowsocks`, `ssr`, `trojan`, `h2`, `h3`, `quic`,
`ws`, `raw`, `ssh`, `unix`. Aliases: `socks4a`→`socks4`, `ss`→`shadowsocks`,
`wss`→`ws` (WebSocket), `tunnel`→`raw`.

Rules: `__` separates hops (`___` rejected as duplicate separator);
`+` stacks protocols within a scheme; userinfo separator is the last
unbracketed `@`; credentials are percent-decoded; SSH defaults to port 22;
port 0 rejected (except Unix); unmatched brackets fail closed. The `quic` and
`h3` transport protocols are only supported at hop 0; a later hop is rejected
at chain validation. Trojan and QUIC/H3 hops own their TLS layer: `+tls` is
accepted without adding a second handshake.

## Query parameters

`?rule=<value>` selects a routing rule for the hop.

`?sni=<value>` sets the hop's TLS SNI/verification server name override
(`ProxyHopSpec::server_name`), defaulting to the endpoint host when absent.

`?insecure` (equivalently `?insecure=true`) marks the hop as an explicit
certificate-verification bypass: the TLS peer certificate for that hop is not
validated. It is reachable from configuration, not only from the API —
`eggress-cli` and `eggress-runtime` compile the `insecure-tls` feature
unconditionally. Configuration compilation warns once per upstream that
selects it, naming the upstream id plus the affected hop indexes and protocols
only (never endpoints, credentials, or the source URI), before any chain
executes. For Trojan and QUIC/H3 hops the protocol/transport owns TLS, so
`?insecure` is valid without `+tls`; Trojan fails closed with an explicit error
when no insecure verifier is available instead of falling back to verified TLS,
and a `tls_override` combined with `?insecure` is rejected. Insecure QUIC/H3
hops additionally require the `insecure-quic` build feature and are rejected at
config compile by default. A verification, build, or root-load failure never
falls back to this mode: the hop either verifies or fails closes.

## Example URI Format

```
socks5://user:pass@upstream:1080
http://proxy:8080
socks4://proxy:1080
http+socks4+socks5://:8080
socks5://hop1:1080__http://hop2:8080
http://[::1]:8080
http://[2001:db8::1]:1080
http://proxy:8080?rule=regex
http+tls://proxy:443
socks5+tls://proxy:1080?insecure
shadowsocks://aes-256-gcm:secret@proxy:8388
trojan://password@proxy:443
```

## Redaction

`RedactedUri::Display` and `redact_proxy_uri` mask every credential-bearing
part of a URI: userinfo becomes `****:****@` or `****@` (including schemeless
`user:pass@host` tokens), and any `#fragment` (`auth_prefix`) becomes `#****`
with everything after the first `#` dropped. Display redaction never leaks
fragment credentials even when no userinfo is present.
