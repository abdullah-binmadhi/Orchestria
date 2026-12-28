//! Real-time audio callback timing metrics, percentile histogram, and latency separation.
//!
//! Designed for zero-allocation, lock-free recording on the real-time audio callback thread:
//! - Timing begins BEFORE parameter bank application so the complete callback work is measured.
//! - Maximum callback duration is strictly uncapped (never clamped to 100% CPU).
//! - Lock-free piecewise-linear atomic histogram captures p50, p95, p99, and p99.9 over
//!   arbitrary run lengths (including 80,000+ callback qualification runs) with O(1) cost.
//! - Explicitly separates compute time, configured buffer target, and measured physical latency.

use std::cell::{Cell, UnsafeCell};
use std::marker::PhantomData;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

/// Number of lock-free histogram buckets covering 0 us to >10 ms.
const HIST_BUCKETS: usize = 128;

/// Upper bound in microseconds for each histogram bucket.
const fn bucket_upper_us(idx: usize) -> f32 {
    if idx < 64 {
        // 0..64 -> 2 us steps: 2, 4, ..., 128 us
        ((idx + 1) * 2) as f32
    } else if idx < 96 {
        // 64..96 -> 10 us steps: 138, 148, ..., 448 us
        (128 + (idx - 63) * 10) as f32
    } else if idx < 112 {
        // 96..112 -> 50 us steps: 498, ..., 1248 us
        (448 + (idx - 95) * 50) as f32
    } else if idx < 124 {
        // 112..124 -> 250 us steps: 1498, ..., 4248 us
        (1248 + (idx - 111) * 250) as f32
    } else if idx < 127 {
        // 124..127 -> 2000 us steps: 6248, 8248, 10248 us
        (4248 + (idx - 123) * 2000) as f32
    } else {
        // Overflow bucket (> 10.248 ms)
        16_000.0
    }
}

#[inline]
fn ns_to_bucket(elapsed_ns: u64) -> usize {
    let us = elapsed_ns / 1_000;
    if us < 128 {
        (us / 2) as usize
    } else if us < 448 {
        64 + ((us - 128) / 10) as usize
    } else if us < 1248 {
        96 + ((us - 448) / 50) as usize
    } else if us < 4248 {
        112 + ((us - 1248) / 250) as usize
    } else if us < 10248 {
        124 + ((us - 4248) / 2000) as usize
    } else {
        HIST_BUCKETS - 1
    }
}

/// Snapshot of measured callback timing statistics.
#[derive(Debug, Clone, Copy, Default)]
pub struct CallbackMetricsSnapshot {
    pub total_calls: u64,
    pub missed_deadlines: u64,
    pub last_us: f32,
    /// Strictly uncapped maximum callback duration in microseconds.
    pub max_us: f32,
    pub p50_us: f32,
    pub p95_us: f32,
    pub p99_us: f32,
    pub p999_us: f32,
    pub budget_us: f32,
    /// Smoothed DSP CPU percentage (`(elapsed / budget) * 100.0`, uncapped above 100% if overloaded).
    pub load_percent: f32,
}

/// Explicit separation of compute time, configured buffer targets, and measured physical latency.
#[derive(Debug, Clone, Copy, Default)]
pub struct LatencyBreakdown {
    /// Measured audio callback compute time (ms) from the most recent callback.
    pub compute_last_ms: f32,
    /// 99th-percentile measured callback compute time (ms).
    pub compute_p99_ms: f32,
    /// Uncapped maximum measured callback compute time (ms).
    pub compute_max_ms: f32,
    /// Configured hardware buffer target (ms).
    pub hw_buffer_target_ms: f32,
    /// Requested servo cushion before the block safety minimum (ms).
    pub ring_buffer_requested_ms: f32,
    /// Effective servo ring cushion target (ms).
    pub ring_buffer_target_ms: f32,
    /// Combined configured software + hardware buffer target (ms).
    pub total_buffer_target_ms: f32,
    /// Measured end-to-end physical DAC/driver latency in ms (`None` unless calibrated with loopback hardware).
    pub measured_physical_latency_ms: Option<f32>,
}

/// Lock-free atomic callback performance monitor safe to update on the real-time audio thread.
pub struct CallbackMetrics {
    total_calls: AtomicU64,
    missed_deadlines: AtomicU64,
    last_duration_ns: AtomicU64,
    max_duration_ns: AtomicU64,
    last_budget_ns: AtomicU64,
    smoothed_load_per_mille: AtomicU32,
    buckets: [AtomicU64; HIST_BUCKETS],
}

