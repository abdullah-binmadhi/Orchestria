# Orchestria Release & Hardware Qualification Matrix (`v1.5.0`)

**Baseline Commit:** `84399c7` (`v1.3.6` prior release; Phases 1–6 included in `v1.5.0`)  
**Primary Measured Host:** `Linux 7.3.7-1-1-ARCH aarch64` · `PipeWire 1.6.12` (`PulseAudio compat 15.0.0`) · `rustc 1.100.0 (0ef1bc386 2026-11-09)` · `ffmpeg n9.1`

This document tracks what is **verified automatically** versus what remains **pending physical hardware or clean-VM release-candidate testing**. Release publication must remain blocked on any unresolved data loss, incorrect playback, or stranded audio routing.

---

## 1. Automated Verification Summary (Verified on `linux/aarch64`)

| Suite | Command | Passed | Failed | Ignored | Unavailable | Status |
|---|---|---:|---:|---:|---:|:---:|
| Architecture boundary guard | `bash scripts/check_architecture.sh` | 3 rules | 0 | 0 | 0 | **PASS** |
| Formatting check (clean/new Phase 4–5 files) | `rustfmt --edition 2021 --check` (10 files) | 10 | 0 | 0 | 0 | **PASS** |
| Compiler check (`--all-targets`) | `cargo check --locked --all-targets` | — | 0 | 0 | 0 | **PASS** |
| Strict Clippy (`correctness`, `suspicious`, unused) | `cargo clippy --locked --all-targets -- -A clippy::all -D ...` | — | 0 | 0 | 0 | **PASS** |
| Clippy warning baseline ceiling | `bash scripts/check_clippy_baseline.sh` | 147 / 147 | 0 | 0 | 0 | **PASS** |
| Library unit tests (incl. UI snapshots 40×12–220×70) | `cargo test --locked -- --test-threads=1` | 501 | 0 | 2 | 0 | **PASS** |
| Binary CLI tests | `src/main.rs` | 5 | 0 | 0 | 0 | **PASS** |
| Architecture exit gate | `tests/architecture_boundaries.rs` | 2 | 0 | 0 | 0 | **PASS** |
| Offline audio accuracy & FFmpeg/Rubato conformance | `tests/audio_accuracy.rs` | 1 | 0 | 0 | 0 | **PASS** |
| Nightly randomized stress & malformed inputs | `tests/nightly_stress.rs` | 4 | 0 | 0 | 0 | **PASS** |
| Real-time callback gate (debug) | `tests/realtime_callback.rs` | 4 | 0 | 0 | 0 | **PASS** |
| Real-time callback gate (release, 80,000 calls) | `cargo test --release --locked --test realtime_callback` | 4 | 0 | 0 | 0 | **PASS** |
| Release qualification (HTTP/update/rollback/media/routing) | `tests/release_qualification.rs` (`ORCHESTRIA_REQUIRE_FFMPEG=1`) | 4 (5 media checks) | 0 | 0 | 0 | **PASS** |
| Spectral transcoding validation (5 categories, 24 fixtures) | `tests/spectral_validation.rs` (`ORCHESTRIA_REQUIRE_FFMPEG=1`) | 1 (24 fixtures) | 0 | 0 | 0 | **PASS** |
| Release manifest script (synthetic 5-archive + negative test) | `bash scripts/verify_release_manifest.sh` | 5 archives + `--require-minisig` reject | 0 | 0 | 0 | **PASS** |
| Module line coverage report | `bash scripts/report_coverage.sh` | 0 | 0 | 0 | 1 (`cargo-llvm-cov` absent locally) | **UNAVAILABLE** (runs in CI `coverage` job) |

**Deterministic Totals:** `522 passed` · `0 failed` · `2 ignored` (live `slskd` & Spotify network checks, isolated in `.github/workflows/nightly.yml`) · `0 unavailable` (media/spectral suites) / `1 unavailable` (local `cargo-llvm-cov`).

---

## 2. Measured Offline Audio & Real-Time Callback Results (`linux/aarch64`)

### 2.1 Release-Mode 80,000-Callback Gate (`tests/realtime_callback.rs`, 48 kHz)

Conditions: Presets 01 & 22, 10 active EQ bands, concurrent rapid off-thread parameter bank edits, concurrent `AnalysisWorker`, simulated input starvation (`target/rt-reports-release/realtime_callback_report.md`).

