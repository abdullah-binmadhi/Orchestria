# Orchestria 1.6.0 proposal — Automatic audio buffering and recovery

**Status** — Implemented, audited, and released in v1.6.0. Automated checks (architecture boundaries, clean-file formatting, strict Clippy & warning baseline, deterministic recovery/buffering/storage/layout/UI suites, and `--release` 80,000-call zero-allocation `realtime_callback` suite) all pass with zero failures. Built on the v1.5.9 baseline at `05a3e9d`.

## 1. Decision and success criteria

Make **Automatic** the normal experience. Keep **Advanced Settings** visible on EQ & Sound → Audio Output for people who want a latency preference, resampling choice or a fixed software buffer. Let the operating system negotiate the hardware buffer when opening a device. Changing a buffering preference during playback must leave that stream open.

The motivating report is a Mac switching from Extra Smooth to Balanced. The panel selected Balanced, showed a 21 ms target and stayed at “Reconnecting audio…” with 0.0% CPU. The screenshot establishes what the panel displayed. It does not identify the CoreAudio error, establish whether callbacks resumed or prove which route failed.

A successful release meets all of these conditions.

- A user can start playback and leave buffering alone. Every ordinary policy change uses **zero hardware stream restarts**, including rapid toggles, reset and keyboard shortcuts.
- Stream opens are **transactional**: a candidate session (servo, workers, IPC, output stream) is built and validated before replacing a working route. On a working route, a rejected preference leaves playback and the previous saved preference intact. A stopped engine stays stopped.
- Pause, playhead position, volume, **mute state**, EQ, hearing settings and device selection survive recovery where the device remains available. Recovery never silently unmutes a muted device.
- Automatic buffering scales consistently by **time (ms)** across 44.1, 48, 96 and 192 kHz routes, provides enough ceiling headroom for Bluetooth and jittery shared devices, and performs automatic downward trials via the existing PLL with **zero dropped frames**.
- Recovery has a bounded deadline, runs off the UI thread and reaches a visible outcome. A missing device, failed capture and failed output are distinguishable. The user can act without restarting Orchestria.
- Current layout overrides (`Original`, `Auto`, `Balanced`, `Compact`, `Full`, `Custom`) continue working. Primary controls are discoverable by mouse and keyboard across paired, stacked and readings geometries.
- The real-time callback keeps its existing allocation, ownership and timing guarantees. No claim of uninterrupted audio during physical disconnection, driver failure or a required format change.

**Outside this release** — Rewriting the resampler, replacing CPAL, installing drivers, changing OS-wide buffer settings, measuring physical latency without a loopback test, cloud profiles and redesigning unrelated workstations.

## 2. Current behavior and investigation

| Existing code | Verified current behavior and required change |
| --- | --- |
| [SyncMode](../src/dsp/streamer/types.rs) | Couples software target frames, fixed CPAL hardware buffer request, resampler choice and dead Linux `pacat`/`parec` timing helpers (`linux_pacat_*`, `linux_parec_*`, `linux_block_frames` are already ignored by `linux.rs`). Separate these concerns and remove dead helpers. |
| [Health and mode changes](../src/dsp/streamer/health.rs) | `set_sync_mode` persists first and discards `restart()`. `poll_health` runs synchronously on the UI thread, polls CPAL hotplug every 2.5 s, uses wall-clock `now_epoch_ms()` and retries indefinitely. `force_resync` resets the servo but cannot reopen a stopped output. `set_game_mode` mutates servo bounds directly rather than acting as a non-destructive overlay. |
| [Stream lifecycle](../src/dsp/streamer/mod.rs) | `restart` stops first. `start` mutates `player` sample rate, replaces `servo_control`/`param_tx` and stops/respawns `analysis_worker`/`ipc_server` **before** `open_output_stream` succeeds—leaving orphaned workers/IPC on failure. `toggle_pause` synthesizes `last_callback_epoch_ms` on resume instead of observing real callback progress. |
| [CPAL callback construction](../src/dsp/streamer/callback.rs) | A rejected `Fixed` build falls back to `Default`, but a `play()` error or missing first callback still leaks state. `is_paused_out` returns early **before** updating `last_cb_arc`, hiding callback liveness while paused. Verify single-owner resource handoff across failures. |
| [Platform adapters](../src/dsp/streamer/platform/) | macOS and Windows request a restart when the hardware request changes. `macos.rs` unconditionally calls `unmute_device` in `prepare_output_device` and `auto_heal_device_volume_and_mute` in `heal_routing_platform`, risking unmuting a muted device during recovery. `linux.rs` `open_with_timeout` detaches a hung helper thread without quarantine tracking. Preserve each backend's routing rules. |
| [Servo control & reader](../src/dsp/servo/control.rs), [reader](../src/dsp/servo/reader.rs), [servo](../src/dsp/servo.rs) | `CUSHION_LADDER` already has 7 half-steps (`[256, 384, 512, 768, 1024, 1536, 2048]`) and the ring capacity is 32,768 frames. `set_target_frames` sets `pending_trim = true` on reductions, causing `trim_ring_smoothly` to drop samples and crossfade, even though the existing two-zone PID PLL (`±1000 ppm` near target) can drain reductions smoothly with zero dropped frames. |
| [Audio Output](../src/ui/app/render_routing/audio_output.rs), [layout](../src/ui/app/render_routing/layout.rs) | Treats `!is_running` as reconnecting, derives some values from nominal presets, and synchronously calls `AudioStreamer::available_output_names()` every 3 s inside `render_routing()`. Geometry minimums are `DEVICE_MIN = 49`, `HEALTH_MIN = 41`, `MIN_WIDTH = 90`, `Stacked` health inner height = 6 rows, `Readings` min = `28×8`. |
| [Volume settings](../src/dsp/volume_storage.rs) | Confirmed: `VolumeConfig::default()` stores `sync_mode: None`. Explicit `Some(SyncMode)` is only persisted after user interaction. Keep `volume.json` untouched for gain/capture and support downgrade. |