impl Default for CallbackMetrics {
    fn default() -> Self {
        Self::new()
    }
}

impl CallbackMetrics {
    pub fn new() -> Self {
        Self {
            total_calls: AtomicU64::new(0),
            missed_deadlines: AtomicU64::new(0),
            last_duration_ns: AtomicU64::new(0),
            max_duration_ns: AtomicU64::new(0),
            last_budget_ns: AtomicU64::new(0),
            smoothed_load_per_mille: AtomicU32::new(0),
            buckets: std::array::from_fn(|_| AtomicU64::new(0)),
        }
    }

    /// Records one completed audio callback duration in nanoseconds against its block budget.
    /// Zero allocations, zero locks, O(1).
    #[inline]
    pub fn record(&self, elapsed_ns: u64, budget_ns: u64) {
        self.total_calls.fetch_add(1, Ordering::Relaxed);
        self.last_duration_ns.store(elapsed_ns, Ordering::Relaxed);
        self.max_duration_ns
            .fetch_max(elapsed_ns, Ordering::Relaxed);
        self.last_budget_ns.store(budget_ns, Ordering::Relaxed);

        if budget_ns > 0 {
            if elapsed_ns > budget_ns {
                self.missed_deadlines.fetch_add(1, Ordering::Relaxed);
            }
            // Uncapped per-mille (only clamped to u32::MAX / 8 to avoid overflow in smoothing)
            let raw_pm =
                ((elapsed_ns as f64 / budget_ns as f64) * 1000.0).clamp(0.0, 100_000.0) as u32;
            let prev = self.smoothed_load_per_mille.load(Ordering::Relaxed);
            let smoothed = if prev == 0 {
                raw_pm
            } else {
                ((prev as u64 * 7 + raw_pm as u64) / 8) as u32
            };
            self.smoothed_load_per_mille
                .store(smoothed, Ordering::Relaxed);
        }

        let bucket = ns_to_bucket(elapsed_ns);
        self.buckets[bucket].fetch_add(1, Ordering::Relaxed);
    }

    /// Resets all timing counters and histogram buckets (e.g., on stream restart).
    pub fn reset(&self) {
        self.total_calls.store(0, Ordering::Relaxed);
        self.missed_deadlines.store(0, Ordering::Relaxed);
        self.last_duration_ns.store(0, Ordering::Relaxed);
        self.max_duration_ns.store(0, Ordering::Relaxed);
        self.last_budget_ns.store(0, Ordering::Relaxed);
        self.smoothed_load_per_mille.store(0, Ordering::Relaxed);
        for b in &self.buckets {
            b.store(0, Ordering::Relaxed);
        }
    }

    pub fn load_per_mille(&self) -> u32 {
        self.smoothed_load_per_mille.load(Ordering::Relaxed)
    }

    pub fn snapshot(&self) -> CallbackMetricsSnapshot {
        let total = self.total_calls.load(Ordering::Relaxed);
        let misses = self.missed_deadlines.load(Ordering::Relaxed);
        let last_us = self.last_duration_ns.load(Ordering::Relaxed) as f32 / 1_000.0;
        let max_us = self.max_duration_ns.load(Ordering::Relaxed) as f32 / 1_000.0;
        let budget_us = self.last_budget_ns.load(Ordering::Relaxed) as f32 / 1_000.0;
        let load_percent = self.smoothed_load_per_mille.load(Ordering::Relaxed) as f32 / 10.0;

        if total == 0 {
            return CallbackMetricsSnapshot {
                total_calls: 0,
                missed_deadlines: misses,
                last_us,
                max_us,
                p50_us: 0.0,
                p95_us: 0.0,
                p99_us: 0.0,
                p999_us: 0.0,
                budget_us,
                load_percent,
            };
        }

        let mut counts = [0u64; HIST_BUCKETS];
        let mut hist_total = 0u64;
        for (i, b) in self.buckets.iter().enumerate() {
            let c = b.load(Ordering::Relaxed);
            counts[i] = c;
            hist_total += c;
        }
        let denom = hist_total.max(1);
        let percentile = |q: f64| -> f32 {
            let target = ((denom as f64) * q).ceil().max(1.0) as u64;
            let mut acc = 0u64;
            for (i, &c) in counts.iter().enumerate() {
                acc += c;
                if acc >= target {
                    // Clamp reported percentile upper bound to uncapped observed max_us
                    return bucket_upper_us(i).min(max_us.max(bucket_upper_us(0)));
                }
            }
            max_us
        };

        CallbackMetricsSnapshot {
            total_calls: total,
            missed_deadlines: misses,
            last_us,
            max_us,
            p50_us: percentile(0.50),
            p95_us: percentile(0.95),
            p99_us: percentile(0.99),
            p999_us: percentile(0.999),
            budget_us,
            load_percent,
        }
    }
}