| Preset | Block (f) | Budget (µs) | p50 (µs) | p95 (µs) | p99 (µs) | p99.9 (µs) | Max (µs) | Misses | Allocs / Frees / Reallocs |
|---|---:|---:|---:|---:|---:|---:|---:|---:|:---:|
| 01. Audiophile Reference (Pure Direct) | 64 | 1333.3 | 10.0 | 14.0 | 22.0 | 26.0 | 31.2 | 0 | `0 / 0 / 0` |
| 01. Audiophile Reference (Pure Direct) | 128 | 2666.7 | 20.0 | 24.0 | 32.0 | 38.0 | 48.2 | 0 | `0 / 0 / 0` |
| 01. Audiophile Reference (Pure Direct) | 256 | 5333.3 | 40.0 | 50.0 | 54.0 | 60.0 | 91.6 | 0 | `0 / 0 / 0` |
| 01. Audiophile Reference (Pure Direct) | 512 | 10666.7 | 80.0 | 92.0 | 98.0 | 104.0 | 127.3 | 0 | `0 / 0 / 0` |
| 22. Hip-Hop & Trap (Sub-Bass Precision) | 64 | 1333.3 | 14.0 | 14.0 | 24.0 | 28.0 | 34.3 | 0 | `0 / 0 / 0` |
| 22. Hip-Hop & Trap (Sub-Bass Precision) | 128 | 2666.7 | 26.0 | 32.0 | 38.0 | 42.0 | 50.6 | 0 | `0 / 0 / 0` |
| 22. Hip-Hop & Trap (Sub-Bass Precision) | 256 | 5333.3 | 52.0 | 62.0 | 66.0 | 74.0 | 87.0 | 0 | `0 / 0 / 0` |
| 22. Hip-Hop & Trap (Sub-Bass Precision) | 512 | 10666.7 | 102.0 | 116.0 | 120.0 | 128.0 | 131.7 | 0 | `0 / 0 / 0` |

### 2.2 Media Roundtrips & Probe Agreement (`tests/release_qualification.rs`)

| Format | Rate / Depth | Tag Write + Read-Back | `probe_media` vs `ffprobe` | Status |
|---|---|---|---|:---:|
| PCM WAV (pure Rust) | 48,000 Hz / 16-bit | Unicode title, artist, album, year, track, genre, lyrics | Matches | **PASS** |
| FLAC 16-bit | 44,100 Hz / 16-bit | Exact match | `FLAC`, 16-bit, 44,100 Hz | **PASS** |
| FLAC 24-bit | 96,000 Hz / 24-bit | Exact match | `FLAC`, 24-bit, 96,000 Hz | **PASS** |
| MP3 320 kbps | 44,100 Hz / lossy | Exact match | `MP3`, 44,100 Hz | **PASS** |
| M4A / AAC 128 kbps | 48,000 Hz / lossy | Exact match | `AAC`, 48,000 Hz | **PASS** |

### 2.3 Nightly Stress Seeds (`tests/nightly_stress.rs`)

| Scenario | Seed | Evidence | Status |
|---|---:|---|:---:|
| `bounded_memory_and_sustained_playback` | `202195247546064617` | 240,000 frames (~5.0 s @ 48 kHz), peak `(-9.1, -9.6) dBFS`, short-term `-10.0 LUFS` | **PASS** |
| `malformed_inputs_never_panic` | `202195247546064623` | EQ parser, probe/tagger, HAL SHM header, integrity & updater (caught & fixed NaN/Inf biquad regression) | **PASS** |
| `queue_reordering_and_stale_worker_races` | `202195247546064622` | 2,000 randomized queue commands & out-of-order worker completions, 0 invariant violations | **PASS** |
| `randomized_block_sizes_rate_switches_clock_drift_rapid_edits` | `202195247546064620` | 71,169 frames across 240 odd/standard blocks, ±0.5% drift, 16 rate switches | **PASS** |

### 2.4 Coverage Targets vs Current Status

Local host lacks `cargo-llvm-cov` (explicitly reported as `UNAVAILABLE` by `scripts/report_coverage.sh`). CI's dedicated `coverage` job (`.github/workflows/ci.yml`) installs `llvm-tools-preview` + `cargo-llvm-cov` and enforces `ORCHESTRIA_REQUIRE_COVERAGE=1`.

