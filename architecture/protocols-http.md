# eggress-protocol-http -- HTTP/1.1 CONNECT, Forward Proxy, H2 CONNECT

HTTP protocol family: server-side CONNECT accept, client-side CONNECT,
absolute-form forward proxying with origin-form conversion, and HTTP/2
CONNECT with a connection pool. Detection (`HttpDetector`) distinguishes
proxy-usable HTTP from other protocols by method/response shape.

## Module map

| File | Role | Key lines |
|---|---|---|
| `request_head.rs` | `read_request_head`: the byte-at-a-time request-head loop both request paths run, with `HeaderLineBound` carrying the one-line difference between them | `MAX_HEAD_SIZE` (:12), `MAX_HEADER_LINES` (:15), `HeaderLineBound` (:25), `read_request_head` (:53) |
| `connect/server.rs` | `handle_connect`: bounded CONNECT head, Basic auth constant-time compare, 200/407 | `handle_connect` (:40), `read_connect_request` (:86), `parse_authority` (:142), `parse_basic_auth` (:225) |
| `connect/client.rs` | `http_connect`: CONNECT authority/request via `eggfetch-http-connect`, local byte-preserving reply parse; `validate_credentials` rejects control chars | `HttpConnectLimits`, `validate_credentials`, `http_connect`, `parse_status_code` (compat helper); private: `connect_target` (Eggress validation adapter), `build_connect_request`, `map_connect_error`, `parse_status_from_bytes`, `read_response_status` (intentionally local, Outcome B) |
| `forward/server.rs` | Absolute-to-origin form, hop-by-hop filter, body framing, chunk caps, informational bound | `BodyCopyLimits` (:7), `determine_request_body_kind` (:270), `filter_hop_by_hop` (:394), `forward_response` (:642), `forward_request` (:841), `parse_header_line` (:1042) |
| `h2_connect.rs` | H2 CONNECT client/server/relay; `H2ConnectionPool`/`H2PoolRegistry` keyed by endpoint + SHA-256 cred hash; `H2_PROTOCOL_METRICS` | `h2_connect_relay` (:169), `H2PoolKey` (:443), `H2ConnectionPool` (:552), `h2_connect_client_pooled_in_registry` (:885) |
| `detect.rs` | `HttpDetector`: confidence 100 for methods, 95 for responses | `HttpDetector` (:7), `HTTP_METHODS` (:9) |
| `error.rs` | `HttpError` with `status_code()` mapping | `HttpError` (:3), `status_code` (:82) |
| `connect/test_server.rs` | Synthetic CONNECT proxy (Success/AuthRequired/Forbidden/MalformedStatus/SlowResponse/HeadersTooLarge) | `ProxyMode` (:7) |
| `connect/mod.rs`, `forward/mod.rs` | Re-export shims for the `connect` / `forward` submodules | — |

## Public API surface

Re-exported from `lib.rs` (:12-27): `handle_connect`, `ConnectRequest`,
`http_connect`, `validate_credentials`, `HttpConnectLimits`,
`build_origin_request`, `copy_request_body`, `determine_request_body_kind`,
`filter_hop_by_hop`, `forward_request`/`forward_request_stream`,
`forward_response`, `has_unsupported_expectation`, `BodyCopyLimits`, `BodyCopyReport`,
`ForwardRequest`, `ForwardResponse`, `ForwardResponseReport`, `ForwardResult`, `RequestBodyKind`,
`h2_connect_client`, `h2_connect_client_pooled`,
`h2_connect_client_pooled_in_registry`, `h2_connect_relay`,
`H2ConnectError`, `H2PoolGuard`, `H2PoolKey`, `H2PoolRegistry`, `H2PoolStats`,
`H2ProtocolMetrics`, `H2StreamRead`, `H2StreamWrite`,
`H2_POOL_REGISTRY`, `H2_PROTOCOL_METRICS`, `HttpDetector`, `HttpError`.

## Wire format

