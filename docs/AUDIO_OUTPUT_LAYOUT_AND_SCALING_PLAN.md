# Orchestria · Audio Output and per-tab layout settings

**Status** Phases 0–4 implemented. The Phase 5 macOS release build and automated layout checks passed. Original remains the startup default pending visual review in Kitty and on Arch / Hyprland.
**First target** EQ & Sound → [3] Audio Output on macOS.
**Compatibility target** Preserve the current Arch Linux / Hyprland layout until the user opts in.

## 1. What should change

The two graphs should use their panel width, share a divider with the controls above them and stay readable in a tall terminal. A user should be able to adjust just one tab, preview the result, and undo the change without touching audio settings. The same controls should be available for other workstations.

Start with a responsive Audio Output renderer. Add the settings editor once the renderer can demonstrate a good automatic result. Keep the existing layout available as **Original**. None of this changes the terminal font, window size, DSP, device selection, audio latency, hearing thresholds or telemetry history.

### Evidence from the screenshot and source

- The macOS screenshot shows both traces and horizontal guides ending well before the right borders. In `src/ui/app/render_routing/audio_output.rs`, the listening estimate, digital level and smoothness paths each cap the plot at 64 columns. The curve functions already interpolate to the requested width. Growing the 60-sample history would change the time window and would leave this cap in place.
- The top strip uses four rows. The next row uses ten or twelve. The chart row gets the remainder. At large heights the unused vertical space dominates the page.
- The middle panels split at 52/48 and the lower ones at 50/50. This produces a visible step between rows.
- These rules are shared across platforms. The screenshot establishes the symptom on the Mac. It does not establish an OS-specific rendering bug. Record the actual grid and font on both machines before tuning the defaults. Screenshot pixels alone cannot give an exact terminal grid.

## 2. Sketches

Schematic views use the same outer width. The dotted line is a chart guide. The terminal header, tabs and status bar remain in their current positions.

### A · Current large window

```text
┌─ Audio Path ─────────────────────────────────────────────────────────┐
│ All System Audio → Orchestria EQ & Sound → External Headphones       │
└──────────────────────────────────────────────────────────────────────┘
┌─ Speakers & Headphones ────────────┐┌─ Responsiveness & Health ──────┐
│ ● External Headphones              ││ Balanced    ● Stable           │
│ [Auto-Pick] [Refresh]              ││ [Re-Sync] [Pause]              │
└────────────────────────────────────┘└────────────────────────────────┘
┌─ Live Sound Level ───────────────┐┌─ Playback Smoothness ────────────┐
│ 95dB ┤                           ││ 100% ┤━━━━━━━━━━━━━━━━           │
│      │                           ││      │                           │
│      │                           ││      │                           │
│ 70dB ┼················           ││  50% ┤················           │
│      │                           ││      │                           │
│      │                           ││      │                           │
│ 45dB └────────────────           ││   0% └────────────────           │
└──────────────────────────────────┘└──────────────────────────────────┘
```

### B · Proposed Auto on a wide, tall Mac window

```text
┌─ Audio Path ─────────────────────────────────────────────────────────┐
│ All System Audio → Orchestria EQ & Sound → External Headphones       │
└──────────────────────────────────────────────────────────────────────┘
┌─ Speakers & Headphones ──────────┐┌─ Responsiveness & Health ────────┐
│ ● External Headphones            ││ Balanced    ● Stable             │
│ [Auto-Pick] [Refresh]            ││ [Re-Sync] [Pause]                │
└──────────────────────────────────┘└──────────────────────────────────┘
┌─ Live Sound Level ───────────────┐┌─ Playback Smoothness ────────────┐
│ 95dB ┤                           ││ 100% ┤━━━━━━━━━━━━━━━━━━━━━━━━━━ │
│ 70dB ┼·························· ││  50% ┤·························· │
│ 45dB └────────────────────────── ││   0% └────────────────────────── │
│ Quiet       [Adjust Estimate]    ││ Stable · Delay 32 ms             │
└──────────────────────────────────┘└──────────────────────────────────┘
```

For tall windows, keep the path and both panel rows together. Divide surplus space above and below the group when centered. Top alignment puts the surplus below. Never insert empty rows between a graph and its footer. The traces shown are illustrative. Silence must still draw the correct floor.

### C · Layout & Scaling dialog

