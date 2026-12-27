# Spectral Transcoding Validation Report (`v1.5.0`)

Generated deterministically by:
```bash
ORCHESTRIA_REQUIRE_FFMPEG=1 ORCHESTRIA_SPECTRAL_REPORT_DIR=target/spectral-reports \
  cargo test --locked --test spectral_validation -- --nocapture
```

- **Host:** `Linux 7.3.7-1-1-ARCH aarch64` · `ffmpeg n9.1` · `rustc 1.100.0`
- **FFmpeg available:** `true` (`0` skipped FFmpeg fixtures)
- **Flag rule:** `SpectralConfidence::ConfirmedFake` (lossless container, `>= 5.0 s` active audio `>= -35 dBFS`, brickwall cliff `>= 22.0 dB`, dead-zone floor `<= -72.0 dB`, cutoff `< 18.8 kHz`) **or** `is_upsampled_hires` (`>= 88.2 kHz` container with dead ultrasonic band `> 22.5 kHz`).
- **Scope limitation:** This benchmark exercises 24 deterministic synthetic and FFmpeg-encoded fixtures. Real-world commercial masters (e.g., high-bitrate 256/320 kbps MP3/AAC transcodes whose cutoffs sit near `19.2–20.5 kHz`, heavily limited loudness-war tracks, or analog recordings filtered sharply at mastering) can return `Inconclusive` and should be interpreted alongside the reported cutoff, cliff slope, floor, and active duration.

## Summary by Category

| Category | Total | Flagged | Authentic | Inconclusive | FP | FN | FP Rate | FN Rate |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `known_conversions` | 7 | 7 | 0 | 1 | 0 | 0 | 0.0% | 0.0% |
| `original_recordings` | 5 | 0 | 5 | 0 | 0 | 0 | 0.0% | 0.0% |
| `older_masters` | 3 | 0 | 3 | 0 | 0 | 0 | 0.0% | 0.0% |
| `silence` | 3 | 0 | 0 | 3 | 0 | 0 | 0.0% | 0.0% |
| `naturally_limited_bandwidth` | 6 | 0 | 6 | 0 | 0 | 0 | 0.0% | 0.0% |

*Note:* `synth_upsampled_96k_from_cd` is classified `Inconclusive` (never `ConfirmedAuthentic`) and flagged via `is_upsampled_hires = yes`.

## Per-Fixture Evidence

| Category | Fixture | Expected | Verdict | Cutoff (Hz) | Cliff (dB) | Floor (dB) | Active (s) | Upsampled | Result |
|---|---|---|---|---:|---:|---:|---:|:---:|:---:|
| `known_conversions` | `synth_brickwall_16k_44k1_a` | `TranscodePositive` | `FakeLossless(15250)` | 15250 | 100.9 | -120.0 | 7.9 | no | **OK** |
| `known_conversions` | `synth_brickwall_16k_44k1_b` | `TranscodePositive` | `FakeLossless(15250)` | 15250 | 100.8 | -120.0 | 7.9 | no | **OK** |
| `known_conversions` | `synth_brickwall_18k_48k` | `TranscodePositive` | `FakeLossless(17250)` | 17250 | 100.3 | -120.0 | 7.9 | no | **OK** |
| `known_conversions` | `synth_upsampled_96k_from_cd` | `TranscodePositive` | `TrueLosslessCD` | 20500 | 100.0 | -120.0 | 8.0 | yes | **OK** |
| `original_recordings` | `ffmpeg_wav_to_flac_44k1` | `AuthenticNegative` | `TrueLosslessCD` | 21750 | 0.5 | -20.6 | 13.9 | no | **OK** |
| `known_conversions` | `ffmpeg_mp3_128k_to_flac` | `TranscodePositive` | `FakeLossless(16750)` | 16750 | 89.9 | -111.1 | 13.9 | no | **OK** |
| `known_conversions` | `ffmpeg_mp3_192k_to_flac` | `TranscodePositive` | `FakeLossless(18750)` | 18750 | 90.5 | -111.8 | 13.9 | no | **OK** |
| `known_conversions` | `ffmpeg_aac_128k_to_flac` | `TranscodePositive` | `FakeLossless(16500)` | 16500 | 64.4 | -83.7 | 13.9 | no | **OK** |
| `original_recordings` | `fullband_44k1_a` | `AuthenticNegative` | `TrueLosslessCD` | 21750 | 0.6 | -20.7 | 7.9 | no | **OK** |
| `original_recordings` | `fullband_44k1_b` | `AuthenticNegative` | `TrueLosslessCD` | 21750 | 0.7 | -20.6 | 7.9 | no | **OK** |
| `original_recordings` | `fullband_48k` | `AuthenticNegative` | `TrueLosslessHiRes` | 23700 | 0.5 | -20.9 | 7.9 | no | **OK** |
| `original_recordings` | `genuine_hires_96k_36k` | `AuthenticNegative` | `TrueLosslessHiRes` | 36100 | 0.5 | -120.0 | 8.0 | no | **OK** |
| `older_masters` | `warm_jazz_12db_oct` | `AuthenticNegative` | `TrueLosslessCD` | 21750 | 2.4 | -33.2 | 7.9 | no | **OK** |
| `older_masters` | `vintage_vinyl_18db_oct` | `AuthenticNegative` | `TrueLosslessCD` | 21750 | 3.3 | -42.8 | 7.9 | no | **OK** |
| `older_masters` | `archive_tape_24db_oct` | `AuthenticNegative` | `TrueLosslessCD` | 21750 | 4.1 | -54.6 | 7.9 | no | **OK** |
| `silence` | `digital_zero_6s` | `InconclusiveNonFake` | `TrueLosslessCD` | 0 | 0.0 | 0.0 | 0.0 | no | **OK** |
| `silence` | `quiet_pad_minus52dbfs` | `InconclusiveNonFake` | `TrueLosslessCD` | 0 | 0.0 | 0.0 | 0.0 | no | **OK** |
| `silence` | `quiet_intro_plus_short_15k8_clip` | `InconclusiveNonFake` | `TrueLosslessCD` | 16550 | 43.0 | -67.1 | 1.5 | no | **OK** |
| `naturally_limited_bandwidth` | `low_rate_16khz` | `InconclusiveNonFake` | `TrueLosslessCD` | 7600 | 0.0 | -40.0 | 5.8 | no | **OK** |
| `naturally_limited_bandwidth` | `low_rate_22k05` | `InconclusiveNonFake` | `TrueLosslessCD` | 10625 | 0.0 | -40.0 | 5.9 | no | **OK** |
| `naturally_limited_bandwidth` | `low_rate_32khz` | `InconclusiveNonFake` | `TrueLosslessCD` | 15600 | 0.0 | -40.0 | 5.9 | no | **OK** |
| `naturally_limited_bandwidth` | `solo_cello_44k1` | `InconclusiveNonFake` | `TrueLosslessCD` | 10000 | 0.0 | -90.9 | 6.9 | no | **OK** |
| `naturally_limited_bandwidth` | `solo_flute_44k1` | `InconclusiveNonFake` | `TrueLosslessCD` | 10150 | 0.0 | -74.8 | 6.9 | no | **OK** |
| `naturally_limited_bandwidth` | `speech_band_8k_44k1` | `InconclusiveNonFake` | `TrueLosslessCD` | 10000 | 0.0 | -71.7 | 6.9 | no | **OK** |
