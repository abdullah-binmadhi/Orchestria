/// Curated, jargon-free release highlights for the current Orchestria build.
/// Also read by `.github/workflows/release.yml` to publish clean GitHub Release notes.
pub const BUILTIN_CURRENT_RELEASE_NOTES: &[&str] = &[
    "[NEW] v1.6.1 — Unified Settings Center (\\) With Workstation Subtabs: Press \\ anywhere (or click [ \\ Settings ] in the bottom bar / right-click → Settings…) to open Orchestria's new interactive Settings Center organized into 4 clear subtabs (1. General, 2. EQ & Sound, 3. Downloads, 4. Stream) with live inline controls, cross-tab / search filtering, non-blocking Stream cache cleanup, 1-click links into every wizard, and automatic saving of your theme, download format, lyrics, and visualizer preferences across restarts.",
    "[IMPROVED] Redesigned Playback Source & Alternative Matches Popup (A in Stream) & Cleaner Right-Click Menus: Rebuilt the Stream match picker with spacious 2-line cards on wide screens and clean aligned columns on compact macOS terminals so text never jams together or clips, added an inline [/] Refine search bar with mouse scroll and pagination, and removed the out-of-place 'Search Music' item from Stream right-click menus.",
    "[FIXED] Accurate Stream Song Duration & Click-to-Seek: Fixed the bug where Stream songs displayed 00:04 as their end time on WebM/MKV/Opus tracks by respecting container time_base during Symphonia probing and decoding, invalidating mis-probed stream cache metadata, and unifying Now Playing time and click-to-seek calculations across all songs.",
    "[NEW] v1.6.0 — Automatic Audio Buffering & Smarter Recovery: Audio buffering now manages itself automatically across macOS, Linux, and Windows, smoothly adding headroom during jitter and easing back down via the PLL with zero dropped frames or stream restarts. Press s or type :audio on Audio Output for Advanced Audio Settings (Automatic preferences, Manual buffer steps, and Resampling), or press d / :audio-details for live diagnostics and one-click anonymized summary copy.",
    "[IMPROVED] Safer Recovery & Non-Destructive Game Mode: Output recovery runs within bounded retries with clear Recovering, Unavailable, and System Capture Unavailable states plus one-click Recover Audio and Retry Capture actions. Pinned headphones and USB DACs stay protected instead of silently switching to built-in speakers, Game Mode applies as a temporary overlay that restores your saved buffering when turned off, and buffering settings save atomically to audio-buffering.json with read-only migration from legacy presets.",
    "[FIXED] Eliminated silent unmuting on macOS during open, recovery, and routing heal; moved audio device polling off the UI thread so Audio Output stays responsive; fixed paused-stream false stalls, hung-open retry loops, clock-domain retry/grace collisions, dropdown click priority, narrow-window modal clipping, and 44.1 kHz sample-rate labels.",
    "[NEW] v1.5.9 — Layout & Scaling for all 11 views. Open :layout or right-click to pick a workstation and tab, preview a preset, or set your own width, height and alignment. Save or reset each tab independently. Original remains the default.",
    "[IMPROVED] If the graphs look stretched on your Mac, open EQ & Sound → Audio Output and choose Auto in :layout. The graphs adapt to your terminal and use the available width. Smaller windows switch to stacked charts or compact readings.",
    "[FIXED] Scrolled menus keep the same action under your pointer, Digital view shows loudness warnings, and two open copies of Orchestria can save layouts without losing changes to other tabs.",
    "[FIXED] v1.5.8 — Smarter Soulseek Search Accuracy, Visible Artist Column & Linux PipeWire Audio Fix: Kept artist names in every Soulseek search and deep swarm pass with relevance-first ranking and typo tolerance, added an Artist / Folder column and full Folder/File details to the Release Picker so you can tell tracks apart at a glance, and fixed silent startup audio on Linux PipeWire/WirePlumber by keeping Orchestria_Audio and its capture/output streams unmuted at full unity gain while prioritizing PipeWire over raw ALSA.",
    "[FIXED] v1.5.7 — Verified Cross-Platform Release for Download Queue & Soulseek Sharing: Fixed macOS listener port-collision detection and Windows build checks so the new Downloads queue and live Soulseek sharing ship cleanly on macOS, Windows, and Linux.",
    "[FIXED] v1.5.6 — Release Build Check Fix: Restored cross-platform release checks after the v1.5.5 download queue and Soulseek sharing release by moving a UI queue test out of the background Soulseek module.",
    "[NEW] v1.5.5 — Smarter Download Queue, Live Soulseek Sharing & Accurate End-of-Track Playback: Redesigned the Downloads queue with stable job selection, clear next actions, saved Soulseek results you can reopen without re-searching, album-preserving query refinement, exact Artist/Title tagging, and stricter album file verification; added built-in Soulseek sharing controls with polite folder defaults, shared-file preview, live upload activity and speed caps, a connection check, optional background sharing on exit ([B]), and filters keeping unfinished downloads private; and fixed end-of-track audio frame counting and EOF handling.",
    "[FIXED] v1.5.4 — Smarter Linux Routing, Cleaner Health Alerts & Per-Device Calibration: Stopped PipeWire from routing Orchestria back into its own virtual sink or flipping the default output on restart; showed real hardware names (including Focusrite Scarlett interfaces) and recent-only overflow warnings on Audio Output; and gave every connected device its own hearing-safety calibration with a wider range and clear Uncalibrated status.",
    "[FIXED] v1.5.3 — Seamless Device Switching & Smarter Error Handling: Kept active music playing cleanly through output device switches, USB DAC/headphone hotplugs, and macOS/Windows audio delay preset changes; accurately reported corrupt WAV, FLAC, and MP3 files even when FFmpeg is not installed; and tightened cross-platform release checks.",
    "[FIXED] v1.5.2 — Rock-Solid Audio Buffer & Sample-Rate Switching: Rebuilt the audio buffer cushion and resampler switching so Instant, Fast, Balanced, and Extra Smooth presets, large hardware block sizes, and sample-rate changes stay glitch-free with zero audio-thread pauses or memory growth.",
    "[FIXED] Smooth UI & Clean Track Switching Across Stream, Library & Editor: Moved all track loading, probing, and decoding off the interface thread so rapid track switching, seeking, and queue changes never stall the screen, mix up tracks, or misfire auto-advance.",
    "[IMPROVED] Safer Background Decoding, Cache Protection & Reliability Checks: Bounded streaming memory and worker pools, cleaned up cancelled decoder processes automatically, protected personal music files from cache cleanup, and hardened automated cross-platform real-time and stress tests.",
    "[FIXED] v1.5.1 restores release packaging for Intel Macs and Windows. Both archives now pass through the correct verification steps before publication.",
    "[NEW] v1.5.0 — Onboarding Choice, Source Transparency & Evidence-Based Checks: First-run setup now lets you choose App-Only Playback ([1]) or System-Wide Tuning ([2]) with your active output, helper status, an RMS level-matched EQ comparison ([C]), one-key route restore ([O]), and collapsible Expert controls ([E]). Stream separates playlist origin from the yt-dlp playback source with an [A] alternative-match picker, and quality checks report confidence and supporting evidence backed by a 24-fixture validation report.",
    "[IMPROVED] Playback, Data Integrity & Audio Accuracy: Fixed end-of-track audio tails, locked queue entries and prefetches to stable track IDs so sorting or re-selection never mixes tracks, replaced file-size guessing with real media header probing, added ratio-dependent anti-aliasing resampling (>116 dB stopband rejection in reference tests), upgraded loudness to continuous ITU-R BS.1770-5 / EBU R128, made the spectrum block-size independent, and added an 8x oversampled true-peak limiter alongside low-latency sample-peak mode.",
    "[IMPROVED] Real-Time Engine, Qualification & Reliability: Moved decoding, FFT visualization, and coefficient preparation off the audio callback (zero allocations/frees across 80,000 release callbacks), isolated updates with full staging cleanup and rollback verification, added randomized nightly stress tests (fixing a malformed-AutoEQ NaN bug), separated queue/updater/UI/routing boundaries with architecture guards, and aligned docs and CLI help around: 'Tune your headphones across apps. Play and organize your music from the terminal.'",
    "[FIXED] v1.3.6 keeps audio connected when another copy of Orchestria opens. Browser audio can now connect even when the handshake arrives in pieces, and invalid samples are silenced without muting the other channel.",
    "[FIXED] Interrupted updates now check where the download resumes and keep unfinished files out of the installer. Update extraction also handles special characters in folder names.",
    "[IMPROVED] MusicBrainz imports keep tracks with unreadable release dates. The feed command now explains invalid file arguments before starting the audio engine.",
    "[FIXED] Zero-Hiccup Audio Delay Preset Switching & Re-Sync Audio: Eliminated the 'Occasional hiccups' warning loop when changing between Instant, Fast, Balanced, and Extra Smooth or pressing [ Re-Sync Audio ]. Switching presets on Linux now adjusts the ring cushion lock-free in place with zero audio gap, and a drift-free burst-limiter pacer prevents PipeWire startup drains from starving the buffer.",
    "[IMPROVED] Smooth Crossfaded Cushion Transitions & Smart Silence Handling: Added two-zone PLL slewing for rapid upward buffer fills (e.g. Balanced -> Extra Smooth), 128-sample clickless crossfading for instant downward latency drops, PipeWire minimum-quantum awareness, silence-aware underrun detection so pausing music never triggers false warnings, and grace-window-protected Re-Sync with fast 4-second recovery.",
    "[FIXED] Windows PowerShell 5.1 Installer & PATH Safety: Fixed SHA-256 checksum parsing on default Windows 10/11 PowerShell 5.1, prevented single-entry User PATH corruption, preserved TLS 1.3, and mapped declined UAC prompts cleanly.",
    "[FIXED] macOS Sound Engine Reliability & Cargo Install Support: Ensured /Library/Audio/Plug-Ins/HAL permissions always allow CoreAudio to load the Zero-Dot driver regardless of umask, staged driver updates cleanly outside bin/, and added signed auto-download fallback for `cargo install --git` users.",
    "[IMPROVED] Automatic First-Launch Media Helpers & Linux Audio Verification: Orchestria now silently auto-bootstraps missing `yt-dlp` and `ffmpeg` on first launch across all platforms, verifies `pacat` readiness on Linux, raises download timeouts for large static `ffmpeg` packages, and fixes Windows overwrite renames.",
    "[IMPROVED] Hardened macOS/Linux Shell Installer: Added strict option validation (`--version`, `--dir`), retry-enabled downloads, fixed-string PATH matching, macOS Bash profile support, and safe custom `--dir` isolation.",
    "[NEW] Universal 1-Line Install & Sound Doctor (`orchestria doctor`): Added native Linux ARM64 releases, older-Linux glibc 2.35 compatibility, automatic PATH setup across macOS/Linux/Windows, Start Menu shortcut on Windows, and `orchestria doctor --fix` to diagnose and auto-rescue sound routing in seconds.",
    "[NEW] Bulletproof Cross-Platform System-Wide Audio: Windows now uses native Win32 COM routing (zero PowerShell modules required) with 1-click guided VB-Cable setup and crash-safe speaker restoration; Linux verifies PipeWire/PulseAudio tools with distro-specific fixes; macOS extends CoreAudio HAL v2 registration polling for Bluetooth devices.",
    "[NEW] Built-In Audio Self-Test & Zero-Package-Manager Media Helpers: Press [T] inside the Setup Wizard (F12) for a gentle speaker verification chime; Orchestria now auto-bootstraps static `ffmpeg`, native Linux ARM64 `yt-dlp`, and rate-limit-proof `slskd` across every platform.",
    "[FIXED] Setup Wizard Self-Update & Clean Release Channel: Fixed the [U] self-update action inside the Setup Wizard so progress displays cleanly without hanging, and separated stable SemVer releases from rolling builds.",
    "[NEW] 6 Selectable Waveform Timeline Looks: The Music Editor now offers six distinct, lively ways to see your song—Mirror Studio, Stereo L/R, Silk HD, DJ Spectral (color-coded by bass, vocals, and treble), SoundCloud Bars, and Classic Scope. Press V (or Shift+V), click the style button in the top-right corner, or right-click the timeline to switch anytime, and Orchestria remembers your favorite look.",
    "[IMPROVED] Full-Height Timeline With Clear Beat & Loudness Detail: Removed the old height limit and empty gap below the editor timeline so the sound wave fills the entire window cleanly. Played and upcoming sections are clearly shaded, stereo styles split left and right channels, and evenly spaced time markers make finding any exact moment effortless.",
    "[FIXED] Timeline Stopping Early on 3-Minute Songs: Fixed a playback speed and length mismatch that could make a 3:00 track appear to end around 2:45. Songs now stay perfectly in time with your speakers and track accurately all the way from start to finish, including when zooming in or dropping Start and End markers.",
    "[IMPROVED] Auto-Following Playhead & Exact Mouse Markers: When zoomed in during playback, the timeline now pans smoothly to keep the playhead in view. Left-clicking to jump and right-clicking to place Start or End markers now align precisely with the sound wave columns.",
    "[NEW] Your Downloaded Music Library: A brand-new Library tab now gathers all your downloaded albums and songs in one tidy place. Albums expand and collapse cleanly, you can search instantly, and every song you download (including albums already sitting in your Music folder) is ready to play right inside Orchestria.",
    "[NEW] Listen Live & Save Your EQ Version: The EQ Lab now includes live playback controls right above the sliders so you can tweak the sound while listening to any downloaded song. When it sounds just right, save a fresh copy with your sound adjustments baked in—or apply the same tuning to an entire album at once—in FLAC, WAV, MP3, AAC, or Opus while keeping song info and cover art.",
    "[NEW] Built-In Simple Music Editor: A new Editor tab lets you shape your music right inside Orchestria without opening another app. View the sound wave, zoom in to find the exact spot, trim intros and outros, cut out parts you don't want smoothly with no pops or clicks, loop a favorite section, add gentle fade-ins and fade-outs, balance loudness, merge multiple songs together with smooth transitions, and undo or redo any change.",
    "[NEW] Easy Right-Click Everywhere: Right-click any song or album in your Queue or Library to play it, send it straight to the EQ Lab or Music Editor, add it to a merge list, or export it. You also get dedicated right-click menus in EQ Lab, Audio Player, and right on the Editor's sound wave to drop your Start and End markers exactly where you click.",
    "[IMPROVED] Album Playback That Just Works: Playing a full album from the queue or Library now smoothly starts at Track 1, skips automatically to the next track when a song finishes, and lets you jump forward or back between songs anytime. Exports always save as new files so your original downloads are never overwritten.",
    "[IMPROVED] Smarter, Faster Audio Delay Presets: Instant, Fast, Balanced, and Extra Smooth now genuinely tune your system audio buffers on Linux, macOS, and Windows, remember your chosen preset across restarts, display real live latency, and clear false hiccup warnings automatically once playback is smooth.",
    "[NEW] Simpler 4-Step Audio Gear Setup with Live Preview: Replaced the technical 7-step gear wizard with 4 plain-English questions (Device Type, Fit or Speaker Placement, Natural Sound, and Name/Auto-Link) that preview sound changes live as you browse, restore your previous sound if cancelled, and apply real, clean tuning for every headphone, earbud, IEM, and speaker type.",
    "[NEW] Saved Gear Library & Quick Dropdown Switcher: Save multiple headphones, earbuds, and speakers in one place and switch, edit, or delete them directly from the new Active Gear dropdown on the Presets & Gear tab, with automatic switching when a linked device is connected.",
    "[NEW] Hearing Safety on the Audio Output tab: the Live Sound Level panel now shows an estimated ear loudness in dB with a dotted line at your personal safe limit (default 75 dB, adjustable from 65 to 95 dB). It warns you only after loud sound lasts a few seconds, and Orchestria never lowers your volume on its own.",
    "[NEW] One-click [ Lower to Safe ] button and gear-aware settings: press H (or click [ Adjust Safety ]) to pick your safe limit, tell Orchestria how hard your earphones or speakers are to drive, or play a song at your normal volume and click [ This Feels Normal ] to match your own ears. Settings are remembered separately for each device.",
    "[FIXED] The random 'Choose a Workspace' popup and stray 'Jump to track' numbers in the Stream workspace: background helpers no longer steal your mouse clicks while a song is loading, and the song list no longer drops clicks while you scroll.",
    "[NEW] Colorful Visuals Studio Showcase: Added 12 vibrant, beat-reactive Visual Art modes (Mirror Horizon, Northern Lights Aurora, Neon Mandala Bloom, Cosmic Warp Starfield, Synthwave Sunset & Grid, Chromatic Plasma, Prism Mountain Horizon, Solar Eclipse, Liquid Silk, Bass Ripples, Prism Rain, and Infinite Prism Tunnel), 4 dynamic studio layouts, and 6 one-click curated showcases.",
    "[IMPROVED] Full-Height Visuals, Right-Click Menu & Meter Polish: Removed the bottom keybind strip for 100% canvas height, added right-click tile menus and a live-preview Visual & Layout Picker, moved shortcuts into the Keybinds popup, and eliminated dead space and clipped dB labels on Spectrum, Analog VU, Lissajous, and Spectrogram tiles.",
    "[IMPROVED] Dedicated Saved Playlists Library & Explicit Save: Separated [ + Import Playlist ] from [ Saved (N) ] so pasted links preview without auto-saving, added an explicit [ Save ] button inside Import Playlist, and built a dedicated 2-pane Saved Playlists popup with multi-select, track preview, refresh, and delete.",
    "[IMPROVED] Faster, Cleaner Engine & Lower Memory Use: Eliminated preset memory leaks, pooled network connections across all providers, and reorganized the audio engine, downloader, and streaming hub into smaller focused modules for smoother reliability on macOS, Linux, and Windows.",
    "[FIXED] Clean Saved Playlists & Test Isolation: Prevented automated tests from writing sample playlists, accounts, presets, or cache files into your personal Orchestria config folder, keeping your Streaming Hub library clean.",
    "[FIXED] YouTube Music Scraping & Stream Helper Temp Isolation: Isolated all yt-dlp runs to ~/.cache/orchestria/ytdlp_tmp/ with automatic stale _MEI* cleanup so a full /tmp never breaks scraping or triggers [PYI-... crashes, moved cached streams to ~/.cache/orchestria/streams/ (500 MB LRU cap), and added multi-renderer YTM + Innertube browse fallback.",
    "[FIXED] Play Button & Double-Click Playback State: Guarded the audio player against empty-buffer fake playback, made [ ▶ Play ] / Space automatically resolve or retry unloaded and failed tracks instead of sticking at 00:00 / 00:00, and cleaned up failed track status badges.",
    "[NEW] Exit Confirmation Popup on Quit (q / Q): Pressing q now opens a centered ◈ EXIT ORCHESTRIA? dialog with active-playback/download warnings, safe Cancel · Stay default, full mouse & keyboard support, and zero colored backgrounds.",
];