| Current display | Legacy value | Software frames | Software target at 48 kHz | Hardware request |
| --- | --- | ---: | ---: | --- |
| Instant | Extreme | 256 | 5.3 ms | 128 frames |
| Fast | Ultra | 512 | 10.7 ms | 256 frames |
| Balanced | Balanced | 1,024 | 21.3 ms | 512 frames |
| Extra Smooth | Stable | 2,048 | 42.7 ms | OS default |

The 21 ms label describes a software target at 48 kHz only. At 96 or 192 kHz, the same frame count cuts the buffer time in half or to a quarter. Actual hardware callback size, processing time, device buffering and Bluetooth transport also differ. A selected button is not confirmation that a stream is healthy.

## 3. Proposed interface

These sketches show illustrative values and fit the existing layout minimums (`DEVICE_MIN = 49`, `HEALTH_MIN = 41`, `Stacked` 6 interior rows, `Readings` `28×8`). Reuse the current terminal theme, tab navigation, layout sizing and hearing controls. Keep the Audio Path, device list and both plots. Replace the four delay buttons inside Responsiveness & Health.

### A. Wide terminal, healthy system capture

```text
 EQ & Sound  /  Audio Output                                [ Layout & Scaling ]
╭─ Audio Path ─────────────────────────────────────────────────────────────────╮
│ [● All System Audio]  [ App Only ]      ──►  USB DAC               ● Playing │
│ Flow: All Apps & Browser ──► Orchestria EQ & Sound ──► USB DAC               │
╰──────────────────────────────────────────────────────────────────────────────╯
╭─ Speakers & Headphones ────────╮╭─ Responsiveness & Health ──────────────────╮
│  ● USB DAC           USB DAC   ││ Buffering   Automatic · Balanced           │
│  ○ Built-in Speakers Built-in  ││ Health      ● Smooth                       │
│  ○ AirPods Pro       Bluetooth ││ Target      21.3 ms · 1,024f (HW 512f)     │
│                                ││ Format      48 kHz · Stereo · Sinc         │
│                                ││ CPU         2.4% (p99 180us · 0 miss)      │
│  Active: Apple USB · 48k 24b   ││                                            │
│  [ Auto-Pick: ON ] [ Refresh ] ││ [ Advanced Settings ] [ Re-Sync ] [ Pause ]│
╰────────────────────────────────╯╰────────────────────────────────────────────╯
╭─ Live Sound Level ─────────────╮╭─ Playback Smoothness ──────────────────────╮
│          existing plot         ││                existing plot               │
╰────────────────────────────────╯╰────────────────────────────────────────────╯
```

Inline status variations inside **Responsiveness & Health** keep automatic behavior transparent without forcing users into Details:

```text
 Adapted automatically:
   Buffering   Automatic · Balanced (+512f auto)
   Target      32.0 ms · 1,536f (HW 512f)

 At ceiling with ongoing jitter:
   Buffering   Automatic · Balanced (at ceiling)
   Health      ▲ Jitter at ceiling · press D for Details

 Game Mode active (runtime overlay):
   Buffering   Game Mode override (cap 512f)
   Format      48 kHz · Stereo · Fast Hermite

 Migrated Manual preset:
   Buffering   Manual · 2,048f  [ Use Auto ]
```

- Keep **Re-Sync** for a running stream (resets software timing only). Replace it with **Recover Audio** on output failure or **Retry Capture** on capture failure.
- When `Responsiveness & Health` is narrower than 48 inner columns (down to `HEALTH_MIN = 41`), wrap `[ Pause ]` onto a second action row (`[ Advanced Settings ] [ Re-Sync ]` / `[ Pause ] [ Details ]`). In `Stacked` mode (6 interior rows), combine `Format` and `CPU` on one compact line so every action stays visible without truncation.
- The layout shortcut opens the existing `:layout` editor. Audio settings use a separate dialog so changing visual proportions cannot change buffering.

### B. Advanced Audio Settings & Diagnostics Details

```text
╭─ Advanced Audio Settings ──────────────────────────────────╮
│ Output       USB DAC (48 kHz · Stereo)                     │
│ Buffering    [ Automatic                               ▾ ] │
│ Preference   [ Balanced (~21 ms target)                ▾ ] │
│              Low Latency (~11 ms) · Balanced (~21 ms)      │
│              Stability (~43 ms)                            │
│ Resampling   [ High Precision (Sinc)                   ▾ ] │
│                                                            │
│ Hardware     OS managed · observed 512f (10.7 ms)          │
│ Software     1,024f · 21.3 ms (auto range 512–3,072f)      │
│                                                            │
│ Automatic adds buffering smoothly if playback breaks up    │
│ and lowers it gradually via PLL when stable.               │
│ Changes take effect when you choose Apply.                 │
│                                                            │
│ [ Restore Defaults ]       [ Details ] [ Cancel ] [ Apply ]│
╰────────────────────────────────────────────────────────────╯

┌─ When Buffering = Manual ──────────────────────────────────┐
│ Software     [ 512f · 10.7 ms at 48 kHz                ▾ ] │
│ Effective    1,024f · 21.3 ms (clamped by device floor)    │
│ Hardware     OS managed · observed 512f                    │
└────────────────────────────────────────────────────────────┘

┌─ When Game Mode is ON ─────────────────────────────────────┐
│ ℹ Game Mode active: software target capped at 512f (10.7ms)│
│   and Fast Hermite enabled. Saved preference resumes when  │
│   Game Mode turns off.                                     │
└────────────────────────────────────────────────────────────┘
```

