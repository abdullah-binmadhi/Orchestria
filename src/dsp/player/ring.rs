use super::STREAM_PREFILL_WATERMARK;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

const RAMP_FRAMES: u32 = 128;

#[inline]
fn pack_stereo(frame: [f32; 2]) -> u64 {
    (frame[0].to_bits() as u64) | ((frame[1].to_bits() as u64) << 32)
}

#[inline]
fn unpack_stereo(bits: u64) -> [f32; 2] {
    [
        f32::from_bits(bits as u32),
        f32::from_bits((bits >> 32) as u32),
    ]
}

/// 100% safe-Rust lock-free bounded SPSC stereo PCM ring buffer using `AtomicU64`.
///
/// The audio callback pops frames with `&self`, zero mutexes, zero allocations, and zero frees.
pub(crate) struct BoundedStreamRing {
    buf: Box<[AtomicU64]>,
    mask: usize,
    write_pos: AtomicUsize,
    read_pos: AtomicUsize,
    eof: AtomicBool,
    primed: AtomicBool,
    recovering: AtomicBool,
    ramp_pos: AtomicU32, // 0..=RAMP_FRAMES (0 = silent, RAMP_FRAMES = unity)
    last_frame_bits: AtomicU64,
    starvation_events: AtomicU64,
    total_frames_hint: AtomicUsize,
}

impl BoundedStreamRing {
    pub(super) fn total_frames_hint(&self) -> usize {
        self.total_frames_hint.load(Ordering::Acquire)
    }

    pub(super) fn set_total_frames_hint(&self, frames: usize) {
        self.total_frames_hint.store(frames, Ordering::Release);
    }

    pub(super) fn is_eof(&self) -> bool {
        self.eof.load(Ordering::Acquire)
    }

    pub(super) fn starvation_events(&self) -> u64 {
        self.starvation_events.load(Ordering::Relaxed)
    }

    pub(super) fn new(capacity: usize) -> Self {
        let cap = capacity.next_power_of_two().max(4096);
        let buf: Vec<AtomicU64> = (0..cap).map(|_| AtomicU64::new(0)).collect();
        Self {
            buf: buf.into_boxed_slice(),
            mask: cap - 1,
            write_pos: AtomicUsize::new(0),
            read_pos: AtomicUsize::new(0),
            eof: AtomicBool::new(false),
            primed: AtomicBool::new(false),
            recovering: AtomicBool::new(false),
            ramp_pos: AtomicU32::new(RAMP_FRAMES),
            last_frame_bits: AtomicU64::new(0),
            starvation_events: AtomicU64::new(0),
            total_frames_hint: AtomicUsize::new(0),
        }
    }

    fn capacity(&self) -> usize {
        self.mask + 1
    }

    pub(super) fn clear(&self) {
        let w = self.write_pos.load(Ordering::Acquire);
        self.read_pos.store(w, Ordering::Release);
        self.eof.store(false, Ordering::Release);
        self.primed.store(false, Ordering::Release);
        self.recovering.store(false, Ordering::Release);
        self.ramp_pos.store(RAMP_FRAMES, Ordering::Release);
        self.last_frame_bits.store(0, Ordering::Relaxed);
    }

    #[inline]
    pub(super) fn available(&self) -> usize {
        let w = self.write_pos.load(Ordering::Acquire);
        let r = self.read_pos.load(Ordering::Acquire);
        w.wrapping_sub(r)
    }

    #[inline]
    fn free_slots(&self) -> usize {
        self.capacity().saturating_sub(self.available() + 1)
    }

    /// Pushes as many frames as fit without blocking; returns count written.
    pub(super) fn push_chunk(&self, frames: &[[f32; 2]]) -> usize {
        let avail_space = self.free_slots();
        let take = frames.len().min(avail_space);
        if take == 0 {
            return 0;
        }
        let mut w = self.write_pos.load(Ordering::Relaxed);
        for &f in &frames[..take] {
            self.buf[w & self.mask].store(pack_stereo(f), Ordering::Relaxed);
            w = w.wrapping_add(1);
        }
        self.write_pos.store(w, Ordering::Release);
        take
    }

    pub(super) fn mark_eof(&self) {
        self.eof.store(true, Ordering::Release);
    }