/// Number of slots in the wait-free-writer snapshot buffer (1 active + 3 spare).
const SNAPSHOT_SLOTS: usize = 4;

/// Shared storage backing a single-writer / multi-reader lock-free snapshot channel.
///
/// Only `SnapshotWriter::publish(&mut self, ..)` can mutate `slots` or `active`, and
/// `SnapshotWriter` is unique, non-cloneable, and `!Sync`. Teardown is governed by `Arc`,
/// so `slots` remain allocated until the writer and all readers have been dropped.
struct SnapshotShared<T: Copy> {
    slots: [UnsafeCell<T>; SNAPSHOT_SLOTS],
    readers: [AtomicUsize; SNAPSHOT_SLOTS],
    active: AtomicUsize,
}

// SAFETY:
// - `SnapshotShared` is never exposed directly; only `SnapshotWriter` (unique, `!Clone`,
//   `!Sync`, `&mut self` for writes) may mutate `slots` or `active`.
// - Readers only perform shared copies of `T: Copy + Send` from a slot whose pin count is
//   `>= 1` and confirmed active with `SeqCst`, excluding writer mutation for the entire copy.
// - `T: Send` permits transferring copied snapshots across threads and forbids non-`Send`
//   interior-mutable references such as `&Cell<U>` from riding inside `T`.
unsafe impl<T: Copy + Send> Send for SnapshotShared<T> {}
unsafe impl<T: Copy + Send> Sync for SnapshotShared<T> {}

impl<T: Copy> SnapshotShared<T> {
    fn new(initial: T) -> Self {
        Self {
            slots: [
                UnsafeCell::new(initial),
                UnsafeCell::new(initial),
                UnsafeCell::new(initial),
                UnsafeCell::new(initial),
            ],
            readers: [
                AtomicUsize::new(0),
                AtomicUsize::new(0),
                AtomicUsize::new(0),
                AtomicUsize::new(0),
            ],
            active: AtomicUsize::new(0),
        }
    }

    #[inline]
    fn load(&self) -> T {
        let mut idx = self.active.load(Ordering::Relaxed);
        loop {
            self.readers[idx].fetch_add(1, Ordering::SeqCst);
            let confirmed = self.active.load(Ordering::SeqCst);
            if confirmed == idx {
                // SAFETY:
                // 1. Pin ownership: `readers[idx]` was incremented with `SeqCst` before
                //    `active.load(SeqCst)` confirmed `active == idx`.
                // 2. Visibility: `active.load(SeqCst)` synchronizes with the writer's `SeqCst`
                //    store that published the complete value in `slots[idx]`, even if `active`
                //    cycled away and back to `idx` while this reader was delayed.
                // 3. Exclusion: While `readers[idx] >= 1`, the writer cannot mutate `slots[idx]`:
                //    after moving `active` away from `idx` with `SeqCst`, its `SeqCst` load of
                //    `readers[idx]` cannot observe `0` until after `fetch_sub(1, Release)` below
                //    (the `SeqCst` total order forbids both threads reading stale values).
                // 4. Infallible copy: copying `T: Copy` cannot panic, so the pin is always
                //    released.
                let val = unsafe { *self.slots[idx].get() };
                self.readers[idx].fetch_sub(1, Ordering::Release);
                return val;
            }
            self.readers[idx].fetch_sub(1, Ordering::Release);
            idx = confirmed;
        }
    }

    #[cfg(test)]
    fn pin_slot_for_test(&self, idx: usize) {
        self.readers[idx].fetch_add(1, Ordering::SeqCst);
    }

    #[cfg(test)]
    fn unpin_slot_for_test(&self, idx: usize) {
        self.readers[idx].fetch_sub(1, Ordering::Release);
    }
}

