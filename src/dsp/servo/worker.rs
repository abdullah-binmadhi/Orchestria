use super::{
    validate_resampler_ratio, AntiAliasSincBank, ResamplerConfig, ResamplingMode, ServoControl,
    ServoShared, DOWNSAMPLE_THRESHOLD, WORKER_POLL_INTERVAL,
};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;

impl Drop for ResamplerConfig {
    fn drop(&mut self) {
        // Fallback accounting only when an rtrb ring drops a stranded config during teardown
        // (never invoked on the RT audio thread, which only moves configs into `retire_tx`).
        if let Some(weak) = self.owner.take() {
            if let Some(shared) = weak.upgrade() {
                if self.bank_bytes > 0 {
                    shared.banks_live.fetch_sub(1, Ordering::Relaxed);
                    shared
                        .bank_bytes_live
                        .fetch_sub(self.bank_bytes, Ordering::Relaxed);
                }
                shared.configs_destroyed.fetch_add(1, Ordering::Release);
            }
        }
    }
}

pub(super) fn build_resampler_config(
    generation: u64,
    ratio: f64,
    mode: ResamplingMode,
    shared: &Arc<ServoShared>,
) -> Result<Box<ResamplerConfig>, String> {
    let valid_ratio = validate_resampler_ratio(ratio)?;
    let aa_bank = if valid_ratio > DOWNSAMPLE_THRESHOLD {
        Some(AntiAliasSincBank::try_new(valid_ratio)?)
    } else {
        None
    };
    let bank_bytes = aa_bank.as_ref().map_or(0, AntiAliasSincBank::table_bytes);
    shared.configs_built.fetch_add(1, Ordering::Relaxed);
    if bank_bytes > 0 {
        shared.banks_live.fetch_add(1, Ordering::Relaxed);
        shared
            .bank_bytes_live
            .fetch_add(bank_bytes, Ordering::Relaxed);
    }
    Ok(Box::new(ResamplerConfig {
        generation,
        nominal_ratio: valid_ratio,
        mode,
        aa_bank,
        bank_bytes,
        owner: Some(Arc::downgrade(shared)),
    }))
}

pub(super) fn destroy_resampler_config(mut cfg: Box<ResamplerConfig>, shared: &ServoShared) {
    cfg.owner = None;
    let bank_bytes = cfg.bank_bytes;
    drop(cfg);
    if bank_bytes > 0 {
        shared.banks_live.fetch_sub(1, Ordering::Relaxed);
        shared
            .bank_bytes_live
            .fetch_sub(bank_bytes, Ordering::Relaxed);
    }
    shared.configs_destroyed.fetch_add(1, Ordering::Release);
}

fn drain_retired_configs(
    retire_rx: &mut rtrb::Consumer<Box<ResamplerConfig>>,
    shared: &ServoShared,
) {
    while let Ok(old) = retire_rx.pop() {
        destroy_resampler_config(old, shared);
        shared.retire_queued.fetch_sub(1, Ordering::Release);
    }
}

fn record_worker_error(shared: &ServoShared, generation: u64, message: String) {
    if let Ok(mut st) = shared.worker_state.lock() {
        st.last_error = Some(message);
    }
    shared
        .processed_generation
        .fetch_max(generation, Ordering::Release);
    shared.worker_cvar.notify_all();
}