```text
┌─ Layout & Scaling ─────────────────────────────────────┐
│ Workstation     [ EQ & Sound                      ▾ ]  │
│ Tab             [ Audio Output                    ▾ ]  │
│                                                        │
│ Layout          [ Custom                          ▾ ]  │
│ Width           [ − ] ━━━━━━━━━━━━━━━━━━━● 100% [ + ]  │
│ Height          [ − ] ━━━━━━━━━━━━●━━━━━━━  65% [ + ]  │
│ Alignment       [ Center                          ▾ ]  │
│                                                        │
│ Available 240 × 69 cells     Effective 240 × 45 cells  │
│ Applies only to EQ & Sound → Audio Output              │
│                                                        │
│ [Preview]    [Reset this tab]       [Cancel] [Apply]   │
└────────────────────────────────────────────────────────┘
```

Open from the right-click menu **Layout & Scaling…** or the existing command bar with `:layout`. Preselect the current workstation and tab. The size readout is an example, not a measurement from the screenshot. Use the app theme, including a visible focus marker that does not depend on color.

### D · Full preview

```text
┌─ ORCHESTRIA    Downloads     [EQ & Sound]     Stream ───┐
│ [1] EQ   [2] Sound Enhancer   [3] Audio Output   …      │
│                                                         │
│ ┌─ Audio Path ───────────────────────────────────────┐  │
│ └────────────────────────────────────────────────────┘  │
│ ┌─ Speakers ──────────────┐┌─ Health ────────────────┐  │
│ └─────────────────────────┘└─────────────────────────┘  │
│ ┌─ Sound Level ───────────┐┌─ Smoothness ────────────┐  │
│ └─────────────────────────┘└─────────────────────────┘  │
│                                                         │
└ Preview · 100% × 65%   ↑↓ Height   ←→ Width   Esc Back ─┘
```

Use the existing status row for preview instructions. A new row would change the measured height. Keep the preview read-only except for layout controls. Esc returns to the dialog with draft changes. Cancel there discards them. Apply is the only write.

## 3. Behavior and sizing contract

### Defaults and presets

| Choice | Audio Output | Other tabs |
| --- | --- | --- |
| Original | Existing sizes, splits and chart cap | Existing renderer and full body |
| Auto | Fill available plot width and limit tall plots using the cell ratio | Native tab sizing until a tab has its own Auto rule |
| Balanced | Same chart rule with a fixed 2:1 cell height-to-width assumption for predictable results | Center a body at most 90% of available height |
| Compact | Shorter plots with a wider target ratio | Center a body at most 75% of available height |
| Full | Full body, responsive plot widths, no height cap | Full body |
| Custom | Use the requested body percentages with responsive plots, no second height cap | Use the requested body percentages |

Proposed shipping defaults are **Auto for macOS Audio Output only** after visual sign-off and **Original everywhere else**. Keep Original as the fallback during development. This is a rollout choice, not an OS-specific sizing formula. Make every preset available on both systems. Hide equivalent choices on tabs with identical behavior. Show the effective default beside Reset. Explicit Original must remain selectable on Mac.

Use width and height in 5% steps from 50% through 100%, with keyboard and clickable minus/plus buttons. Changing a dimension starts Custom from the currently effective size rounded to the closest step. Alignment options are Center and Top, both horizontally centered. Defer free-form aspect ratios and draggable sliders until the simpler controls have been tested.

### Layout calculation

1. Resolve the selected tab's content rectangle **after** fixed navigation and status rows. Use the dimensions supplied by Ratatui on every frame. Never scale coordinates for global navigation, menus or dialogs.
2. For Custom, round each available dimension times its percentage to the nearest cell. Clamp to the tab's measured minimum and the available size. If the terminal itself is smaller than the minimum, use the available rectangle and the tab's compact fallback. Keep the requested values for the next resize. Display any constraint in the dialog, e.g. “Height limited to 20 rows to keep controls visible.”
3. In responsive Audio Output modes use a single horizontal split for both rows. Start at 50/50, giving an odd spare column to the right. If minimum control widths require an offset, shift both dividers together. Calculate minimums from the displayed button labels, padding and borders. Shorten descriptive text before hiding actions.
4. For each chart subtract borders, the eight-cell axis prefix and one trailing cell. Derive axis width from the widest formatted label if it exceeds five cells. Reserve the footer before computing available plot rows. Use the narrower plot to set a shared height. Avoid invoking the existing curve helpers below their eight-column, two-row floor.
5. In Auto use the formula below. Cell aspect means **cell pixel height divided by cell pixel width**. Prefer valid window pixel and grid measurements from the same terminal size query. Cache on startup and refresh on resize. Reject zero, inconsistent or implausible measurements and fall back to 2.0. Do not probe the terminal in the draw loop. Balanced always uses 2.0. Start with a width-to-height target of 2.2 for Auto and Balanced, 3.0 for Compact. These are tuning candidates for Phase 1.
6. Center or top-align the final group in the parent. Use saturating arithmetic, bounded offsets and deterministic rounding. Original bypasses the new sizing logic. Never scale text or resample a rendered terminal buffer.

