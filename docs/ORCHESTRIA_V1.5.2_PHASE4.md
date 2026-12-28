# Orchestria v1.5.2 — Phase 4 · Safe snapshot publication

**28 December 2026** · [Implementation plan](ORCHESTRIA_V1.5.2_IMPLEMENTATION_PLAN.md) · [Phase 1 baseline](ORCHESTRIA_V1.5.2_BASELINE.md) · [Phase 2](ORCHESTRIA_V1.5.2_PHASE2.md) · [Phase 3](ORCHESTRIA_V1.5.2_PHASE3.md)

The local A3 change replaced the shared `&self` `LockFreeSnapshot::publish` API with a unique, non-cloneable, `!Sync` `SnapshotWriter<T>` handle paired with cloneable `SnapshotReader<T>` handles, and upgraded the 4-slot pin/publish handshake to `SeqCst` to eliminate weak-memory StoreLoad reordering races across slot wraparound.

## Publisher and reader inventory

| Snapshot | Creation | Writer owner | Reader owners | Restart and teardown |
|---|---|---|---|---|
| `TelemetrySnapshot` | `AudioStreamer::start()` ([mod.rs](../src/dsp/streamer/mod.rs)) | Moved once via `telemetry_tx_handoff: Arc<Mutex<Option<SnapshotWriter<TelemetrySnapshot>>>>` into `CallbackResources` ([callback.rs](../src/dsp/streamer/callback.rs)). Returned only if dropped before callback #0 (`BufferSize::Fixed` → `Default` retry); never shared across live closures. | `AudioStreamer::telemetry_reader` (`SnapshotReader<TelemetrySnapshot>`) | Each `start()` allocates a fresh `(SnapshotWriter, SnapshotReader)` pair and swaps `telemetry_reader` after `open_output_stream` succeeds. Dropping `output_stream` drops the callback's writer; `Arc` retains shared slots until all readers drop. |
| `AnalysisSnapshot` | `AnalysisWorker::spawn()` ([analysis_worker.rs](../src/dsp/analysis_worker.rs)) | Moved directly into the `orchestria-vis-analysis` worker thread closure (`mut snap_writer`). | `AnalysisWorker::snapshot` (`SnapshotReader<AnalysisSnapshot>`) | `AnalysisWorker::stop()` sets `stop_flag` and joins the thread (dropping the writer). `AnalysisWorker::snapshot()` continues serving the last complete snapshot until `AnalysisWorker` drops. |
| Test harnesses | `build_test_output_callback` ([tests.rs](../src/dsp/streamer/tests.rs)), [realtime_callback.rs](../tests/realtime_callback.rs), [nightly_stress.rs](../tests/nightly_stress.rs) | `telemetry_tx_handoff` holding a single `SnapshotWriter` | `SnapshotReader` returned from `create_snapshot_channel` | Same single-owner handoff contract as production. |

`LockFreeSnapshot<T>` is retained as a type alias for `SnapshotWriter<T>` and re-exported from [dsp/mod.rs](../src/dsp/mod.rs) alongside `create_snapshot_channel`, `SnapshotWriter`, and `SnapshotReader`.

## Synchronization argument

In [callback_metrics.rs](../src/dsp/callback_metrics.rs), `SnapshotShared<T: Copy>` holds 4 `UnsafeCell<T>` slots, 4 `AtomicUsize` pin counts, and `active: AtomicUsize`.

