//! Real-time audio callback timing metrics, percentile histogram, and latency separation.
//!
//! Designed for zero-allocation, lock-free recording on the real-time audio callback thread:
//! - Timing begins BEFORE parameter bank application so the complete callback work is measured.
//! - Maximum callback duration is strictly uncapped (never clamped to 100% CPU).
//! - Lock-free piecewise-linear atomic histogram captures p50, p95, p99, and p99.9 over
//!   arbitrary run lengths (including 80,000+ callback qualification runs) with O(1) cost.
//! - Explicitly separates compute time, configured buffer target, and measured physical latency.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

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
    /// Configured servo ring cushion target (ms).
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

/// Wait-free, data-race-free, zero-allocation single-writer / multi-reader snapshot slot.
///
/// Uses 4 pinned slots so a single real-time writer (audio callback or analysis worker) can
/// publish `Copy` snapshots without any mutex, while concurrent UI/test readers pin a slot
/// with an atomic reference count before copying.
pub struct LockFreeSnapshot<T: Copy> {
    slots: [UnsafeCell<T>; 4],
    readers: [AtomicU32; 4],
    active: AtomicUsize,
}

// SAFETY: Single-writer publication only writes to a slot `s != active` that has `readers[s] == 0`
// observed with `Acquire`, then publishes `s` with `Release`. Readers pin `idx` with `AcqRel`,
// re-verify `active == idx` with `Acquire`, copy `T`, and unpin with `Release`.
unsafe impl<T: Copy + Send> Send for LockFreeSnapshot<T> {}
unsafe impl<T: Copy + Send> Sync for LockFreeSnapshot<T> {}

impl<T: Copy> LockFreeSnapshot<T> {
    pub fn new(initial: T) -> Self {
        Self {
            slots: [
                UnsafeCell::new(initial),
                UnsafeCell::new(initial),
                UnsafeCell::new(initial),
                UnsafeCell::new(initial),
            ],
            readers: [
                AtomicU32::new(0),
                AtomicU32::new(0),
                AtomicU32::new(0),
                AtomicU32::new(0),
            ],
            active: AtomicUsize::new(0),
        }
    }

    /// Publishes a new value from the single writer thread without blocking or allocating.
    /// Returns `true` if published, or `false` if all alternate slots are momentarily pinned.
    #[inline]
    pub fn publish(&self, value: T) -> bool {
        let cur = self.active.load(Ordering::Relaxed);
        for offset in 1..4 {
            let candidate = (cur + offset) & 3;
            if self.readers[candidate].load(Ordering::Acquire) == 0 {
                // SAFETY: `candidate != active` so no new reader can select it, and `readers == 0`
                // with `Acquire` guarantees all prior readers have completed their copy.
                unsafe {
                    *self.slots[candidate].get() = value;
                }
                self.active.store(candidate, Ordering::Release);
                return true;
            }
        }
        false
    }

    /// Reads the latest published snapshot without blocking the writer.
    #[inline]
    pub fn load(&self) -> T {
        loop {
            let idx = self.active.load(Ordering::Acquire);
            self.readers[idx].fetch_add(1, Ordering::AcqRel);
            if self.active.load(Ordering::Acquire) == idx {
                // SAFETY: Slot `idx` is pinned (`readers[idx] >= 1`) and active, so the writer
                // cannot mutate it until after we release the pin below.
                let val = unsafe { *self.slots[idx].get() };
                self.readers[idx].fetch_sub(1, Ordering::Release);
                return val;
            }
            self.readers[idx].fetch_sub(1, Ordering::Release);
        }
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
        use std::sync::Arc;
        let slot = Arc::new(LockFreeSnapshot::new((0u64, 0u64)));
        let reader_slot = Arc::clone(&slot);
        let reader = std::thread::spawn(move || {
            for _ in 0..50_000 {
                let (a, b) = reader_slot.load();
                assert_eq!(a, b, "Torn snapshot read: {} != {}", a, b);
            }
        });
        for i in 1..=50_000u64 {
            slot.publish((i, i));
        }
        reader.join().unwrap();
        assert_eq!(slot.load(), (50_000, 50_000));
    }
}
