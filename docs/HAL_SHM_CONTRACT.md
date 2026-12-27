# Orchestria HAL ↔ Rust POSIX Shared-Memory ABI Contract

This document defines the binary layout, ownership model, synchronization protocol, and cursor-wrap rules shared between:

- **Writer (C, macOS CoreAudio HAL v2):** `drivers/orchestria_hal/OrchestriaAudio.h` & `drivers/orchestria_hal/OrchestriaAudio.c`
- **Reader (Rust, Orchestria engine):** `src/dsp/shm_capture.rs` (`OrchestriaShmRing`, `ShmRingReader`)

## 1. Ownership & Permissions

| Role | Process | POSIX Flags | Responsibilities |
|---|---|---|---|
| **Sole Writer** | `coreaudiod` (`OrchestriaAudio.driver`) | `O_CREAT \| O_RDWR`, `PROT_READ \| PROT_WRITE` | Creates `/orchestria_audio_shm`, initializes the 64-byte header, writes interleaved stereo `f32` PCM samples into `frames[]`, publishes `write_cursor`, `sample_rate_hz`, `volume_bits`, `is_muted`, `io_running`, and `heartbeat_ns`. |
| **Read-Only Consumer** | `orchestria` | `O_RDONLY`, `PROT_READ`, `MAP_SHARED` | Never mutates shared memory. Opens read-only, validates header invariants, maintains a private `read_cursor: u64`, and copies newly produced frames into the lock-free `ServoWriter`. |

Because `OrchestriaAudio.driver` v2 exposes strictly an output stream (zero CoreAudio input streams) and `orchestria` maps `/orchestria_audio_shm` read-only, macOS never activates microphone capture permissions or the orange microphone indicator dot during System-Wide EQ.

## 2. Binary Layout (`#[repr(C, align(64))]`)

Constants (verified by unit tests against `drivers/orchestria_hal/OrchestriaAudio.h`):

- `ORCHESTRIA_SHM_NAME = "/orchestria_audio_shm"`
- `ORCHESTRIA_SHM_MAGIC = 0x4F4D_5348` (`"OMSH"`)
- `ORCHESTRIA_SHM_VERSION = 2`
- `ORCHESTRIA_SHM_FRAMES = 32_768` (power-of-two stereo frames)
- `ORCHESTRIA_SHM_CHANNELS = 2` (interleaved `[L, R]` `f32`)
- **Total Size:** `64 + (32_768 × 2 × 4) = 262,208` bytes
- **Alignment:** `64` bytes (single cache line header)

| Offset | Size | C Field (`OrchestriaAudio.h`) | Rust Field (`shm_capture.rs`) | Memory Ordering |
|---:|---:|---|---|---|
| `0` | 4 | `uint32_t magic` | `magic: u32` | Written once before publishing |
| `4` | 4 | `uint32_t version` | `version: u32` | Written once (`2`) |
| `8` | 4 | `uint32_t channels` | `channels: u32` | Written once (`2`) |
| `12` | 4 | `uint32_t capacity_frames` | `capacity_frames: u32` | Written once (`32768`) |
| `16` | 4 | `_Atomic uint32_t sample_rate_hz` | `sample_rate_hz: AtomicU32` | `Relaxed` |
| `20` | 4 | `_Atomic uint32_t volume_bits` | `volume_bits: AtomicU32` | `Relaxed` (IEEE-754 `f32::to_bits`) |
| `24` | 4 | `_Atomic uint32_t is_muted` | `is_muted: AtomicU32` | `Relaxed` (`0` = unmuted, non-zero = muted) |
| `28` | 4 | `_Atomic uint32_t io_running` | `io_running: AtomicU32` | `Release` / `Acquire` |
| `32` | 8 | `_Atomic uint64_t write_cursor` | `write_cursor: AtomicU64` | `Release` (writer) / `Acquire` (reader) |
| `40` | 8 | `_Atomic uint64_t heartbeat_ns` | `heartbeat_ns: AtomicU64` | `Relaxed` |
| `48` | 16 | `uint8_t _pad[16]` | `_pad: [u8; 16]` | Reserved zero padding |
| `64` | 262,144 | `float frames[32768 * 2]` | `frames: [[f32; 2]; 32768]` | Synchronized by `write_cursor` |

## 3. Synchronization & Cursor-Wrap Semantics

1. **Publish Order:** `coreaudiod` writes stereo frames into `frames[(write_cursor + i) % 32768]` first, then executes an atomic store with `memory_order_release` to `write_cursor`.
2. **Consume Order:** `ShmRingReader::read_available` loads `write_cursor` with `Ordering::Acquire`, guaranteeing all frame writes prior to `write_cursor` are visible before copying.
3. **Ring Wraparound:** `start = (read_cursor as usize) % 32768`. If `start + to_read > 32768`, the copy splits cleanly into `[start..32768]` followed by `[0..second]`.
4. **Overrun Recovery:** If `write_cursor - read_cursor > 32768` (reader fell more than one full ring behind), `read_cursor` snaps forward to `write_cursor.saturating_sub(512)` so latency never spirals and stale overwritten slots are skipped.
5. **Writer Reset:** If `coreaudiod` restarts and `write_cursor < read_cursor`, `read_cursor` re-anchors to `write_cursor` cleanly without underflow.
6. **Header Validation:** Any mismatch in `magic`, `version`, `channels`, or `capacity_frames` causes `ShmRingReader::open_default` to `munmap`, `close`, and reject the mapping cleanly.
