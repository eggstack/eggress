# Installation

Canonical install and update guide. The root README stays concise and links here.

Eggress has three distribution channels sharing one version/tag invariant
(`vX.Y.Z` == workspace version == Python package versions). Each serves a
different user persona; they are not competing "preferred" paths for the same
user.

| Channel | Artifact | For |
|---|---|---|
| PyPI | `eggress` wheel/sdist | Python users / migrating from `pproxy` |
| GitHub Releases | prebuilt `eggress` + `pproxy` binaries | Standalone command-line proxy users |
| crates.io | Rust crate source (manual publish) | Rust developers / custom builds |

## Python / pproxy migration (primary Python distribution)

```bash
pip install eggress

# For AEAD cipher support:
pip install "eggress[cipher-api]"
```

- This is the primary Python distribution and the first-class path for
  replacing or migrating from `pproxy`.
- Supported Python versions: 3.9, 3.10, 3.11, 3.12, 3.13, 3.14, 3.15.
  Python 3.15 is RC-qualified (newest available release candidate at the
  planning baseline); final-release wording lands once final 3.15 is tested.
  One `cp39-abi3` wheel per platform covers all of them — there is no
  per-minor wheel matrix. A free-threaded interpreter needs a separate
  version-specific `cp314-cp314t` wheel (Linux x86_64 GNU, first shipped in
  1.0.13); every other free-threaded platform installs from the sdist.
  Prebuilt wheels are published for Linux
  x86_64/aarch64/armv7l (GNU `manylinux` + `musllinux_1_2`), macOS
  x86_64/arm64, and Windows x86_64/ARM64
  (see `.github/workflows/publish-python.yml` for the exact matrix).
- SBC note: compatibility is determined by architecture/libc/Python ABI, not
  board branding. 64-bit Raspberry Pi/Le Potato-class systems running a 64-bit
  GNU/Linux userland consume the ordinary AArch64 `manylinux` wheel; 32-bit
  userlands consume the ARMv7 wheel; Alpine/SBC musl systems consume the
  matching `musllinux` wheel. First-class SBC claims additionally require the
  one-time target-class qualification in the wheel plan (board class,
  `uname -m`, distribution, glibc/musl version, Python version, wheel
  filename, smoke outcome) before 32-bit/64-bit Pi-class support is advertised
  as hardware-proven rather than architecture-compatible.
- The `eggress` wheel provides only the `eggress` package. For a bounded,
  Eggress-backed top-level `pproxy` import, additionally install the opt-in
  compatibility distribution from a repository checkout:

  ```bash
  pip install ./python-pproxy-compat
  ```

- Never install upstream `pproxy` and `eggress-pproxy-compat` together; they
  provide the same import namespace. Uninstall upstream `pproxy` first.

## Standalone CLI — preferred binary install

Unix (Linux, macOS):

```bash
curl -fsSL https://github.com/eggstack/eggress/releases/latest/download/install.sh | bash
```

This installs both binaries from one version-aligned release archive:

```text
eggress
pproxy
```

Default locations:

```text
root       -> /usr/local/bin
non-root   -> $HOME/.local/bin
```

Pinned version:

```bash
curl -fsSL https://github.com/eggstack/eggress/releases/latest/download/install.sh | bash -s -- --version 1.0.14
```

Custom directory:

```bash
bash install.sh --dir /custom/bin
bash install.sh --version 1.0.14 --dir "$HOME/.local/bin"
```

Auditable alternative (review before running; piping remote code to a shell
is convenient but never risk-free):

```bash
curl -fsSLO https://github.com/eggstack/eggress/releases/latest/download/install.sh
less install.sh
bash install.sh
```

The installer never invokes `sudo` and never edits shell startup files. If the
destination is not writable it fails with an explicit remediation (rerun with
appropriate privilege or pick a user-writable `--dir`). If
`$HOME/.local/bin` is not in `PATH` it prints an advisory; add it yourself:

```bash
export PATH="$HOME/.local/bin:$PATH"
```

### What the installer verifies

1. Downloads the target archive and matching `.sha256` sidecar.
2. Verifies SHA-256 of the complete archive before extraction. The sidecar is
   downloaded from the same GitHub Release: it detects corruption or
   mismatched assets but is not an independent signature or
   publisher-authentication guarantee.
3. Extracts and verifies both staged executables (`eggress version` and
   `pproxy --version` must report the same release version; pinned installs
   must equal the requested version).
4. Installs both binaries together. A failed verification leaves the current
   installation untouched.