```text
desired_plot_rows = round(narrower_plot_columns / (cell_aspect × target_ratio))
plot_rows         = min(available_plot_rows, max(3, desired_plot_rows))
chart_panel_rows  = plot_rows + 2 border rows + 1 footer row
group_rows        = path_rows + control_rows + chart_panel_rows
```

**Worked example** — In a 240 × 76 terminal the existing header, EQ tabs and status consume seven rows. With a 69-row body, reserve four path rows and twelve control rows. Each 120-column panel has 109 plot columns after borders, axis and padding. The current plot is 64 × 50 cells. Auto with a 2.0 cell aspect gives 109 × 25 cells and a 44-row group. Centering leaves 12 rows above and 13 below. Custom at 100% × 65% gives a 45-row group and 26 plot rows. Full gives 109 × 50. Compare these results on the Mac before choosing the final ratio.

**Small terminals** — Use the existing ten-row controls when the body is under 26 rows. If the body cannot fit four path rows, ten control rows and a six-row chart panel, replace the plots with a concise pair of readings and retain access to hearing adjustment. When width is insufficient for two cards, use stacked cards if the height permits. Otherwise prioritize mode, selected output, health, hearing warning and reachable actions over plots. Provide a keyboard-accessible actions list for controls that cannot fit. At extreme sizes show a resize hint and leave navigation and Escape functional. Determine the actual cutoffs from fixtures, including long device names. Do not shrink the entire app to make a graph fit.

## 4. Phased implementation

Each phase ends with a reviewable change. Keep unfinished controls out of the normal UI. Phases 0–1 establish whether automatic sizing solves the original problem. Phases 2–4 deliver the per-tab editor. Phase 5 decides the shipping defaults.

### Phase 0 — Reproduce and capture the baseline

- Record terminal emulator, font, font size, line spacing, grid columns/rows, reported pixel dimensions if available, and app revision on the Mac and Arch / Hyprland. Compare the same grid on both platforms as well as each machine's normal window.
- Extend `src/ui/app/tests.rs` near `test_routing_tab_redesign_rendering_and_engine_switch`. Close the startup modal, select SystemEq tab 2, inject fixed histories and render with Ratatui TestBackend. Capture layout coordinates separately from changing device names or CPU values.
- Cover listening estimate, digital level, stable playback, silence, threshold crossings, paused playback, a long output name and multiple devices. Record the current last plotted column and the two divider positions.
- Measure minimum dimensions needed for buttons, status labels and hearing warnings. Record a reference draw time for large grids. Confirm the existing input tests pass before modifying layout.

**Exit check** — A wide fixture reproduces the 64-column cutoff. Original-mode fixtures document the expected Linux layout. Save paired screenshots for manual comparison.

**Mac baseline** — The installed macOS arm64 binary reported Orchestria 1.5.8 at `32772af`. Kitty 0.51.1 was installed. The supplied screenshot shows the symptom in Kitty. A separate pseudo-terminal capture used explicit grids and an isolated configuration with App Only selected. It reported zero pixel dimensions. The screenshot's exact grid, font, font size and line spacing are unknown. Arch / Hyprland measurements are pending.

| Grid | Body | Control divider | Chart divider | Last plotted columns | Plot size |
| --- | --- | ---: | ---: | --- | --- |
| 240 × 76 | 240 × 69 | 125 | 120 | 72 and 192 | 64 × 50 |
| 100 × 24 | 100 × 17 | 52 | 50 | 47 and 97 | 39 × 3 |

Coordinates are zero-based. Dividers are the left edges of the right panels. At 100 × 24 the health panel clipped Re-Sync and Pause. At 240 × 76 both charts left 45 usable columns empty.