/// Returns curated plain-English release notes for the currently running Orchestria build.
pub fn default_current_release_notes() -> Vec<String> {
    BUILTIN_CURRENT_RELEASE_NOTES
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

/// Translates raw GitHub Release notes or commit messages into up to 5 plain-English,
/// jargon-free bullet points prefixed with `[NEW]`, `[FIXED]`, or `[IMPROVED]`.
pub fn simplify_release_notes(raw_body: &str) -> Vec<String> {
    let mut bullets: Vec<String> = Vec::new();

    // 1. If the release body contains an explicit <!-- orchestria-notes-start --> block, parse it first.
    if let (Some(start_idx), Some(end_idx)) = (
        raw_body.find("<!-- orchestria-notes-start -->"),
        raw_body.find("<!-- orchestria-notes-end -->"),
    ) {
        let inner_start = start_idx + "<!-- orchestria-notes-start -->".len();
        if inner_start < end_idx {
            for line in raw_body[inner_start..end_idx].lines() {
                if let Some(translated) = translate_single_note_line(line) {
                    push_unique_bullet(&mut bullets, translated);
                }
            }
        }
    }

    // 2. Also scan the rest of the release body if we still need bullets.
    if bullets.is_empty() {
        for line in raw_body.lines() {
            if let Some(translated) = translate_single_note_line(line) {
                push_unique_bullet(&mut bullets, translated);
            }
            if bullets.len() >= 12 {
                break;
            }
        }
    }

    bullets.truncate(12);
    if bullets.is_empty() {
        bullets.push(
            "[IMPROVED] Faster performance, cleaner sound routing, and stability improvements."
                .to_string(),
        );
    }
    bullets
}

fn push_unique_bullet(bullets: &mut Vec<String>, candidate: String) {
    if bullets.len() >= 12 {
        return;
    }
    let norm = candidate.to_ascii_lowercase();
    if !bullets.iter().any(|b| b.to_ascii_lowercase() == norm) {
        bullets.push(candidate);
    }
}

fn translate_single_note_line(raw_line: &str) -> Option<String> {
    let trimmed = raw_line.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("<!--")
        || trimmed.starts_with('#')
        || trimmed.starts_with("Full Changelog")
        || trimmed.starts_with("**Full Changelog**")
    {
        return None;
    }

    // Strip leading markdown list markers (`- `, `* `, `+ `, `• `, `1. `)
    let mut line = trimmed
        .trim_start_matches(|c: char| matches!(c, '-' | '*' | '+' | '•'))
        .trim();
    if let Some((num, rest)) = line.split_once('.') {
        if !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()) {
            line = rest.trim();
        }
    }
    if line.is_empty() {
        return None;
    }

    // Honor explicit `Simple:` or `Note:` override lines from commit messages verbatim.
    for prefix in ["Simple:", "simple:", "Note:", "note:"] {
        if let Some(custom) = line.strip_prefix(prefix) {
            let clean = custom.trim();
            if !clean.is_empty() {
                if clean.starts_with("[NEW]")
                    || clean.starts_with("[FIXED]")
                    || clean.starts_with("[IMPROVED]")
                {
                    return Some(ensure_period(clean));
                }
                return Some(format!("[IMPROVED] {}", ensure_period(clean)));
            }
        }
    }

    // Already formatted with our friendly badge?
    for badge in ["[NEW]", "[FIXED]", "[IMPROVED]"] {
        if let Some(rest) = line.strip_prefix(badge) {
            let cleaned = strip_github_trailers(rest.trim());
            if !cleaned.is_empty() {
                return Some(format!("{} {}", badge, ensure_period(&cleaned)));
            }
        }
    }

    let lower = line.to_ascii_lowercase();

    // Filter out non-user-facing noise (merges, chores, tests, CI, version bumps)
    if lower.starts_with("merge pull request")
        || lower.starts_with("merge branch")
        || lower.starts_with("chore")
        || lower.starts_with("ci:")
        || lower.starts_with("ci(")
        || lower.starts_with("test:")
        || lower.starts_with("test(")
        || lower.starts_with("tests:")
        || lower.starts_with("docs:")
        || lower.starts_with("docs(")
        || lower.starts_with("style:")
        || lower.starts_with("build:")
        || lower.starts_with("bump ")
    {
        return None;
    }

    // Determine category badge from conventional commit prefix or verbs
    let badge = if lower.starts_with("feat")
        || lower.starts_with("add ")
        || lower.starts_with("added ")
        || lower.starts_with("introduce")
    {
        "[NEW]"
    } else if lower.starts_with("fix")
        || lower.starts_with("resolve")
        || lower.starts_with("prevent")
        || lower.starts_with("repair")
        || lower.contains("bug")
        || lower.contains("crash")
    {
        "[FIXED]"
    } else {
        "[IMPROVED]"
    };

    // Strip conventional commit prefix like `feat(audio):` or `fix:`
    let stripped = strip_conventional_prefix(line);
    let stripped = strip_github_trailers(&stripped);
    if stripped.is_empty() {
        return None;
    }

    let s_lower = stripped.to_ascii_lowercase();

    // Domain-aware plain-English translation rules (zero technical jargon)
    if s_lower.contains("orange dot")
        || s_lower.contains("shm")
        || (s_lower.contains("hal") && s_lower.contains("zero"))
    {
        return Some(format!(
            "{} System-wide sound processing now runs silently in the background without triggering the macOS orange microphone indicator.",
            badge
        ));
    }
    if (s_lower.contains("input_capture")
        || s_lower.contains("x key")
        || s_lower.contains("airpods")
        || s_lower.contains("cycle_engine")
        || s_lower.contains("audio engine"))
        && (s_lower.contains("restore")
            || s_lower.contains("output")
            || s_lower.contains("switch")
            || s_lower.contains("toggle")
            || s_lower.contains("dac"))
    {
        return Some(format!(
            "{} Switching between the Orchestria Sound Engine and your external DAC or headphones now works smoothly in both directions.",
            badge
        ));
    }
    if s_lower.contains("sync")
        || s_lower.contains("underrun")
        || s_lower.contains("latency")
        || s_lower.contains("xrun")
    {
        return Some(format!(
            "{} Smoother sound latency presets with zero popping or clipping when switching audio engines.",
            badge
        ));
    }
    if (s_lower.contains("hotplug")
        || s_lower.contains("hot-plug")
        || s_lower.contains("dac")
        || s_lower.contains("rescan"))
        && (s_lower.contains("output")
            || s_lower.contains("switch")
            || s_lower.contains("detect")
            || s_lower.contains("recover")
            || s_lower.contains("unplug"))
    {
        return Some(format!(
            "{} Plugging in headphones or a USB DAC now switches automatically with no app restart needed.",
            badge
        ));
    }
    if s_lower.contains("routing")
        && (s_lower.contains("redesign")
            || s_lower.contains("layout")
            || s_lower.contains("audition")
            || s_lower.contains("chart"))
    {
        return Some(format!(
            "{} Upgraded the Audio Routing screen with live sound charts, connected device list, and instant DAC switching.",
            badge
        ));
    }
    if s_lower.contains("wasapi")
        || s_lower.contains("ipolicyconfig")
        || (s_lower.contains("windows") && s_lower.contains("eq"))
    {
        return Some(format!(
            "{} Smoother system-wide sound setup and automatic speaker routing on Windows.",
            badge
        ));
    }
    if s_lower.contains("pipewire") || s_lower.contains("pulseaudio") || s_lower.contains("pactl") {
        return Some(format!(
            "{} Instant system-wide audio routing on Linux with zero password prompts.",
            badge
        ));
    }
    if s_lower.contains("touch id")
        || s_lower.contains("osascript")
        || s_lower.contains("first-run")
        || s_lower.contains("guided setup")
        || s_lower.contains("onboarding")
    {
        return Some(format!(
            "{} Easier one-click sound engine setup with native system permission prompts.",
            badge
        ));
    }
    if s_lower.contains("auto-update")
        || s_lower.contains("autoupdate")
        || s_lower.contains("rolling")
        || s_lower.contains("self-update")
        || s_lower.contains("what's new")
    {
        return Some(format!(
            "{} Automatic background updates with simple summaries of what's new and fixed.",
            badge
        ));
    }
    if s_lower.contains("biquad")
        || s_lower.contains("crossfader")
        || s_lower.contains("pultec")
        || s_lower.contains("enhancer")
        || s_lower.contains("dac")
        || s_lower.contains("autoeq")
    {
        return Some(format!(
            "{} Cleaner, richer sound quality and smoother EQ adjustments across your headphones and speakers.",
            badge
        ));
    }
    if s_lower.contains("slskd")
        || s_lower.contains("soulseek")
        || s_lower.contains("nicotine")
        || s_lower.contains("spectral")
        || s_lower.contains("flac")
    {
        return Some(format!(
            "{} Faster and more reliable high-quality music search and lossless verification.",
            badge
        ));
    }
    if s_lower.contains("yt-dlp") || s_lower.contains("ffmpeg") || s_lower.contains("stream") {
        return Some(format!(
            "{} More reliable music downloading and smoother cloud audio streaming.",
            badge
        ));
    }

    // Generic plain-English cleanup: remove file paths, module names, and code ticks
    let humanized = humanize_free_text(&stripped);
    if humanized.len() < 4 {
        return None;
    }
    Some(format!("{} {}", badge, ensure_period(&humanized)))
}