**Diagnostics Details modal** (opened from `[ Details ]`, failure cards, Actions menu, or `d` on Audio Output):

```text
╭─ Audio Diagnostics & Recovery Details ─────────────────────╮
│ Engine      Running · Gen #4 · CoreAudio + SHM v2          │
│ Output      USB DAC (Auto-Pick) · 48 kHz out / 48 kHz in   │
│ Capture     Active (Zero-Dot SHM v2) · IPC OK              │
│ Buffering   Automatic · Balanced · Req 1,024f / Eff 1,536f │
│ Callbacks   Observed 512f · last 11 ms ago · 0 misses      │
│ Counters    Underruns 4 (10s: 0) · Overflows 0 · Drops 0   │
│ Recovery    Idle · 0/3 attempts · Last: +512f auto (2m ago)│
│                                                            │
│ Recent Events (anonymized, bounded)                        │
│  -2m14s  auto_step_up 1024f -> 1536f (4 underruns / 2s)    │
│  -6m02s  stream_open_ok gen=4 hw=512f sr=48000             │
│                                                            │
│ [ Copy Summary ]                         [ Close (Esc) ]   │
╰────────────────────────────────────────────────────────────╯
```

- Open Advanced Settings with the visible button, right-click menu, `:audio` or lowercase `s` on Audio Output. Open Details with `[ Details ]`, `:audio-details` or lowercase `d` on Audio Output. Update help and remove direct preset cycling from arrows, Enter, menus and common actions. Preserve existing shortcuts elsewhere, including `Shift+S`, and keep `H` available for hearing controls.
- `Tab` / `Shift+Tab` move focus. Arrows change a focused choice. `Enter` activates. `Esc` closes a dropdown first, then cancels the draft. `Restore Defaults` sets an `Automatic / Balanced / High Precision (Sinc)` draft. Only `Apply` submits. Mouse and keyboard use the same actions. Block background paste, scroll and click events.
- Show requested and effective values if clamped. Explain when the current source bypasses the software buffer (direct local `TrackPlayer` playback). Do not display a fictitious target for direct playback. Keep preferences editable for the next buffered source.
- A route change or sample-rate change during editing refreshes device limits and shows an inline notice requiring review before `Apply`. Disable duplicate submissions while pending. An error keeps the draft and offers retry. Never let a stale completion close a newer dialog.

### C. Compact window and failure states

```text
╭─ Audio Output (Recovering) ────────────────╮
│ USB DAC · Automatic · Balanced             │
│ ◌ Recovering · attempt 2 of 3 (6s left)    │
│ Last error · device busy                   │
│ [ Details ]  [ Actions (.) ]               │
╰────────────────────────────────────────────╯

╭─ Audio Output (Unavailable) ───────────────╮
│ ✕ Output unavailable · USB DAC             │
│ CoreAudio: device did not start.           │
│ [ Recover Audio ]  [ Choose Output ]       │
│ [ Advanced ]  [ Details ]                  │
╰────────────────────────────────────────────╯

╭─ System Capture Unavailable ───────────────╮
│ ▲ App Only playback is working.            │
│ OS default restored · mute preserved.      │
│ [ Retry Capture ]  [ Details ]             │
╰────────────────────────────────────────────╯

╭─ Audio Output (28×8) ────╮
│ * Safe ~68 dB est.       │
│ USB DAC · ● Smooth       │
│ Auto 21.3 ms · 2.4% CPU  │
│ [ Actions (.) ]          │
╰──────────────────────────╯
```

In the smallest `Readings` view (`28×8` minimum), keep the hearing warning, one-line device/health state and `[ Actions (.) ]` menu. Put `Advanced Settings`, `Choose Output`, `Details` and the relevant recovery action (`Re-Sync`, `Recover Audio` or `Retry Capture`) in that menu. Below the minimum geometry (`Variant::Resize`), show a resize hint and retain `Esc`. Rebuild hitboxes after every render. Never reuse coordinates of a hidden delay button. Use text alongside color and preserve hearing-warning priority.

## 4. Engine design

```text
 Keyboard / mouse / startup / hotplug
                  │
                  ▼ (non-blocking intents)
    ┌───────────────────────────┐
    │   Audio Control Worker    │ ──► immutable EngineSnapshot ──► UI Thread
    │ (single serialized owner) │          (lock-free read;        (zero cpal
    └──────┬─────────────┬──────┘           zero UI blocking)       probing)
           │             │
     policy edit    route / failure
           │             │
           ▼             ▼
    buffering.rs    recovery.rs ──► CandidateSession (build + play + verify)
           │                               │
           │                        atomic swap / rollback
           ▼                               ▼
     servo target ──────────────► real-time audio callback ──► CallbackLiveness
    (PLL smooth /                 (zero alloc/lock/IO;          (gen, seq,
     step-up / trim)               ticks seq before pause)       monotonic_ms)
```

### One owner for each decision