### Phase 1 — Correct Audio Output in isolation

- Add a pure geometry function in `src/ui/app/render_routing/layout.rs` and register it in `render_routing/mod.rs`. Return rectangles for path, devices, health, level and smoothness, plus plot dimensions and the small-screen variant. Keep the existing path available under Original.
- In `render_routing/audio_output.rs`, consume the rectangles for both rendering and hitbox creation. Replace the three responsive width calculations with one shared helper. Keep the chart sample counts, units, thresholds and interpolation unchanged.
- Check `render_routing/curves.rs` for axis label widths and minimum dimensions. The generic curve renderer is also used by Sound Enhancer in `render_eq/mastering.rs`. Keep sizing decisions at the Audio Output call sites.
- Clear all routing hitboxes before every layout pass, including buttons skipped by compact branches. Use final absolute coordinates in `input_mouse/system_eq.rs`. Ignore clicks in the new margins. Ensure controls remain reachable in reduced layouts.
- Add a test-only way to render Original, Auto, Full and Custom before introducing saved settings. Compare Auto and Full on the Mac to isolate the effect of the width change from the height change.

**Exit check** — At 240 × 76 with the fallback cell aspect, Auto produces the worked example. Reference lines extend to the last plot column, both rows share a divider, footers remain visible and no other tab's fixture changes. Confirm the result visually before tuning ratios.

**Phase 1 review** — The responsive layout uses paired panels from 90 × 20 body cells and stacked panels from 49 × 30 when the body is narrower than 90 columns. From 28 × 8 it can show readings with an Actions button. Press `.` to open the list, use Up or Down to select an action and press Enter. Smaller bodies show a resize hint. The 2.2 target ratio is provisional.

The test fixture uses one set of histories for all four presets. Run the following commands from the checkout to verify the layout and print the frames and mean draw times.

```sh
cargo test --locked --lib routing
cargo test --locked --lib capture_routing_layouts -- --ignored --nocapture
```

### Phase 2 — Store settings per workstation and tab

- Add `src/ui/layout_settings.rs` for typed targets, presets, alignment, validation, default resolution and persistence. Register it in `src/ui/mod.rs`. Keep saved settings separate from the dialog draft. Initialize both normal and test App instances in `src/ui/app/mod.rs`.
- Use stable identifiers. Map EQ tab index 2 to `system_eq.audio_output` at the UI boundary. Never persist a translated label or a numeric position. Store only explicit overrides.
- Use a dedicated local `~/.config/orchestria/layout.json` on macOS and Linux. Follow the path fallback and same-directory temporary-file pattern in `src/dsp/hearing_safety.rs`. Keep test paths isolated. Load once, write on Apply, and replace the original file only after the new file is ready.
- Resolve in order of preview draft for this target, saved override, platform default for this target, then Original. Reset removes only the selected override on Apply. Do not include layout values in audio presets or trigger an audio reset.
- Missing file means defaults. Reject invalid ranges, preserve unrelated valid entries and warn on malformed data. Never silently overwrite a corrupt file or a newer schema. On write failure keep the old preferences active, retain the draft and show a retryable error.

Example of a local override after Apply

```json
{
  "version": 1,
  "overrides": {
    "system_eq.audio_output": {
      "preset": "custom",
      "width_percent": 100,
      "height_percent": 65,
      "alignment": "center"
    }
  }
}
```

**Exit check** — Round-trip two independent targets. Reset one and verify the other survives restart. Test absent, malformed, future-version and unwritable files. Confirm repeated renders and resizes perform no preference writes.

**Phase 2 review** — The app loads overrides on startup and checks the latest file on Apply so it can merge changes to other tabs. If an entry is invalid, valid entries still load. Repair the file and retry Apply to save the draft. Reset stages removal of the selected override.

### Phase 3 — Build the editor and preview