- **Exclusive writer mutation:** `SnapshotWriter::publish(&mut self, value: T)` requires `&mut self`, does not implement `Clone`, and holds `PhantomData<Cell<()>>` (`!Sync`), so Rust rejects sharing `&SnapshotWriter<T>` across threads or calling `publish` through `Arc`. Only this writer modifies `active`, and every candidate satisfies `candidate != cur == active`.
- **Weak-memory fix (`SeqCst`):** On the baseline `Release`/`Acquire` implementation, a writer's `active.store(2, Release)` followed by `readers[1].load(Acquire)` could reorder with a reader's `readers[1].fetch_add(1, AcqRel)` followed by `active.load(Acquire)`, allowing both threads to observe stale values (`0` and `1`) and race on slot 1. Using `SeqCst` on `readers[candidate].load`, `active.store`, `readers[idx].fetch_add`, and `active.load` establishes a single total order that rules out that cycle:
  - If a reader's `fetch_add(1, SeqCst)` precedes the writer's `readers[candidate].load(SeqCst)`, seeing `0` requires the reader's `fetch_sub(1, Release)` (via the contiguous RMW release sequence on `readers[candidate]`) to happen-before the writer's load, ordering the read strictly before the mutation.
  - If the writer's `readers[candidate].load(SeqCst)` precedes the reader's `fetch_add(1, SeqCst)`, the reader's `active.load(SeqCst)` cannot observe an index earlier than `j != candidate`; it reads `slots[candidate]` only if it observes the completed `SeqCst` store publishing `candidate` (or a later complete publication), even if `active` cycled away and back to `candidate` while the reader was delayed.
- **Bounded publication:** `publish` probes at most 3 alternate slots (`1..SNAPSHOT_SLOTS`) and returns `false` without mutating `slots` or `active` when all 3 spare slots are pinned.
- **Safe copy and teardown:** `T: Copy + Send` excludes non-`Send` interior-mutable references (such as `&Cell<U>`), bitwise copy of `T: Copy` cannot panic (guaranteeing every pin increment is paired with a decrement), and `Arc<SnapshotShared<T>>` keeps storage alive until the writer and all readers have dropped.

## Model, compile-fail, and fault tests

- **Compile-fail doctests** on `SnapshotWriter` ([callback_metrics.rs](../src/dsp/callback_metrics.rs)):
  - `E0596`: cannot call `publish` through `&SnapshotWriter`.
  - `E0599`: `SnapshotWriter` cannot be cloned.
  - `E0277`: `Arc<SnapshotWriter<u64>>` cannot be sent/shared across threads (`!Sync`).
- **Deterministic state-space model** (`a3_model_checker_verifies_seqcst_and_catches_baseline_races`):
  - Reproduces the baseline `&self` dual-writer overlapping write race on slot 1.
  - Reproduces the baseline single-writer `Release`/`Acquire` StoreLoad reordering race with a delayed reader; verifies zero races and zero torn reads under `SeqCst`.
  - Exhaustively explores the `SeqCst` 4-slot protocol with 2 concurrent readers (`wrap_states=520`, including a reader paused across full `1 → 2 → 3 → 0 → 1` wraparound) and overlapping release-sequence slot reuse (`reuse_states=91`, confirming pinned slot 1 is skipped while pinned by both readers and reused only after both unpin). Asserts `<= 3` probes per `publish`, zero concurrent read/write overlap, and zero torn reads.
  - Verifies all 6 drop permutations of `(writer, reader1, reader2)` keep `SnapshotShared` alive until the last handle drops (`drop_count == 1`).
- **Bounded spare-slot skip** (`a3_all_spare_slots_busy_skips_bounded_and_recovers`): deterministically pins slots 1, 2, and 3, confirms `publish` returns `false` without modifying slot 0, confirms `load` still returns `(1, 1)`, and confirms unpinning one slot immediately restores publication.
- **Duplicate callback handoff** (`a3_callback_factory_refuses_duplicate_writer_handoff` in [tests.rs](../src/dsp/streamer/tests.rs)): confirms an unused dropped closure returns the writer for `Fixed → Default` retry, a second live closure built from the same factory receives no writer and cannot alias `cb1`, and dropping an active closure retires its writer.
- **Multi-reader contention stress** (`test_lock_free_snapshot_concurrent_stress`): 4 reader threads × 50,000 reads of `[u64; 16]` against 50,000 publications, asserting complete (non-torn) and monotonic snapshots.

## Verification

