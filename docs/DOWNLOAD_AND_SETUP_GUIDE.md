# Orchestria: Download, Packaging, Setup & Architecture Guide

This guide covers the packaging format, installation workflows, system prerequisites, out-of-the-box behavior, troubleshooting procedures, and pipeline architectures of Orchestria.

---

## 1. Out-of-the-Box Experience: What Works Immediately?

When an end-user downloads and launches the compiled `orchestria` binary, the application requires zero database setup, zero background cloud dependencies, and zero license registration.

### Fully Functional Immediately (Zero External Dependencies)
1. **Universal Streaming Hub & Audio Player (Workstation 4)**:
   - Direct audio playback of local files (FLAC, MP3, WAV, AAC, M4A, OGG, Opus).
   - Unified multi-platform queue management (add, remove, shuffle, loop, deduplicate).
   - In-memory pure Rust playback engine powered by Symphonia decoders.
2. **64-Bit Audiophile DSP Engine**:
   - 10-band interactive parametric EQ with real-time biquad filtering.
   - Preamp headroom scaling with automatic intersample clipping protection.
   - 21 studio mastering presets (Acoustic Transparency, Harman Target, Tube Warmth, Mid-Side Stereo Widener, Tape Saturation, Bass Consolidation).
   - Transducer auto-calibration wizard (IEMs, Open-Back Headphones, Closed-Back, Studio Monitors, Bookshelf Speakers).
   - Zero-latency Lookahead Brickwall Limiter.
3. **Hardware DAC & Analog Flavor Mimicker**:
   - Dynamic real-time emulation of iconic DAC architectures:
     - `Stock OEM+` (100% bit-perfect neutral studio reference).
     - `iFi Zen DAC V2` (Burr-Brown True Native with TrueBass & 2nd-harmonic tube saturation).
     - `iBasso DC04 Pro` (Dual Cirrus CS43131 with vocal presence and Mid-Side stage expansion).
     - `Chord Mojo 2` (Rob Watts WTA filter emulation with 35% 3D acoustic crossfeed).
     - `Schiit Multibit` (True R2R ladder architecture with Supercomb filtering and discrete Class-A push-pull warmth).
   - Single-keystroke cycling across all workstations via `Shift+D`, `F6`, or `Ctrl+D` with clickless 15 ms crossfading.
4. **Real-Time Visual Graph & Telemetry Suite**:
   - 32 visual spectrum analysis modes (FFT bars, waterfall, stereophonic vectorscope, phase correlation meter, lissajous patterns).
   - CPU and memory consumption bounded under 0.8% CPU and ~25 MB RAM.

### Features Requiring Local System Prerequisites

| Feature Area | Prerequisite | Why It Is Needed | Default Behavior If Missing |
| :--- | :--- | :--- | :--- |
| **System-Wide Audio EQ (Workstation 2)** | CoreAudio HAL Loopback Driver (`OrchestriaAudio.driver` or BlackHole) | macOS security policy requires an AudioServerPlugIn to capture global operating system output. | App functions in local auditioning mode with built-in test tones and local player; guides user to run driver installer. |
| **Media Harvesting & Downloader (Workstation 1)** | `ffmpeg` and `yt-dlp` | Required for stream resolution, demuxing, AAC/MP3/Opus transcoding, and embedding ID3/Vorbis cover art metadata. | Plain URL downloads notify user in the status bar: `"ffmpeg or yt-dlp not found on system PATH"`. |
| **Soulseek Lossless Swarm (P2P Ingestion)** | Free Soulseek username/password or local Nicotine+ config | Connects to the decentralized Soulseek P2P network to discover bit-perfect FLAC files. | Slskd daemon auto-detects existing local Nicotine+ credentials in `~/.config/nicotine/` if available, or presents the login modal (`A`). |
| **Cloud Playlist Ingestion (Workstation 3)** | Public Playlist URLs or Browser Cookies | Fetches metadata from Spotify, Apple Music, and YouTube Music playlists. | Public playlist links ingest without authentication; private playlists utilize linked browser session cookies. |

---

## 2. Download Packaging and Distribution

Orchestria is distributed as a self-contained, statically linked standalone executable with minimal dynamic system linkages.

### Release Packaging Matrix