fn resampler_worker_loop(
    weak_shared: std::sync::Weak<ServoShared>,
    mut ready_tx: rtrb::Producer<Box<ResamplerConfig>>,
    mut retire_rx: rtrb::Consumer<Box<ResamplerConfig>>,
) {
    let mut pending_ready: Option<Box<ResamplerConfig>> = None;

    loop {
        let Some(shared) = weak_shared.upgrade() else {
            break;
        };

        #[cfg(test)]
        let retire_gate = shared
            .worker_state
            .lock()
            .ok()
            .and_then(|mut st| st.pause_before_retire.take());
        #[cfg(test)]
        if let Some(gate) = retire_gate {
            gate.wait(shared.retire_queued.load(Ordering::Acquire) as u64);
        }

        drain_retired_configs(&mut retire_rx, &shared);

        // Flush any previously prepared config waiting for space in the bounded ready ring.
        // Hold `worker_state` across checking `shutdown || reader_dropped` and pushing into
        // `ready_tx` so a config is never stranded in an abandoned ready ring after teardown.
        if let Some(cfg) = pending_ready.take() {
            let mut drop_cfg: Option<Box<ResamplerConfig>> = None;
            let mut notify_ready = false;
            {
                let Ok(st) = shared.worker_state.lock() else {
                    destroy_resampler_config(cfg, &shared);
                    break;
                };
                let desired_gen = shared.desired_generation.load(Ordering::Acquire);
                if st.shutdown || st.reader_dropped {
                    drop_cfg = Some(cfg);
                } else if cfg.generation < desired_gen {
                    shared.coalesced_requests.fetch_add(1, Ordering::Relaxed);
                    drop_cfg = Some(cfg);
                } else {
                    let cfg_gen = cfg.generation;
                    shared.ready_queued.fetch_add(1, Ordering::AcqRel);
                    match ready_tx.push(cfg) {
                        Ok(()) => {
                            shared
                                .processed_generation
                                .fetch_max(cfg_gen, Ordering::Release);
                            notify_ready = true;
                        }
                        Err(rtrb::PushError::Full(returned)) => {
                            shared.ready_queued.fetch_sub(1, Ordering::Release);
                            pending_ready = Some(returned);
                        }
                    }
                }
            }
            if let Some(stale) = drop_cfg {
                destroy_resampler_config(stale, &shared);
            }
            if notify_ready {
                drain_retired_configs(&mut retire_rx, &shared);
                shared.worker_cvar.notify_all();
            }
        }

        #[cfg(test)]
        let (req, should_exit, build_gate) = {
            let Ok(mut st) = shared.worker_state.lock() else {
                break;
            };
            let gate = if st.latest_request.is_some() {
                st.pause_before_build.take()
            } else {
                None
            };

            if st.shutdown || st.reader_dropped {
                (None, true, gate)
            } else if let Some(req) = st.latest_request.take() {
                (Some(req), false, gate)
            } else {
                let in_flight = shared
                    .configs_built
                    .load(Ordering::Relaxed)
                    .saturating_sub(shared.configs_destroyed.load(Ordering::Relaxed));
                let needs_poll = pending_ready.is_some()
                    || shared.ready_queued.load(Ordering::Acquire) > 0
                    || shared.retire_queued.load(Ordering::Acquire) > 0
                    || in_flight > 1;
                if needs_poll {
                    drop(shared.worker_cvar.wait_timeout(st, WORKER_POLL_INTERVAL));
                } else {
                    drop(shared.worker_cvar.wait(st));
                }
                continue;
            }
        };
        #[cfg(not(test))]
        let (req, should_exit) = {
            let Ok(mut st) = shared.worker_state.lock() else {
                break;
            };
            if st.shutdown || st.reader_dropped {
                (None, true)
            } else if let Some(req) = st.latest_request.take() {
                (Some(req), false)
            } else {
                let in_flight = shared
                    .configs_built
                    .load(Ordering::Relaxed)
                    .saturating_sub(shared.configs_destroyed.load(Ordering::Relaxed));
                let needs_poll = pending_ready.is_some()
                    || shared.ready_queued.load(Ordering::Acquire) > 0
                    || shared.retire_queued.load(Ordering::Acquire) > 0
                    || in_flight > 1;
                if needs_poll {
                    drop(shared.worker_cvar.wait_timeout(st, WORKER_POLL_INTERVAL));
                } else {
                    drop(shared.worker_cvar.wait(st));
                }
                continue;
            }
        };

        if should_exit {
            let st_guard = shared.worker_state.lock();
            drain_retired_configs(&mut retire_rx, &shared);
            if let Some(cfg) = pending_ready.take() {
                destroy_resampler_config(cfg, &shared);
            }
            shared.worker_running.store(false, Ordering::Release);
            drop(st_guard);
            shared.worker_cvar.notify_all();
            break;
        }

        let Some(req) = req else {
            continue;
        };

        #[cfg(test)]
        if let Some(gate) = build_gate {
            gate.wait(req.generation);
        }

        // Coalesce immediately if a newer request already superseded this one while waking/gated.
        let newer_waiting = shared
            .worker_state
            .lock()
            .ok()
            .map(|st| st.latest_request.is_some() || st.shutdown || st.reader_dropped)
            .unwrap_or(true);
        if newer_waiting || req.generation < shared.desired_generation.load(Ordering::Acquire) {
            shared.coalesced_requests.fetch_add(1, Ordering::Relaxed);
            continue;
        }

        // If an older un-sent config is still waiting for ready queue space, retire it off-thread.
        if let Some(stale) = pending_ready.take() {
            shared.coalesced_requests.fetch_add(1, Ordering::Relaxed);
            destroy_resampler_config(stale, &shared);
        }

        match build_resampler_config(req.generation, req.ratio, req.mode, &shared) {
            Ok(cfg) => {
                let mut drop_cfg: Option<Box<ResamplerConfig>> = None;
                let mut notify_ready = false;
                {
                    let Ok(st) = shared.worker_state.lock() else {
                        destroy_resampler_config(cfg, &shared);
                        break;
                    };
                    if st.shutdown || st.reader_dropped {
                        drop_cfg = Some(cfg);
                    } else if st.latest_request.is_some()
                        || cfg.generation < shared.desired_generation.load(Ordering::Acquire)
                    {
                        shared.coalesced_requests.fetch_add(1, Ordering::Relaxed);
                        drop_cfg = Some(cfg);
                    } else {
                        let built_gen = cfg.generation;
                        shared.ready_queued.fetch_add(1, Ordering::AcqRel);
                        match ready_tx.push(cfg) {
                            Ok(()) => {
                                shared
                                    .processed_generation
                                    .fetch_max(built_gen, Ordering::Release);
                                notify_ready = true;
                            }
                            Err(rtrb::PushError::Full(returned)) => {
                                shared.ready_queued.fetch_sub(1, Ordering::Release);
                                pending_ready = Some(returned);
                            }
                        }
                    }
                }
                if let Some(stale) = drop_cfg {
                    destroy_resampler_config(stale, &shared);
                }
                if notify_ready {
                    drain_retired_configs(&mut retire_rx, &shared);
                    shared.worker_cvar.notify_all();
                }
            }
            Err(err) => {
                record_worker_error(&shared, req.generation, err);
            }
        }
    }
}