    /// Pops frames into `out` on the real-time audio thread with zero locks and zero allocations.
    /// Returns `(frames_written, source_frames_consumed, reached_eof)`.
    /// Buffering silence and starvation fades do not advance the media clock.
    #[inline]
    pub(super) fn pop_realtime(&self, out: &mut [[f32; 2]]) -> (usize, usize, bool) {
        let needed = out.len();
        if needed == 0 {
            return (0, 0, false);
        }

        // Acquire the producer’s EOF publication before counting its final frames.
        let is_eof = self.is_eof();
        let avail = self.available();

        // Wait for prefill watermark on initial start or after starvation recovery
        if !self.primed.load(Ordering::Relaxed) {
            let watermark = STREAM_PREFILL_WATERMARK.min(self.capacity() / 4);
            if avail < watermark && !is_eof {
                // Smoothly finish any fade-out ramp, then emit silence while buffering
                let mut ramp = self.ramp_pos.load(Ordering::Relaxed);
                let mut last = unpack_stereo(self.last_frame_bits.load(Ordering::Relaxed));
                for frame in out.iter_mut() {
                    if ramp > 0 {
                        ramp -= 1;
                        let g = ramp as f32 / RAMP_FRAMES as f32;
                        last = [last[0] * 0.985, last[1] * 0.985];
                        *frame = [last[0] * g, last[1] * g];
                    } else {
                        *frame = [0.0, 0.0];
                    }
                }
                self.ramp_pos.store(ramp, Ordering::Relaxed);
                self.last_frame_bits
                    .store(pack_stereo(last), Ordering::Relaxed);
                return (needed, 0, false);
            }
            if avail == 0 && is_eof {
                out.fill([0.0, 0.0]);
                return (0, 0, true);
            }
            self.primed.store(true, Ordering::Relaxed);
        }

        let take = needed.min(avail);
        let mut r = self.read_pos.load(Ordering::Relaxed);
        let mut recovering = self.recovering.load(Ordering::Relaxed);
        let mut ramp = self.ramp_pos.load(Ordering::Relaxed);
        let mut last = unpack_stereo(self.last_frame_bits.load(Ordering::Relaxed));

        for frame in out[..take].iter_mut() {
            let mut s = unpack_stereo(self.buf[r & self.mask].load(Ordering::Relaxed));
            r = r.wrapping_add(1);
            last = s;
            if recovering {
                if ramp < RAMP_FRAMES {
                    ramp += 1;
                    let g = ramp as f32 / RAMP_FRAMES as f32;
                    s = [s[0] * g, s[1] * g];
                } else {
                    recovering = false;
                }
            }
            *frame = s;
        }
        self.read_pos.store(r, Ordering::Release);

        if take < needed {
            // Re-check EOF after draining ring
            if self.eof.load(Ordering::Acquire) && self.available() == 0 {
                out[take..].fill([0.0, 0.0]);
                self.ramp_pos.store(RAMP_FRAMES, Ordering::Relaxed);
                self.recovering.store(false, Ordering::Relaxed);
                self.last_frame_bits.store(0, Ordering::Relaxed);
                return (take, take, true);
            }

            // Starvation mid-track: record event, drop primed, smoothly fade out tail
            self.starvation_events.fetch_add(1, Ordering::Relaxed);
            self.primed.store(false, Ordering::Relaxed);
            self.recovering.store(true, Ordering::Relaxed);
            for frame in out[take..].iter_mut() {
                if ramp > 0 {
                    ramp -= 1;
                    let g = ramp as f32 / RAMP_FRAMES as f32;
                    last = [last[0] * 0.985, last[1] * 0.985];
                    *frame = [last[0] * g, last[1] * g];
                } else {
                    *frame = [0.0, 0.0];
                }
            }
            self.ramp_pos.store(ramp, Ordering::Relaxed);
            self.last_frame_bits
                .store(pack_stereo(last), Ordering::Relaxed);
            return (needed, take, false);
        }

        self.recovering.store(recovering, Ordering::Relaxed);
        self.ramp_pos.store(ramp, Ordering::Relaxed);
        self.last_frame_bits
            .store(pack_stereo(last), Ordering::Relaxed);
        (take, take, false)
    }
}