- Introduce a pure buffer policy module in `src/dsp/streamer/buffering.rs` and a pure recovery state machine in `src/dsp/streamer/recovery.rs`.
- Execute all stream lifecycle operations, CPAL device enumeration, hotplug rescans and recovery attempts on a **single dedicated Audio Control Worker** so blocking OS audio calls can never stall the TUI render/input loop. Respect OS thread affinity: CoreAudio calls are safe on this worker, Windows WASAPI initializes COM consistently on this worker, and Linux `pacat`/`parec`/ALSA opens run under this owner with explicit hang quarantine.
- Remove synchronous `AudioStreamer::available_output_names()` calls from [render_routing](../src/ui/app/render_routing/audio_output.rs); the UI reads cached device lists, health, latency and diagnostics exclusively from the latest immutable `EngineSnapshot`.
- Track desired playback separately from stream state, capture status, Game Mode overlay and buffering preference. Keep configured, pending, effective and last-known-working values distinct. Include a monotonically increasing `route_generation: u64` and `request_id: u64`. Late callbacks, watchdog events and completions may affect only their own generation.
- A buffering policy edit updates the software target through `ServoControl` only. **Zero** calls to stop, restart, route healing, device probing, volume/mute synchronization or player seek. Defer hardware selection to actual stream opens. Cache platform constraints outside the callback and refresh on route or sample-rate changes.
- Keep resampling quality independent of automatic target changes. Preserve explicit Game Mode behavior as a **runtime overlay** (`cap = 512f` at 48 kHz scaled by sample rate, `FastHermite`) that never overwrites saved policy. Use the existing off-thread resampler control worker when resampling quality genuinely changes. No new callback locks, allocations, file access, logging, sleeps or worker joins.
- Use a **monotonic clock** (`OnceLock<Instant>` epoch ms) for all deadlines, stall watchdogs, grace windows, cooldowns and telemetry intervals. Inject time and backend outcomes for deterministic tests. Keep wall-clock timestamps for human-readable diagnostic logs only.

### Transactional stream open (`CandidateSession`)

- Never mutate or tear down the active `AudioStreamer` state before a replacement stream is ready.
- Construct a self-contained `CandidateSession` holding the candidate `ServoControl`, `ParamSlotProducer`, `AnalysisWorker`, output `Stream` (or Linux `pacat` handle) and generation-scoped `CallbackLiveness`. Preserve the active `IpcAudioServer` listener socket across output recoveries when sample rate is unchanged, or swap cleanly without leaving an orphaned socket or worker on failure.
- Commit (`swap` into active session and drop the retired session) only once the candidate opens cleanly. On any failure during enumerate, configure, build or `play()`, drop `CandidateSession` once so workers, streams and ring handles clean up deterministically with zero leaks and zero damage to the previous route.
- If a hardware device requires exclusive access (cannot open candidate while old stream is open), capture an explicit `RollbackRecipe` (previous device, format, capture mode, mute/volume snapshot) before closing the old stream and restore it if the candidate fails.

### Recovery contract

```text
 Stopped ── Start ──► Opening ── fresh gen callback seq ──► Running ⇄ Paused
                        │                                      │
                   build/play/                            error / stall /
                   first-cb fail                          device removed
                        └────────────► Recovering ◄────────────┘
                                           │
             ┌─────────────────────────────┼─────────────────────────────┐
             ▼                             ▼                             ▼
     Restored previous             App Only fallback                Unavailable
     or compatible route           if capture failed             wait for user/hotplug
             │                             │                             │
             └───────────► Running ◄───────┘                 Recover / device returns
                                                                         │
                                                                      Opening
 Any state ── explicit Stop / Quit ──► cancel pending work ──► Stopped
```

1. **Stage-classified errors.** Classify failures by stage (`Enumerate`, `Configure`, `Build`, `Play`, `FirstCallback`, `CallbackStall`, `CaptureAttach`, `IpcBind`, `HungOpen`). Retain the first actionable backend error before any retry can overwrite it, along with last working device, format, capture intent and player state. `IpcBind` failure alone leaves local playback running.
2. **Generation-scoped callback liveness.** Each opened stream generation owns a `CallbackLiveness` (`callback_seq: AtomicU64`, `last_mono_ms: AtomicU64`). Increment `callback_seq` and store monotonic time at callback entry **before** the `is_paused_out` early-return. An opening counts as healthy **only** after `callback_seq > 0` for its own generation (silent tracks and paused streams both verify hardware clocking). Never synthesize fake timestamps in `toggle_pause` or trust `play() == Ok(())` alone.
3. **Sleep/wake resilience.** Detect large monotonic/wall-clock wake gaps (e.g., macOS wake from sleep) cleanly: allow one brief post-wake grace window before declaring `CallbackStall`, and never let a wake gap permanently poison cooldown timers or unmute hardware.
4. **Bounded incident budget.** Propose at most **3 attempts per incident** within **10 seconds** of detection. Candidate order:
   1. Requested compatible route (OS-default hardware buffer),
   2. Last known working route (if distinct),
   3. Supported OS-default buffer on an allowed physical output (only when not user-pinned).
   Deduplicate identical candidates, count internal fallback builds toward the budget and cap remaining attempts by the deadline. Retry transient `device busy` with bounded backoff (e.g. `400 ms → 1,200 ms`). Strictly respect `user_pinned_output`: never silently switch pinned headphones/DAC to speakers.