All checks ran on Linux ARM64 with Rust 1.100.0 after integrating A3. The isolated release `realtime_callback` run started at load average `2.20, 1.60, 1.55` and finished at `3.10, 1.95, 1.67` (compile load included before the 6.43s test run).

| Preset | Block (f) | Budget (µs) | p99.9 (µs) | Max (µs) | Misses | Allocs/Frees/Reallocs | Underruns |
|---:|---:|---:|---:|---:|---:|:---|---:|
| 01 | 64 | 1,333.3 | 44.0 | 64.7 | 0 | 0/0/0 | 2 |
| 01 | 128 | 2,666.7 | 56.0 | 83.1 | 0 | 0/0/0 | 2 |
| 01 | 256 | 5,333.3 | 108.0 | 1,329.2 | 0 | 0/0/0 | 2 |
| 01 | 512 | 10,666.7 | 168.0 | 201.9 | 0 | 0/0/0 | 2 |
| 22 | 64 | 1,333.3 | 46.0 | 61.2 | 0 | 0/0/0 | 2 |
| 22 | 128 | 2,666.7 | 66.0 | 79.5 | 0 | 0/0/0 | 2 |
| 22 | 256 | 5,333.3 | 100.0 | 118.6 | 0 | 0/0/0 | 2 |
| 22 | 512 | 10,666.7 | 188.0 | 2,011.8 | 0 | 0/0/0 | 2 |

- Release `realtime_callback`: 8 passed, 0 failed in 6.43s. All p99.9 values remained well below half a block budget (highest `188.0 µs` vs `5,333.3 µs` half-budget) with zero missed deadlines, zero heap activity, and exact `2` deliberate starvation underruns per cell (depletion calls `2007/6007` at 64f, `2003/6002` at 128f, `2000/6000` at 256f and 512f). Two single-call host scheduling spikes (`1,329.2 µs` at 256f, `2,011.8 µs` at 512f) stayed well within budget.
- Release `nightly_stress`: 4 passed, 0 failed in 0.59s.
- Full debug suite (`ORCHESTRIA_REQUIRE_FFMPEG=1`): 539 passed, 0 failed, 5 ignored (`lib`: 511/5, `main`: 5, `architecture_boundaries`: 2, `audio_accuracy`: 1, `nightly_stress`: 4, `realtime_callback`: 8, `release_qualification`: 4, `spectral_validation`: 1, `doc-tests`: 3 compile-fail). The 5 ignored tests are the 2 live-provider checks and the 3 remaining Phase 1 probes for B1, B2, and B3.
- Architecture checks, formatting on changed files, strict Clippy, and the 147-warning Clippy baseline all passed.

### Reproduce

```bash
rustfmt --edition 2021 --check src/dsp/callback_metrics.rs src/dsp/mod.rs src/dsp/analysis_worker.rs src/dsp/streamer/callback.rs src/dsp/streamer/mod.rs src/dsp/streamer/tests.rs tests/realtime_callback.rs tests/nightly_stress.rs
bash scripts/check_architecture.sh
cargo clippy --locked --all-targets -- -A clippy::all -D clippy::correctness -D clippy::suspicious -D unused_variables -D unused_imports -D dead_code
bash scripts/check_clippy_baseline.sh
cargo test --locked --doc -- --nocapture
cargo test --locked --lib dsp::callback_metrics -- --test-threads=1 --nocapture
cargo test --locked --lib dsp::analysis_worker -- --test-threads=1
cargo test --locked --lib dsp::streamer::tests::a3_callback_factory_refuses_duplicate_writer_handoff -- --test-threads=1
ORCHESTRIA_RT_REPORT_DIR=target/phase4-rt cargo test --release --locked --test realtime_callback -- --test-threads=1 --nocapture
cargo test --release --locked --test nightly_stress -- --test-threads=1
ORCHESTRIA_REQUIRE_FFMPEG=1 cargo test --locked -- --test-threads=1
```

Phase 5 covers B1 and B2 (session-bound loads and exactly-once completion).
