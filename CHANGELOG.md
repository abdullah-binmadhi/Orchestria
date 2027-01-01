# Changelog

All notable changes to `harvester` are documented here. Versioning follows
[Semantic Versioning](https://semver.org/). The milestone mapping is in
[`docs/10-roadmap.md`](docs/10-roadmap.md).

## [Unreleased]

### Added

- **PLAYER dynamic per-preset visual system (formerly Full Vision; docs/research/player-art-direction.md):** the studio is renamed end to end (`player_studio.py`, `player_designs.py`, `Player*` symbols, `plr-*` ids, `orchestria-player` console script) and every one of the 23 built-in pages now carries its own authored page grammar — control rail and axis, companion/dock/motif slots, frame glyphs, border roles, motion signature, and a per-family transport vocabulary (`keys`, `brackets`, `pills`, `plaques`, `knobs`, `kiosk`, `toggles`, `lcd`) resolved at runtime by `player_layout.py`; user-saved layouts keep the legacy chrome through the `LEGACY_*` maps. A terminal render-fidelity engine (`render_fidelity.py`) spans octant (opt-in), sextant (default), quadrant, half-block, braille, and ASCII with Unicode-name pattern tables, nearest-pattern shape matching, dithering, and cell deltas; a living companion (`companion.py`) derives determined moods and BPM from the audio stream, renders 23 scene recipes, speaks preset-voiced dialogue, and tracks a cheer meter; and a single palette bus drives chrome, cards, companion, and scene from the active Stitch theme. Reskin acceptance tests assert unique structural, visual, and companion signatures per preset at 100×30 and 200×50. `ui.visual_fidelity` and `ui.reduced_motion` (documented in `config.example.toml` and the README) tune the render ladder and motion accessibility; `reduced_motion` freezes the companion scene, disables blink/marquee/scanline, and renders portraits statically.
- **Lossless enhanced masters (docs/01 D37, M19):** the Deck's export menu gains **Enhanced WAV** and **Enhanced FLAC** beside the default 320 kbps MP3. Both formats run the exact same render chain as the MP3 (`export_enhanced_lossless` shares `_render_enhanced`), so EQ, preset and genre colour can never diverge; output is **24-bit PCM / 48 kHz** — the engine's native rate, no resample — with container-appropriate provenance (Vorbis comments for FLAC, an ID3 chunk for WAV). An unsupported format raises instead of writing something else, and the MP3 stays the one-press default.
- **Genre-aware tasteful mastering (docs/01 D38, M20):** the Deck gains a `GENRE` control (`Auto` / `Neutral` / `Mix…` / 20 profiles) with **Subtle / Balanced / Bold** intensity, backed by a new `analysis/enhancement/genres.py` engine. Profiles are capped (≤4 bands, ≤2.5 dB, at least six of ten bands untouched), mixes of up to six genres are averaged so conflicting intentions cancel instead of stacking, and detection is automatic — local genre tags first (only genre-ish keys: titles/comments can never masquerade), then a background MusicBrainz refinement while the mode is `Auto`, never overriding a manual pick. The composed curve layers on top of the user's master EQ and feeds playback, the ENH cache tag, MP3/WAV/FLAC exports and the Repair master; provenance records `GENRE`, `GENRE_MIX` and `GENRE_INTENSITY`, and a Deck recipe line states the moves, intensity and limiter in plain language.

### Fixed

- **Visual Dashboard Arrange Mode keyboard focus:** The arrange mode lost keyboard focus after swapping panels due to the DOM being asynchronously rebuilt after layout changes. `move_card`, `toggle_card_span`, and `toggle_card_tall` no longer attempt to synchronously focus the destroyed DOM element; focus restoration now properly occurs at the end of the async `_rebuild_canvas` routine.
- **Repeating visuals in Dashboard Presets (docs/01 D39):** Previously, while presets enforced 10 unique *renderer families* internally, the dashboard UI suffered from identical repeated visuals globally because the pool of renderers was too small. We re-assigned all 200 preset dashboard panels to pull from a strict pool of 200 fully unique engines (drawing from `catalog_100` and `catalog_200`), guaranteeing 100% uniqueness across the entire application's layout store without weakening per-preset constraints.
- **REPAIR page rendered nothing (M18 follow-up):** `RepairPanel` is a bare `Widget` with no CSS, so Textual computed **height 0** and clipped every child — the page showed an empty box even though the card, buttons and ranges all existed (tests asserted `styles.display`/text but never sizes, so it shipped). The panel now carries explicit component CSS (`height: auto; layout: vertical`), the page gets `min-height: 1fr`, and the action card is always visible: disabled controls plus a hint in the idle state, analysis failures printed on the page with a retry instead of a silent log, an automatic engine badge (`◈ ENGINE: NEURAL AI · BS-RoFormer + HDEMUCS` / eco reason — the neural toggle is deliberately not coming back), the Gentle/Balanced/Strong choice on the card, and a new **𝄢 SEPARATE STEMS** action that writes master + acapella + instrumental with no analysis. New glyphs (`◈ 𝄢 ⌂ ⌖`) match the app's existing symbol vocabulary. Regression tests now assert non-zero panel/card/button regions at both panel and workbench level.

### Changed

- **Target-scoped EQ with baked exports (docs/01 D36):** the EQ page gets a `Target` select (`MASTER` / `VOCALS` / `INSTRUMENTAL`) with its own preset bank and per-target memory (bands, HPF, trim). The old ±4–5 dB master presets are replaced by tasteful curves (master ≤ ±3 dB: `Warm`, `Air`, `Smile`, `De-Box`, `Soft Highs`; stems ≤ ±2.5 dB: `Presence`, `Warm Body`, `Tame Sibilance`, `Intimate` / `Punch`, `Clarity`, `Sparkle`, `Tight Sub`). Choosing a stem target auditions that stem or tells you to run Repair → `𝄢 STEMS ONLY` (this also fixes an `AttributeError`: the VOC/INST stream branches still called the separator deleted in M18). EQ is now baked into exports — the deck's acapella/karaoke export shapes the WAV with that target's curve, `execute_repair` applies `eq_by_target` to the written stems while the master reconstruction stays neutral, and the master curve feeds `render_audio_buffer`. `apply_mastering_eq` now honours BYPASS for band gains in the numpy path, and `is_flat()` skips no-op processing. Nav order is now `Deck · ♻ REPAIR · EQ` (F4=Repair, F5=EQ); repair/save icons use the theme vocabulary (`♻`, `⤓`, `♪ ♬ ♩`).


- **Repair page redesigned + deck-only stream controls (M18 follow-up):** the page is now one switching content area — an overview card (analysis summary, a plain-language *Fixes ready* list, `⚡ QUICK FIX` / `𝄢 STEMS ONLY` / `✎ CUSTOMIZE` / `↺ RERUN ANALYSIS`, and a single quiet options row for Local/Hosted and Gentle/Balanced/Strong) that is replaced in place by the wizard, summary or result pane. `QUICK FIX` is disabled until analysis produces a plan, and `RERUN ANALYSIS` is now reachable in every state (the old retry hint pointed at a button inside the hidden result pane). The workbench header's stream row (`[1] MP3` / `[2] ENH`), preset select and `SAVE ENHANCED` row now render **only on the DECK page**, giving the Visualizer, EQ and Repair pages their full height.


- **Guided Repair replaces the Stems and Layers pages (docs/01 D35, M18):** the workbench is now Tracks, Visualizer, Deck, EQ and **REPAIR (F5)**. The detached layer terminal, sidecar channel, lane plans/dynamic lanes and per-second manual editing are deleted outright (`ui/layer_studio.py`, `ui/layer_terminal.py`, `ipc/layer_sidecar.py`, `analysis/enhancement/layers.py`, `layer_editor.py`, `dynamic_layers.py`, `lane_plan.py` and their tests).
  - **Two paths on one page:** a zero-question **Quick Fix** built from acoustic detection (issues → pre-ticked symptoms → one press) and a sequential MCQ **wizard** (Vocals → Instrumental; every question shows what the analysis found and "Not sure" defers to it) reached from *Not happy? Improve it* after a preview.
  - **Sections:** every fix targets the whole track or `min:sec → min:sec` sections you add, with **✨ Suggest spots** proposing hot-spot ranges from the per-second issue detector. A strength choice (Gentle/Balanced/Strong) replaces the blend/crossover/dereverb steppers and the Eco/Neural toggle; neural models are the default engine.
  - **Engine:** Local or opt-in **Hosted MVSEP** per track (explicit upload confirmation; hosted vocal lanes are summed, the instrumental is the explicit lane or phase-inversion of the source, then the same plan runs).
  - **Three deliverables per run:** enhanced repaired master (edited stems recombined — LR4 identity is sanity-checked against the decoded source — then the enhancement chain with provenance tags), clean acapella and clean instrumental.
  - **Upkeep relocated:** Track Info modal (`i`) holds credits, CLAP tags, measured speakers, model cache and actions; diagnostics moved to `d`. Header keeps only `[1] MP3` / `[2] ENH`; the `3`/`4` stream keys are gone; F6 is free.
  - **New modules:** `analysis/enhancement/segment_analysis.py`, `repair_plan.py`, `repair_ops.py`, `services/repair.py`, `ui/repair.py`, `ui/track_info.py`. Supersedes D16–D19, D21–D27, D31, D33; docs/12 removed, docs/13/14 banner-marked historical.

### Added

- **Neural model registry reality check (docs/01 D34, docs/10 M10):** every registry checkpoint was audited against what the providers can actually load, and the three that could not load were fixed or retired.
  - **FlashSR is now the real pipeline.** `FlashSRProvider` runs the upstream one-step distilled-diffusion model — student LDM + VAE + SR vocoder — resampling to 48 kHz, processing exactly-245,760-sample (5.12 s) windows with equal-power overlap-add, extracting only the band above `max(cutoff, 16 kHz)` and resampling back. Measured 31 s per window on CPU (MPS used when available). The three weight files are registry entries (`flashsr_ldm` 1.0 GB, `flashsr_vae` 1.7 GB, `flashsr` 0.6 GB); because the upstream redistribution packages badly (`find_packages()` with namespace subpackages), the runtime snapshots just the inference code (2.8 MB) into the model cache and imports from there, wrapping `torch.load` with `map_location="cpu"` while the CUDA-saved checkpoints load. Any missing weight, snapshot failure or inference error degrades to the harmonic air-band generator — never a failed run.
  - **NVSR's registry slot is retired.** `haoheliu/wellsolve…/basic.pth` is the AudioSR latent-diffusion bundle (verified by state-dict keys), not a one-shot SR model, and upstream `audiosr` pins `numpy<=1.23.5` / `transformers==4.30.2`, so it cannot be installed beside this project. `NVSRProvider` keeps its name and preset wiring but is now honestly the harmonic high-band engine (Torch MPS/CPU, NumPy fallback), and the dead `torch.jit.load` path and 5.8 GB download spec are gone.
  - **Neural de-reverb wired.** `anvuew/dereverb_bs_roformer` (51 M-param state_dict, no modeling code upstream) now runs through the vendored MSST BS-RoFormer architecture (GPL-3.0, `src/harvester/vendor/msst/`, attributed and excluded from lint) in 10 s windows at 50 % overlap; `_apply_dereverb_isolation` blends the neural dry vocal by the existing intensity knob and keeps the spectral kurtosis engine as fallback. Verified on the real checkpoint: loads in 1 s, 2 s stereo in 2.1 s.
  - **Dependencies:** `restore` extra gains `transformers`, `beartype`, `rotary_embedding_torch`; new `flashsr` extra (librosa, matplotlib, psutil, pyyaml, tqdm); the workbench model registry now reports the four engines and FlashSR's three files.
  - **Tests:** new `tests/test_dereverb.py` (7 cases: chunk math, vendored architecture forward, intensity blending, spectral fallback, identity) plus a mocked FlashSR neural-path case and updated registry/provider tests that stay hermetic against an empty model cache.

- **Spectral anti-fraud v2 (docs/16, implements docs/04 §9, D32):** the four promised rules are now real, all FRAUD-only and all evaluated after the v1 rules, so no existing verdict changes except the documented `up96_void` upgrade (INCONCLUSIVE → FRAUD).
  - **Hi-res void (R1):** a ≥ 88.2 kHz claim whose energy above 22.05 kHz sits within 6 dB of FLOOR **and** ≥ 20 dB below BASE is an upsample. The second condition is deliberate: on flat material the 10th-percentile FLOOR sits at the content level, so the literal §9.1 test would call honest hi-res audio a void.
  - **Fake bit depth (R2):** a ≥ 24-bit claim whose content's low byte is empty in ≥ 98 % of a ≥ 1 s native-rate excerpt. Measured against real ffmpeg output: the informative byte is bits 8–15 (ffmpeg left-aligns every depth into `s32le`, so bits 0–7 are always zero), the statistic is a *share* rather than a bitwise OR (one clipped sample would dominate a union), saturated samples are dropped (a clipped master pins that byte to 0xFF), and the decode keeps the file's own rate and channel layout (`-ac 2` on mono fabricates a full-range low byte; `-ac 1` on stereo leaks a 17th bit through the downmix).
  - **SBR / tonal artifacts (R3):** ≥ 3 bands above the passband top + 1 kHz that beat their four neighbours by ≥ 6 dB and sit ≥ FLOOR + 6 dB — content above the encoder's own passband is injected, not recorded.
  - **Stereo asymmetry (R4):** the side channel must carry energy within 20 dB of the mid (a near-mono mix abstains); the lower of the two v1 cutoffs must then be ≤ 19 kHz, differ from the other by ≥ 2 kHz and be steep (S ≥ 20 dB/kHz).
  - **Wiring:** phase 4 decodes the excerpt as **stereo** f32 and splits mid/side (`mid_side`) instead of a mono downmix, which would average the asymmetry away; the native-rate s32 decode runs only for ≥ 24-bit claims and is best-effort (a failure leaves the bit rule to abstain instead of sinking a verdict the spectral rules reached). `FfmpegService` gains `probe_bit_depth` and `decode_s32`, `decode_f32` gains `channels`, `probe_audio_info` reports `bits`.
  - **Tests:** `tests/test_spectral_v2.py` (17 cases: every rule, its controls — honest hi-res, symmetric stereo, quiet side, no-birdie brick wall — the helpers, and one ffmpeg-backed end-to-end bit-depth case), three new phase-4 wiring cases, and the `up96_void` fixture fix: it never actually contained a void (the old recipe zero-padded the *time* domain, which reinterprets 44.1 kHz samples at 88.2 kHz and fills the top of the band; its INCONCLUSIVE came from FLOOR sitting at content level). No new dependencies.
- **Obsidian second-brain bridge (docs/15, M16):** opt-in, manual two-way bridge between Orchestria and a local Obsidian vault, driven by `Orchestria obsidian-sync`. **Outbound:** `Library/` album notes built from `upgraded` batch-report rows, `Sessions/` notes per Mode B report (status/verdict rollups + track log), `Studio/` preset snapshots plus a regenerated inventory index, and the `Orchestria.md` hub. **Inbound:** any note under `Wants/` becomes a rip job via `ytsearch1:` (`want → queued → done|failed`; `--retry-failed` re-queues failures) — Orchestria edits only the `status` frontmatter key and appends to the `## Orchestria` section, never the body. `Library/`, `Sessions/` and `Studio/` are Orchestria-owned and fully regenerated; everything else in the vault (`Journal/`, `.obsidian/`) is never read or written. No new dependencies (stdlib frontmatter codec), atomic note writes, every path resolved against the vault root, `[obsidian]` config section (disabled by default), `--dry-run` / `--timeout` / `--no-*` flags, and no orchestrator changes — the bridge is CLI-driven. Live-verified end to end against a real vault (docs/15 §11).
- **Fix — dead preset wikilinks:** `Studio/README.md` and the hub linked `[[presets/fast_balanced]]` (raw preset id) while the notes on disk are slugified (`presets/fast-balanced.md`), so 7 of 8 links resolved to nothing in Obsidian. Both call sites now share `naming.studio_note_name`, with a regression test asserting every wikilink in those notes resolves.
- **UI Hardening & Product Polish (docs/14, D28–D31):**
  - **Per-track state & operation lifecycle:** `harvester.ui.operation_state` — one monotonic generation per loaded track and one exclusive `Operation` at a time; every background worker carries an `OperationToken` and may touch UI/state only while it is current. `load_job()` resets all track-scoped state, so a stale worker can never mutate the new track. Dirty staged edits are guarded by `DiscardEditsConfirmScreen` (track switch) and `QuitDirtyConfirmScreen` (quit).
  - **Sidecar & cache identity:** sidecars are per-track (`.{stem}.layer_sidecar.json`), carry source identity (size + mtime + head/tail fingerprint) and are written atomically; a sidecar belonging to different audio is never read or handed to the terminal. The stem dir gains a `cache_manifest.json` (source fingerprint, engine, mode, preset) — cached stems are adopted only when the manifest matches (missing manifest = legacy-valid).
  - **Hosted-run isolation:** MVSEP downloads stage to temp names; the previous run's hosted stems are swapped out only after every new stem landed (rollback on failure), so old and new models never mix. Stage metadata (`diarization.json`, `tags.json`, `hosted_run.json`) restores on reload only when the source matches.
  - **Safe operations UX:** `HostedSeparationScreen` — the only audio-egress path now requires a blocking confirm showing file, size, scope and an MVSEP model picker; cancel = zero network. Every failure status names the cause and its retry action. New `🔍 DIAG` diagnostics modal (model versions via `importlib.metadata`, tool paths, credential presence only — never values). Elapsed-time heartbeat while pyannote measures speakers on CPU.
  - **Cache repair & result reuse:** `♻ REBUILD`, `🏷 RE-TAGS` and `🗑 CLEAR CACHE` (confirmed; deletes only the current track's stem dir) on the LAYERS page. The pyannote pipeline loads once per session; advisory tags/speakers restore on reload with model/device shown.
  - **Terminal polish:** the detached terminal owns a heartbeat file, so the main app flags a dead window and suggests relaunch; an ownership banner states who owns selection vs transport; `f` cycles a lane provenance filter (all → audio → hosted → credits → tags); the save summary reports files, edited seconds, rebuilt length and the mix-residual verdict.

- **Lane Expansion (docs/13, D21–D24):**
  - **Processing presets** (`[processing] preset`): `fetch_only` (acquire + tag, no separation), `standard` (4-source separation + song-driven lanes, default), `neural_full` (adds guitar/piano extras, MusicBrainz credits and tagging). The separator's engine fallback chain stays separate and is now reported loudly — a run that lands on the `eco` 2-layer fallback raises a warning instead of silently replacing the chosen preset.
  - **Lane provenance** (`analysis/enhancement/lane_plan.py`): every grid row carries an origin (`separator`, `dsp-split`, `extra-source`, `mix`, `credit-only`, `tag-only`), a confidence and a human note. Credited-but-unrenderable instruments (sax, violin) and tag-only labels are listed **without** an audio row — never faked. `LayerTrack.replan()` refreshes provenance when credits arrive, with no re-segmentation.
  - **MusicBrainz recording credits** (`CoverArtService.fetch_recording_credits`): documented instruments, vocal parts and a singer count, cached under `cache/credits/`, surfaced via the new `🏷 CREDITS` button on the `LAYERS` page. Live-verified on Imogen Heap — *Headlock* (double bass, lead vocals + 1 backing vocal → 2 singers).
  - **6-source extras** (`StemSeparator.separate_extra_lanes`): HTDemucs-6s (54.9 MB, `adefossez/HTDemucs-6s`) writes `{stem}_{mode}_raw_guitar.wav` / `_raw_piano.wav` after the 4-source run, so guitar and piano become first-class lanes via the existing disk discovery. Loaded alone and unloaded before the next stage; a missing model degrades to 4-source lanes.
  - Sidecar schema **v2** carries the lane plan (`lane_plan`, `singer_count`, `credit_instruments`, `tag_labels`) so the detached terminal labels rows exactly like the workbench.
  - **CLAP instrument/vocal tagging** (`analysis/enhancement/tags.py`, D25): `laion/clap-htsat-unfused` (614 MB) scores up to 24 evenly spaced 5 s windows against 12 instrument/vocal prompts. Scores are the mean softmax share across labels (relative, not calibrated probabilities — an even spread reports nothing), gated by `[processing] tag_threshold` (default 0.15). Results land in `tags.json` beside the stems and fold into the lane plan: a tag annotates the lane that renders it, or becomes a `tags only` row with no audio. Advisory only — never the verdict, the mix or the file metadata; every failure mode degrades to "no tags".
- **Optional `diarize` extra:** `pyannote.audio>=4.0` installs cleanly on this Python 3.14 venv (58 additive packages, no upgrades to existing pins) and powers the advisory speaker measurement (D27).
- **Hosted separation, opt-in per track** (`services/mvsep.py`, D26): the new `☁ HOSTED SEPARATE` button on the `LAYERS` page uploads an excerpt to MVSEP, polls the job (`waiting` → `processing` → `done`, top-level `status`, `sep_type` = the **`render_id`** of `GET /api/app/algorithms` — *not* its `id`), downloads every returned stem and files it as `{stem}_{mode}_hosted_raw_{lane_key}.wav`. Because the filename token *is* the lane key, a 4-, 21- or 53-stem model needs **no per-model table**: sum stems (`instrum-only`, `back-instrum`) are skipped, an unknown token still becomes a lane, and every hosted row carries `hosted (MVSEP)` provenance at high confidence. Deliberately **not** a preset: it is the only path that sends audio off the machine, so nothing hosted runs unless the button is pressed for a specific track, and a missing `MVSEP_API_KEY` is a status line, not an error. New `[processing] hosted_sep_type` / `hosted_max_seconds` (0 = whole track). The API key is never logged and is scrubbed from every message, including a hostile error body that echoes it back. Live-verified: a real job queued, separated and filed as lanes (docs/13 §7.1).
- **Advisory speaker measurement** (`services/diarization.py`, D27): the new `👥 SPEAKERS` button measures the vocals stem with pyannote (`speaker-diarization-community-1`, or a component-built fallback when the token cannot read the pipeline repo) and records `LanePlan.measured_speakers` **beside** `singer_count` — the plan reads `2 singers · 1 speakers measured`, and the workbench names credits as authoritative when the two disagree. It never overwrites credits, never adds or removes a lane, and never gates a stage: measured counts are noisy (*Headlock* → 1 measured vs 2 credited; a controlled two-singer splice → 3). Runs on CPU by design (Apple MPS fails on the pooling layer). New `[processing] diarize_max_seconds` (0 = whole track).
- **6-Page Full-Width Navigation Architecture:**
  - Decoupled workbench into six dedicated full-width pages (`F1`–`F6`): `[ ≡ TRACKS & LOGS ]`, `[ ◈ VISUALIZER ]`, `[ ⎈ DECK ]`, `[ 🎚 EQ ]`, `[ 𝄢 STEMS ]`, and `[ ▤ LAYERS ]`.
  - Dedicated multi-panel Audio Visualizer studio (`F2`) featuring a dual-channel calibrated VU meter, real-time 10-band octave spectrum analyzer, stereo phase correlation meter, and full-width braille waveform scrub ruler.
- **FL Studio Multi-Track Arrangement Interface:**
  - 24-character track header cards displaying stem badges, glowing Mute `[●]` LED indicators, Solo `[S]` buttons, and distinct stem color accents (Vocals Pink, Drums Red, Bass Blue, Instruments Amber).
  - 3-row high-density Braille waveforms per track displaying amplitude and transient contours.
  - Dual musical Bars/Beats and time ruler calibrated to track BPM.
- **10 Per-Second Surgical Stem DSP Operations:**
  - Expanded surgical toolkit with 5 new operations: `de_hum` (50/60 Hz notch + sub-rumble cut, -18 dB), `air_boost` (10–20 kHz high-shelf presence sheen, +4 dB), `de_click` (outlier derivative spike detector with 5-sample median interpolation), `noise_gate` (downward expander for noise floor < -38 dBFS), and `transient_tame` (soft tanh peak compression limiter > -3 dBFS).
  - Existing surgical operations: `mute`, `de_bleed`, `de_ess`, `de_mud`, `drum_punch`, and `reset`.
  - Distinct op badges (`M`, `B`, `S`, `U`, `P`, `H`, `A`, `C`, `G`, `T`) on timeline cells.
- **Stems-to-Layers Pipeline Cohesion:**
  - One-click `[ ▤ OPEN IN LAYERS ]` bridge on `STEMS` page directly populating the FL Studio arrangement timeline.
  - One-click `[ ⚡ BUILD STEMS ]` trigger on `LAYERS` toolbar initiating neural separation on demand.
  - Mouse-clickable tool palette buttons for all 10 operations, `[ 💾 COMMIT ]`, and `[ RELOAD ]` — these live in the detached layer terminal (the workbench `LAYERS` page is the control panel: build / open terminal / save / clear).

### Changed

- **Layer Studio true zoom-in (docs/12 §1, docs/01 D33 M2):** the analysis now also computes a fine int8 min/max envelope per lane at 25 ms (`FINE_BUCKET_S = 0.025`, 40 points/s, ~48 KB per 10-minute lane) — one file load, vectorized. It is shipped to the detached terminal as a companion `.{stem}.layer_sidecar.peaks.npz` written atomically beside the JSON with the same source fingerprint, so the edit-plan channel stays small; `read_peaks` attaches it on terminal load/reload and silently falls back to the per-second envelope for a missing, legacy, corrupt, version-mismatched or fingerprint-mismatched file. The widget's zoom ladder gains `0.5 / 0.25 / 0.1 s per column` with real sub-second detail (a 0.5 s transient now renders in one column instead of smearing across its whole second), and 2-row lanes mirror the fine min/max around the lane centre (top row grows upward from the maximum, bottom row downward from the minimum). Workbench writes peaks wherever it writes the sidecar (terminal open, post-commit refresh). Tests: `tests/test_layer_fine.py` (9 cases) plus a terminal-channel test.
- **Layer Studio rebuilt as a tui-wave-style continuous editor (docs/12 §2.2/§4, docs/01 D33):** the detached terminal's grid no longer draws three-band braille rows with an unbroken `─` line through silence. Each lane is now one continuous Braille strip from its per-second peak envelope, and silence renders blank — strips read as disconnected clips, not endless lines. Interaction follows tui-wave: `←/→` move the cursor second, `shift+←/→` extend a region selection, `+/-` step the zoom ladder (16 → 0.1 s per column, anchored on the cursor), `v` toggles 1-row/2-row lane strips, `x` clears the selection, and an op key (`m/b/s/u/p/h/a/c/g/t/r`) applies to **every second in the region** (or the cursor second when there is none). **Click accuracy is fixed:** render and hit-testing now share one layout contract (24-column header cards, 3 ruler rows, lane height) and clicks map through Textual's content-offset API, so padding no longer shifts x, the separator/ruler no longer clamp to lane 0, and the previous off-by-one that made the third row of a lane select the next lane is gone; mute/solo zones (columns 1–3 / 5–7) match what is drawn. The terminal status line shows zoom, lane height and the selected region, and the studio takes focus so the key map works without clicking it first.
- **Song-driven dynamic lanes:** the fixed four rows (vocals / bass / drums / other) are replaced by the lanes the song actually has. `analysis/enhancement/dynamic_layers.py` splits a family into disjoint child lanes — `drums → kick / snare / hats`, `bass → sub_bass / bass` — using the zero-phase complementary crossover with a narrow transition, and keeps a split only when every child clears the presence gate (active-second ratio ≥ 5 %, mean RMS ≥ -50 dBFS); otherwise the parent row survives whole. Children partition the parent exactly, so mix reconstruction keeps its -40 dBFS budget. Extra neural sources (e.g. `guitar` / `piano` from a 6-source model) become lanes automatically, so a track can render 4–8+ rows. The `LAYERS` status line reports the detected layout (`kick/snare/hats · bass → sub_bass/bass`).
- **Lane rows render only in the detached layer terminal:** the workbench `LAYERS` page no longer embeds the grid or the tool palette, so the timeline gets the full width of its own terminal window.
- **The detached terminal is now genuinely connected to Orchestria playback:** a new transport channel (`layer_sidecar.transport.json`, atomic writes) publishes the playhead / playing state / duration from the main app — which owns audio — at 5 Hz and carries the terminal's seek/play requests back. The terminal follows that playhead (the grid moves with the song), re-issues unanswered requests until the main app confirms them, and reloads lanes whenever the sidecar changes. Fixes the detached page sitting still while a track played in Orchestria.
- **AcoustID `meta` is posted as a repeated form field** (`meta=recordings&meta=releases&…`) instead of one `+`-joined string, which URL-encoded to a literal `+` and silently returned results with no recordings block (no title/artist resolution). Verified against the live API on a real track (title + artist + MusicBrainz recording id + 0.98 confidence).
- **Local secret file for API keys:** a gitignored `.env` (or `ORCHESTRIA_ENV_FILE`) is loaded into the process environment at startup, so GUI launches that do not inherit shell exports still find `ACOUSTID_API_KEY`; real environment variables still win and values are never logged or written back. `.env.example` documents the keys.

## [1.6.1] — 2027-01-01

### Added

- **Dedicated Unified Settings Center (`\`) with Workstation Subtabs** — Press `\` from anywhere (or click `[ \ Settings ]` in the bottom bar, run `:settings`, or right-click → **Settings…**) to manage Orchestria preferences across four workstation subtabs (`1. General`, `2. EQ & Sound`, `3. Downloads`, `4. Stream`). Includes instant live inline controls (theme, automatic/manual buffering with zero stream restarts, resampling, game mode, DAC flavor, hearing safe limit, download format/lyrics, Soulseek backend, Stream queue sort/visualizer/loop/paste mode), ranked cross-tab `/` search filtering with clipboard paste support, off-thread Stream cache sizing and safe clearing, two-step Factory Defaults confirmation, 1-click deep-links into all specialized wizards, and atomic persistence at `~/.config/orchestria/app-settings.json`.

### Changed

- **Redesigned *Playback Source & Alternative Matches* modal (`A` in Stream)** — Rebuilt with responsive 2-line cards on wide windows and aligned 1-line columns on compact macOS terminals, origin pills, fixed-width duration columns, `[● Active]` / `[✓ Time]` badges, scroll pagination (`1–5 of N`), inline `/` query refinement with `[ ↻ Search ]` and stale-response guarding, and full mouse/keyboard input isolation blocking background queue clicks.
- **Stream right-click context menu cleanup** — Removed the out-of-place `"Search Music"` entry from Stream track and canvas context menus (keeping the top search bar and `S` shortcut intact) and promoted `"Play / Pause"` to the primary action on the Stream canvas menu.

### Fixed

- **Stream `00:04` song duration & seek bug** — Fixed Symphonia duration probing and decoding across MKV/WebM/Opus and MP4 containers by computing durations via `time_base.calc_time(n_frames)` (with `sample_rate` fallback), bumped the stream cache probe schema version to `3` to re-probe mis-cached entries, threaded `duration_hint_secs` through `TrackPlayer` across seeks and sample-rate switches, and unified Stream Now Playing time display and click-to-seek calculations on `active_track_time()`.
- **Settings UI & z-order edge cases** — Moved post-clear Stream cache re-measurement onto the background worker (zero UI-thread disk I/O), dynamically adapted Settings subtab width so all 4 subtabs stay visible on `80×24` terminals, preserved `Event::Paste` routing for deep-linked wizards (Soulseek login, Stream playlist paste), guarded bottom `[ \ Settings ]` clicks behind higher-z-order modals, persisted theme changes from Keybinds `QuickTheme`, and fixed `abbreviate_home_path` path-boundary handling on Unix and Windows.

## [1.6.0] — 2027-01-01

### Added

- **Automatic audio buffering & live Advanced Audio Settings** — Automatic buffering is now the default across macOS, Linux, and Windows, scaling targets by sample rate (44.1 / 48 / 96 / 192 kHz), stepping up smoothly during jitter, and lowering via the PID PLL with zero dropped frames or hardware stream restarts. Press `s` or run `:audio` on Audio Output to adjust `Automatic` / `Manual` buffering and `Resampling` in a local draft modal, saved atomically to `~/.config/orchestria/audio-buffering.json` with read-only migration from legacy `volume.json` presets.
- **Bounded audio recovery & Audio Diagnostics modal** — Added transactional stream opens (`CandidateSession`), generation-scoped monotonic callback liveness, bounded recovery incidents (3 attempts / 10 s), hung-open quarantine, `user_pinned_output` protection, sleep/wake grace, off-thread device probing, and dedicated `Recovering`, `Unavailable`, and `System Capture Unavailable` Audio Output states. Press `d` or run `:audio-details` to inspect recent anonymized events and copy a diagnostic summary.

### Fixed

- Stopped silently unmuting physical audio devices on macOS during open, recovery, and routing heal.
- Fixed paused-stream false stall restarts, hung-open retry loops, monotonic/wall clock collisions in capture retry and grace windows, Game Mode overwriting saved buffering settings, dropdown mouse hit-testing z-order, narrow-window modal bounds, `[ Choose Output ]` / `[ Use Auto ]` hitboxes, 44.1 kHz rate formatting, and host-dependent test flakes in CI.

## [1.5.9] — 2027-01-01

### Added

- **Per-tab terminal sizing** — Open `:layout` or choose **Layout & Scaling…** to preview and save a layout for any of the 11 views in EQ & Sound, Downloads, and Stream. Audio Output gains full-width plots, automatic aspect sizing, and a compact readings view for small windows. **Original** remains the default. **Reset this tab** followed by **Apply** removes one local override.

### Fixed

- Audio Output can now adapt to terminal cell proportions with **Auto**, reducing stretched graphs on macOS. Digital view keeps loudness warnings visible.
- Hovering over a scrolled menu keeps the intended action under the pointer. Layout previews block input to hidden controls.
- Concurrent layout saves protect changes to other tabs and keep the draft available for retry.
- Driver discovery and audio queue tests use more reliable fixtures. Nightly provider checks exclude the manual layout benchmark.

## [0.2.0] — 2026-09-18

Milestone 10 release: Neural Audio Enhancement Workbench.

### Added

- **M10 — Optional Neural & DSP Audio Enhancement Workbench:**
  - `restore` optional extra in `pyproject.toml` (`torch`, `torchaudio`, `huggingface_hub`).
  - `ModelManager` for automated Hugging Face checkpoint download and SHA-256 integrity verification into `~/.cache/orchestria/models/`.
  - DSP engine: complementary linear-phase crossover (`split_bands`), progressive mono bass filter (`apply_progressive_mono`: <100Hz mono, 100-250Hz fade, >250Hz stereo preserved), spectral slope matching (`match_spectral_slope`), and soft-knee peak limiter (`apply_limiter`).
  - Four enhancement providers: `ConservativeDSPProvider` (pure NumPy), `NVSRProvider` (Apple Silicon MPS / CPU), `FlashSRProvider` (air-band generator), and `HybridCoOpProvider`.
  - Five deterministic presets: `Conservative DSP`, `Fast Neural (Balanced)`, `Milder Highs (De-Sizzle)`, `Extended Air (Hybrid)`, and `Narrow Residual`.
  - Non-destructive `EnhancementExporter`: direct FFmpeg subprocess encoding to 320k MP3 derivatives with explicit Mutagen ID3 provenance tags (`TXXX:DERIVED_FROM_LOSSY`, `TXXX:SYNTHETIC_HIGH_BAND`, etc.).
  - `PreviewManager`: RMS-based 15s energetic excerpt detection, matched A/B WAV pair generation, and non-blocking system player dispatch.
  - `CurationWorkbenchModal` in Textual TUI accessible via `w` keybinding in `JobTable`.
  - Headless CLI flags: `harvester --enhance <file> [--preset <preset>] [--bitrate <bitrate>]`.

## [0.1.0] — 2026-09-18

Initial milestone-complete release (M0–M7).

### Added

- **M0 — Scaffold & environment:** package layout, validated TOML config with
  CLI > env > file precedence (secrets only via env vars), platformdirs layout,
  state machine with legal-transition table + D12 anti-loop guard, error taxonomy,
  async dependency probing, secret-masking logging, bootable Textual shell.
- **M1 — Mode A fallback-only:** killable subprocess registry, yt-dlp probe/download
  with progress parsing and failure catalog, ffmpeg transcode + probe, ID3v2.3 +
  provenance tagging, 5-stage async orchestrator, TUI wiring.
- **M2 — slskd hunt lane:** title cleaning (multi-query), candidate hard filters +
  scoring, circuit breaker, typed slskd client (OpenAPI verification, search/poll,
  transfer poll, stall detection), candidate retry + quarantine + fast-fail fallback.
- **M3 — Ground-truth ID:** fpcalc subprocess, AcoustID client (≤3 req/s token bucket,
  90-day SQLite cache), MusicBrainz/Cover Art Archive, FLAC Vorbis + MP3 APIC tagging,
  metadata fallback chain.
- **M4 — Spectral anti-fraud:** pure-numpy FFT brick-wall detector, 7-fixture verdict
  suite (encoder-faithful spectral bricks), Phase 4 gate with FRAUD→fallback reroute
  and `spectral.strict`.
- **M5 — Mode B batch audit:** recursive mutagen scanner with D1 skip matrix, free-space
  guard, atomic swap with byte-identical `.trash/` rollback, retention purge, incremental
  JSONL batch report, `identity_shift` warnings.
- **M6 — TUI hardening:** throttled UI bridge (coalescing ≤ 8 Hz, render-hash diffing,
  500-row cap), level-filtered log console, quit/purge/playlist/first-run modals,
  `Ctrl+P` mode toggle, live status worker, worker-crash banner, playlist expansion (D10).
- **M7 — QA & packaging:** CI matrix (Python 3.11/3.12 × ubuntu/macos, ruff + pytest with
  80% core-coverage gate), console script `harvester`, quick-start README, this changelog.

### Notes

- `ffmpeg`/`ffprobe`, `yt-dlp`, and (for fingerprinting) `fpcalc` are runtime binaries —
  they are **not** vendored. Install them before first run.
- The P2P lane requires a running [slskd](https://github.com/slskd/slskd) daemon and an
  API key; without it, harvester runs in yt-dlp-only fallback mode (FR-6).
- AcoustID lookups require a free API key (`ACOUSTID_API_KEY`); without it, the metadata
  fallback chain is used (AC-10).
