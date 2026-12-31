use super::*;
use std::sync::mpsc::{Receiver, SyncSender};
use std::thread::ThreadId;
use std::time::Duration;
use std::time::Instant;

pub(crate) struct DecodeGate {
    pub entered: SyncSender<ThreadId>,
    pub resume: Receiver<()>,
}

impl DecodeGate {
    pub(super) fn wait(self) {
        self.entered.send(std::thread::current().id()).unwrap();
        self.resume
            .recv_timeout(Duration::from_secs(10))
            .expect("decode gate watchdog");
    }
}

// Observe the publication barrier without draining the UI's result queue.
pub(crate) fn wait_for_result(player: &TrackPlayer, generation: u64) -> AsyncLoadResult {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(result) = player
            .async_load_results
            .lock()
            .unwrap()
            .iter()
            .find(|result| result.generation == generation)
        {
            return result.clone();
        }
        assert!(
            Instant::now() < deadline,
            "no queued result for generation {generation}"
        );
        std::thread::yield_now();
    }
}

/// Waits until all background streaming decode workers have exited so assertions on
/// buffered frame counts or cleanup observe a quiescent ring buffer.
pub(crate) fn wait_for_workers_idle(player: &TrackPlayer) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while player.active_decode_workers() > 0 {
        assert!(
            Instant::now() < deadline,
            "decode workers did not become idle within 10s (active={})",
            player.active_decode_workers()
        );
        std::thread::yield_now();
    }
}

pub(crate) fn write_wav(path: &Path, sample_rate: u32, samples: &[i16]) {
    let bytes = samples.len() as u32 * 4;
    let mut wav = Vec::with_capacity(44 + bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * 4).to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&bytes.to_le_bytes());
    for sample in samples {
        wav.extend_from_slice(&sample.to_le_bytes());
        wav.extend_from_slice(&sample.to_le_bytes());
    }
    std::fs::write(path, wav).expect("write test wav");
}

impl TrackPlayer {
    pub(crate) fn set_session_owner_for_test(
        &self,
        owner: PlaybackOwner,
        entry_id: u64,
        context_id: u64,
    ) {
        let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
        state.owner = owner;
        state.owner_entry_id = entry_id;
        state.owner_context_id = context_id;
        let session = PlaybackSession {
            generation: state.generation,
            owner,
            owner_entry_id: entry_id,
            owner_context_id: context_id,
        };
        let _ = state.session_writer.publish(session);
    }

    pub(crate) fn inject_stale_async_result_for_test(&self, result: AsyncLoadResult) {
        if let Ok(mut q) = self.async_load_results.lock() {
            q.push_back(result);
        }
    }

    pub(crate) fn push_streaming_chunk_for_test(
        &self,
        gen: u64,
        slice: &[[f32; 2]],
    ) -> Option<usize> {
        let state = self.session_state.lock().ok()?;
        if state.generation != gen {
            return None;
        }
        Some(self.stream_ring.push_chunk(slice))
    }

    pub(crate) fn async_result_queue_len_for_test(&self) -> usize {
        self.async_load_results.lock().map(|q| q.len()).unwrap_or(0)
    }

    pub(crate) fn set_raw_pending_completion_for_test(&self, gen: u64) {
        self.pending_completion_gen
            .fetch_max(gen.saturating_add(1), Ordering::SeqCst);
    }
}