- Add `src/ui/layout_modal.rs` and integrate it with `app/modals.rs`, `app/mod.rs`, keyboard and mouse modal handlers, `app/commands.rs`, `context_menu.rs` and `keybinds_modal.rs`. Use the existing command bar and context menu. Avoid creating a second general settings system.
- Start with Audio Output available internally. Expose the public selectors after Phase 4. A workstation change must refresh its tab list. If the draft is dirty, offer Apply, Discard or Stay before switching targets.
- Tab and Shift+Tab move focus. Arrows change values. Enter activates the focused control. Escape closes an open dropdown first, then backs out of preview, then cancels the draft. Support mouse selection and wheel changes only over focused controls. Use a scrollable single-column form on small screens.
- Render the current draft's effective dimensions in the dialog. Preview temporarily hides the dialog and draws the selected target using its actual available area. Recompute immediately on arrow changes and terminal resize. Keep the preview toolbar in the status row.
- Keep preview selection separate from live navigation. Pass an explicit render target to the relevant body renderer. Avoid invoking workstation switch actions, starting playback, changing output, or firing commands when previewing another tab. Preserve focus, scroll position and active selections. Rebuild live hitboxes on return before accepting clicks.
- Capture input while the modal or preview is open. Keep existing higher-priority dialogs and hearing warnings visible and actionable. Restore the prior view on Cancel, Apply or interrupted preview. Persist only after a successful Apply.

**Exit check** — The user can open the editor, adjust Audio Output to 100% × 65%, preview, cancel, reopen, apply and restart. A click over the underlying Pause or device button during preview does nothing. Esc restores the prior workstation, tab and focus.

**Phase 3 review** — Open EQ & Sound → Audio Output and enter `:layout` or right-click inside a panel and choose **Layout & Scaling…**. Use Tab and Shift+Tab to move focus. Choose **Auto** for automatic sizing, or adjust Width and Height in 5% steps. In Preview, Left and Right adjust width and Up and Down adjust height. Press Esc to return to the draft. **Apply** saves it and **Cancel** discards it.

Run the new preference and editor tests with `cargo test --locked --lib layout_`.

### Phase 4 — Connect every workstation

| Workstation | Selector targets | Where to apply the selected rectangle |
| --- | --- | --- |
| EQ & Sound | 10-Band EQ, Sound Enhancer, Audio Output, Presets & Gear, Visuals | `src/ui/app/mod.rs` after the three-row tab strip |
| Downloads | Queue, Library, EQ Lab, Editor, Player | `src/ui/downloader/render_main.rs` after the action bar |
| Stream | Main view | `src/ui/streaming_hub/render.rs` after the search bar, before the queue/player split |

- Stream currently has a single split view. Show “Main view” as a fixed selection rather than inventing separate tabs for Queue and Now Playing. Map Downloads' internal `DownloaderTab::Visuals` to the Player label.
- Add a shared body-rectangle helper and per-tab minimums. Route only one sizing calculation to Audio Output so Custom dimensions are never applied twice. Keep overlays anchored to their original full area.
- Audit each renderer for hard-coded origins, mouse math, scroll limits and drag calculations. Update hitboxes using the final rectangle. Test EQ sliders, editor timeline, queue selection, player controls and visualizer resizing at nonzero origins.
- Ensure previewing an inactive tab uses its actual navigation height. Keep controls disabled for any target until its renderer and input handling pass the same tests.

**Exit check** — All 11 targets are selectable. Changing one leaves the other ten intact. Verify two similarly named views in different workstations retain different values. Returning to Original reproduces the baseline.

**Phase 4 review** — The editor now starts on the live target. Workstation changes load the first tab in the selected workstation. The tab selector is fixed to Main view for Stream. The renderer uses the chosen target’s navigation height even during an inactive preview. The regression tests cover all 11 targets and include mouse checks at nonzero origins.

### Phase 5 — Qualify and release

1. Run the automated matrix below, then compare the same content at each machine's usual grid and at matching grid sizes. Review Auto, Full, Original and Custom side by side.
2. Check frame time and allocation growth for full-width Braille rendering at large sizes. If needed, group adjacent same-style cells into spans while preserving exact glyphs and colors. Recheck Sound Enhancer if shared curve code changes.
3. Enable Auto by default only for macOS Audio Output after visual review. Leave the existing Arch layout as Original by default. If the automatic result is still unsatisfactory, keep Original as default and ship Auto as an option pending further tuning.
4. Document `:layout`, per-tab scope, keyboard and mouse operation, local storage, reset behavior and the Original fallback in `docs/08-tui-design.md` and the user guide. Record the change in `CHANGELOG.md`.

**Exit check** — Both machines pass manual review, resizing leaves no stale buttons or clipped warnings, the user can revert without editing files and no DSP or audio configuration changes are needed.