5. **Single-owner teardown & hung-open quarantine.** Stop and release failed candidates, workers, listeners and capture resources exactly once. If an OS open call blocks past the attempt deadline, invalidate its `request_id`/`route_generation`, quarantine the hung backend call so late completions are dropped cleanly on arrival, and **never** launch overlapping retries against a hung owner. Report the hung backend state and offer a clear restart instruction if teardown cannot complete.
6. **Capture fallback without unmuting or hijacking.** If output works but system capture fails, restore the prior physical OS default only if Orchestria still owns the virtual route, switch status to `App Only`, preserve user mute and volume (remove unconditional `unmute_device` and `auto_heal_device_volume_and_mute` calls in [macos.rs](../src/dsp/streamer/platform/macos.rs) during open/recovery/heal), and offer **Retry Capture**. Never leave system audio pointed at an unread virtual device, and never override a user's external device switch.
7. **Terminal stop and clean re-arm.** On budget exhaustion, display the last actionable error and stop timer-driven retries. Start a new bounded incident only on explicit **Recover Audio**, **Retry Capture**, a user device change or a debounced return of the desired device (e.g., 750 ms debounce). Do not reset incident budget on repeated identical OS notifications or a single momentary callback; require sustained healthy callbacks (e.g., 5 s) before clearing incident history.

The deadline (10 s), retry budget (3), debounce (750 ms) and sustained-health window (5 s) are proposed starting values to confirm on slow Bluetooth reconnects and USB wake in Phase 0/5. A deadline bounds Orchestria's visible recovery state, not an uninterruptible kernel/driver call.

## 5. Automatic buffering policy

Treat the following numbers as testable starting points. Preferences are defined in **target milliseconds** and converted to frames at the active `input_sample_rate` (`frames = target_ms × input_sample_rate / 1000`), then snapped to the nearest valid step on the sample-rate-scaled half-octave ladder.

| Preference | Target (ms) | Range (ms) | Frames @ 48 kHz (init [min–max]) | Frames @ 96 kHz (init [min–max]) | Frames @ 192 kHz (init [min–max]) |
| --- | ---: | ---: | --- | --- | --- |
| Low Latency | ~10.7 ms | 5.3 – 21.3 ms | 512 [256 – 1,024] | 1,024 [512 – 2,048] | 2,048 [1,024 – 4,096] |
| Balanced (default) | ~21.3 ms | 10.7 – 64.0 ms | 1,024 [512 – 3,072] | 2,048 [1,024 – 6,144] | 4,096 [2,048 – 12,288] |
| Stability | ~42.7 ms | 21.3 – 85.3 ms | 2,048 [1,024 – 4,096] | 4,096 [2,048 – 8,192] | 8,192 [4,096 – 16,384] |
| Manual | Fixed step | Fixed step | Selected step (clamped to safe floor/cap) | Selected step | Selected step |

Base half-step ladder at ≤48 kHz: **`[256, 384, 512, 768, 1024, 1536, 2048, 3072, 4096]`** (scaled by `rate_mult = ceil(input_sample_rate / 48_000)` for high-rate streams, always bounded by usable ring capacity ≤ `32,768 − reserve`).

1. **Separate software and hardware reporting.** Compute software buffer time from `input_sample_rate` (`1000 × effective_frames / input_sample_rate`) and observed hardware callback time from `output_sample_rate` (`1000 × observed_hw_frames / output_sample_rate`). Mark unavailable values unknown. Keep physical latency unmeasured unless calibrated.
2. **Safe bounds & clamping.** Restrict effective targets to safe values accounting for platform floors, observed hardware callback size, producer block size, rate-conversion ratio, reader lookahead (`HISTORY_FRAMES + INPUT_RESERVE`), usable ring capacity and active Game Mode overlay. Never request an unreachable fill. If clamped, display both requested and effective values with the reason. If no safe value exists, reject the change and retain the working configuration.
3. **Eligible sampling windows.** Sample counters in **2-second monotonic windows** during active buffered input only. Ignore pause, idle/silence, direct local `TrackPlayer` playback (which bypasses the capture ring), prefill, route transitions and a **3.5-second grace window** after startup, capture attachment, wake or manual `Re-Sync`. Advance baselines silently during grace. Detect missing callbacks separately from ring underruns.
4. **Step-up rule.** After **≥3 genuine underruns** in one eligible 2-second window, raise by **one half-step** on the ladder (e.g. `1,024 → 1,536 → 2,048 → 3,072` at 48 kHz). Enforce at most one increase per **10 seconds**. Keep `ServoControl` as the single writer of effective targets. Diagnose ring overflow, CPU callback deadline misses and decoder stalls separately—do not blindly inflate the buffer when the cause is a full ring or CPU spike.
5. **Zero-drop PLL trial reduction.** After **120 uninterrupted active seconds** of healthy buffered playback (zero underruns, zero overflows, adequate fill), attempt **one half-step reduction** within the preference range.
   - **Transition mechanism:** Use a new `ServoControl::set_target_frames_smooth(next)` that updates `target_frames` **without** setting `pending_trim = true`, allowing the existing near-target PID PLL (`±1000 ppm`, <1.7 cents—inaudible) to drain the excess frames smoothly over ~5–10 seconds with **zero dropped samples and zero crossfade splice**.
   - **Revert & backoff:** Restart the 120-second timer after any change. If underruns return within **30 active seconds** of a trial reduction (and never suppress this check with grace), revert one step up promptly and suppress further reductions for **5 active minutes**.
   - Keep `pending_trim` (`trim_ring_smoothly`) strictly for user-initiated large manual drops and explicit `Re-Sync`.
