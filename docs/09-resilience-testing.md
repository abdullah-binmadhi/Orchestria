# 09 — Testing, Verification & Contributor Guide

> **Status:** Current (Rust crate `orchestria`, v1.4.0 qualification workflow).  
> Replaces the legacy Python/pytest testing specification from the pre-Rust prototype.

## 1. Quick Start for Contributors

Toolchain and formatting rules are pinned in [`rust-toolchain.toml`](../rust-toolchain.toml) and [`rustfmt.toml`](../rustfmt.toml).

```bash
# 1. Verify architecture dependency boundaries
bash scripts/check_architecture.sh

# 2. Compile all targets (lib, bin, integration tests)
cargo check --locked --all-targets

# 3. Run strict Clippy checks + baseline warning guard
cargo clippy --locked --all-targets -- \
  -A clippy::all \
  -D clippy::correctness \
  -D clippy::suspicious \
  -D unused_variables \
  -D unused_imports \
  -D dead_code
bash scripts/check_clippy_baseline.sh

# 4. Run the full deterministic test suite
ORCHESTRIA_ACCURACY_REPORT_DIR=target/accuracy-reports \
ORCHESTRIA_RT_REPORT_DIR=target/rt-reports \
cargo test --locked -- --test-threads=1

# 5. Run the 80,000-callback release real-time allocation & latency gate
ORCHESTRIA_RT_REPORT_DIR=target/rt-reports \
cargo test --release --locked --test realtime_callback -- --nocapture

# 6. Format code (keep mechanical formatting isolated from behavioral commits)
cargo fmt --all -- --check
```

## 2. Test Layers & Coverage Map

| Test Suite | Location | What It Verifies |
|---|---|---|
| **Queue Domain** | `src/queue/tests.rs` | Terminal-free `QueueEngine` commands, outcomes, typed errors, stable `entry_id`, generation guards, prefetch isolation, shuffle/loop transitions. |
| **Download Worker** | `src/ui/downloader/worker/mod.rs` | Duplicate-job rejection, cancellation generation invalidation, retry budgets, atomic `.part` staging with zero partial saves on cancel or truncation. |
| **Shared Updater** | `src/harvest/updater/state_machine.rs`, `src/ui/update_modal.rs` | Identical check failure, externally-managed channel, cancellation, and rollback behavior across CLI and TUI. |
| **Input & UI Snapshots** | `src/ui/app/tests.rs` | Keyboard vs mouse `AppAction` state parity; `TestBackend` snapshot renders across `40×12`, `80×24`, `120×40`, `220×70`, workspace/tab focus, and CJK/Unicode metadata. |
| **OS Routing & HAL SHM ABI** | `src/driver/interface.rs`, `src/dsp/shm_capture.rs` | `FakeRoutingBackend` activation/hotplug/rollback transitions; exact C struct size (`262,208 B`), alignment (`64 B`), field `offset_of!`, header version rejection, and multi-revolution cursor wrap. |
| **Offline Audio Accuracy** | `tests/audio_accuracy.rs` | 12 off-diagonal sample-rate pairs (passband ripple & ≥90 dB stopband rejection), ITU-R BS.1770-5 / EBU R128 loudness, block-size invariant 2,048-pt FFT spectrum, 8× oversampled true-peak limiting, and continuous-phase test signals. |
| **Real-Time Callback Gate** | `tests/realtime_callback.rs` | 80,000 callbacks across Presets 01 & 22, 10 active EQ bands, 64–512f @ 48 kHz, rapid edits, concurrent `AnalysisWorker`, and starvation — requiring `0` allocs, `0` frees, `0` reallocs, `0` missed deadlines. |
| **Architecture Exit Gate** | `tests/architecture_boundaries.rs` | Proves adding a sort target or diagnostic meter requires zero platform/provider changes and validates single-source `ReleaseFacts`. |

## 3. Coding & Review Rules

1. **Pair every bug fix with a regression test** that reproduces the old failure before fixing it.
2. **Isolate test state:** Never write to real `~/.config/orchestria`, live sockets, or live OS audio routes in unit tests.
3. **Isolate mechanical formatting:** Run `cargo fmt` in dedicated formatting commits rather than mixing unrelated reformatting into behavioral changes (see [`docs/CODE_QUALITY_BASELINE.md`](CODE_QUALITY_BASELINE.md)).
4. **Respect module boundaries:** Run `bash scripts/check_architecture.sh` before pushing.