| Area | v1.3.6 Audit Baseline | Milestone Goal | Current Local Measurement |
|---|---:|---:|---|
| Counted application source (`src/`) | 57.5% | 85% | `UNAVAILABLE` (collect via CI `coverage-report-ubuntu-latest`) |
| DSP subsystem (`src/dsp/`) | 74.0% | 95% | `UNAVAILABLE` (collect via CI) |
| Audio callback (`src/dsp/streamer/callback.rs`) | 37.3% | 95% | `UNAVAILABLE` (collect via CI) |
| Updater installation (`src/harvest/updater/`) | 14.9% | 90% | `UNAVAILABLE` (collect via CI) |
| Acquisition (`src/harvest/`) | — | 85% | `UNAVAILABLE` (collect via CI) |
| Download worker (`src/ui/downloader/worker/`) | 24.6% | 85% | `UNAVAILABLE` (collect via CI) |
| Media tagging (`src/harvest/tagger.rs`) | 0.0% | 85% | `UNAVAILABLE` (collect via CI) |
| UI & modals (`src/ui/`) | 11.1–19.0% | 80% | `UNAVAILABLE` (collect via CI) |

---

## 3. Cross-Platform & Physical Hardware Qualification Matrix

Run `bash scripts/hardware_qualify.sh --mode quick` (or `load-2h` / `overnight`) on each physical reference machine and update cells only after recording real evidence artifacts.

| OS / Arch | Audio Stack / Route | Device Class | Sample Rates / Buffers | Latency / CPU / Mem / Drops / Recovery | Clean Install | 2h Load | Overnight | Status |
|---|---|---|---|---|:---:|:---:|:---:|:---:|
| `linux/aarch64` | PipeWire 1.6.12 (PulseAudio compat) | `iBasso DC03 Pro` USB DAC & Built-in Headphones (detected) | 48 kHz (configured) | Offline compute verified above; physical latency/unplug not yet run | Pending VM | Pending | Pending | **Automated only** |
| `linux/x86_64` | PipeWire / PulseAudio | Built-in / USB / Bluetooth | 44.1 / 48 / 96 kHz | Pending CI + hardware run | Pending VM | Pending | Pending | **Pending** |
| `macos/arm64` | CoreAudio + `OrchestriaAudio.driver` HAL v2 | Built-in / USB DAC / AirPods (BT) | 44.1 / 48 / 96 kHz | Pending hardware run | Pending VM | Pending | Pending | **Pending** |
| `macos/x86_64` | CoreAudio + `OrchestriaAudio.driver` HAL v2 | Built-in / USB / Bluetooth | 44.1 / 48 kHz | Pending hardware run | Pending VM | Pending | Pending | **Pending** |
| `windows/x64` | WASAPI + VB-Cable / VoiceMeeter | Built-in / USB / Bluetooth | 44.1 / 48 kHz | Pending hardware run | Pending VM | Pending | Pending | **Pending** |

### Physical Checklist Required Before General Availability

- [ ] Install all five packaged release artifacts (`macos-arm64`, `macos-x86_64`, `windows-x64`, `linux-x86_64`, `linux-arm64`) on clean systems and verify `SHA256SUMS` + `SHA256SUMS.minisig` (when signed).
- [ ] Upgrade from the previous stable release binary on each OS, interrupt/cancel mid-transfer, verify denied-permission handling, and confirm `orchestria --rollback` restores the prior executable with settings, playlists, and gear profiles intact.
- [ ] Exercise USB DAC unplug/replug, Bluetooth disconnect/reconnect, system sleep/wake, capture loss, restart, and clean quit on each OS; confirm zero stranded virtual routing.
- [ ] Complete `load-2h` and `overnight` soak runs via `scripts/hardware_qualify.sh` on each reference route and attach the generated Markdown/JSON reports and CSV memory logs.

### Unsupported / Deferred Combinations

- **Cross-arch macOS binary smoke execution in CI:** `x86_64-apple-darwin` built on `arm64` runners skips `--smoke-run` unless native host arch matches (explicitly logged in `.github/workflows/release.yml`).
- **Live third-party streaming providers in PR CI:** Excluded from deterministic PR tests due to datacenter IP rate limits; executed separately in `.github/workflows/nightly.yml` (`live-providers` job).
- **Physical acoustic latency measurements:** Offline callback compute times above exclude OS mixer buffering, driver scheduling, and Bluetooth codec latency.

---

## 4. Failure Policy & Rollback Procedure

- **Release blockers:** Unresolved data loss, incorrect playback, stranded system audio routing, non-zero callback allocations/frees, or failing manifest/signature verification.
- **Rollback command:**
  ```bash
  orchestria --rollback
  ```
  Restores the single-generation backup (`orchestria.prev` / `orchestria.prev.exe`) verified by native binary magic and minimum size while leaving saved `~/.config/orchestria/` settings, playlists, and gear profiles untouched.