### CONNECT request (client-to-proxy)

```
CONNECT host:port HTTP/1.1\r\n
Host: host:port\r\n
[Proxy-Authorization: Basic <base64(user:pass)>\r\n]
\r\n
```

Outbound authority comes from `eggfetch_http_connect::ConnectTarget`
(constructed after a local Eggress validation adapter preserves the
narrower accepted domain: empty hosts and request-line splitting bytes —
controls, DEL, space, plus `:`, `@`, `/` in domains — fail closed before
any wire bytes) so the request line and `Host` agree. Domains/IPv4 render
as `host:port`; IPv6 renders bracketed as `[addr]:port`. Outbound request
framing is owned by `encode_connect_request()` (request line, generated
`Host`, `Proxy-Authorization` placement, CRLF framing, unsafe-header
rejection; compatibility-unbounded head bound preserving the pre-migration
absence of an adapter-imposed size cap). Credential
acceptance stays an Eggress contract: `validate_credentials()` permits
`:` in usernames (the upstream `basic_auth_value()` helper rejects them),
so the `Basic` value is encoded locally with the established
`username:password` Base64 semantics and passed pre-encoded. Credentials
are validated before the request is built and never appear in errors.

Server limits: head <= 32 KiB (`MAX_HEAD_SIZE`, :10), headers <= 128
(`MAX_HEADER_LINES`, :13). Authority (`:177`): `host:port`, `[ipv6]:port`;
domain-only without a port implies the default CONNECT port 443
(`DEFAULT_CONNECT_PORT`).

### Client-side CONNECT response limits (`HttpConnectLimits` defaults)

| Limit | Default | Counts |
|---|---|---|
| `max_status_line` | 1024 B | Status-line bytes before CRLF |
| `max_headers_bytes` | 32 KiB | Total response-head bytes |
| `max_header_count` | 100 | Actual header fields only (status line and terminal empty line excluded) |

Response parsing is byte-preserving: only the status line must be UTF-8;
header values may carry obs-text bytes without failing the tunnel.
Read-ahead bytes after `\r\n\r\n` stay buffered in the returned
`BoxStream`.

Status mapping: 200-299 success, 407/403/502/504 to typed errors,
other codes `UnexpectedStatus`.

Ownership note: outbound H1 CONNECT authority/request framing is owned
by `eggfetch-http-connect 0.2.0` (crates.io; workspace MSRV is 1.89 and
Base64 is 0.23 to match it). Response parsing intentionally remains
local (Outcome B): `HttpConnectLimits::max_headers_bytes` accounts the
total head while reading and header lines are counted without shape
validation, which the upstream `ConnectResponseLimits` accounting
(per-line cap plus aggregate field-bytes sum, `name: value` shape
required) cannot reproduce exactly. No `eggfetch-core` dependency
exists and no Eggfetch types leak into the public surface. H2 CONNECT
ownership is unchanged. The reverse `connect_jump` compatibility shim
(`eggress-protocol-reverse`) keeps its distinct keep-alive CONNECT
framing and 200-only policy under the frozen reverse semantics.

### Forward request

`build_origin_request` (:428) converts `GET http://host:port/path HTTP/1.1`
to `GET /path HTTP/1.1`, strips hop-by-hop headers, appends `Connection:
close`. `Proxy-Authorization` removed at parse time (:911).

### Forward response

Response head bounded at 32 KiB (`MAX_RESPONSE_HEAD_SIZE`, :342), headers
<= 128 lines (:349). Informational (1xx except 101) capped at 8
(:346). 101 returns `UpgradeUnsupported`.

### Body limits

Request-side (`BodyCopyLimits` defaults): chunk-size-line 1024 B, chunk-size
64 MiB, decoded-body 64 MiB, trailer-line 8192 B, trailers 32 KiB.
Response-side constants: `MAX_RESPONSE_CHUNK_SIZE` 64 MiB (:352),
`MAX_TRAILER_BYTES` 64 KiB (:356).