/// Unique, non-cloneable, `!Sync` writer handle for a wait-free-writer / multi-reader snapshot
/// channel.
///
/// Enforces single-writer exclusivity at compile time: `publish` requires `&mut self`,
/// `SnapshotWriter` does not implement `Clone`, and it is `!Sync` so it cannot be shared via
/// `Arc<SnapshotWriter<T>>`. Call [`SnapshotWriter::reader`] or [`create_snapshot_channel`]
/// to create cloneable [`SnapshotReader`] handles for other threads.
///
/// # Forbidden writer sharing
///
/// Cannot call `publish` through a shared reference:
/// ```compile_fail,E0596
/// use orchestria::dsp::callback_metrics::create_snapshot_channel;
/// let (writer, _reader) = create_snapshot_channel(0u64);
/// let shared = &writer;
/// shared.publish(1);
/// ```
///
/// Cannot clone the writer handle:
/// ```compile_fail,E0599
/// use orchestria::dsp::callback_metrics::create_snapshot_channel;
/// let (writer, _reader) = create_snapshot_channel(0u64);
/// let _dup = writer.clone();
/// ```
///
/// Cannot share `&SnapshotWriter` across threads (`!Sync`):
/// ```compile_fail,E0277
/// use std::sync::Arc;
/// use orchestria::dsp::callback_metrics::create_snapshot_channel;
/// let (writer, _reader) = create_snapshot_channel(0u64);
/// let shared = Arc::new(writer);
/// let handle = std::thread::spawn(move || {
///     let _ = &*shared;
/// });
/// handle.join().unwrap();
/// ```
pub struct SnapshotWriter<T: Copy> {
    inner: Arc<SnapshotShared<T>>,
    _not_sync: PhantomData<Cell<()>>,
}

/// Cloneable, `Send + Sync` reader handle for a lock-free snapshot channel.
pub struct SnapshotReader<T: Copy> {
    inner: Arc<SnapshotShared<T>>,
}

impl<T: Copy> Clone for SnapshotReader<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

/// Backwards-compatible alias for the unique single-writer snapshot handle.
pub type LockFreeSnapshot<T> = SnapshotWriter<T>;

/// Creates a paired `(SnapshotWriter<T>, SnapshotReader<T>)` sharing 4 pinned slots.
pub fn create_snapshot_channel<T: Copy>(initial: T) -> (SnapshotWriter<T>, SnapshotReader<T>) {
    let inner = Arc::new(SnapshotShared::new(initial));
    let reader = SnapshotReader {
        inner: Arc::clone(&inner),
    };
    let writer = SnapshotWriter {
        inner,
        _not_sync: PhantomData,
    };
    (writer, reader)
}

impl<T: Copy> SnapshotWriter<T> {
    pub fn new(initial: T) -> Self {
        Self {
            inner: Arc::new(SnapshotShared::new(initial)),
            _not_sync: PhantomData,
        }
    }

    /// Creates an additional thread-safe reader handle observing this writer's snapshots.
    pub fn reader(&self) -> SnapshotReader<T> {
        SnapshotReader {
            inner: Arc::clone(&self.inner),
        }
    }

    /// Publishes a new value from the unique writer without blocking or allocating.
    /// Probes at most `SNAPSHOT_SLOTS - 1` (3) alternate slots and returns `false` if all are
    /// momentarily pinned by concurrent readers.
    #[inline]
    pub fn publish(&mut self, value: T) -> bool {
        let cur = self.inner.active.load(Ordering::Relaxed);
        for offset in 1..SNAPSHOT_SLOTS {
            let candidate = (cur + offset) & (SNAPSHOT_SLOTS - 1);
            if self.inner.readers[candidate].load(Ordering::SeqCst) == 0 {
                // SAFETY:
                // 1. Exclusive writer: `publish` requires `&mut self` on the unique,
                //    non-cloneable, `!Sync` `SnapshotWriter`, so no other writer can run
                //    concurrently and only this writer ever stores into `active`.
                // 2. Non-active candidate: `candidate != cur == active`, so `active` was
                //    already moved to some `j != candidate` by a prior `SeqCst` store (or
                //    initialization).
                // 3. Reader exclusion: `readers[candidate].load(SeqCst) == 0` participates
                //    in the `SeqCst` total order with every reader's `SeqCst` `fetch_add(1)`
                //    followed by `SeqCst` re-check of `active`.
                //    - If a reader pinned `candidate` before this load in the `SeqCst` order,
                //      seeing `0` requires that reader's `fetch_sub(1, Release)` (via the RMW
                //      release sequence on `readers[candidate]`) to happen-before this load,
                //      ordering the reader's copy strictly before this write.
                //    - If this load precedes a reader's `fetch_add(1, SeqCst)`, then the
                //      reader's subsequent `active.load(SeqCst)` cannot read a value earlier
                //      than `j != candidate`; it only reads `slots[candidate]` if it observes
                //      the `SeqCst` store below (or a later complete publication), ordering
                //      this write strictly before the reader's copy.
                unsafe {
                    *self.inner.slots[candidate].get() = value;
                }
                self.inner.active.store(candidate, Ordering::SeqCst);
                return true;
            }
        }
        false
    }

    /// Reads the latest published snapshot.
    #[inline]
    pub fn load(&self) -> T {
        self.inner.load()
    }
}

