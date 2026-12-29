use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const PCM_SLOTS: usize = 4;
const NO_SLOT: usize = usize::MAX;

/// 4-slot wait-free hazard-pinned PCM buffer bank for lock-free audio-thread rendering.
///
/// Writers (control thread) serialize via `write_lock` (never touched by the audio thread),
/// install new `Arc<Vec<[f32; 2]>>` into an unpinned inactive slot, flip `active_slot` with
/// `Release`, and drop retired buffers strictly on the control thread.
///
/// The real-time audio callback pins `active_slot`, reads directly from `&[[f32; 2]]`, and
/// unpins — zero mutex locks, zero allocations, and zero `Arc` deallocations on the RT thread.
pub(super) struct LockFreePcmBank {
    slots: [UnsafeCell<Option<Arc<Vec<[f32; 2]>>>>; PCM_SLOTS],
    readers: [AtomicU32; PCM_SLOTS],
    active_slot: AtomicUsize,
    active_len: AtomicUsize,
    write_lock: Mutex<()>,
}

// SAFETY: Writers are serialized by `write_lock` and publish `active_slot` with `SeqCst` before
// checking `readers[s].load(SeqCst) == 0`. Readers pin `idx` with `SeqCst`, re-verify
// `active_slot.load(SeqCst) == idx`, only take a shared `&[[f32; 2]]` reference, and release the
// pin with `Release`. The `SeqCst` total order prevents StoreLoad reordering UAF on weak and
// TSO architectures alike.
unsafe impl Send for LockFreePcmBank {}
unsafe impl Sync for LockFreePcmBank {}

impl LockFreePcmBank {
    pub(super) fn new() -> Self {
        Self {
            slots: [
                UnsafeCell::new(None),
                UnsafeCell::new(None),
                UnsafeCell::new(None),
                UnsafeCell::new(None),
            ],
            readers: [
                AtomicU32::new(0),
                AtomicU32::new(0),
                AtomicU32::new(0),
                AtomicU32::new(0),
            ],
            active_slot: AtomicUsize::new(NO_SLOT),
            active_len: AtomicUsize::new(0),
            write_lock: Mutex::new(()),
        }
    }

    #[inline]
    pub(super) fn len(&self) -> usize {
        self.active_len.load(Ordering::Acquire)
    }

    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Publishes a new buffer on the control thread, reclaiming any idle retired slots.
    pub(super) fn publish(&self, data: Vec<[f32; 2]>) {
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let new_len = data.len();
        if new_len == 0 {
            self.active_slot.store(NO_SLOT, Ordering::SeqCst);
            self.active_len.store(0, Ordering::Release);
            self.reclaim_locked();
            return;
        }

        let cur = self.active_slot.load(Ordering::SeqCst);
        let mut chosen = None;
        for s in 0..PCM_SLOTS {
            if s != cur && self.readers[s].load(Ordering::SeqCst) == 0 {
                chosen = Some(s);
                break;
            }
        }
        // Fallback wait if all 3 alternate slots were momentarily pinned (extremely unlikely).
        let target = loop {
            if let Some(s) = chosen {
                break s;
            }
            std::thread::yield_now();
            for s in 0..PCM_SLOTS {
                if s != cur && self.readers[s].load(Ordering::SeqCst) == 0 {
                    chosen = Some(s);
                    break;
                }
            }
        };

        let arc = Arc::new(data);
        // SAFETY: Writer holds `write_lock`, `target != active_slot`, and `readers[target] == 0`
        // observed with `SeqCst`.
        unsafe {
            *self.slots[target].get() = Some(arc);
        }
        self.active_len.store(new_len, Ordering::Release);
        self.active_slot.store(target, Ordering::SeqCst);
        self.reclaim_locked();
    }

    pub(super) fn clear(&self) {
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.active_slot.store(NO_SLOT, Ordering::SeqCst);
        self.active_len.store(0, Ordering::Release);
        self.reclaim_locked();
    }

    /// Drops retired `Arc<Vec<[f32; 2]>>` buffers on the control thread once no reader holds them.
    pub(super) fn reclaim_retired(&self) -> usize {
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.reclaim_locked()
    }

    fn reclaim_locked(&self) -> usize {
        let cur = self.active_slot.load(Ordering::SeqCst);
        let mut reclaimed = 0;
        for s in 0..PCM_SLOTS {
            if s != cur && self.readers[s].load(Ordering::SeqCst) == 0 {
                // SAFETY: Exclusive control-thread access; slot is inactive and has zero readers.
                let prev = unsafe { (*self.slots[s].get()).take() };
                if prev.is_some() {
                    reclaimed += 1;
                }
            }
        }
        reclaimed
    }

    /// Clones the currently active buffer (control-thread helper for whole-buffer editing).
    pub(super) fn clone_active(&self) -> Option<Vec<[f32; 2]>> {
        self.with_active_slice(|slice| slice.to_vec())
    }

    /// Wait-free, lock-free read of the active PCM slice on the real-time audio thread.
    #[inline]
    pub(super) fn with_active_slice<R>(&self, f: impl FnOnce(&[[f32; 2]]) -> R) -> Option<R> {
        loop {
            let idx = self.active_slot.load(Ordering::SeqCst);
            if idx >= PCM_SLOTS {
                return None;
            }
            self.readers[idx].fetch_add(1, Ordering::SeqCst);
            if self.active_slot.load(Ordering::SeqCst) == idx {
                // SAFETY: `idx` is pinned (`readers[idx] >= 1`) so no writer can mutate or drop it.
                let opt = unsafe { &*self.slots[idx].get() };
                let result = opt.as_ref().map(|arc| f(arc.as_slice()));
                self.readers[idx].fetch_sub(1, Ordering::Release);
                return result;
            }
            self.readers[idx].fetch_sub(1, Ordering::Release);
        }
    }
}