### H2 CONNECT

`h2_connect_relay` (:168): bidirectional H2-to-TCP relay. Drain timeout
`H2_RELAY_DRAIN_TIMEOUT` = 5s (:23). `H2StreamWrite` (:89) implements
capacity-aware `AsyncWrite`.

## How it works

### Accept flow (CONNECT)

1. `handle_connect` (:35) reads head byte-by-byte until `\r\n\r\n` or limit.
2. Validates HTTP/1.0 or HTTP/1.1 (:140). Parses authority via `parse_authority`
   (:168). If auth required, verifies via `subtle::ConstantTimeEq` (:47-49);
   sends 407 on mismatch. Writes `200 Connection Established\r\n\r\n` and
   returns the upgraded stream.

### Forward flow

1. `forward_request` (:846) reads absolute-form request.
2. `parse_absolute_uri` (:981) extracts target and path.
3. `determine_request_body_kind` (:269) resolves framing; rejects TE+CL,
   conflicting CL, non-chunked TE. Body copied via `copy_request_body` (:45).
4. `forward_response` (:647) reads upstream, filters hop-by-hop, writes to
   client. Returns `ForwardResult` with `upstream_alive`/`client_should_close`.

### H2 connect flow

1. `h2_connect_client` (:372): H2 handshake + CONNECT with optional Basic auth.
2. `h2_connect_client_pooled` (:869): acquires from pool or creates new.
   Pool key includes SHA-256 of credentials (:477-490); the
   `..._in_registry` variant takes an explicit registry for chain-scoped
   pooling.
3. `H2PoolGuard` (:832) releases on drop.
4. `h2_connect_relay` (:169): domain targets checked against DNS rebinding;
   IP literals connect directly (NOT a policy boundary, see :152-166).

## Error and failure model

`HttpError` maps to HTTP status codes via `status_code()` (:error.rs:82):
400 for malformed/invalid framing, 403/407 for auth, 417 for expectation,
431 for header limits, 500 for other, 501 for upgrade, 502 for upstream/
connection errors, 504 for timeout. `H2ConnectError` adds `PoolExhausted`
and `DnsRebinding`.

## Security notes

| Resource | Limit | Enforced at |
|---|---|---|
| CONNECT head | 32 KiB | `read_connect_request` (:81) |
| CONNECT headers | 128 lines | `read_connect_request` (:110) |
| Forward req/resp head | 32 KiB | `:871`, `:481` |
| Forward headers | 128 lines | `:899`, `:548` |
| Client CONNECT status | 1024 B | `HttpConnectLimits` (:21) |
| Client CONNECT headers | 32 KiB / 100 lines | `:22`, `:23` |
| Informational responses | 8 | `forward_response` (:648) |
| Request/response chunk | 64 MiB | `BodyCopyLimits`, `:352` |
| Request/response trailers | 32/64 KiB | `BodyCopyLimits` (:22), `:356` |

**Constant-time auth**: CONNECT server uses `subtle::ConstantTimeEq`
(:connect/server.rs:47-49). `validate_credentials`
(`connect/client.rs`) rejects bytes < 0x20 or 0x7F before wire; the
outbound builder validates before producing request bytes and redacts
credentials from errors.

**Header validation**: forward `parse_header_line` (:forward/server.rs:1085)
rejects NUL/CR/LF in names/values per RFC 7230 s3.2.4. Reason phrase validated
as printable ASCII (:forward/server.rs:573). `Proxy-Authorization` stripped
at parse (:forward/server.rs:911).

**Hop-by-hop filter** (:forward/server.rs:362): removes `connection`,
`keep-alive`, `proxy-authenticate`, `proxy-authorization`, `te`, `trailers`,
`upgrade`, `proxy-connection`, non-`chunked` TE. `Connection`-nominated
headers removed per RFC 7230 s6.1 (:384).

