# Delivery Milestone 005 — Python binding concurrency correctness

Status: proposed — not authorized for handoff

Repository baseline: `79cbe87` (`main`, clean working tree)

Source roadmap:

- `plans/subsystems/delivery-roadmap.md` §2 (invariants), §7 (Milestones 5), §9 (verification strategy)

Long-term requirements:

- `plans/000-long-term-specification.md` §2 (goal 6–7), §4 (invariants 9, 11)
- `plans/001-terminology-and-domain-model.md` §2 (Deployment forms)

Applicable ADRs:

- `plans/adrs/ADR-0007-python-free-threaded-support-boundary.md` (proposed; the
  attestation decision this milestone substantiates)

Primary class: invariant

## 1. Objective

Make the Python bindings' documented concurrency contract true: lifecycle
methods are safe and idempotent from any thread, and no binding call can block
the interpreter or invert a lock against the GIL. This milestone fixes live
defects in the currently published wheel and is a precondition for shipping any
free-threaded artifact.

## 2. Why this milestone is ready

- The defects are reproduced against the published API with no new surface and
  no dependency on the free-threaded distribution work.
- `crates/eggress-python` has zero `unsafe` and the workspace denies
  `unsafe_code`; the changes are lock-discipline and ownership changes, not
  soundness work.
- The existing gated-transport test pattern in `outbound.rs` already provides a
  deterministic way to hold a transport write/read pending without timing races.
- The public Python contract is already documented (`docs/PYTHON_BINDINGS.md`
  §Thread safety, the `python-bindings` skill), so this milestone restores a
  stated invariant rather than inventing one.

## 3. Findings ledger

Severity: **(B)** blocking, **(S)** significant, **(P)** polish. Evidence is
labelled *measured* (reproduced in this audit) or *code-level* (read from the
current source, not reproduced as a failure).

### C1 (B) — lifecycle methods taking `&mut self` raise `Already borrowed`

`PyEggressHandle::shutdown` (`crates/eggress-python/src/service.rs:191`),
`PyEggressService::start` (`service.rs:69`), `PyConnection::close`
(`connection.rs:148`), and `PyAppliedSystemProxy::restore`
(`system_proxy.rs:12`) take `&mut self` and then release the GIL inside. A
second caller that arrives while the first is detached gets an exclusive-borrow
conflict instead of the documented idempotent behaviour.