6. **Volatile per-device session memory.** Maintain a small in-memory `HashMap<DeviceKey, SessionBufferHint>` (never persisted to disk) remembering the last stable adapted step per output device during the current run. Switching from AirPods (adapted to 2,048f) to USB DAC and back resumes at 2,048f immediately without re-suffering crackles; hints expire after extended idle or explicit `Restore Defaults`.
7. **Ceiling & Manual behavior.** At the preference ceiling, stop stepping up and surface `Jitter at ceiling` in Health/Details. In Manual mode, display the exact same diagnostics without altering the user's target automatically. Recovery remains active in both modes. Automatic adaptations **never** write to disk.

**Example trace (48 kHz, Balanced)** — Starts at 1,024f (21.3 ms). Four underruns in an eligible 2 s window step it to 1,536f (32.0 ms). After two clean active minutes, `set_target_frames_smooth(1024)` drains back to 1,024f via the PLL with zero dropped frames. If underruns recur within 30 active seconds, it restores 1,536f and suppresses reductions for 5 active minutes. Hardware stream open count stays `1` throughout.

## 6. Configuration and diagnostics

Store buffering policy in a sibling `audio-buffering.json` beside `volume.json`. This isolates buffering writes from shared gain/capture writers and preserves downgrade compatibility. Keep `layout.json` and hearing calibration independent. Store one global preference in v1.6.0; resolve device limits and per-device session hints in memory at runtime.

```json
{
  "version": 1,
  "mode": "automatic",
  "preference": "balanced",
  "manual_frames": 1024,
  "resampling": "audiophile_sinc"
}
```

