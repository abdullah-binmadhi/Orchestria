<div align="center">

```text
   ██████╗ ██████╗  ██████╗██╗  ██╗███████╗███████╗████████╗██████╗ ██╗ █████╗
  ██╔═══██╗██╔══██╗██╔════╝██║  ██║██╔════╝██╔════╝╚══██╔══╝██╔══██╗██║██╔══██╗
  ██║   ██║██████╔╝██║     ███████║█████╗  ███████╗   ██║   ██████╔╝██║███████║
  ██║   ██║██╔══██╗██║     ██╔══██║██╔══╝  ╚════██║   ██║   ██╔══██╗██║██╔══██║
  ╚██████╔╝██║  ██║╚██████╗██║  ██║███████╗███████║   ██║   ██║  ██║██║██║  ██║
   ╚═════╝ ╚═╝  ╚═╝ ╚═════╝╚═╝  ╚═╝╚══════╝╚══════╝   ╚═╝   ╚═╝  ╚═╝╚═╝╚═╝  ╚═╝
   ▁▂▃▄▅▆▇█▇▆▅▄▃▂▁  ♫  DOWNLOAD · STREAM · SOUND STUDIO  ♫  ▁▂▃▄▅▆▇█▇▆▅▄▃▂▁
```

### Tune your headphones across apps. Play and organize your music from the terminal.

