# 02 — Rust Architecture & Module Boundaries

> **Status:** Current (Rust crate `orchestria`, v1.4.0 architecture).  
> Replaces the legacy Python/Textual architecture notes from the pre-Rust prototype.

## 1. High-Level System Diagram

```mermaid
flowchart TD
    CLI["src/main.rs\nCLI & TUI Entry"] --> UI["src/ui/\nRatatui TUI, Actions & Panel Renderers"]
    CLI --> UPD["src/harvest/updater/\nShared UpdateStateMachine & Rollback"]
    CLI --> DRV["src/driver/\nOS Routing Traits & Platform Backends"]

    UI --> ACT["src/ui/app/actions.rs\nShared Keyboard & Mouse AppAction"]
    UI --> QUEUE["src/queue/\nUI-Independent QueueEngine & SortableTrack"]
    UI --> UPD
    UI --> DLW["src/ui/downloader/worker/\npolicy · transfer · verification · tagging · events"]
    UI --> STR["src/dsp/streamer/\nCPAL Output, Capture & Param Swap"]

    HARV["src/harvest/\nResolvers, Library Sync, Media Probe, Soulseek"] --> QUEUE
    STR --> PURE["Pure Real-Time DSP Core\nbiquad · limiter · resampler · telemetry · enhancer · servo"]
    STR --> DRV
    STR --> SHM["src/dsp/shm_capture.rs\nO_RDONLY HAL v2 SHM Reader"]
    SHM -. "POSIX /orchestria_audio_shm\n(64B aligned, v2 ABI)" .-> HAL["drivers/orchestria_hal/\nmacOS CoreAudio HAL v2 (C)"]
```

## 2. Module Responsibilities & Dependency Direction

Enforced automatically in CI via [`scripts/check_architecture.sh`](../scripts/check_architecture.sh):

| Module | Owns | Forbidden Dependencies |
|---|---|---|
| **Pure DSP Core** (`src/dsp/{biquad,limiter,resampler,telemetry,test_signals,servo,callback_metrics,analysis_worker}.rs`, `src/dsp/enhancer/*`) | Zero-allocation biquad SOS banks, ITU-R BS.1770-5 loudness & true-peak limiting, anti-aliased sinc rate conversion, rolling 2,048-pt FFT spectrum, lock-free servo ring, callback timing histograms. | `crate::ui`, `crate::harvest`, `crate::driver`, `crate::autoeq`, `cpal`, `reqwest`, `std::fs`, `std::net`, `std::process`, `ratatui`, `crossterm`. |
| **Audio Runtime** (`src/dsp/{streamer,player,shm_capture,transport,editor_dsp,restoration,hardware_detect,hearing_safety,volume_storage}.rs`) | CPAL output callback, cancellable bounded-ring streaming player, IPC transport, macOS SHM reader, offline editor/restoration export. | `crate::ui`, `ratatui`, `crossterm`. |
| **Queue Domain** (`src/queue/`) | `StreamQueueItem`, monotonic `entry_id`, `QueueEngine` (`QueueCommand` / `QueueOutcome` / `QueueError`), `SortableTrack`, sorting and deduplication. | `crate::ui`, `ratatui`, `crossterm`, `cpal`, `reqwest`. |
| **Acquisition & Updater** (`src/harvest/`) | Shared media probing (`probe_media`), playlist parsers, library sync, Soulseek orchestration, tagging, spectral checks, and the shared CLI/TUI `UpdateStateMachine`. | `crate::ui`, `ratatui`, `crossterm`. |
| **OS Routing & Driver Interface** (`src/driver/`) | Narrow `DeviceDiscoveryBackend` and `AudioRoutingBackend` traits, `RouteController`, `FakeRoutingBackend`, and OS adapters (`macos`, `linux`, `windows`, `bundle`). | `crate::ui`, `ratatui`, `crossterm`. |
| **AutoEQ Profiles** (`src/autoeq/`) | 20 bundled parametric EQ profiles, Squiglink/AutoEQ parser, user preset storage. | `crate::ui`, `ratatui`, `crossterm`. |
| **Terminal UI** (`src/ui/`) | Three workspaces (`Downloads`, `EQ & Sound`, `Stream`), shared `AppAction` dispatch for keyboard & mouse, panel-split renderers (`render_eq/*`, `render_routing/*`), `downloader/worker/*`, and `visuals/*`. | Never performs blocking decode or network I/O on the render/input loop. |
| **Release Facts** (`src/release_facts.rs`) | Single compiled source of truth for version, build SHA, preset counts, bundled EQ count, visual mode count, DAC flavors, and HAL ABI version. | N/A (crate-root aggregator). |

## 3. Real-Time Audio Thread Contract

- **Zero heap allocations, frees, reallocs, blocking locks, or I/O** inside the CPAL render callback (`tests/realtime_callback.rs` enforces this across 80,000 callbacks with a thread-local counting `#[global_allocator]`).
- Parameter and EQ filter banks are prepared off-thread (`PreparedPipelineBank`) and swapped via paired lock-free `rtrb` rings with retired buffer reclamation on the control thread.
- Visualization FFT and stimulus-gated THD+N run on a dedicated `AnalysisWorker` fed by a bounded lock-free ring that drops stale visual blocks rather than blocking audio.
- macOS zero-dot System-Wide EQ uses a read-only POSIX shared-memory ring (`docs/HAL_SHM_CONTRACT.md`).

## 4. Extending Orchestria Cleanly

- **Adding a sort mode:** Add the variant to `TrackSortMode` and its comparator branch in `src/queue/sort.rs`. All `SortableTrack` collections (`StreamQueueItem`, `DiscoveredTrackItem`, and any custom test type) inherit it automatically with zero platform or provider changes.
- **Adding a diagnostic meter:** Read measured values from `DiagnosticSnapshot` (`src/dsp/telemetry.rs`) and add a renderer under `src/ui/visuals/` — zero platform driver, network, or provider changes required.
- **Adding an OS routing target:** Implement `DeviceDiscoveryBackend` and `AudioRoutingBackend` in `src/driver/` and verify transitions with `RouteController`.