This contradicts `docs/PYTHON_BINDINGS.md:841` ("`start()`/`close()`: safe from
any thread") and the "idempotent `shutdown()`" contract asserted by the
`python-bindings` skill.

*Measured* on CPython 3.14.3 free-threaded, `eggress-1.0.12`:

```text
two concurrent shutdown()      -> RuntimeError: Already borrowed   (trial 0 of 20)
shutdown() racing status()     -> RuntimeError: Already borrowed
8 threads x 20 status/metrics  -> 0 errors        (shared borrows are fine)
```

The defect is present in the GIL build too, but the window is narrower because
the second caller must arrive during the first caller's `detach`.

### C2 (B) — `close()` cannot interrupt a pending `read()`, and deadlocks the GIL build

`PyOutboundStream::with_read_stream` acquires `read_state`
(`Mutex<Option<ReadHalf<BoxStream>>>`) **before** `py.detach` and holds it across
`runtime.block_on`, so the mutex is held for the whole network read.
`close_inner` takes the same mutex while the caller is still attached.

Two distinct failures follow:

1. **Functional (all builds):** `close()` waits for the in-flight read instead
   of interrupting it, so closing a stream does not unblock its reader. This
   contradicts the skill's "close() is non-blocking" statement.
   *Measured* on 3.14t: with a peer that stalls, `close took 2.0 s` and returned
   only after the peer hung up; the pending `read()` returned `b''`.
2. **Deadlock (GIL build):** the reader holds `read_state` and needs the GIL
   back to finish `detach`, while `close()` holds the GIL and waits for
   `read_state`. *Measured*: the control run (read blocked, no concurrent
   `close()`) completed a 1.0 s sleep in **1.00 s**; adding a concurrent
   `close()` froze the interpreter until faulthandler fired at its 10 s bound.
   The lock/GIL cycle itself is *code-level inference*; the freeze and its cause
   (concurrent close) are measured and isolated by the control.

### C3 (S) — the read path hoards the GIL by lock ordering

Same root as C2. Because `read_state` is acquired attached and released after
I/O, a second thread calling `read()`/`readexactly()` on the same stream blocks
**while holding the GIL**, stalling every other Python thread for the duration of
the first thread's network read — even with no `close()` involved.

`write_blocking`, `drain`, `write_eof`, and `wait_closed` already detach before
locking and are correct. Only the read path is inverted. *Code-level.*

### C4 (P) — Python bridge has one unsynchronized check-then-set

`AsyncBridge._bind_loop` (`python/eggress/_asyncio.py`) reads and writes
`self._loop` outside `self._lock`, so two threads binding the same bridge
concurrently can both observe `None` and the second silently overwrites the
first instead of raising `LoopAffinityError`. `CloseWaiter.is_closed` /
`is_closing` and `PluginBridge._shutdown` are similarly unlocked reads of plain
attributes. *Code-level; none of these were reproduced as failures.*

### Explicitly not findings

- `AsyncEggressHandle.shutdown` and `AsyncOutboundStream.wait_closed` guard
  correctly through `CloseWaiter`; their unlocked fast-path reads are advisory.
- `PyOutboundStream` already uses `&self` plus internal mutexes and is the
  pattern C1 should follow.

## 4. Invariants that must not regress

- No public Python symbol is renamed, removed, or re-parented; the 13 classes, 18
  functions, and 18 exception types keep their identities and hierarchy.
- Exception classes and message wording for existing failure paths are
  unchanged, except where this milestone removes a spurious
  `RuntimeError: Already borrowed`.
- The GIL is released for all blocking I/O; no new call may block the
  interpreter while holding a `std` lock.
- `__del__` remains non-blocking, never spawns during interpreter finalization,
  and never uses `std::mem::forget`.
- `unsafe_code = "deny"` is not relaxed; no `unsafe` is introduced.
- `write()` keeps synchronous completion semantics for the sync API;
  `_submit_write` stays a private queue-only path.
- Credentials remain redacted in reprs, diagnostics, and errors.

## 5. Scope

### In scope

- Lifecycle take-once refactor for the four classes in C1.
- Read-path lock discipline and `close()`-interrupts-`read()` for
  `PyOutboundStream`.
- Python-side locking for `AsyncBridge._bind_loop` and the advisory properties.
- Regression tests that fail before and pass after, on both the GIL and
  free-threaded builds.
- Documentation corrections where the stated contract drifted from behaviour.

### Explicitly out of scope

- Any free-threaded wheel, CI lane, or `abi3t` work (Milestone 006).
- Changing `eggress-core::BoxStream` or any transport trait.
- Rewriting the async bridge or plugin bridge architecture.
- Adding public Python API, new exception types, or new constructor parameters.
- Performance tuning beyond removing the lock-held-across-I/O hazard.
- A version bump, tag, or publication.

## 6. Required production changes

### Delivery (CLI/embed/Python/release)

Replace exclusive-borrow lifecycle state with interior-mutable take-once state
so that `#[pymethods]` can take `&self`. A viable shape is
`#[pyclass(frozen)]` with `Mutex<Option<Inner>>` (or an `Arc`-shared inner
cloned out under the lock), but the requirement is behavioural:

- `shutdown()` called twice concurrently: both calls return successfully; the
  service shuts down once.
- `status()`/`metrics_text()` concurrent with `shutdown()`: no
  `Already borrowed`; calls either observe the pre-shutdown state or a
  closed-handle error consistent with the current "handle consumed" path.
- `start()` called twice: the existing "service already started" error, not a
  borrow error.
- `restore()` called twice: idempotent.

**Hazard to avoid:** a naive `Mutex<Option<_>>` conversion that holds the guard
across `py.detach` recreates C2 inside the handle classes. Take or clone what
is needed under the lock, drop the guard, then detach.

For the read path, the requirement is:

- No `std` lock is held across `Python::detach`.
- `close()` returns promptly (bounded well under one second in tests) while
  another thread is blocked in `read()`/`readexactly()`.
- The pending read unblocks as a closed-stream error or an EOF, consistently
  with the documented `ConnectionClosedError`/`ConnectionError` mapping.
- Two concurrent reads do not block the interpreter while the first is in I/O.

A viable shape is to `take()` the `ReadHalf` out of its slot under the lock,
release the lock, then `py.detach(|| block_on(select!(read, close_notify)))`, and
return the half to the slot on a non-terminal outcome. Implementers may choose
another structure that satisfies the same observable behaviour.

### Documentation and static guards

- Correct `docs/PYTHON_BINDINGS.md` §Thread safety so it describes what is
  guaranteed (idempotent, non-blocking, free of borrow errors) and what is not
  (a stream is single-reader; concurrent reads serialize).
- Update `architecture/python-bindings.md` where it describes the read/write
  path and the `__del__` contract.
- Add a short comment at each new lock site stating which detach it must not
  span, so the hazard is reviewable.

### Core/relay, Server/runtime/config, Routing/health/observability, Protocols/transports/chain, Compat translation and manifest

No changes. If a fix appears to require one, stop and report (see §14).

## 7. Ordered work packages

### Work package A — Lifecycle take-once semantics (C1)

Intent: remove exclusive borrows from lifecycle mutation so concurrency produces
the documented behaviour instead of `Already borrowed`.

Required changes: `service.rs` (`PyEggressHandle`, `PyEggressService`),
`connection.rs` (`PyConnection`), `system_proxy.rs`
(`PyAppliedSystemProxy`). Preserve `__enter__`/`__exit__`, `__del__`, and
`connection_stats` behaviour.

Acceptance evidence: the C1 probes return no exception; double-`start` still
raises the "already started" message; `Connection` counters stay balanced under
double close.

### Work package B — Read-path cancellation and lock discipline (C2, C3)

Intent: `close()` interrupts a pending read, and no read path holds a lock
across `detach`.

Required changes: `outbound.rs` `PyOutboundStream` read path and
`close_inner`.

Acceptance evidence: a gated-transport Rust test proving `close()` completes
while a read is pending; the C2 control/treatment probe no longer freezes the
GIL build; concurrent reads do not stall an unrelated Python counter thread.

### Work package C — Python bridge locking (C4)

Intent: binding-loop selection is atomic.

Required changes: `_asyncio.py` `AsyncBridge._bind_loop` under `self._lock`;
document the advisory nature of the unlocked properties or take the lock.

Acceptance evidence: a two-thread first-use test raises `LoopAffinityError`
rather than silently binding the second loop.

### Work package D — Regression evidence

Intent: every finding gets a test that fails on the baseline and passes after.

Required changes: new Python test module and Rust unit tests (see §10).

Acceptance evidence: recorded before/after output in the closure record.

### Work package E — Documentation alignment

Intent: the documented contract matches the fixed behaviour.

Required changes: §12 list.

Acceptance evidence: diff review; no claim remains that the code does not meet.

## 8. Failure, cancellation, restart, and contention semantics

- **Double close/shutdown:** idempotent; exactly one native shutdown; the second
  caller returns normally.
- **Close during read:** `close()` wins promptly; the read unblocks with a
  closed-stream error or EOF; no partial data is reported as success.
- **Shutdown during status:** status either completes or raises the existing
  consumed-handle error; never a borrow error.
- **Cancellation:** an async caller cancelled mid-await must not leave a `std`
  lock held; guard scopes must be panic/cancel safe.
- **Panic safety:** a poisoned mutex maps to the existing
  `ConnectionError`/"... lock poisoned" wording rather than propagating a panic.
- **Process restart:** not applicable; no persistent state.
- **Contention:** concurrent readers serialize on the stream (single-reader
  semantics) but must not block the interpreter.

## 9. Compatibility and migration

- No Python-visible API change; no new parameters; no changed return shapes.
- Behavioural deltas are limited to: no spurious `Already borrowed`;
  `close()` interrupts a read; `restore()`/`shutdown()` genuinely idempotent.
- No configuration, protocol, tier, or manifest change; no pproxy compat claim
  moves.
- No legacy path is removed, so no removal criteria are needed.

## 10. Required tests

### Focused unit tests

- Rust (`crates/eggress-python/src/outbound.rs`): `close_interrupts_blocked_read`
  using the existing gated-transport pattern; `close_is_idempotent_under_pending_read`.
- Rust: a test that a second read on the same stream does not acquire the
  `read_state` mutex before detaching (structural assertion via a probe
  transport that records attach state, or a documented review check if a
  deterministic assertion is not feasible).

### Integration tests

- New `python/tests/test_native_concurrency.py`:
  - `test_concurrent_status_and_metrics` (guards against regressing shared
    borrows).
  - `test_concurrent_shutdown_is_idempotent` (C1).
  - `test_shutdown_racing_status_does_not_raise_borrow_error` (C1).
  - `test_double_start_raises_already_started` (C1).
  - `test_duplicate_restore_is_idempotent` (C1).
  - `test_close_interrupts_pending_read` with a peer that never writes,
    asserting a bounded `close()` (C2).
  - `test_concurrent_reads_do_not_stall_other_threads` (C3).

### Restart and recovery tests

- Not applicable; state is per-object. Assert instead that a closed stream
  rejects subsequent reads with the existing closed-stream error.

### Contention and cancellation tests

- Two-thread `AsyncBridge` first-use must raise `LoopAffinityError` (C4).
- Cancelled `aconnect_tcp`/`close()` must leave no lock held; follow with a
  successful operation on a fresh object.

### Security and negative tests

- Error messages and reprs for the touched classes still contain no
  credential-bearing URI (reuse `python/tests/test_pproxy_redaction.py` style).

### Migration and compatibility tests

- The existing suites must pass unchanged: `python/tests/test_threading.py`,
  `test_connection.py`, `test_service.py`, `test_asyncio_semantic.py`,
  `test_outbound_stream_verification.py`.

## 11. Required verification commands

```bash
# build the extension into the repo venv
(cd crates/eggress-python && ../../.venv/bin/maturin develop)

# narrow regression suites
cargo test -p eggress-python --locked --lib
.venv/bin/python -m pytest python/tests/test_native_concurrency.py -q
.venv/bin/python -m pytest python/tests/test_threading.py python/tests/test_connection.py \
  python/tests/test_service.py python/tests/test_asyncio_semantic.py -q

# full python suite
.venv/bin/python -m pytest python/tests tests/compat -q

# static gate for substantial Rust changes
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked --no-fail-fast
```

Free-threaded execution of the same Python suite is Milestone 006's lane. Until
then, a maintainer may reproduce it manually with a 3.14t interpreter; the
closure record must state whether that was done.

Do not claim commands that were not actually run in the closure record.

## 12. Documentation updates

- `docs/PYTHON_BINDINGS.md` §Thread and GIL behavior and §Thread safety: state
  the idempotency, non-blocking, and single-reader guarantees precisely.
- `architecture/python-bindings.md`: read/write path, `close`, `__del__`.
- `.skills/python-bindings/skill.md`: the "close() is non-blocking" line becomes
  accurate.
- `docs/python/PYTHON_LIFECYCLE_PARITY.md` if it asserts borrow-free concurrent
  lifecycle behaviour.

## 13. Acceptance criteria

1. Two concurrent `shutdown()` calls on one handle both return without raising.
2. `status()` concurrent with `shutdown()` never raises `Already borrowed`.
3. `close()` returns promptly while another thread is blocked in `read()`, and
   the read unblocks.
4. No reachable binding path holds a `std` lock across `Python::detach`.
5. A second thread blocked in `read()` does not stall an unrelated Python
   thread.
6. The public symbol set, exception hierarchy, and existing messages are
   unchanged.
7. `python/tests` plus `tests/compat` pass; `fmt`, `clippy`, and the workspace
   suite pass.

## 14. Stop conditions

Stop and report rather than improvise when:

- making `close()` interrupt a read would require changing
  `eggress-core::BoxStream` or any transport trait;
- a fix requires `unsafe` or relaxing `unsafe_code = "deny"`;
- a fix requires a public Python API or exception-hierarchy change;
- the only viable structure holds a lock across `detach`;
- a change would alter protocol, relay, transport, or compat behaviour;
- existing tests contradict the documented contract in a way that needs a
  product decision rather than a fix.

## 15. Closure evidence required

- Baseline-failing / post-fix-passing output for C1 (both races), C2 (control and
  treatment, GIL build), and C4.
- The 3.14t result for the C1 and C2 probes, labelled as manual if not yet in CI.
- Test names added and the suites they run in.
- Confirmation that no `std` lock spans `detach` at each new site, with the
  reviewed file list.
- `fmt`/`clippy`/workspace totals and the Python suite totals.
- A statement that no public symbol, exception identity, or message changed.
- Explicit non-authorization of any tag, publication, or version bump.

## 16. Handoff notes

- The reproduction probes are small (<80 lines each) and depend only on
  `threading`, `socket`, and the installed wheel; the gated-transport Rust
  pattern in `outbound.rs` is the deterministic equivalent and should be
  preferred for CI.
- The GIL-build deadlock probe needs a peer process (`os.fork`) to guarantee the
  read unblocks; without it the probe hangs by design.
- Do not "fix" C1 by making the methods block on a `Mutex` while attached; that
  converts a spurious exception into an interpreter stall.
- `PyConnection.__del__` currently prints to stderr on the unclosed path; keep
  that diagnostic or replace it with `ResourceWarning` deliberately, not
  incidentally.
- Pre-existing flake unrelated to this milestone:
  `update::eggup::tests::absent_destination_fails_closed_without_creating`
  (`ETXTBSY`) passes with `--test-threads=1`.