![Version](https://img.shields.io/badge/version-v1.6.0-6366f1?style=flat-square)
![CI](https://github.com/abdullah-binmadhi/Orchestria/actions/workflows/ci.yml/badge.svg)
![Nightly](https://github.com/abdullah-binmadhi/Orchestria/actions/workflows/nightly.yml/badge.svg)
![Platforms](https://img.shields.io/badge/platforms-macOS%20%7C%20Windows%20%7C%20Linux-0ea5e9?style=flat-square)
![Tests](https://img.shields.io/badge/tests-553%20passing-10b981?style=flat-square)
![License](https://img.shields.io/badge/license-MIT-f59e0b?style=flat-square)

Works with **mouse & keyboard** · Runs on **macOS, Windows & Linux** · **Updates itself** automatically

[Demo](#demo) · [Install](#install-in-seconds) · [The 3 Workspaces](#the-3-workspaces-at-a-glance) · [Sound Flavors](#pick-a-sound-flavor-ctrld) · [Reports & Device Matrix](#tested-device-matrix--measurement-reports) · [Shortcuts](#handy-keyboard-shortcuts)

</div>

---

## Demo

https://github.com/user-attachments/assets/5bcc4f2d-a4f2-4175-82a8-b670b1b48e86

---

## The 3 Workspaces at a Glance

Press **`M`** anytime (or click) to jump between Orchestria's three focused workspaces:

```text
  ╭──────────────────────────╮   ╭──────────────────────────╮   ╭──────────────────────────╮
  │    [1]  DOWNLOADS        │   │    [2]  EQ & SOUND       │   │    [3]  STREAM           │
  │                          │   │                          │   │                          │
  │      ↓  ♫  ↓  ♫  ↓       │   │     ▂ ▅ █ ▆ ▄ ▇ ▃ ▅      │   │     ⏮   ▶  ━━━━━  ⏭      │
  │                          │   │                          │   │                          │
  │  Find songs & albums     │   │  Improve all app audio   │   │  Spotify, Apple Music    │
  │  Spot fake upgrades [V]  │   │  20 EQ + 35 presets [G]  │   │  & YouTube Music in      │
  │  Best / Auto / Fast MP3  │   │  Gaming Mode + 5 flavors │   │  one clean live queue    │
  ╰──────────────────────────╯   ╰──────────────────────────╯   ╰──────────────────────────╯
```

```mermaid
flowchart TD
    classDef start fill:#4f46e5,stroke:#312e81,color:#ffffff,stroke-width:2px
    classDef decision fill:#f59e0b,stroke:#92400e,color:#1f2937,stroke-width:2px
    classDef setup fill:#64748b,stroke:#334155,color:#ffffff
    classDef hub fill:#0f172a,stroke:#6366f1,color:#ffffff,stroke-width:2px
    classDef w1 fill:#0284c7,stroke:#075985,color:#ffffff
    classDef w2 fill:#059669,stroke:#065f46,color:#ffffff
    classDef w3 fill:#7c3aed,stroke:#5b21b6,color:#ffffff
    classDef leaf fill:#f1f5f9,stroke:#94a3b8,color:#0f172a

    START(["Open 'orchestria' anywhere"]):::start --> CHECK{"First time?"}:::decision
    CHECK -- "Yes" --> SETUP["1-Click Guided Setup"]:::setup --> PICK
    CHECK -- "No" --> PICK(["Choose Workspace (Press M)"]):::hub

    PICK --> W1["1 · Downloads"]:::w1
    PICK --> W2["2 · EQ & Sound"]:::w2
    PICK --> W3["3 · Stream"]:::w3

    W1 --> W1A["Exact-match search & full albums"]:::leaf
    W1 --> W1B["Fake-quality check (V)"]:::leaf
    W1 --> W1C["Quality rules: Best · Auto · MP3"]:::leaf

    W2 --> W2A["System-wide sound (X)"]:::leaf
    W2 --> W2B["20 EQ profiles · 35 mastering presets · Gear Wizard (G)"]:::leaf
    W2 --> W2C["Gaming Mode (Shift+G) & 5 flavors"]:::leaf

    W3 --> W3A["Unified Spotify · Apple · YT queue"]:::leaf
    W3 --> W3B["Browser playlist import (L)"]:::leaf
    W3 --> W3C["Sort, group & track-number jump"]:::leaf
```

---

## Install in Seconds

Every option adds `orchestria` straight to your computer so you can run it from **anywhere** just by typing `orchestria`.

| Platform | Recommended command |
| :--- | :--- |
| **macOS & Linux** *(x86_64 & ARM64)* | `curl -fsSL https://raw.githubusercontent.com/abdullah-binmadhi/Orchestria/main/scripts/install.sh \| bash` |
| **Homebrew** *(macOS & Linux)* | `brew tap abdullah-binmadhi/tap && brew install orchestria` |
| **Windows 10/11** *(PowerShell)* | `irm https://raw.githubusercontent.com/abdullah-binmadhi/Orchestria/main/scripts/install.ps1 \| iex` |
| **Build from source** *(Cargo)* | `cargo install --git https://github.com/abdullah-binmadhi/Orchestria.git --locked` |

### Everyday Commands

```text
  orchestria                  Open Orchestria
  orchestria doctor           Check installation, PATH, system-wide audio & media helpers
  orchestria doctor --fix     Restore physical speakers/headphones if a virtual sink was left active
  orchestria update           Check for and install the latest version
  orchestria driver status    Check your system-wide sound setup
  orchestria --rollback       Switch back to the previous version anytime
  orchestria --version        Show installed version
  orchestria --help           Show all available commands
```

---

## How Orchestria Makes Everything Sound Better

On first launch, a quick guided screen turns on system-wide sound so **Spotify, YouTube, browsers, movies, and games** all pass cleanly through your custom sound settings.

```text
  ┌─────────────────────────┐      ┌─────────────────────────┐      ┌─────────────────────────┐
  │   ANY APP ON YOUR PC    │      │   ORCHESTRIA STUDIO     │      │     YOUR EARS           │
  │  Spotify · YouTube ·    │ ───► │  EQ · Headphone Preset  │ ───► │  AirPods · Headphones   │
  │  Browsers · Games       │      │  Gaming · Sound Flavor  │      │  Speakers · Earbuds     │
  └─────────────────────────┘      └─────────────────────────┘      └─────────────────────────┘
```

```mermaid
flowchart LR
    classDef src fill:#334155,stroke:#0f172a,color:#ffffff
    classDef bridge fill:#6366f1,stroke:#312e81,color:#ffffff
    classDef tune fill:#059669,stroke:#065f46,color:#ffffff
    classDef out fill:#0284c7,stroke:#075985,color:#ffffff

    A["Spotify · YouTube<br/>Games · Browsers"]:::src
    B["Orchestria<br/>Sound Bridge"]:::bridge
    C["Your Tuning<br/>EQ · Preset · Flavor"]:::tune
    D["Headphones<br/>AirPods · Speakers"]:::out

    A --> B --> C --> D
```

| Platform | Setup experience | Everyday comfort |
| :--- | :--- | :--- |
| **macOS** *(Apple Silicon & Intel)* | One quick Touch ID or password prompt | **Zero orange mic dot** (HAL v2 shared memory) |
| **Windows** *(10/11 x64)* | 1-click guided VB-Cable UAC setup + native Win32 COM routing | Zero-echo, panic-safe speaker restore |
| **Linux** *(x86_64 & ARM64)* | Automatic zero-sudo PipeWire / PulseAudio sink | Distro-aware `orchestria doctor` preflight |

> **Always clean when you turn it off:** Pressing **`X`** instantly restores your normal speakers or headphones. Quitting (`Q`, with a friendly confirmation popup) does the same automatically.

---

## Inside Each Workspace

### 1 · Downloads — Real High-Quality Music, Zero Guesswork

Search for a song or album and Orchestria puts the best exact matches right at the top, groups multi-disc albums (like Disc 1 & Disc 2) together cleanly, and lets you widen searches anytime with **Search More**.

```mermaid
flowchart LR
    classDef q fill:#1e293b,stroke:#0f172a,color:#ffffff
    classDef mode fill:#f59e0b,stroke:#92400e,color:#1f2937
    classDef hi fill:#059669,stroke:#065f46,color:#ffffff
    classDef mid fill:#0284c7,stroke:#075985,color:#ffffff
    classDef fast fill:#64748b,stroke:#334155,color:#ffffff

    Q["Search song<br/>or album"]:::q --> M{"Quality Rule"}:::mode
    M -- "Lossless Only" --> HI["Highest quality<br/>only"]:::hi
    M -- "Fallback" --> C{"Found?"}:::mode
    C -- "Yes" --> HI
    C -- "No" --> MP3["Clean 320k MP3<br/>alternative"]:::mid
    M -- "Standard MP3" --> FAST["Fast, compact<br/>download"]:::fast
```

#### Check for Possible Transcoding With Evidence (`V`)

Some lossless-container files show sharp high-frequency cutoffs characteristic of lossy transcodes. Press **`V`** on any song or album to inspect its spectral cutoff, cliff slope, dead-zone floor, active duration, and confidence level (`High confidence` vs `Inconclusive`) rather than relying on file size alone. See [`docs/SPECTRAL_VALIDATION_REPORT.md`](docs/SPECTRAL_VALIDATION_REPORT.md) for measured false-positive and false-negative rates across labeled categories.

```text
  Genuine CD / Studio File                  Fake Upgraded File
  22 kHz ██████████████████████████         22 kHz ░░░░░░░░░░░░░░░░░░░░░░░░░░
  16 kHz ██████████████████████████         16 kHz ████████████████░░░░░░░░░░
   8 kHz ██████████████████████████          8 kHz ██████████████████████████
   0 kHz ██████████████████████████          0 kHz ██████████████████████████
         ▲ Full detail all the way up              ▲ Detail cuts off early
```

- **Lost Wi-Fi or woke from sleep?** Press **`F5`** or **`W`** to reconnect without restarting.
- **Song-first release picker:** Compare versions side by side before saving.

---

### 2 · EQ & Sound — Tune Your Audio in Seconds

Make music, movies, and games sound clearer, warmer, or punchier without needing to be an audio engineer.

```mermaid
flowchart LR
    classDef a fill:#059669,stroke:#065f46,color:#ffffff
    classDef b fill:#0284c7,stroke:#075985,color:#ffffff
    classDef c fill:#6366f1,stroke:#312e81,color:#ffffff

    G["Press G"]:::a --> T["Acoustic Gear Wizard:<br/>Headphones or Speakers"]:::b
    T --> M["20 Bundled EQ Profiles<br/>+ 35 Mastering Presets<br/>+ EQ Import (Shift+I)"]:::b
    M --> D["Balanced Sound<br/>Applied Instantly"]:::c
```

- **Bundled EQ & Presets:** Ships with **20 bundled EQ profiles** (including flat/Harman/IEF targets, popular headphones/IEMs, and genre curves) plus **35 mastering presets**.
- **Acoustic Gear Wizard (`G`) & Profile Import (`Shift+I`):** Build tailored tuning for your headphones, earbuds, or speakers in the Gear Wizard, or import external EqualizerAPO / Squiglink parametric EQ files separately.
- **Gaming Mode (`Shift+G`):** Boosts quiet footsteps and cues while gently softening sudden explosions — smooth, snappy, and low delay.
- **Live Visualizer:** Watch your audio across **44 visual styles** (artistic displays and live monitoring views) and themes (Cyberpunk, Matrix, Retrowave, Vaporwave, Lo-Fi, Tokyo Night).

#### Pick a Sound Flavor (`Ctrl+D`)

Cycle through **5 crafted sound personalities** anytime to match your mood or headphones:

```text
  Stock OEM+       Bass ██████░░░░  Mids ██████░░░░  Highs ██████░░░░   Clean & untouched
  Schiit Multibit  Bass ████████░░  Mids ████████░░  Highs ████░░░░░░   Punchy & easygoing
  Chord Mojo 2     Bass ████████░░  Mids ██████░░░░  Highs ██████████   Crisp & ultra-detailed
  iBasso DC Pro    Bass ██████░░░░  Mids ████████░░  Highs ██████████   Bright, airy & lively
  iFi Zen DAC      Bass ██████████  Mids ████████░░  Highs ████░░░░░░   Warm, rich & cozy
```

| Flavor | Best paired with |
| :--- | :--- |
| **Stock OEM+** | Pure neutral listening when you want zero extra color |
| **Schiit Multibit** | Long listening sessions, vocals, and smooth non-tiring punch |
| **Chord Mojo 2** | Detailed headphones, acoustic recordings, and wide soundstage |
| **iBasso DC Pro** | Earbuds, modern pop/electronic mixes, and crisp clarity |
| **iFi Zen DAC** | Jazz, lo-fi, vinyl rips, and warm late-night sessions |

---

### 3 · Stream — One Player for All Your Playlists

Bring **Spotify**, **Apple Music**, and **YouTube Music** together into one clean queue — with live EQ running underneath every song.

```mermaid
flowchart LR
    classDef p1 fill:#7c3aed,stroke:#5b21b6,color:#ffffff
    classDef p2 fill:#0284c7,stroke:#075985,color:#ffffff
    classDef p3 fill:#059669,stroke:#065f46,color:#ffffff
    classDef p4 fill:#f59e0b,stroke:#92400e,color:#1f2937

    IN["Paste Link or<br/>Import Browser (L)"]:::p1 --> PICK["Pick Playlists<br/>with Checkboxes"]:::p2
    PICK --> QUEUE["Unified Queue<br/>Sort · Group · Jump"]:::p3
    QUEUE --> PLAY["Instant Play<br/>with Live EQ"]:::p4
```

- **Playlist origin vs. playback source:** Importing a **Spotify**, **Apple Music**, or **YouTube** playlist supplies the track list (*origin*), while actual audio plays through the downloaded **`yt-dlp` helper** (and optional `ffmpeg`), clearly labeled in Now Playing and the **`[A]` Playback Source & Alternative Matches** picker.
- **Browser access & local caching:** Public links work without login; optional read-only browser cookie access (**Chrome, Safari, Firefox, Edge, Brave, or Zen**) helps with private playlists or auth-gated tracks. Resolved streams are cached locally in `~/.cache/orchestria/streams/` (up to **500 MB**, LRU evicted).
- **Multi-playlist checkboxes & sorting:** Load and mix several playlists together, keep queues grouped cleanly, and press `0`–`9` + `Enter` or `J` / `K` to jump straight to any track.

---

## Automatic Updates & One-Command Undo

Every verified release delivers a **plain-English "What's New" popup** — no confusing technical logs.

```mermaid
sequenceDiagram
    autonumber
    participant App as Orchestria
    participant Rel as Verified Release
    actor You

    App->>Rel: Checks on launch & every 30 min
    Rel-->>App: Newer version ready
    App-->>You: Shows plain-English "What's New" (waits if typing!)
    You->>App: Press Enter (or Ctrl+U anytime)
    App->>Rel: Downloads & verifies safety checksum
    App-->>App: Backs up old copy, swaps in & restarts cleanly
    App-->>You: Right back where you left off
```

- **Never interrupts your typing:** A subtle badge waits quietly in the top bar until you press **`Ctrl+U`**.
- **Instant undo:** Run `orchestria --rollback` (or type `:rollback` inside the app) to go straight back to your previous version.

---

## Live App Preview

```text
╭───────────────────────────────────────────────────────────────────────────────────────────────────╮
│  ORCHESTRIA v1.6.0                                   [VOL: 65%]  [PRESET: Balanced]  [OEM+ Pure]  │
├───────────────────────────────────────────────────────────────────────────────────────────────────┤
│  Search or paste link: [ https://music.youtube.com/playlist?list=...                       ]      │
├────────────────────────────────────────────────────────────────┬──────────────────────────────────┤
│  PLAY QUEUE                                                    │  NOW PLAYING                     │
│  ▸ #01 Midnight Drive                │ Artist One    │ 03:45   │  ♫  Midnight Drive               │
│    #02 Neon Horizon                  │ Artist Two    │ 04:12   │     Artist One                   │
│    #03 Quiet Rain                    │ Artist Three  │ 02:50   │                                  │
│    #04 Morning Coffee                │ Artist Four   │ 05:15   │  Status: Playing                 │
│    #05 Golden Hour                   │ Artist Five   │ 03:38   │  ▁▂▄▆█▇▅▃▂▁▂▄▆█▇▅▃▂▁ 01:25/03:45 │
│    ...                                                         │  Sound:  Balanced Preset         │
├────────────────────────────────────────────────────────────────┴──────────────────────────────────┤
│  [S] Search  [L] Import  [Enter] Play  [Space] Pause  [0-9] Jump  [E] Preset  [M] Switch Mode     │
╰───────────────────────────────────────────────────────────────────────────────────────────────────╯
```

---

## Handy Keyboard Shortcuts

*(Everything works with your **mouse** too — click any tab, button, checkbox, or row!)*

### Anywhere
| Key | What it does |
| :--- | :--- |
| `M` | Switch workspace (**1** Downloads · **2** EQ & Sound · **3** Stream) |
| `X` or `Shift+M` | Turn system-wide sound on / off |
| `Ctrl+D` / `F6` / `Shift+D` | Switch to the next sound flavor |
| `Ctrl+U` | Check for updates / open "What's New" |
| `F12` | Open setup & health check |
| `:` | Open command bar (`:audio`, `:audio-details`, `:recover`, `:layout`, `:update`, `:rollback`, `:setup`, `:q`) |
| `+` / `-` | Volume up / down |
| `Q` | Quit (asks to confirm first and restores your speakers/headphones) |

### Adjust one tab’s layout

Type `:layout` and press Enter, or right-click the workspace and choose **Layout & Scaling…**.
Pick a **Workstation** and **Tab**. Stream has one **Main view**. For tall graphs on a Mac,
choose **EQ & Sound → Audio Output → Auto**. You can also select **Custom** and try
**100% width, 65% height**. The editor shows how much space the tab can use at your current window size.

Use Tab and Shift+Tab to move between fields, arrow keys to change values, and Enter to select.
You can click the lists and the − and + buttons or scroll over the focused control.
**Preview** shows the selected tab. Left and Right adjust width, Up and Down adjust height,
and Esc returns to the editor. **Apply** saves the selected tab locally in
`~/.config/orchestria/layout.json`. **Cancel** discards the draft. When switching tabs with
pending changes, choose **Apply**, **Discard**, or **Stay**.

**Original** is the default. To remove a saved override, choose **Reset this tab** and then
**Apply**. Your other tabs keep their own settings.

### Automatic audio buffering & recovery

Orchestria manages software buffering automatically by default across macOS, Linux, and Windows,
leaving hardware buffer negotiation to the OS (`BufferSize::Default`) so buffering edits apply live
with zero stream restarts. On **EQ & Sound → Audio Output**, press `s` (or run `:audio`) to open
**Advanced Audio Settings** (`Automatic` Low Latency / Balanced / Stability or `Manual` steps and
`Resampling`), or press `d` (`:audio-details`) to inspect live audio diagnostics and copy an
anonymized summary. When a device disconnects or capture fails, use **Recover Audio** (`:recover`)
or **Retry Capture** directly without restarting Orchestria.

<details>
<summary><b>Downloads (Workspace 1) shortcuts</b></summary>

| Key | What it does |
| :--- | :--- |
| `S` or `Ctrl+F` | Search for music |
| `V` | Check if a file is genuine high quality or a fake |
| `Enter` | Download selected song or album |
| `A` | Switch between single song and full album mode |
| `F5` or `W` | Reconnect if your network dropped |
| `Tab` | Move between search, quality mode, and downloads |

</details>

<details>
<summary><b>EQ & Sound (Workspace 2) shortcuts</b></summary>

| Key | What it does |
| :--- | :--- |
| `G` | Open Acoustic Gear Wizard (headphones, IEMs & speakers) |
| `Shift+G` | Turn Gaming Mode on / off |
| `Arrow keys` | Pick a band or setting and adjust it |
| `B` | Compare before vs. after (bypass sound changes) |
| `0` / `R` | Reset one band / reset all bands to flat |
| `Shift+S` | Save your own custom preset |
| `Shift+I` | Import a preset file |

</details>

<details>
<summary><b>Stream (Workspace 3) shortcuts</b></summary>

| Key | What it does |
| :--- | :--- |
| `S` or `/` | Search a song or paste a playlist link |
| `L` | Import playlists from your browser |
| `Space` / `Enter` | Play / pause or play selected song |
| `0`–`9` then `Enter` | Jump straight to a track number |
| `J` / `K` *(or `PgDn`/`PgUp`)* | Skip forward / back 10 songs |
| `N` / `P` | Next / previous song |
| `Left` / `Right` | Skip back / forward 5 seconds |
| `E` | Switch sound preset |
| `D` / `C` | Remove one song / clear queue |

</details>

---

## Tested Device Matrix & Measurement Reports

Orchestria publishes reproducible offline audio, real-time callback, release qualification, and spectral transcoding reports alongside explicit tracking of pending physical hardware checks.

- **Device & Release Qualification Matrix:** [`docs/QUALIFICATION_MATRIX.md`](docs/QUALIFICATION_MATRIX.md) (OS/audio stack coverage, release-mode 80,000-callback latency results, media roundtrips, nightly stress seeds, and pending VM/hardware checks)
- **Spectral Transcoding Validation Report:** [`docs/SPECTRAL_VALIDATION_REPORT.md`](docs/SPECTRAL_VALIDATION_REPORT.md) (per-category false-positive and false-negative rates with fixture evidence)
- **Usability Study Kit (`v1.5.0`):** [`docs/USABILITY_STUDY_KIT.md`](docs/USABILITY_STUDY_KIT.md) (15-participant cross-OS protocol; human sessions pending)
- **Live CI & Nightly Workflows:** [GitHub Actions CI](https://github.com/abdullah-binmadhi/Orchestria/actions/workflows/ci.yml) · [Nightly Stress](https://github.com/abdullah-binmadhi/Orchestria/actions/workflows/nightly.yml)

```bash
# Full deterministic suite
cargo test --locked -- --test-threads=1

# Reproducible measurement reports (written under target/*-reports/)
cargo test --locked --test audio_accuracy -- --nocapture
cargo test --release --locked --test realtime_callback -- --nocapture
cargo test --locked --test release_qualification -- --nocapture
cargo test --locked --test spectral_validation -- --nocapture
```

<details>
<summary><b>GitHub repository metadata (aligned positioning)</b></summary>

- **Description:** `Tune your headphones across apps. Play and organize your music from the terminal.`
- **Topics:** `audio`, `equalizer`, `headphones`, `music-player`, `tui`, `rust`, `dsp`, `autoeq`, `pipewire`, `coreaudio`

</details>

---

<div align="center">

```text
▁▂▃▄▅▆▇█▇▆▅▄▃▂▁  Made for music lovers  ·  MIT License  ·  Orchestria © 2026  ▁▂▃▄▅▆▇█▇▆▅▄▃▂▁
```

</div>