Release binaries use the default `eggress-cli` feature set (the same as
`cargo install eggress-cli`). On the current tree that default is the parity
build: `ssh`, `quic`, legacy crypto, `pproxy-legacy` and `pproxy-daemon` are
compiled in, so a binary built from this tree accepts every protocol family
pproxy 2.7.9 exposes. Reduced builds are a source/Cargo choice below
(`--no-default-features --features slim`).

**Release boundary.** The published `v1.0.12` archives were built before that
default changed: they carry the earlier feature set, which is what `slim`
selects today. Those archives do **not** include `ssh`, `quic`, legacy crypto,
`pproxy-legacy` or `pproxy-daemon`, so downloading `v1.0.12` does not give you
the parity build. The `v1.0.13` and later release archives are built with the
parity default and are published, so download them for the parity build; build
from source (`cargo install eggress-cli --locked`) for an unsupported target.

## Windows standalone install

Initial prebuilt support is Windows x86_64 only.

Auditable use (preferred):

```powershell
Invoke-WebRequest -Uri https://github.com/eggstack/eggress/releases/latest/download/install.ps1 -OutFile install.ps1
Get-Content install.ps1   # review before running
powershell -ExecutionPolicy Bypass -File install.ps1
```

Pinned version or custom directory:

```powershell
powershell -ExecutionPolicy Bypass -File install.ps1 -Version 1.0.14
powershell -ExecutionPolicy Bypass -File install.ps1 -InstallDir "$env:USERPROFILE\.local\bin"
```

Convenience one-liner (runs remote code; review the script above first):

```powershell
irm https://github.com/eggstack/eggress/releases/latest/download/install.ps1 | iex
```

The default is a user-writable location (`$env:USERPROFILE\.local\bin`) so no
Administrator rights are needed. For a system-wide location, rerun from an
elevated shell with `-InstallDir`. The installer verifies the archive
SHA-256 (via `Get-FileHash`) and both staged executable versions before
installing, places `eggress.exe` and `pproxy.exe` together, and never mutates
PATH registry/profile state automatically (it prints PATH advice when needed).

## Cargo installation (Rust/developer path)

```bash
cargo install eggress-cli --locked
```

Appropriate for Rust users, unsupported prebuilt targets, Cargo-managed
installation provenance, and custom builds/features. This installs both the
`eggress` and `pproxy` binaries. The workspace declares Rust MSRV 1.89.

From a repository checkout:

```bash
cargo install --path crates/eggress-cli
```

## Custom feature / source builds

Canonical release binaries built from this tree use the default `eggress-cli`
features, which is the parity build — see the release-boundary note above:
the published `v1.0.12` archives predate that default and were built with the
reduced set. Build from source for an unsupported target, the parity feature
set today, or a reduced binary:

```bash
# Lean HTTP/SOCKS local proxy
cargo build -p eggress-cli --release --no-default-features --features common

# Optional smallest optimization profile
cargo build -p eggress-cli --profile release-small --no-default-features --features common

# Reduced build: drops ssh, quic, SSR framing, legacy ciphers and daemonization
cargo build -p eggress-cli --release --no-default-features --features slim

# Re-add a single family to a reduced build
cargo build -p eggress-cli --no-default-features --features slim,ssh
```

See `crates/eggress-cli/README.md` for the full feature list.

## Updating

Standalone binary installs self-update from the same verified release
assets the installer uses:

```bash
eggress update
```

Behavior:

- Discovers only the latest stable GitHub Release (never a prerelease or
  floating branch build); if the installed version is already current it
  reports `eggress X.Y.Z is already the latest stable version` and changes
  nothing.
- Verifies the archive SHA-256, extracts to a temporary directory, executes
  both staged executables, and requires both staged versions to equal the
  release tag exactly and agree with one another — before replacing
  anything. A checksum, extraction, or candidate-version failure leaves the
  current installation untouched with no fallback to another source.
- Replaces `eggress` and the sibling `pproxy` next to it as one release
  unit through a verified staging transaction (bounded archive extraction
  plus atomic pair commit with rollback on failure; `eggup-core` +
  `eggup-archive` registry dependencies). If no matching sibling
  `pproxy` exists it fails with a repair message instead of replacing only
  `eggress`.
- Never invokes `sudo`, never mutates shell/PATH state, performs no
  background update checks, and never falls back to Cargo/source builds.
  Unwritable destinations and unsupported prebuilt targets fail before
  mutation with an actionable message.