| Target Architecture | Distribution File | Contents | OS Compatibility |
| :--- | :--- | :--- | :--- |
| **macOS Apple Silicon (M1/M2/M3/M4)** | `orchestria-macos-arm64.tar.gz` | `orchestria` binary, `OrchestriaAudio.driver` (HAL v2), `install.sh`, `install.command`, `README.md`, `LICENSE` | macOS 12 Monterey through macOS 15 Sequoia |
| **macOS Intel (x86_64)** | `orchestria-macos-x86_64.tar.gz` | `orchestria` binary, `OrchestriaAudio.driver` (HAL v2), `install.sh`, `install.command`, `README.md`, `LICENSE` | macOS 11 Big Sur through macOS 15 Sequoia |
| **Linux (x86_64)** | `orchestria-linux-x86_64.tar.gz` | `orchestria` binary, `install.sh`, `README.md`, `LICENSE` | Ubuntu 22.04+, Debian 12+, Arch, Fedora, RHEL 9+ (glibc 2.35+) |
| **Linux (ARM64 / aarch64)** | `orchestria-linux-arm64.tar.gz` | `orchestria` binary, `install.sh`, `README.md`, `LICENSE` | Ubuntu 22.04+ ARM64, Debian 12+ ARM64, Arch / Asahi Linux, Raspberry Pi 4/5 |
| **Windows 11 / 10 (x64)** | `orchestria-windows-x64.zip` | `orchestria.exe`, `install.ps1`, `README.md`, `LICENSE` | Windows 10/11 64-bit |

### Single-File Binary Architecture
The compiled release executable contains:
- The entire Textual User Interface (TUI) engine built on `ratatui` and `crossterm`.
- The embedded AutoEQ headphone and IEM calibration database (over 5,000+ headphone measurement profiles).
- The complete 64-bit DSP audio pipeline, including resamplers, biquad filters, and FFT algorithms.
- Built-in HTTP client (`reqwest`) for direct metadata fetching and Squiglink EQ downloads.
- Slskd client manager that interfaces with local or bundled Soulseek daemons.

---

## 3. Anticipated Friction Points & Solutions

### A. macOS Gatekeeper Quarantine
When downloading binaries via web browsers (Safari, Chrome) from GitHub Releases, macOS sets the extended quarantine attribute (`com.apple.quarantine`).

> [!WARNING]
> Attempting to execute an unnotarized binary directly from Finder may display: `"orchestria cannot be opened because Apple cannot check it for malicious software"`.

**Solution**:
Remove the quarantine attribute in Terminal:
```bash
xattr -d com.apple.quarantine orchestria
chmod +x orchestria
sudo mv orchestria /usr/local/bin/
```

### B. Zero-Dot macOS System Audio Capture (HAL v2)
Orchestria ships an output-only CoreAudio AudioServerPlugIn (`OrchestriaAudio.driver` v2) that streams audio frames directly over POSIX shared memory (`/orchestria_audio_shm`) without exposing a microphone input stream.

> [!NOTE]
> Because HAL v2 does not open a CoreAudio microphone input stream, macOS **does not show the orange microphone indicator dot** in your menu bar during system-wide EQ playback.

### C. System Audio Setup Across Platforms
- **macOS**: Launch `orchestria` (or run `orchestria driver install-gui`) to install `OrchestriaAudio.driver` v2 into `/Library/Audio/Plug-Ins/HAL/` via native Touch ID / Admin dialog.
- **Linux**: Zero `sudo` required — Orchestria creates a user-space PipeWire/PulseAudio null sink (`Orchestria_Audio`) automatically. If `pactl`/`parec` are missing, `orchestria doctor` prints the exact 1-line package command for your distro.
- **Windows**: The First-Run Setup Wizard detects any existing virtual cable (`Orchestria Virtual`, `VB-Audio Virtual Cable`, `VoiceMeeter`) or offers 1-click guided VB-Cable UAC setup, switching playback natively via Win32 COM `IPolicyConfig` (no PowerShell modules required) and automatically restoring speakers on exit or crash.