**Body framing**: TE+CL rejected (:306-308), conflicting CL rejected
(:298-299), equal-duplicate CL accepted (:297), chunked must be final
(:314-318), only `chunked` supported (:322-326). Response TE takes
precedence over CL per RFC 7230 s3.3.3 (:558-559).

**H2 pool isolation**: `H2PoolKey` hashes creds via SHA-256 (:475-482), but
does not encode TLS trust policy. The compatibility global registry remains
available to direct consumers; Eggress chain handlers use a bounded registry
scope keyed by the identity of the shared TLS client-config object. Explicit
local-bind/insecure H2 and nested H2 consume their supplied stream without
pooling.
Key includes `hop_index` for cross-chain isolation. Idle connections reaped
at `idle_timeout / 2`.

## Test coverage

- `connect/server.rs`: `parse_authority`, `parse_header_line`,
  `parse_basic_auth`, head-size/header-count rejection.
- `connect/client.rs`: `parse_status_code`/`validate_credentials` compat
  helpers, target adapter unit tests (IPv4/IPv6/domain authority via
  `ConnectTarget`, injection rejection), wire tests (request-line/Host
  agreement, bracketed IPv6, non-default ports, auth header, colon-bearing
  and empty and non-ASCII and large >64 KiB credentials preserved,
  pre-write credential rejection, secret redaction), status tests (200/201/204 success,
  403/407/502/504/arbitrary mappings, malformed/truncated/overlong/
  total-limit, exact-100 vs 101 header counts, non-UTF-8 header acceptance,
  pipelined read-ahead), Outcome B pins (colon-less header line accepted,
  long single header line within total budget accepted), synthetic server
  integration (200/407/403/malformed/slow/headers-too-large).
- `forward/server.rs`: `parse_absolute_uri`, `filter_hop_by_hop`,
  `determine_request_body_kind` (all branches), body copy (chunked/CL/EOF,
  premature EOF, oversized chunk, decoded limit, trailers), `forward_response`
  (Connection:close, HTTP/1.1 keepalive, informational bound, 101, invalid CL,
  conflicting CL, invalid chunk size).
- `h2_connect.rs`: error variants, pool key isolation (auth/TLS/SNI/hop index),
  pool stats, registry get-or-create.
- `detect.rs`: method/response match, partial prefix, empty, no-match.
- `lib.rs`: CONNECT integration (echo, auth, domain, IPv6, invalid method,
  header size), forwarding (GET, proxy-auth removal, origin-form, POST).

**Fuzz targets**: `http_connect_response` exercises `parse_status_code`,
`parse_authority`, `parse_header_line`, `parse_basic_auth`.
`h2_connect_authority` exercises those plus `validate_credentials` with
default and restrictive limits.

## Reviewer gotchas

1. **Two `parse_header_line` fns**: `connect/server.rs:249` (public, no
   control-char check, for fuzzing) vs `forward/server.rs:1086` (private,
   rejects NUL/CR/LF). Different contexts.
2. **Request vs response trailer limits differ**: request-side 32 KiB
   (`BodyCopyLimits`, :22) vs response-side 64 KiB (:356). Both chunk-size
   limits are 64 MiB.
3. **`parse_authority` implies a default port**: the CONNECT server's
   version maps a missing port to `DEFAULT_CONNECT_PORT` (443); use
   `parse_authority_with_default` (:forward/server.rs:1012) only when a
   caller-specific default is needed.
4. **H2 relay is NOT a policy boundary**: checks DNS rebinding for domains
   but NOT IP literals (:152-166). Callers must screen IPs.
5. **EOF framing**: No CL and no TE (:forward/server.rs:794) means body read
   until close; marks `upstream_alive = false`.
6. **HTTP/1.0 keep-alive**: Default is close; alive only with explicit
   non-empty `Keep-Alive` (:forward/server.rs:787-791).

## See also
[Overview](overview.md), [Server](server.md), [UDP](udp.md),
[Routing](routing.md), [Transports TLS](transports-tls.md).