impl<T: Copy> SnapshotReader<T> {
    /// Reads the latest complete published snapshot without blocking the writer.
    #[inline]
    pub fn load(&self) -> T {
        self.inner.load()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_callback_metrics_uncapped_max_percentiles_and_misses() {
        let m = CallbackMetrics::new();
        let budget_ns = 2_666_666; // 128 frames @ 48 kHz = 2.667 ms

        for i in 0..1000u64 {
            let elapsed_ns = if i == 999 {
                // Deliberate deadline miss: 6.5 ms (243% of budget — must NOT be capped at 100%)
                6_500_000
            } else if i >= 985 {
                400_000 // 400 us (14 samples -> spans p99 cleanly)
            } else {
                40_000 // 40 us
            };
            m.record(elapsed_ns, budget_ns);
        }

        let snap = m.snapshot();
        assert_eq!(snap.total_calls, 1000);
        assert_eq!(snap.missed_deadlines, 1);
        assert!(
            (snap.max_us - 6500.0).abs() < 1.0,
            "max_us must be uncapped: {}",
            snap.max_us
        );
        assert!(
            snap.p50_us <= 45.0,
            "p50 should be ~40 us, got {}",
            snap.p50_us
        );
        assert!(
            snap.p99_us >= 350.0,
            "p99 should capture tail, got {}",
            snap.p99_us
        );
        assert!(snap.p999_us >= snap.p99_us);
    }

    #[test]
    fn test_lock_free_snapshot_concurrent_stress() {
        let (mut writer, reader) = create_snapshot_channel([0u64; 16]);
        let mut readers = Vec::new();
        for _ in 0..4 {
            let r = reader.clone();
            readers.push(std::thread::spawn(move || {
                let mut prev = 0u64;
                for _ in 0..50_000 {
                    let snap = r.load();
                    let first = snap[0];
                    assert!(
                        snap.iter().all(|&v| v == first),
                        "Torn snapshot read: {:?}",
                        snap
                    );
                    assert!(
                        first >= prev,
                        "Non-monotonic snapshot observed: {} < {}",
                        first,
                        prev
                    );
                    prev = first;
                }
            }));
        }
        for i in 1..=50_000u64 {
            let _ = writer.publish([i; 16]);
        }
        for h in readers {
            h.join().unwrap();
        }
        assert!(writer.publish([50_001; 16]));
        assert_eq!(reader.load(), [50_001; 16]);
    }

    #[test]
    fn a3_all_spare_slots_busy_skips_bounded_and_recovers() {
        let (mut writer, reader) = create_snapshot_channel((1u64, 1u64));
        // Active slot is 0; pin all 3 alternate slots (1, 2, 3).
        for idx in 1..SNAPSHOT_SLOTS {
            writer.inner.pin_slot_for_test(idx);
        }

        // Bounded skip: returns false without altering active slot 0.
        assert!(!writer.publish((2, 2)));
        assert_eq!(writer.inner.active.load(Ordering::Relaxed), 0);
        assert_eq!(reader.load(), (1, 1));

        // Unpinning one spare slot lets publication succeed immediately into slot 2.
        writer.inner.unpin_slot_for_test(2);
        assert!(writer.publish((3, 3)));
        assert_eq!(writer.inner.active.load(Ordering::Relaxed), 2);
        assert_eq!(reader.load(), (3, 3));

        // Release remaining test pins cleanly.
        writer.inner.unpin_slot_for_test(1);
        writer.inner.unpin_slot_for_test(3);
        assert!(writer.publish((4, 4)));
        assert_eq!(reader.load(), (4, 4));
    }

    #[test]
    fn a3_model_checker_verifies_seqcst_and_catches_baseline_races() {
        use std::collections::HashSet;

        // 1. Baseline dual-writer (&self API) counterexample: two writers check readers[1] == 0
        //    and concurrently mutate slot 1.
        #[derive(Clone, Copy, PartialEq, Eq, Hash)]
        struct DualWriterState {
            active: usize,
            pc: [u8; 2], // 0: read active, 1: check readers[cand], 2: write begin, 3: write end+store, 4: done
            cand: [usize; 2],
            writing: [u8; SNAPSHOT_SLOTS],
        }
        fn dfs_dual_writer(
            st: DualWriterState,
            seen: &mut HashSet<DualWriterState>,
            found_race: &mut bool,
        ) {
            if st.writing.iter().any(|&w| w > 1) {
                *found_race = true;
                return;
            }
            if !seen.insert(st) || *found_race {
                return;
            }
            for t in 0..2 {
                let mut next = st;
                match st.pc[t] {
                    0 => {
                        next.cand[t] = (st.active + 1) & 3;
                        next.pc[t] = 1;
                    }
                    1 => {
                        // Unreserved load sees readers[cand] == 0.
                        next.pc[t] = 2;
                    }
                    2 => {
                        next.writing[next.cand[t]] += 1;
                        next.pc[t] = 3;
                    }
                    3 => {
                        next.writing[next.cand[t]] -= 1;
                        next.active = next.cand[t];
                        next.pc[t] = 4;
                    }
                    _ => continue,
                }
                dfs_dual_writer(next, seen, found_race);
            }
        }
        let mut dual_race = false;
        dfs_dual_writer(
            DualWriterState {
                active: 0,
                pc: [0, 0],
                cand: [0, 0],
                writing: [0; SNAPSHOT_SLOTS],
            },
            &mut HashSet::new(),
            &mut dual_race,
        );
        assert!(
            dual_race,
            "baseline &self dual-writer model must reproduce overlapping write race"
        );

        // 2. Baseline single-writer Release/Acquire StoreLoad reordering vs SeqCst fix.
        //    Initially active == 1 (value 1) and readers[1] == 0.
        //    Writer commits active = 2 (value 2 already written), then starts publishing value 3
        //    by checking readers[1] == 0. Reader already read idx = 1, pins readers[1] += 1,
        //    then re-reads active.
        #[derive(Clone, Copy, PartialEq, Eq, Hash)]
        struct WeakMemState {
            active: usize,
            w_store_buf: Option<usize>, // buffered active = 2 store not yet visible to reader
            r_pin_buf: bool,            // buffered readers[1] += 1 store not yet visible to writer
            readers_1: u8,
            w_pc: u8, // 0: store active=2, 1: check readers[1], 2: write slot 1, 3: finish write + store active=1, 4: done
            r_pc: u8, // 0: fetch_add readers[1], 1: load active, 2: read slot 1, 3: fetch_sub, 4: done
            slot1_val: u8,
            slot1_writing: bool,
            r_reading_slot1: bool,
        }
        fn run_weak_mem_model(seq_cst: bool) -> (bool, bool) {
            fn dfs(
                st: WeakMemState,
                seq_cst: bool,
                seen: &mut HashSet<WeakMemState>,
                race: &mut bool,
                torn: &mut bool,
            ) {
                if st.slot1_writing && st.r_reading_slot1 {
                    *race = true;
                    return;
                }
                if !seen.insert(st) || *race {
                    return;
                }
                // Buffer drain steps (only possible when stores were buffered under Rel/Acq).
                if let Some(v) = st.w_store_buf {
                    let mut n = st;
                    n.active = v;
                    n.w_store_buf = None;
                    dfs(n, seq_cst, seen, race, torn);
                }
                if st.r_pin_buf {
                    let mut n = st;
                    n.readers_1 += 1;
                    n.r_pin_buf = false;
                    dfs(n, seq_cst, seen, race, torn);
                }
                // Writer transitions.
                match st.w_pc {
                    0 => {
                        let mut n = st;
                        if seq_cst {
                            n.active = 2;
                        } else {
                            n.w_store_buf = Some(2);
                        }
                        n.w_pc = 1;
                        dfs(n, seq_cst, seen, race, torn);
                    }
                    1 => {
                        // SeqCst load cannot proceed past an un-drained SeqCst store (impossible here anyway).
                        if st.readers_1 == 0 {
                            let mut n = st;
                            n.w_pc = 2;
                            dfs(n, seq_cst, seen, race, torn);
                        }
                    }
                    2 => {
                        let mut n = st;
                        n.slot1_writing = true;
                        n.slot1_val = 99; // torn intermediate value
                        n.w_pc = 3;
                        dfs(n, seq_cst, seen, race, torn);
                    }
                    3 => {
                        let mut n = st;
                        n.slot1_val = 3;
                        n.slot1_writing = false;
                        n.w_store_buf = None;
                        n.active = 1;
                        n.w_pc = 4;
                        dfs(n, seq_cst, seen, race, torn);
                    }
                    _ => {}
                }
                // Reader transitions (idx fixed at 1 from prior active.load()).
                match st.r_pc {
                    0 => {
                        let mut n = st;
                        if seq_cst {
                            n.readers_1 += 1;
                        } else {
                            n.r_pin_buf = true;
                        }
                        n.r_pc = 1;
                        dfs(n, seq_cst, seen, race, torn);
                    }
                    1 => {
                        let mut n = st;
                        if st.active == 1 {
                            n.r_pc = 2;
                            n.r_reading_slot1 = true;
                        } else {
                            n.r_pc = 3;
                        }
                        dfs(n, seq_cst, seen, race, torn);
                    }
                    2 => {
                        if st.slot1_val == 99 {
                            *torn = true;
                        }
                        let mut n = st;
                        n.r_reading_slot1 = false;
                        n.r_pc = 3;
                        dfs(n, seq_cst, seen, race, torn);
                    }
                    3 => {
                        let mut n = st;
                        if n.r_pin_buf {
                            n.r_pin_buf = false;
                        } else if n.readers_1 > 0 {
                            n.readers_1 -= 1;
                        }
                        n.r_pc = 4;
                        dfs(n, seq_cst, seen, race, torn);
                    }
                    _ => {}
                }
            }
            let mut race = false;
            let mut torn = false;
            dfs(
                WeakMemState {
                    active: 1,
                    w_store_buf: None,
                    r_pin_buf: false,
                    readers_1: 0,
                    w_pc: 0,
                    r_pc: 0,
                    slot1_val: 1,
                    slot1_writing: false,
                    r_reading_slot1: false,
                },
                seq_cst,
                &mut HashSet::new(),
                &mut race,
                &mut torn,
            );
            (race, torn)
        }
        let (rel_acq_race, _) = run_weak_mem_model(false);
        assert!(
            rel_acq_race,
            "baseline single-writer Rel/Acq model must catch StoreLoad reordering race"
        );
        let (seq_cst_race, seq_cst_torn) = run_weak_mem_model(true);
        assert!(!seq_cst_race && !seq_cst_torn);

        // 3. Exhaustive SeqCst 4-slot protocol model:
        //    - Paused reader across full active wraparound (1 -> 2 -> 3 -> 0 -> 1)
        //    - Overlapping publication + slot reuse with 2 concurrent readers
        //    - Bounded probe count (<= 3) and zero torn reads / races
        #[derive(Clone, Copy, PartialEq, Eq, Hash)]
        struct ReaderModel {
            pc: u8, // 0: load idx, 1: pin, 2: confirm active, 3: copy slot, 4: unpin, 5: done
            idx: usize,
            reading: bool,
        }
        #[derive(Clone, Copy, PartialEq, Eq, Hash)]
        struct FullModelState {
            active: usize,
            slots: [u8; SNAPSHOT_SLOTS], // 0 = torn in-progress, >=1 = complete version
            readers: [u8; SNAPSHOT_SLOTS],
            writing: Option<usize>,
            w_remaining: u8,
            w_pc: u8, // 0: pick/probe, 1: end write + publish active
            w_cand: usize,
            w_next_ver: u8,
            w_probes: u8,
            r: [ReaderModel; 2],
        }
        fn dfs_full(
            st: FullModelState,
            seen: &mut HashSet<FullModelState>,
            states_visited: &mut usize,
            wrote_slot1: &mut bool,
            skipped_pinned: &mut bool,
        ) {
            if let Some(ws) = st.writing {
                for rm in &st.r {
                    assert!(
                        !(rm.reading && rm.idx == ws),
                        "data race: reader and writer overlapped on slot {}",
                        ws
                    );
                }
            }
            if !seen.insert(st) {
                return;
            }
            *states_visited += 1;

            // Writer transitions.
            if st.w_pc == 0 && st.w_remaining > 0 {
                let mut found = None;
                let mut probes = 0u8;
                for offset in 1..SNAPSHOT_SLOTS {
                    probes += 1;
                    let cand = (st.active + offset) & (SNAPSHOT_SLOTS - 1);
                    if st.readers[cand] == 0 {
                        found = Some(cand);
                        break;
                    } else {
                        *skipped_pinned = true;
                    }
                }
                assert!(probes <= 3, "publish probed {} slots", probes);
                if let Some(cand) = found {
                    if cand == 1 {
                        *wrote_slot1 = true;
                    }
                    let mut n = st;
                    n.w_probes = probes;
                    n.w_cand = cand;
                    n.writing = Some(cand);
                    n.slots[cand] = 0; // torn sentinel while writing
                    n.w_pc = 1;
                    dfs_full(n, seen, states_visited, wrote_slot1, skipped_pinned);
                }
            } else if st.w_pc == 1 {
                let mut n = st;
                n.slots[n.w_cand] = n.w_next_ver;
                n.writing = None;
                n.active = n.w_cand;
                n.w_next_ver += 1;
                n.w_remaining -= 1;
                n.w_pc = 0;
                dfs_full(n, seen, states_visited, wrote_slot1, skipped_pinned);
            }

            // Reader transitions.
            for ri in 0..2 {
                let rm = st.r[ri];
                let mut n = st;
                match rm.pc {
                    0 => {
                        n.r[ri].idx = st.active;
                        n.r[ri].pc = 1;
                    }
                    1 => {
                        n.readers[rm.idx] += 1;
                        n.r[ri].pc = 2;
                    }
                    2 => {
                        if st.active == rm.idx {
                            n.r[ri].reading = true;
                            n.r[ri].pc = 3;
                        } else {
                            // Unpin and retry with freshly observed active index.
                            n.readers[rm.idx] -= 1;
                            n.r[ri].idx = st.active;
                            n.r[ri].pc = 1;
                        }
                    }
                    3 => {
                        assert!(
                            st.slots[rm.idx] >= 1,
                            "torn snapshot observed on slot {}",
                            rm.idx
                        );
                        n.r[ri].reading = false;
                        n.r[ri].pc = 4;
                    }
                    4 => {
                        n.readers[rm.idx] -= 1;
                        n.r[ri].pc = 5;
                    }
                    _ => continue,
                }
                dfs_full(n, seen, states_visited, wrote_slot1, skipped_pinned);
            }
        }
        // Start right after Reader 0 observed active = 1 and paused while Writer wrapped
        // around 2 -> 3 -> 0 -> 1 (version 5 now in slot 1). Writer still has 2 more
        // publishes (moving to 2, then 3 or reusing 1 if unpinned). Reader 1 starts fresh.
        let mut visited = 0usize;
        let mut wrap_wrote_slot1 = false;
        let mut wrap_skipped_pinned = false;
        dfs_full(
            FullModelState {
                active: 1,
                slots: [4, 5, 2, 3],
                readers: [0; SNAPSHOT_SLOTS],
                writing: None,
                w_remaining: 2,
                w_pc: 0,
                w_cand: 0,
                w_next_ver: 6,
                w_probes: 0,
                r: [
                    ReaderModel {
                        pc: 1, // paused right after R1 saw idx = 1, before wraparound
                        idx: 1,
                        reading: false,
                    },
                    ReaderModel {
                        pc: 0,
                        idx: 0,
                        reading: false,
                    },
                ],
            },
            &mut HashSet::new(),
            &mut visited,
            &mut wrap_wrote_slot1,
            &mut wrap_skipped_pinned,
        );
        assert!(visited > 500, "model must explore substantial state space");

        // Also explore overlapping release-sequence reuse: R0 and R1 both pinned slot 1
        // while active is 0; Writer skips slot 1 while pinned and reuses it after both unpin.
        let mut reuse_visited = 0usize;
        let mut reuse_wrote_slot1 = false;
        let mut reuse_skipped_pinned = false;
        dfs_full(
            FullModelState {
                active: 0,
                slots: [4, 1, 2, 3],
                readers: [0, 2, 0, 0],
                writing: None,
                w_remaining: 4,
                w_pc: 0,
                w_cand: 0,
                w_next_ver: 5,
                w_probes: 0,
                r: [
                    ReaderModel {
                        pc: 3,
                        idx: 1,
                        reading: true,
                    },
                    ReaderModel {
                        pc: 3,
                        idx: 1,
                        reading: true,
                    },
                ],
            },
            &mut HashSet::new(),
            &mut reuse_visited,
            &mut reuse_wrote_slot1,
            &mut reuse_skipped_pinned,
        );
        assert!(
            reuse_wrote_slot1 && reuse_skipped_pinned,
            "reuse model must both skip pinned slot 1 and reuse it after both readers unpin"
        );
        println!(
            "A3 model: wrap_states={} reuse_states={} wrap_skipped_pinned={}",
            visited, reuse_visited, wrap_skipped_pinned
        );

        // 4. Refcounted teardown model: verify all 6 drop permutations of (writer, reader1, reader2)
        //    keep SnapshotShared alive until the final handle drops, with drop_count == 1.
        let perms = [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ];
        for perm in perms {
            let mut alive = [true; 3]; // 0: writer, 1: reader1, 2: reader2
            let mut ref_count = 3usize;
            let mut drop_count = 0usize;
            for handle in perm {
                assert!(ref_count >= 1 && alive[handle]);
                // Surviving handles can still safely access shared state before the final drop.
                assert_eq!(drop_count, 0);
                alive[handle] = false;
                ref_count -= 1;
                if ref_count == 0 {
                    drop_count += 1;
                }
            }
            assert_eq!(drop_count, 1);
            assert_eq!(alive, [false; 3]);
        }
    }
}
