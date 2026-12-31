# Practical pproxy 2.7.9 compatibility matrix

This maintained matrix tracks Eggress against the frozen `pproxy==2.7.9`
tag at commit `09d4752f17ed6787e1a073c93980eec019887ee3`. The required target
is **at least full functional parity**: every capability below works the way
pproxy's does, and the default `eggress`/`pproxy` build — the feature set the
published 1.0.13 and later archives carry, while the published `v1.0.12`
archives predate it — compiles in ssh, quic/h3, pproxy-legacy (SSR framing),
legacy-crypto and pproxy-daemon. Status vocabulary is defined
in [`README.md`](README.md), and the machine-readable inventory is the
canonical source for detailed evidence.

Parity is the target, not a finished claim. No row is an accepted boundary:
capability gaps are required work owned by
`plans/implementation/parity-compat/004-default-parity-shipping-and-remaining-gaps.md`,
and `platform_limited` rows name a platform or privilege constraint.

## CLI surface declared by the 2.7.9 parser

The tagged parser is `pproxy/server.py:895-913`. Each real option appears once
below. `--log`, `-f/--config`, and `--rulefile` are deliberately absent: they
are not 2.7.9 parser options. Eggress may expose native or compatibility
extensions with similar names, but those do not become pproxy claims.

| Option | Surface | Eggress status | Evidence / notes |
|---|---|---|---|
| `-l` | TCP listener URI, repeatable | `matched` | `cli.listen`; translation and listener tests |
| `-r` | TCP remote URI, repeatable | `matched` | `cli.remote`; chain translation/runtime tests |
| `-ul` | UDP listener URI, repeatable | `matched` | `cli.udp_listen`; standalone UDP tests |
| `-ur` | UDP remote URI, repeatable | `matched` | `cli.udp_remote`; UDP upstream tests |
| `-b` | Block regex | `supported_difference` | `cli.block`; lowered to native reject rules |
| `-a` | Alive-check interval | `supported_difference` | `cli.alive`; native health state differs |
| `-s` | `fa`, `rr`, `rc`, or `lc` scheduler | `supported_difference` | `cli.scheduler`; native scheduler mapping |
| `-d` | Debug traceback mode | `supported_difference` | `cli.debug`; Rust tracing defaults, not Python traceback semantics |
| `-v` | Verbose output, repeatable | `supported_difference` | `cli.verbose`; `-v/-vv/-vvv` tracing defaults |
| `--ssl` | Listener certificate/key | `supported_difference` | `cli.ssl_listener`; native TLS configuration |
| `--pac` | PAC path | `supported_difference` | `cli.pac`; mapped to native admin serving |
| `--get` | Static path/file, repeatable | `supported_difference` | `cli.get`; native admin static content |
| `--auth` | Per-source-IP re-auth interval | `supported_difference` | `cli.auth`; bounded process-local IP cache with monotonic expiry |
| `--sys` | Apply system proxy settings | `supported_difference` | `cli.sys`; existing backend, post-bind apply, in-memory rollback; macOS/Windows strict targets |
| `--reuse` | `SO_REUSEPORT` | `matched` | `cli.reuse`; platform behavior is documented |
| `--daemon` | Daemonize process | `supported_difference` | `cli.daemon`; Linux safe re-exec compiled into the default build, fail-closed on other platforms |
| `--test` | Test supplied URL and exit | `supported_difference` | `cli.test`; in-process native upstream test |
| `--version` | Print version and exit | `matched` | `cli.version` |
| `-h / --help` | Argparse help | `matched` | `cli.help` |

Eggress-only CLI extensions such as `--config`, `--log`, `--rulefile`, and
`pproxy check --json` are documented as extensions, not counted as upstream
flags. The compatibility parser can retain them without changing this oracle
contract.

## Protocol, URI, and composition surface