### D. Automatic Media Helpers (`yt-dlp`, `ffmpeg`, `slskd`)
Orchestria automatically downloads standalone `yt-dlp` (including native `yt-dlp_linux_aarch64`), static `ffmpeg` builds across Linux/macOS/Windows, and `slskd` into `~/.local/share/orchestria/` (`%APPDATA%\Orchestria\` on Windows) — no manual package manager setup required.

---

## 4. End-to-End System Architecture

The following diagram illustrates the interaction between user inputs, hardware drivers, workstations, and the DSP engine:

```mermaid
flowchart TD
    subgraph Inputs["1. System & Media Inputs"]
        OSAudio["macOS Global Desktop Audio"]
        CloudSources["Spotify / Apple Music / YouTube URLs"]
        P2PNet["Soulseek Lossless Swarm (Port 5030)"]
        LocalFiles["Local Music Files (FLAC, MP3, WAV)"]
    end

    subgraph Drivers["2. Audio Ingestion Layer"]
        HALDriver["Orchestria CoreAudio HAL Driver (/Library/Audio/Plug-Ins/HAL/)"]
        DownloaderEngine["Downloader & Harvester Engine (yt-dlp + ffmpeg)"]
        SlskdDaemon["Soulseek P2P Daemon (Bounded Memory IPC)"]
        LocalDecoder["Symphonia Pure Rust Decoder Engine"]
    end

    subgraph Workstations["3. Orchestria Workstations"]
        W1["[1] MP3 Downloader & Media Harvester"]
        W2["[2] System EQ & Audiophile Mastering"]
        W3["[3] Cloud Playlist Archiver & Ingestion"]
        W4["[4] Streaming Hub & Universal Player"]
    end

    subgraph DSPEngine["4. Pure Rust 64-Bit DSP Processing Engine"]
        Servo["Low-Latency Servo Ring Buffer (256-2048 frames)"]
        Preamp["Preamp Headroom Gain (-0.5 to -12 dBFS)"]
        DACMimic["Hardware DAC Mimicker (Schiit R2R, Mojo 2, iBasso, iFi)"]
        ParametricEQ["10-Band Biquad Parametric Equalizer"]
        Enhancer["Audiophile Enhancer (Tube Warmth, Spatial Widener, Crossfeed)"]
        Limiter["Zero-Latency Lookahead Brickwall Limiter"]
    end

    subgraph Output["5. Transducer & Playback Targets"]
        Telemetry["32-Band FFT Spectrum & Correlation Telemetry"]
        PhysicalOut["Target Output Device (Headphone Jack, USB DAC, Dongle, Bluetooth)"]
    end

    OSAudio --> HALDriver
    HALDriver --> W2
    CloudSources --> DownloaderEngine --> W1
    P2PNet --> SlskdDaemon --> W1
    CloudSources --> W3
    LocalFiles --> LocalDecoder --> W4

    W1 --> Servo
    W2 --> Servo
    W3 --> Servo
    W4 --> Servo

    Servo --> Preamp --> DACMimic --> ParametricEQ --> Enhancer --> Limiter
    Limiter --> PhysicalOut
    Limiter --> Telemetry
```

---

## 5. Detailed Pipeline Breakdowns

### Pipeline 1: Downloader & Lossless Harvester (Workstation 1)
Downloads media from web links, coordinates candidate search on the Soulseek lossless swarm, and enforces audio authenticity.

```mermaid
flowchart LR
    InputURL["User Input (URL / Plain Text)"] --> Omnibox["Smart Omnibox Resolver"]
    Omnibox --> IngestMode{"Input Type"}

    IngestMode -->|"Streaming URL"| YTDLP["yt-dlp Stream Extractor"]
    IngestMode -->|"Track / Artist"| SlskQuery["Soulseek Swarm Search"]

    YTDLP --> AudioExtract["ffmpeg Audio Demuxing"]
    SlskQuery --> RankEngine["Lossless Candidate Ranker (16/24-bit FLAC)"]
    RankEngine --> P2PDownload["Direct Peer Download"]

    AudioExtract --> SpectralCheck["Authenticity Probe (Spectral Cutoff Verification)"]
    P2PDownload --> SpectralCheck

    SpectralCheck --> Tagging["ID3v2.4 / Vorbis Art & Metadata Tagger"]
    Tagging --> FinalFile["Destination Library (~/Music/Orchestria/)"]
```

---

### Pipeline 2: System EQ & Real-Time DSP Audio Engine (Workstation 2)
Captures global system desktop audio, performs latency-stabilized resynchronization, and processes audio through the audiophile mastering suite.

```mermaid
flowchart TD
    CoreAudio["macOS Desktop Audio Output"] --> VirtualDev["Orchestria Virtual HAL Device"]
    VirtualDev --> CPALInput["CPAL CoreAudio Input Stream"]
    
    CPALInput --> ClockPLL["Pure Rust Master Clock PLL (Drift Compensation)"]
    ClockPLL --> RingBuffer["Lock-Free Servo Ring Buffer (32,768 frames)"]
    
    subgraph DSPProcessing["DSP Pipeline Stage"]
        RingBuffer --> Headroom["Automatic Headroom Attenuator (Crest Factor Shield)"]
        Headroom --> DACStage["Hardware DAC Mimicker (Biquad Filter Bank)"]
        DACStage --> BiquadEQ["10-Band Parametric Filter Array"]
        BiquadEQ --> SpatialStage["Mid-Side Stereo Widener & 35% Crossfeed"]
        SpatialStage --> HarmonicStage["2nd & 3rd Harmonic Tube Saturation"]
        HarmonicStage --> Brickwall["Peak Lookahead Limiter (-0.1 dBFS Ceiling)"]
    end

    Brickwall --> CPALOutput["CPAL Hardware Output Stream"]
    CPALOutput --> ExternalDAC["Physical Output (Schiit Multibit, Dongle, Headphones)"]
```

---

### Pipeline 3: Cloud Playlist Archiver (Workstation 3)
Ingests whole playlists from Spotify, Apple Music, and YouTube Music, checks local duplicate tracks, and generates structured lossless archives.

```mermaid
flowchart LR
    PlaylistURL["Cloud Playlist URL"] --> Scraper["Metadata Harvester (Spotify / Apple / YT API)"]
    Scraper --> TrackList["Parsed Tracklist Manifest"]
    
    TrackList --> Deduplicator{"Local Cache Check"}
    Deduplicator -->|"Already Ingested"| SkipTrack["Skip / Link Existing File"]
    Deduplicator -->|"New Track"| BatchDownload["Parallel Lossless Ingestion Queue"]

    BatchDownload --> AudioProcessing["Lossless Extraction & AutoEQ Mastering"]
    AudioProcessing --> FolderStructure["Organize: Artist/Album/Track.flac"]
    FolderStructure --> M3U8Gen["M3U8 Master Playlist Exporter"]
```

---

### Pipeline 4: Universal Streaming Hub & Low-Latency Player (Workstation 4)
Streams audio from online services or local disks into an interactive queue with zero gap and clickless track switching.

```mermaid
flowchart TD
    Query["Search Query or Playlist"] --> Source{"Source Service"}
    Source -->|"Spotify / Apple Music"| MetadataOnly["Resolve Track Title, Artist & Album Art"]
    Source -->|"YouTube Music"| DirectStream["Resolve High-Bitrate Opus Stream (~160 kbps)"]
    Source -->|"Local Storage"| LocalDisk["Read Direct File Buffer"]

    MetadataOnly --> DirectStream
    DirectStream --> Symphonia["Symphonia Pure Rust Demuxer / Decoder"]
    LocalDisk --> Symphonia

    Symphonia --> LinearAudio["Decoded 32-bit Floating Point Audio Frames"]
    LinearAudio --> ServoResampler["Hermite / Sinc Resampler (Target Sample Rate 44.1 - 192 kHz)"]
    ServoResampler --> UnifiedDSP["Orchestria Audio Pipeline (DAC Mimicker + EQ + Limiter)"]
    UnifiedDSP --> HardwareDevice["Active Audio Hardware Device"]
```

---

### Pipeline 5: Hardware DAC & Analog Flavor Mimicker Sub-Pipeline
Emulates five distinct DAC hardware sound profiles in real time.

```mermaid
flowchart TD
    RawFrame["Raw Audio Sample [L, R]"] --> FlavorSelector{"Active DAC Flavor"}

    FlavorSelector -->|"Stock OEM+"| Clean["Bit-Perfect Unity Gain Passthrough"]
    FlavorSelector -->|"iFi Zen DAC V2"| IfiPath["75 Hz TrueBass Shelf (+4.2 dB) + 500 Hz Mids (+2 dB) + 2nd Harmonic Warmth"]
    FlavorSelector -->|"iBasso DC04 Pro"| IbassoPath["8.5 kHz Air (+3 dB) + 2.8 kHz Vocals (+1.6 dB) + 110% Mid-Side Expansion"]
    FlavorSelector -->|"Chord Mojo 2"| ChordPath["WTA Sinc Deep Bass + 3 kHz Presence + 35% 3D Acoustic Crossfeed"]
    FlavorSelector -->|"Schiit Multibit"| SchiitPath["Dynamic Bass Slam + Vocal Body + Supercomb De-Glare + Class-A Discrete Saturation"]

    Clean --> Crossfader["15 ms Clickless Linear Ramping Crossfader"]
    IfiPath --> Crossfader
    IbassoPath --> Crossfader
    ChordPath --> Crossfader
    SchiitPath --> Crossfader

    Crossfader --> ClampedOutput["Normalized Clamped Frame [-1.0, 1.0]"]
```

---

## 6. Verification and Health Checking

To verify that your installation and system-wide sound engine are running in optimal condition:

```bash
# 1. Full installation, PATH, sound engine, and helper diagnostic
orchestria doctor

# 2. Rescue speakers/headphones if a virtual sink was ever left active after a crash
orchestria doctor --fix

# 3. Check driver status or open 1-click guided setup
orchestria driver status
```
