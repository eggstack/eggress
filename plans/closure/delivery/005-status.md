# Delivery Milestone 005 — Closure Status

Status: closed

Source implementation plan:

- `plans/implementation/delivery/005-python-binding-concurrency-correctness.md`

Source subsystem roadmap:

- `plans/subsystems/delivery-roadmap.md` (§7 Milestone 5, §12 status table)

Applicable ADR:

- `plans/adrs/ADR-0007-python-free-threaded-support-boundary.md` (accepted 2026-12-03)

Repository baseline reviewed: `82f4562`

Implementation commits or pull requests:

- `4043317` — `python: make the binding concurrency contract true (M005)`
- `82f4562` — ADR-0007 acceptance and handoff registration (this record's baseline)

## 1. Executive finding

The documented concurrency contract is now true on the ordinary (GIL) build.
Overlapping lifecycle calls no longer raise `RuntimeError: Already borrowed`,
`close()` interrupts a pending `read()` instead of waiting for the peer, and a
second reader no longer stalls every other Python thread while it waits.

The defects were real on the baseline and are now measured both ways. Running
the new probe module against a baseline worktree (`82f4562`, its own build and
interpreter) produced **6 failed, 3 passed**. The same module against the fixed
build produces **9 passed in 1.50 s**. The failures were four `Already borrowed`
races, a `close()` that never returned within the 5 s child bound, and a
blocked second reader that starved the counter thread until the same bound.

No public Python symbol, exception identity, or existing message changed.

## 2. Requirement-to-evidence matrix

| Requirement | Evidence | Result | Notes |
|---|---|---|---|
| Concurrent `shutdown()` is idempotent (C1) | `test_concurrent_shutdown_is_idempotent` — 20 barrier-synchronised trials × 4 threads | pass | baseline child raised `Already borrowed` |
| `status()` racing `shutdown()` never raises a borrow error (C1) | `test_shutdown_racing_status_does_not_raise_borrow_error` — 5 status threads × 100 calls + one shutdown | pass | baseline child raised `Already borrowed`; `handle consumed` is the only accepted error |
| Double `start()` yields one handle and one documented error (C1) | `test_double_start_raises_already_started` — 5 trials | pass | baseline raised `Already borrowed` instead of "already started" |
| Duplicate `restore()` is idempotent (C1) | `test_duplicate_restore_is_idempotent` | pass (platform-refusal skip honoured) | baseline raised `Already borrowed` |
| Shared borrows still work (C1 non-regression) | `test_concurrent_status_and_metrics` — 8 threads × 20 calls | pass | passes on baseline too; guards the fix |
| `close()` interrupts a pending read (C2) | `test_close_interrupts_pending_read` asserts `close()` < 0.8 s with a peer that never writes | pass | baseline child timed out at 5 s |
| `close()` is idempotent under a pending read | Rust `close_is_idempotent_under_pending_read` | pass | two closes succeed, read unblocks |
| No read path hoards the GIL (C3) | `test_concurrent_reads_do_not_stall_other_threads` — counter gap < 0.15 s while a second read is blocked | pass | baseline child timed out at 5 s |
| Second reader serialises without stalling | Rust `second_reader_observes_close_while_first_is_pending` | pass | documents what it does and does not prove |
| No `std` lock spans `detach` | Reviewed sites: `service.rs` (service/handle), `connection.rs`, `system_proxy.rs`, `outbound.rs` | pass | every guard is created inside the detached closure; the read slot's critical sections contain no await |
| Bridge first-use binding is atomic (C4) | `AsyncBridge._bind_loop` check-then-set under `self._lock`; `test_async_bridge_two_thread_first_use_raises_loop_affinity` | pass | **does not fail on baseline** — see §10 |
| Cancelled bridge call leaves the bridge reusable | `test_cancelled_then_reused_bridge` | pass | passes on baseline; guards the lock change |
| Public symbol set and hierarchy unchanged | `python/tests/test_api_boundary_closure.py` | pass | part of the focused run |
| Existing messages unchanged | full suite diff-free against baseline expectations; `map_error` paths untouched | pass | new messages only for poisoned lifecycle locks |
| `__del__` still non-blocking with its original warning | `connection.rs` `try_lock` + verbatim string | pass | no `std::mem::forget` introduced |
| No `unsafe` | workspace `unsafe_code = "deny"`; clippy clean | pass | — |

## 3. Production implementation evidence

- `crates/eggress-python/src/service.rs`: `PyEggressService` and
  `PyEggressHandle` hold `Mutex<Option<_>>`. `start`,
  `start_with_compatibility_options`, `shutdown`, `status`, `metrics_text`,
  `bound_addresses`, `reload_toml`, and `__exit__` take `&self`. Each acquires
  its lock inside `py.detach`; mutation sites take the value and drop the guard
  before blocking startup/shutdown.
- `crates/eggress-python/src/connection.rs`: the handle moves to
  `Mutex<Option<EggressHandle>>`; `close`, `wait_closed`, and `__exit__` take
  `&self`. `begin_close` CAS semantics, the single live-count decrement, and the
  exact `__del__` warning are preserved. `__del__` reaches the handle through
  `try_lock` (poison is recovered) so finalization never waits.
- `crates/eggress-python/src/system_proxy.rs`: `restore` takes `&self`, takes
  the `AppliedProxy` inside `detach`, and maps the same `ValueError` messages.
- `crates/eggress-python/src/outbound.rs`: `PyOutboundStream` gains
  `read_gate: tokio::sync::Mutex<()>` and `closed_tx: watch::Sender<bool>`. A
  read blocks on the gate inside `block_on` (detached), takes the read half
  under a short `std` mutex, and `select! { biased; ... }`s the read against
  `closed.changed()`. `close()` sets the watch flag first, then drops an idle
  read half and closes the write pump. Length limits, `read(-1)` semantics,
  `ConnectionClosedError("outbound stream is closed")`, and the
  `read failed`/`readexactly failed` wording are unchanged.
- `python/eggress/_asyncio.py`: `_bind_loop` performs the closed-check,
  loop-affinity check, and binding under `self._lock`; `run()` reuses the
  returned loop instead of re-reading `self._loop`. `CloseWaiter` documents
  `is_closed`/`is_closing` as advisory snapshots.

## 4. Verification executed

### Commands run

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked --no-fail-fast
(cd crates/eggress-python && ../../.venv/bin/maturin develop)
.venv/bin/python -m pytest python/tests/test_native_concurrency.py -q
.venv/bin/python -m pytest python/tests/test_threading.py python/tests/test_connection.py \
  python/tests/test_service.py python/tests/test_asyncio_semantic.py \
  python/tests/test_asyncio_bridge_convergence.py python/tests/test_api_boundary_closure.py \
  python/tests/test_outbound_stream_verification.py -q
.venv/bin/python -m pytest python/tests tests/compat -q
# baseline control: worktree at 82f4562 with its own build/interpreter
git worktree add --detach /tmp/m005-baseline 82f4562
CARGO_TARGET_DIR=/tmp/baseline-target maturin build --out /tmp/baseline-dist
/tmp/basevenv/bin/python -m pytest python/tests/test_native_concurrency.py -q
```

### Results

- `cargo fmt --all -- --check`: clean.
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: clean.
- `cargo test --workspace --locked --no-fail-fast`: **3151 passed, 0 failed**
  (the pre-existing `update::eggup::tests::absent_destination_fails_closed_without_creating`
  `ETXTBSY` flake did not appear in this run).
- `cargo test -p eggress-python --locked --lib`: **8 passed, 0 failed**
  (5 pre-existing + 3 new read-path regressions).
- `python/tests/test_native_concurrency.py` on the fixed build: **9 passed in
  1.50 s**.
- Focused Python suites: **232 passed, 12 skipped**.
- Full Python suite: **2323 passed, 115 skipped, 0 failed in 163.41 s**
  (baseline count was 2314 passed; the difference is exactly the 9 new tests).
- Baseline control (`82f4562`): **6 failed, 3 passed in 11.35 s**. Failures:
  `test_concurrent_shutdown_is_idempotent`,
  `test_shutdown_racing_status_does_not_raise_borrow_error`,
  `test_double_start_raises_already_started`,
  `test_duplicate_restore_is_idempotent` (all reporting
  `RuntimeError('Already borrowed')`),
  `test_close_interrupts_pending_read` and
  `test_concurrent_reads_do_not_stall_other_threads` (child timed out at 5 s).
  Passing on baseline: `test_concurrent_status_and_metrics`,
  `test_async_bridge_two_thread_first_use_raises_loop_affinity`,
  `test_cancelled_then_reused_bridge`.
- Rust read-path timings on the fixed build (focused `--nocapture` run):
  `close()` **19.7 µs**, read unblocked **1.9 µs** after the pending-read
  synchronisation point.

Not run in this pass: the free-threaded 3.14t suite (the audit ran it manually
before the change: 2314 passed / 115 skipped); M006 adds the hosted lane.

## 5. Invariant review

- Public Python surface: unchanged; `test_api_boundary_closure.py` passes and no
  symbol was renamed, added, or removed in the diff.
- GIL release: every blocking call still runs under `py.detach`; no path
  acquires a lock before detaching.
- `__del__`: non-blocking, no thread spawn during finalization, no
  `std::mem::forget`, original diagnostics preserved.
- Write semantics: `write()` still completes synchronously; `_submit_write`
  remains the private queue-only path.
- Credentials: no repr, diagnostic, or error path was touched.
- `unsafe_code = "deny"` untouched; no `unsafe` added.

## 6. Failure and recovery review

- **Duplicate close/shutdown**: take-once state; exactly one native shutdown, the
  second caller returns normally (asserted for handles and connections).
- **Close during read**: close sets the signal before touching the slot, so the
  reader is woken even while its half is out of the slot; the reader returns the
  closed-stream error and drops the half.
- **Shutdown during status**: status either completes or raises the existing
  "handle consumed" error; never a borrow error.
- **Cancellation**: guards live only inside synchronous critical sections, so a
  cancelled async caller cannot leave a lock held.
- **Panic safety**: poisoned lifecycle locks map to explicit
  "… lock poisoned" `ConnectionError`/`EggressError` messages; `__del__`
  recovers the poisoned guard instead of panicking.
- **Contention**: concurrent readers serialise on the Tokio gate while detached;
  the interpreter keeps running.

## 7. Migration and compatibility review

- No Python-visible API, signature, return shape, or exception change.
- Behavioural deltas are exactly the three intended ones: no spurious
  `Already borrowed`, `close()` interrupts a read, lifecycle calls are genuinely
  idempotent.
- No config, protocol, transport, tier, manifest, or feature change.
- No version bump, tag, or publication; `v1.0.12` artifacts are unchanged.

## 8. Security review

- No credential-bearing value is added to a message, repr, or log.
- The changes reduce denial-of-service surface: a peer that never sends can no
  longer pin a closer, and a blocked reader can no longer freeze other threads.
- No new dependency, no new network path, no relaxation of a bound.

## 9. Documentation and operations

- `docs/PYTHON_BINDINGS.md`: thread/GIL section now states the idempotency,
  close-interrupts-read, and single-reader guarantees; the async stream note and
  the `Server` thread-safety list match the implemented behaviour.
- `architecture/python-bindings.md`: lock discipline, the `try_lock`
  finalizer path, and the read-cancellation structure.
- `.skills/python-bindings/skill.md`: `close()` wording.
- `docs/python/PYTHON_LIFECYCLE_PARITY.md`: lifecycle concurrency guarantee.

## 10. Unresolved findings

| Severity | Finding | Impact | Required action |
|---|---|---|---|
| low | The C4 probe (`test_async_bridge_two_thread_first_use_raises_loop_affinity`) passes on the baseline build, so it documents the contract but does not reproduce the original TOCTOU | The bridge fix is justified by code inspection, not by a failing-to-passing test | None for closure; the free-threaded lane (M006) exercises the same path with the GIL off, where the race window is real |
| low | The GIL-build window for `Already borrowed` is narrower than on 3.14t; the baseline control reproduced it reliably only because the probes use barrier-synchronised callers | A future regression might pass a single-threaded run | The probe module uses barriers and many trials; keep it in CI |
| low | `PyConnection::__del__` leaves the handle in place when `try_lock` reports `WouldBlock` | Finalization then relies on `EggressHandle` drop to cancel the shutdown token (same fallback the previous code used when no runtime was available) | None; document if a leak is ever observed |

## 11. Roadmap disposition

Milestone closed. The free-threaded wheel work (M006) is unblocked: its hard
dependency was this milestone's closure, and ADR-0007 is already accepted.

## 12. Registry updates

- `plans/registry.md`: Delivery M005 row `active` → `closed` with this record as
  the controlling evidence; M006 row `blocked` → `active`.
- `plans/subsystems/delivery-roadmap.md`: Milestone 5 status, dependency graph,
  and §12 status table.
- `docs/ROADMAP.md`: the workstream subsection now records M005 closed.

Performed in the same commit as this record.