- Requires only a **trusted system `curl`**: `/usr/bin/curl` or `/bin/curl`
  on Unix, `%SystemRoot%\System32\curl.exe` on Windows. `PATH` is not scanned,
  a symlinked or group/other-writable tool is refused, and a missing trusted
  binary fails before anything is downloaded. SHA-256 is computed in-process,
  so `sha256sum`/`shasum` are not needed and cannot influence verification.
- Uses a private staging directory: one unpredictable, owner-only (`0700`)
  directory per run, `create_new` download files that never overwrite or follow
  a symlink, and a second hash of the archive immediately before extraction. A
  planted or replaced staging path fails the update closed and leaves the
  installed pair untouched.
- Every update URL is HTTPS (`curl` also runs with `--proto =https
  --tlsv1.2`). Release binaries ignore `EGRESS_UPDATE_BASE_URL` and reject
  `file://`; that offline fixture hook exists only in test builds or builds
  with the non-default `update-fixtures` cargo feature.
- Does not touch a Python environment. There is no background update check.

Re-running the installer (latest or pinned) remains a supported equivalent;
it replaces `eggress` and `pproxy` together after re-verifying checksums
and staged versions:

```bash
curl -fsSL https://github.com/eggstack/eggress/releases/latest/download/install.sh | bash
```

Python installs are separate and unaffected by the binary installer or
`eggress update`:

```bash
python -m pip install --upgrade eggress
```

Cargo-managed installs stay Cargo-managed if preferred (`eggress update`
installs canonical GitHub Release binaries and therefore moves a
Cargo-installed pair to release-binary provenance):

```bash
cargo install eggress-cli --locked --force
```

## Version inspection

```bash
eggress version
pproxy --version
```

Both binaries ship in one version-aligned archive per target. `eggress
version` prints `eggress X.Y.Z` deterministically with no network access;
`eggress --version` remains functional. The standalone `pproxy` binary keeps
its pproxy-style `--version` surface (`eggress-pproxy-compat X.Y.Z`).

## Supported prebuilt matrix

| Platform | Rust target | Archive |
|---|---|---|
| Linux x86_64 | `x86_64-unknown-linux-gnu` | `eggress-x86_64-unknown-linux-gnu.tar.gz` |
| Linux AArch64 | `aarch64-unknown-linux-gnu` | `eggress-aarch64-unknown-linux-gnu.tar.gz` |
| macOS Intel | `x86_64-apple-darwin` | `eggress-x86_64-apple-darwin.tar.gz` |
| macOS Apple Silicon | `aarch64-apple-darwin` | `eggress-aarch64-apple-darwin.tar.gz` |
| Windows x86_64 | `x86_64-pc-windows-msvc` | `eggress-x86_64-pc-windows-msvc.zip` |

Each archive contains both executables from the same build/version plus a
`.sha256` sidecar. `install.sh` and `install.ps1` are attached to every
release so `/releases/latest/download/install.sh` stays stable.

Linux GNU artifacts target an explicit glibc 2.17 floor (via cargo-zigbuild +
Zig, matching the manylinux2014 Python wheel floor) rather than whatever
glibc the build runner happens to provide.

## Troubleshooting

- `$HOME/.local/bin` not in `PATH`: the installer prints an advisory; add the
  directory to `PATH` yourself. Shell startup files are never edited.
- Unsupported platform/architecture: the installer fails with the
  Cargo/source-build alternative instead of compiling from source.
- Checksum/version verification failure: the installer exits before touching
  the current installation. Re-run; if it persists, the downloaded asset does
  not match the release (network issue or mismatched mirror).
- Destination not writable: the installer never escalates privilege. Rerun
  with a user-writable `--dir` / `-InstallDir`, or from a shell with write
  access to the destination.
- Deliberately reduced binary: the default archives already include `ssh`,
  `quic`, legacy crypto, SSR framing and `pproxy-daemon`. If you want to drop
  them, build from source with `--no-default-features --features slim` and
  re-add only what you need.
- `eggress update` reports an unsupported target: that host has no prebuilt
  archive — use a Cargo/source build.
- `eggress update` reports a missing/mismatched sibling `pproxy`: reinstall
  with the bootstrap installer to repair the version-aligned pair, then
  update normally.
- `eggress update` reports no trusted `curl`: install `curl` as a system
  package so it exists at `/usr/bin/curl` or `/bin/curl`
  (`%SystemRoot%\System32\curl.exe` on Windows). A `curl` found only earlier on
  `PATH` is intentionally ignored; use the bootstrap installer if the platform
  has no system `curl`.
- `eggress update` reports a refused staging path: another update transaction
  (or a planted path) owns that file. Nothing was replaced — rerun the update;
  a persistent failure means the temp directory is not private to your user.