| Load condition (`audio-buffering.json` / `volume.json`) | Behavior |
| --- | --- |
| No `audio-buffering.json`, `sync_mode: None` (factory default) | `Automatic / Balanced / AudiophileSinc` |
| No `audio-buffering.json`, `sync_mode: Some(Balanced)` | `Automatic / Balanced / AudiophileSinc` (so users who merely tested another preset and returned to Balanced aren't locked out of Automatic; show a one-time notice with a quick path to Manual 1,024f) |
| No `audio-buffering.json`, `sync_mode: Some(Extreme \| Ultra \| Stable)` | Preserve selected software target as `Manual` (`256`, `512` or `2,048` frames; `FastHermite` if `Extreme`), and show a one-click `[ Use Auto ]` switch |
| Valid `audio-buffering.json` | Takes precedence over legacy `sync_mode`. Apply runtime device/rate constraints without rewriting saved intent |
| Corrupt JSON, unknown `version` or invalid enum/range | Warn user, fall back to safe session defaults (`Automatic / Balanced`) and preserve original file bytes untouched until explicit Apply or Reset |

- Migration is **read-only** until the user explicitly chooses `Apply` or `Use Auto`. Legacy fixed hardware buffer requests are retired; document this in the changelog and Advanced Settings help.
- Validate and confirm live application **before** writing to disk. When stopped, save validated intent for the next start without starting playback. Serialize writes through one storage helper, write a temp file in the same directory, `sync_all()`, and atomically rename. On save failure, retain the draft and last saved file, report the active session setting and offer `Retry Save` or `Revert`.
- `Restore Defaults` inside Advanced Settings resets buffering only (and clears in-memory per-device hints). Master reset explicitly restores `Automatic / Balanced / AudiophileSinc`. Older builds continue reading `volume.json`'s `sync_mode` untouched.
- **Details & anonymized export** show: engine state, stream generation, backend/capture kind, output device pin status, input/output sample rates, requested vs. effective frames/ms, observed hardware callback size, last callback age, callback misses, recent underruns/overflows/drops, active Game Mode overlay, recovery attempt count and a bounded event ring (e.g., last 32 transitions). Exclude audio samples, track titles, user paths, account tokens and full hardware serial/UID strings from exported summaries.

## 7. Phased delivery

Each phase is independently reviewable and mergeable. Keep the existing Audio Output UI until Phases 0–3 prove recovery and live updates. Never flip the Automatic default until its verification gates pass.

### Phase 0 — Reproduce and establish a baseline

- Record macOS version, build, output device, capture mode, sample rates and whether audio physically stops. Reproduce `Extra Smooth → Balanced` first, then all 12 directed legacy transitions in both `App Only` and `All System Audio`.
- Instrument structured diagnostic events around preference selection, stop, candidate build, `play()`, first callback, capture attach, watchdog trigger and retry. Capture the **first error** before any retry overwrites it. Compare the same 12 transitions on Linux and Windows.
- Build a deterministic fake backend (scripted build/play/first-callback/stall/detach/capture/hung-open failures) with an injectable monotonic fake clock. Capture baseline wide, stacked and readings UI geometry plus callback timing and allocation counts.

**Exit** — A recorded trace distinguishes a failed open, a stalled callback and a misleading UI state. A deterministic test reproduces the indefinite reconnect loop. Any unconfirmed Mac-specific CoreAudio error code is tracked explicitly.

### Phase 1 — Transactional recovery, worker boundary and mute safety

- Move stream lifecycle, hotplug polling and device enumeration onto the dedicated **Audio Control Worker**, publishing immutable `EngineSnapshot`s to the UI (removing synchronous CPAL enumeration from `render_routing()`).
- Implement `CandidateSession` transactional open/commit/rollback so failed opens leave the working route intact and leak zero workers, sockets or streams.
- Route start, restart, health polling, device switching and hotplug through `recovery.rs` with typed stage errors, monotonic clocks, generation-scoped `CallbackLiveness` (ticked before pause early-return), 3-attempt/10 s budget, hung-open quarantine and authoritative Stop/Quit cancellation.
- Remove unconditional `unmute_device` / `auto_heal_device_volume_and_mute` calls during open/recovery/heal in [macos.rs](../src/dsp/streamer/platform/macos.rs) so muted devices stay muted.
- Wire `Recover Audio` and `Retry Capture` to actual recovery while keeping software `Re-Sync` distinct.

**Exit** — Every injected failure reaches a verified working route, visible `App Only` fallback, `Stopped` or `Unavailable` within budget. Zero endless reconnects, zero leaked workers/threads, zero automatic retries after explicit stop, and zero unintended unmutes.

### Phase 2 — Decouple software delay from hardware negotiation

- Split `SyncMode` into buffering policy intent, effective servo target, resampling quality and OS-managed stream-open config. Delete dead `linux_pacat_*` / `linux_parec_*` / `linux_block_frames` helpers in `types.rs`.
- Use `BufferSize::Default` (OS-managed) on new opens across macOS, Windows and Linux. Keep capture, player, OS routing, analysis and IPC attached across all buffering changes.
- Redirect all existing UI/keybind paths through the single live-change operation. Update latency readouts, smoothness chart denominators, status notices and diagnostics to read effective targets from `EngineSnapshot`. Verify direct `TrackPlayer` bypass separately.

**Exit** — `Extra Smooth → Balanced` and all 12 directed transitions produce **zero** extra stream opens, closes, route changes or player resets on macOS, Linux and Windows. Rejected changes leave the active stream untouched.

### Phase 3 — Adaptive controller, PLL step-downs and migration

- Implement `buffering.rs` (sample-rate-scaled ms targets, 9-step half-octave ladder up to 4,096f @ 48 kHz and scaled at 96/192 kHz, cooldowns, 120 s clean timer, 30 s revert / 5 min backoff, volatile per-device session hints and Game Mode runtime overlay).
- Add `ServoControl::set_target_frames_smooth` (PLL-only downward convergence with zero dropped frames) and keep `pending_trim` for manual drops and `Re-Sync`.
- Implement `audio-buffering.json` atomic persistence, read-only legacy migration (`None` and `Some(Balanced)` → Automatic/Balanced; other legacy presets → Manual + `[ Use Auto ]`) and corrupt-file preservation.
- Benchmark adaptive runs against fixed Balanced on identical seeded workloads (48, 96 and 192 kHz; jitter bursts; steady streams). Record underruns, overflows, target history, dropped frames and callback timing.

**Exit** — Deterministic fake-clock traces match policy exactly, stable playback does not oscillate, automatic reductions pass continuous-tone zero-drop integrity checks, Manual remains fixed within safe bounds and zero background disk writes occur.

### Phase 4 — Audio Output, Advanced Settings and Details UI

- Implement the Section 3 sketches in `render_routing/audio_output.rs` and recompute minimums in `render_routing/layout.rs` for final button widths, wrapping below 48 inner cols, `Stacked` (6 inner rows) and `Readings` (`28×8`). Preserve all six visual layout presets (`Original`, `Auto`, `Balanced`, `Compact`, `Full`, `Custom`).
- Add the **Advanced Audio Settings** and **Audio Diagnostics & Recovery Details** modals with modal priority, input capture, context menu, `:audio` / `:audio-details` commands, `s` / `d` shortcuts and updated keybind help. Audit `actions.rs`, `commands.rs`, `input_keys.rs`, `input_keys/controls.rs`, `input_mouse/system_eq.rs` and `presets.rs` to remove obsolete preset-cycling paths.
- Verify live updates, failed Apply, route/rate changes while editing, Game Mode overlay banner, migrated `[ Use Auto ]` button, hearing-warning priority and terminal shrink/restore while editing.

**Exit** — A first-time user can inspect status, open Advanced Settings or Details, apply/cancel changes and recover from output or capture failure using either keyboard or mouse. Zero hidden controls receive clicks; displayed values match `EngineSnapshot`.

### Phase 5 — Qualification and rollout

- Run the Section 8 matrix on release builds: reporting Mac first, then Arch/Hyprland (PipeWire/PulseAudio/ALSA) and Windows (WASAPI). Archive anonymized traces, test counts and hardware inventory alongside the build SHA.
- Update README, TUI design docs, changelog and updater highlights explaining Automatic buffering, sample-rate scaling, legacy migration, Manual override and `Recover Audio` vs `Re-Sync`.
- Roll out to opt-in builds first; enable Automatic for fresh installs after all gates pass. Verify upgrade, restart and downgrade with copies of real `volume.json` files.

**Exit** — All automated gates and available hardware checks pass. Untested backends receive explicit release review. The original Mac `Extra Smooth → Balanced` symptom is confirmed resolved on the affected hardware before claiming the fix.

## 8. Verification matrix

| Area | Scenarios | Acceptance evidence |
| --- | --- | --- |
| Live changes | All 12 legacy pairs, same-value Apply, 1,000 rapid requests, Reset/Game Mode toggle during pending change | Final accepted intent wins. Stream generation, device and playback position remain continuous. Zero duplicate callbacks or extra opens. |
| Recovery & worker | Enumerate/configure/build/play/first-callback/stall/hung-open/capture/IPC failures, stale late success, paused open, Quit during retry | Bounded ≤3 attempts / ≤10 s, transactional `CandidateSession` rollback, exact stage error, quarantined hung open, zero leaked threads/handles/workers, UI stays responsive. |
| Policy & scaling | 2 vs 3 underruns, 3.5 s grace, 10 s cooldown, 120 s clean window, 30 s revert + 5 min backoff, ceiling, pause, wake clock jump, 44.1/48/96/192 kHz scaling, per-device session hints, Game Mode overlay | Exact fake-clock transition sequence. Correct frame ladder per sample rate. No oscillation or background disk writes. |
| Audio integrity | Silence, continuous sine, impulses, variable callback blocks, clock drift, 48/96/192 kHz, unequal input/output rates, automatic PLL step-down vs manual trim | Zero dropped frames, clicks or phase discontinuities on automatic PLL reductions; zero callback heap activity or locks. Compare against fixed Balanced baseline. |
| macOS | Built-in, USB DAC (48/96/192 kHz), Bluetooth AirPods, Zero-Dot SHM v2, busy device, unplug, sleep/wake, external default switch, **muted device recovery** | Audible playback when unmuted, muted device stays muted, fresh generation callbacks, physical OS route and gain restored cleanly. |
| Linux | Arch/Hyprland PipeWire, PulseAudio and ALSA fallback | Respects platform floor, preserves capture route, zero `pacat`/`parec` restarts on policy edits, quarantined ALSA open timeout. |
| Windows | WASAPI shared output, USB DAC, virtual endpoint capture, default-device switch, COM worker affinity | Negotiated format, live edits, disconnect recovery and App Only fallback without UI freeze. |
| TUI & layout | `80×20`, `100×24`, `140×36`, `240×76`, `320×100`, `Stacked` widths 49/89, `Paired` width 90, `Readings` `28×8`, resize while editing modals | Aligned borders, accurate hitboxes, wrapping actions, visible hearing warning, accessible Details/Advanced/Actions, zero stale clicks or panics. |
| Storage | `sync_mode: None`, `Some(Balanced)`, `Some(Extreme/Ultra/Stable)`, corrupt JSON, unknown version, concurrent writers, read-only dir, interrupted write | Unrelated settings untouched; corrupt bytes preserved; failed writes recoverable via Retry Save / Revert; clean downgrade to v1.5.9. |
| Soak | ≥1 hour per primary backend with active/idle cycles, repeated hotplug, sleep/wake and live policy edits | Zero permanent reconnects, zero growing thread/FD/handle count, zero unexplained route changes or oscillation. |

Run hardware tests at a low initial volume. Record and restore the previous output, mute and gain. Never automatically unmute a device to validate playback.

### Automated checks

Keep the existing [CI workflow](../.github/workflows/ci.yml) gates and the [real-time callback suite](../tests/realtime_callback.rs). Prefix new deterministic tests with `audio_recovery_` and `audio_buffering_`. Verify nonzero test counts for every filtered run.

```sh
bash scripts/check_architecture.sh
cargo check --locked --all-targets
cargo clippy --locked --all-targets -- -A clippy::all -D clippy::correctness -D clippy::suspicious -D unused_variables -D unused_imports -D dead_code
bash scripts/check_clippy_baseline.sh
cargo test --locked --lib audio_recovery_ -- --test-threads=1
cargo test --locked --lib audio_buffering_ -- --test-threads=1
cargo test --locked --lib layout_ -- --test-threads=1
cargo test --locked --no-fail-fast -- --test-threads=1
cargo test --release --locked --test realtime_callback -- --test-threads=1 --nocapture
```

Run release timing tests separately from heavy builds. Use the repository's formatting checks for changed modules. Run the full suite on a host with local socket access. Keep hardware-dependent results separate from scripted fake-backend tests—a green headless test cannot prove real CoreAudio playback.

## 9. Rollback and review decisions

- **Feature-level rollback:** If PLL-based reductions still cause unexpected behavior on a specific backend, disable automatic reductions while keeping bounded step-ups and all recovery fixes. If adaptation itself regresses, pin Automatic to a fixed safe time-scaled target while keeping recovery and zero-restart live updates. Never restore restart-on-preset-change behavior as a fallback.
- **Release rollback:** If a platform adapter regresses, hold the release and roll back to the previous verified binary with untouched `volume.json` settings. Never delete `audio-buffering.json` or `volume.json` during rollback.
- **Resolved during codebase audit:**
  - `VolumeConfig::default()` stores `sync_mode: None` (confirmed in [volume_storage.rs](../src/dsp/volume_storage.rs)); explicit `Some(Balanced)` migrates to `Automatic / Balanced` with an easy switch to Manual, while `Extreme`/`Ultra`/`Stable` migrate to Manual with a one-click `[ Use Auto ]` switch.
  - `macos.rs` unconditional unmuting during open/heal is flagged as a Phase 1 defect fix.
- **Remaining decisions to confirm with hardware measurements (Phase 0 / Phase 5):**
  - Confirm whether `Low Latency` should start at ~5.3 ms (256f @ 48 kHz) or ~10.7 ms (512f @ 48 kHz) on real USB/built-in routes.
  - Validate the 10-second incident deadline and 750 ms hotplug debounce against real Bluetooth (AirPods) reconnect and wake times.
  - Confirm whether the `Resampling` selector (`AudiophileSinc` / `FastHermite`) stays in Advanced Settings or remains tied exclusively to Game Mode.
- **First implementation milestone:** **Phase 0 only.** Keep the trace of the reported Mac transition and the failing deterministic regression test alongside Phase 0 so later phases prove concrete improvement.
