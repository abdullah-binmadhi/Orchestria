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

The [v1.5.0 Linux coverage job](https://github.com/abdullah-binmadhi/Orchestria/actions/runs/52169855095/job/161322169706) completed on commit `ea2aa06`. The job requires a report. Its success does not enforce the percentage targets. These are whole-module line counts from `scripts/report_coverage.sh`. They include inline tests and use broader groupings than the original audit, particularly for the updater and UI. Use this run as the baseline for future comparisons with the same script.

| Area | Covered / counted lines | Measured | Goal |
|---|---:|---:|---:|
| Application source | 41,761 / 67,253 | 62.10% | 85% |
| DSP | 10,837 / 13,965 | 77.60% | 95% |
| Audio callback | 153 / 268 | 57.09% | 95% |
| Updater module | 984 / 1,678 | 58.64% | 90% |
| Acquisition and harvest | 8,337 / 14,380 | 57.98% | 85% |
| Download worker | 624 / 1,940 | 32.16% | 85% |
| Media tagging | 103 / 129 | 79.84% | 85% |
| Queue | 467 / 647 | 72.18% | 90% |
| Drivers and routing | 1,102 / 1,767 | 62.37% | 85% |
| UI and modals | 20,190 / 35,388 | 57.05% | 80% |

### 2.5 Implementation review of ea2aa06

Review scope includes the [implementation plan](ORCHESTRIA_IMPLEMENTATION_PLAN.md), its regression suites and the failed [release run](https://github.com/abdullah-binmadhi/Orchestria/actions/runs/52169855095). The v1.5.1 packaging patch leaves playback behavior unchanged.

| Plan area | Evidence | Remaining work |
|---|---|---|
| Playback and data integrity | The callback explicitly fills partial tails. Queue completion checks entry ID, generation and operation ID. Media tests compare decoded properties with FFprobe. | Apply the same freshness rule to asynchronous player completions. [Downloader event polling](../src/ui/downloader/worker/events.rs) applies queued results without checking their generation. Test loading A, switching to B before polling, then delivering A's completion. |
| Audio accuracy | [Audio accuracy tests](../tests/audio_accuracy.rs) exercise conversion, loudness, spectrum, peaks, test signals and transitions. | Retain evidence from the official EBU reference vectors separately from generated scenarios. FFmpeg comparisons can be absent when the tool or its output is unavailable. |
| Real-time playback | [Callback tests](../tests/realtime_callback.rs) check allocation counts, timing and diagnostics. The downloader uses a bounded decode worker. | Both cache hits and resolved tracks in the [streaming hub](../src/ui/streaming_hub/worker.rs) still call synchronous whole-file `load_file`. Move these calls off UI polling and route completions to the owning workspace. Test rapid switches with long files and a slow decoder. |
| Application boundaries | The queue module, shared update state machine and architecture checks are in place. | Review playback ownership when switching workspaces. [App polling](../src/ui/app/mod.rs) can consume the shared finished flag for a library album before the streaming hub polls. Test album → stream → end of track. |
| Release qualification | All three OS test jobs passed before packaging failed. Intel macOS hit empty-array expansion in Bash. Windows attempted to read ZIP with GNU tar. | Verify all five payloads and native smoke runs where architectures match. The physical and clean-machine checks below remain separate. |
| Product validation | The repository includes onboarding and a [study protocol](USABILITY_STUDY_KIT.md). | All 15 participant records are pending. Record observed task completion and restoration before claiming the usability target. |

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

---

## 5. `v1.5.3` Candidate Addendum (`linux/aarch64` + GitHub Actions Coverage)

See [ORCHESTRIA_V1.5.2_PHASE7.md](ORCHESTRIA_V1.5.2_PHASE7.md) for all audit rounds, CI workflow gates, and raw callback tables.

- **Verified locally (offline):** `check_architecture.sh` **PASS**, `check_clippy_baseline.sh` **`146 / 147`**, strict Clippy **PASS**, `rustfmt --check --config skip_children=true` **PASS** on touched files, isolated `scripts/install.sh` smoke test **PASS (`orchestria 1.5.3`)**, full debug suite with `ORCHESTRIA_REQUIRE_FFMPEG=1` **`552 passed, 0 failed, 2 ignored`** (including `3` A3 `compile_fail` doctests), CI 26-scenario & RT JSON gate **PASS**, isolated release `realtime_callback` **`8/8` (`0/0/0` heap ops, `0` misses, max p99.9 `120.0 µs` on 512f Preset 22, max `137.7 µs` on 512f Preset 01)**, extended release `nightly_stress` **`4/4` (`2,400,064` frames, `10,000` queue ops, `2,000` DSP steps)**.
- **Verified in GitHub Actions `coverage (ubuntu-latest)` (run `52359010283`, `rustc 1.101.0`):** Every tracked module improved over the clean `v1.5.1` baseline (`docs/ORCHESTRIA_V1.5.2_BASELINE.md`): App `63.87%` (was `62.46%`), DSP `79.84%` (was `78.91%`), Audio callback `59.86%` (was `44.03%`), Download worker `32.77%` (was `32.16%`), Queue `72.18%`, Updater `58.64%`.
- **Skipped / Pending:** 2-hour active and 8-hour uninterrupted physical hardware sessions and physical exit/relaunch route checks were skipped by user request for this pass and remain **Pending** across all five targets; rolling 5-archive verification and post-tag checks run on GitHub Actions.