**Phase 5 verification on macOS arm64**

- The release build, Clippy with CI flags, architecture checks and 29 focused tests passed. Changed Rust files pass rustfmt. Repository-wide formatting still reports differences in untouched files.
- After the audit, the macOS run outside the sandbox passed 624 tests across nine suites with zero failures and three intentionally ignored tests. All eight release-mode real-time callback tests also passed.
- Before the follow-up audit, the full macOS suite outside the sandbox passed 620 tests across nine suites, with zero failures and three intentionally ignored tests. The driver discovery and servo fixtures were corrected before that run. It also verified the local socket and CoreAudio tests previously blocked by the sandbox.
- In a macOS pseudo-terminal with isolated preferences, the release binary opened `:layout`, previewed Auto, saved only `system_eq.audio_output`, resized through all eight grids without rewriting the file, and reset the override. At 240 × 76 the top of the panel moved from row 6 to row 18 (zero-based). The real Kitty font and Arch / Hyprland session still need visual review.

The optimized TestBackend capture averaged 100 draws per preset. A temporary build reused the real-time callback test's thread-local allocator counters for a separate 100 draws. Allocations and frees matched per frame on average in all eight runs. Timings exclude terminal display latency.

| Preset | 240 × 76 mean | Allocations / reallocations per frame | 320 × 100 mean | Allocations / reallocations per frame |
| --- | ---: | ---: | ---: | ---: |
| Original | 0.812 ms | 715 / 801 | 1.254 ms | 981 / 1,142 |
| Auto | 0.736 ms | 434 / 501 | 1.209 ms | 533 / 713 |
| Full | 0.996 ms | 709 / 901 | 1.751 ms | 975 / 1,436 |
| Custom 100% × 65% | 0.756 ms | 445 / 517 | 1.301 ms | 610 / 839 |

## 5. Verification matrix

| Test | Required result |
| --- | --- |
| 80 × 20 and 100 × 24 | No panic, overlap or underflow. Reduced layout or resize hint appears. Escape works. |
| 140 × 36 and 180 × 50 | Existing routing tests remain green. Buttons, readings and footers fit. |
| 151 × 43 and 153 × 43 | Check the transition around 64 available plot columns. Both plots expand with available space. |
| 240 × 76 and 320 × 100 | No blank right-hand strip in responsive modes. Both dividers line up and centering differs by at most one cell. |
| Cell height/width 1.6, 2.0, 2.4 and missing pixels | Auto responds to valid measurements. Fallback is deterministic. Custom percentages remain stable. |
| Wide → narrow → wide with the editor open | Requested settings survive. Old click areas disappear. No resize writes to disk. |
| Hearing estimate and digital view | Correct axis labels, endpoints, threshold colors, hearing adjustment and warning visibility. |
| Mode, device and delay actions | Click the first and last visible cell of each button, then one outside. Only the intended action fires. |
| Cross-target preview during playback | Active playback and navigation survive preview, Cancel and Apply. No hidden control receives input. |
| Restart, reset and write failure | Persist only confirmed values. Reset one target independently. Keep the last valid file on failure. |
| Default Arch / Hyprland | Original matches the baseline. Explicit overrides still work. |
| Default macOS | Only Audio Output adopts Auto after approval. Other tabs retain their previous geometry. |

Use deterministic TestBackend assertions for geometry and input, plus real terminals for font proportions and visual judgment. Compare fixed guides or synthetic nonzero data at the final plot column. A naturally silent sample is not evidence of clipping.

Suggested checks from the repository root after implementation

```sh
cargo fmt --all -- --check
cargo test --locked --lib routing
cargo test --locked --lib layout_
cargo test --locked --lib capture_routing_layouts -- --ignored --nocapture
cargo test --locked
```

Prefix new regression tests with `layout_` so the focused command selects them. Run the full suite on both supported environments with the project's native dependencies available.

## 6. Rollback and scope

The quickest per-tab rollback is **Layout & Scaling → Original → Apply**. Reset restores the platform default, which may be Auto on the Mac. For a release rollback, switch the default resolver back to Original without deleting saved preferences. Keep the new file independent of audio configuration so older binaries can ignore it.

Defer cloud sync, per-monitor profiles, terminal font changes, global UI zoom and custom aspect-ratio entry. Revisit them only if the measured results show a need beyond per-tab sizing.