| Surface | Status | Evidence / boundary |
|---|---|---|
| HTTP/HTTPS, SOCKS4/4a, SOCKS5 CONNECT | `matched` | URI, protocol, and paired compatibility tests |
| SOCKS5 username/password authentication | `matched` | Success and failure differential cases |
| SOCKS5 UDP ASSOCIATE | `supported_difference` | pproxy-compatible interop is served by `standalone_pproxy_udp`, which implements pproxy's reply framing (bare payload, no RSV/FRAG/ATYP header) on both the listener reply and the SOCKS5 UDP upstream receive path, because `proto.py` overrides neither `udp_pack` nor `udp_unpack`. The native `socks5_udp_associate` path keeps strict RFC 1928 in both directions and is recorded separately as `protocol.socks5_udp_framing` |
| Direct TCP/UDP and HTTP/SOCKS upstreams | `matched` | Runtime and differential tests |
| pproxy backward/reverse raw channels | `supported_difference` | Separate raw-auth adapter, reconnect and jump tests; QUIC is compiled in by default |
| pproxy backward/reverse SOCKS5 `+in` | `supported_difference` | Real pproxy 2.7.9 oracle payload evidence via the gated `reverse_interop` tests; reverse/backward TLS composition remains unsupported; the native reverse listener topology is a distinct stronger protocol |
| UDP chains of SOCKS5/Shadowsocks hops | `supported_difference` | Composable codecs and runtime flow tests; unsupported protocols fail validation |
| TCP `__` chains and routing predicates | `supported_difference` | Native chain model preserves supported compositions |
| Shadowsocks AEAD TCP/UDP | `supported_difference` | Four modern methods with method-specific salts; standard UDP upstream plus exact pproxy PacketCipher standalone inbound path |
| Trojan client/server roles | `supported_difference` | Native implementation; no private pproxy API claim |
| H2 and WS/WSS | `supported_difference` | Upstream and compatibility listener roles; H2 multiplexes CONNECT streams, WS/WSS use fixed targets |
| SSR framing and built-in plugins | `supported_difference` | TCP framing and the six built-in plugin codecs are the complete 2.7.9 surface: `proto.py` gives `SSR` no UDP methods (only `SS` has them) and `plugin.py:152` builds a closed registry from module globals with no external loader. OTA-tagged ATYPs `0x11/0x13/0x14` are accepted as aliases of `0x01/0x03/0x04`, as upstream does. The canonical manifest keeps `protocol.ssr` at `supported_difference` because this is a bounded framing/plugin subset and its connect-side ATYP choice is not oracle-verified |
| SSH upstream/jump/remote-forward | `supported_difference` | `ssh` transport compiled in by default; upstream-only (pproxy has no SSH listener either) and warning-bearing host-key behavior |
| QUIC/H3 listener/client roles | `supported_difference` | `quic` transport compiled in by default; UDP association mode is an explicit unsupported composition |
| Legacy stream ciphers and OTA | `supported_difference` | The full 2.7.9 inventory now parses and runs, including `cast5-cfb`, `idea-cfb`, `rc2-cfb` and `seed-cfb`; OTA HMAC and PacketCipher UDP framing included. Warning-bearing and unauthenticated by design, compiled in by default |
| SOCKS4/SOCKS5 BIND | `unsupported` by both | Tagged accept paths require CONNECT (`0x01`); not Eggress-specific strict work |
| Linux redir | `platform_limited` | Requires original-destination facilities and privileges |
| macOS PF | `platform_limited` | `DIOCNATLOOK` original-destination recovery implemented behind the correct 84-byte `pfioc_natlook` layout, with compile-time offset asserts; requires privileged `/dev/pf` access and macOS hardware, so runtime verification is outstanding (corrected premise: ADR-0006; implementation decision: ADR-0005) |

## Python package inventory

The exact tagged package contains ten module files: `__init__`, `__doc__`,
`__main__`, `cipher`, `cipherpy`, `plugin`, `proto`, `server`, `sysproxy`, and
`verbose`. The Eggress wheel ships all ten modules. The adapters preserve the
tracked imports and callable shapes while keeping networking, cipher
execution, and system-proxy mutation in the existing native/runtime paths.
Legacy pure-Python cipher names remain import-compatible but fail explicitly
when constructed; they are not silently substituted.

Run the compact comparison probe with an isolated oracle interpreter and then
with the interpreter containing the Eggress wheel:

```bash
.venv-oracle/bin/python scripts/pproxy_surface_probe.py > /tmp/pproxy-2.7.9.json
.venv/bin/python scripts/pproxy_surface_probe.py > /tmp/eggress-pproxy.json
```

The focused source/wheel contract is covered by
`python/tests/test_pproxy_phase4_contract.py`, including `python -m pproxy
--version` and the native system-proxy bridge boundary.

See [`pproxy_capability_manifest.toml`](pproxy_capability_manifest.toml) for
the per-module, per-capability status, source evidence, implementation path,
strict phase, and focused test references.

## Gap status

The target is at least full functional parity with pproxy 2.7.9. No manifest
entry carries `status = gap` any more. The four capabilities tracked as
required work in M004 closed as follows:

- **macOS `pf://` original-destination recovery** — implemented as
  `DIOCNATLOOK` against the correct 84-byte `pfioc_natlook` layout
  (`plans/adrs/ADR-0006-macos-pf-natlook-layout.md`; the implementation
  decision remains in ADR-0005), with compile-time size and offset asserts.
  Status is `platform_limited`: it needs privileged `/dev/pf` access and macOS
  hardware, so runtime interop verification is outstanding and is not claimed.
  The pproxy 2.7.9 format `!16s16s32xHxxHxx8xBBxB` is 84 bytes:
  `sport`/`dport` at 64/68, `af`/`proto`/`direction` at 80/81/83, with
  `proto_variant`@82 zero. Its `rdaddr`@48 and `rdxport.port`@76 reads are
  correct, making the request byte-equivalent to Eggress's; the upstream-defect
  conclusion is withdrawn.
- **`cast5-cfb`, `idea-cfb`, `rc2-cfb`, `seed-cfb`** — implemented. CAST5, IDEA
  and RC2 use maintained RustCrypto block ciphers; SEED is an in-tree safe
  implementation ported from the pinned pure-Python reference. All four carry
  oracle-derived known-answer vectors.
- **SSR over UDP and external plugins** — withdrawn as a claimed gap, because
  neither is a 2.7.9 capability: `proto.py` gives `SSR` no UDP methods (only
  `SS` has them) and `plugin.py` resolves plugins from a closed module registry
  with no external loader. The one real divergence underneath — OTA-tagged
  address types in SSR framing — is fixed.
- **pproxy SOCKS5 UDP framing** — implemented for `standalone_pproxy_udp` and
  its SOCKS5 UDP upstream path, which reply with the bare payload. RFC 1928
  framing remains the behaviour of `socks5_udp_associate`.

Everything else in the tables above is implemented, and every optional
protocol family is compiled into the default build (`full`). `slim` is the
opt-out set for reduced binaries. Platform constraints are not gaps: Linux
`redir` needs `SO_ORIGINAL_DST` and privileges, and Unix listeners need a Unix
host. SOCKS4/SOCKS5 BIND remains unimplemented because pproxy does not
implement it either.

Post-2.7.9 upstream work — `httpadmin://` and the unreleased
`pproxy/admin.py` — is recorded in
`plans/implementation/parity-compat/005-httpadmin-boundary.md` and is not part
of this 2.7.9 contract.