fn strip_conventional_prefix(line: &str) -> String {
    if let Some((head, tail)) = line.split_once(':') {
        let h = head.trim().to_ascii_lowercase();
        let known = [
            "feat", "fix", "perf", "refactor", "ui", "audio", "dsp", "harvest", "driver", "update",
            "updater", "improve",
        ];
        if known.iter().any(|k| {
            h == *k || h.starts_with(&format!("{}(", k)) || h.starts_with(&format!("{}!", k))
        }) {
            return tail.trim().to_string();
        }
    }
    line.trim().to_string()
}

fn strip_github_trailers(line: &str) -> String {
    let mut s = line.trim().to_string();
    // Strip ` by @user in https://...`
    if let Some(idx) = s.find(" by @") {
        s.truncate(idx);
    }
    if let Some(idx) = s.find(" in https://") {
        s.truncate(idx);
    }
    // Strip trailing `(#123)` PR reference
    if let Some(open) = s.rfind("(#") {
        if s.ends_with(')') && s[open + 2..s.len() - 1].chars().all(|c| c.is_ascii_digit()) {
            s.truncate(open);
        }
    }
    s.trim().to_string()
}

fn humanize_free_text(input: &str) -> String {
    let mut words = Vec::new();
    for raw_word in input.split_whitespace() {
        let clean = raw_word.trim_matches('`');
        // Skip raw file paths or Rust module paths like `src/dsp/streamer.rs` or `foo::bar`
        if clean.contains("src/")
            || clean.contains(".rs")
            || clean.contains("::")
            || clean.starts_with("0x")
        {
            continue;
        }
        words.push(clean);
    }
    let joined = words.join(" ");
    let mut chars = joined.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn ensure_period(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.ends_with('.') || trimmed.ends_with('!') || trimmed.ends_with('?') {
        trimmed.to_string()
    } else {
        format!("{}.", trimmed)
    }
}