impl ServoShared {
    pub(super) fn shutdown_worker(&self) {
        if let Ok(mut st) = self.worker_state.lock() {
            st.shutdown = true;
            st.latest_request = None;
        }
        self.worker_cvar.notify_all();
        let handle = self.worker_handle.lock().ok().and_then(|mut g| g.take());
        if let Some(handle) = handle {
            if handle.thread().id() != thread::current().id() {
                let _ = handle.join();
            }
        }
        self.worker_running.store(false, Ordering::Release);
    }
}

impl Drop for ServoShared {
    fn drop(&mut self) {
        self.shutdown_worker();
    }
}

impl ServoControl {
    pub(super) fn spawn_resampler_worker(
        &self,
        ready_tx: rtrb::Producer<Box<ResamplerConfig>>,
        retire_rx: rtrb::Consumer<Box<ResamplerConfig>>,
    ) {
        let weak = Arc::downgrade(&self.0);
        match thread::Builder::new()
            .name("orchestria-resampler-ctrl".to_string())
            .spawn(move || resampler_worker_loop(weak, ready_tx, retire_rx))
        {
            Ok(handle) => {
                self.0.worker_running.store(true, Ordering::Release);
                if let Ok(mut g) = self.0.worker_handle.lock() {
                    *g = Some(handle);
                }
            }
            Err(err) => {
                if let Ok(mut st) = self.0.worker_state.lock() {
                    st.last_error = Some(format!("failed to spawn resampler worker: {err}"));
                }
            }
        }
    }
}
