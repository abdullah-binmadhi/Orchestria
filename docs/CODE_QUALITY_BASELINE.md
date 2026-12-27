# Orchestria Code Quality, Formatting & Clippy Baseline

**Pinned Toolchain:** `rust-toolchain.toml` (`stable` with `rustfmt` and `clippy` components)  
**Formatting Configuration:** `rustfmt.toml` (`edition = "2021"`, `max_width = 100`, `newline_style = "Unix"`)  
**Measured On:** `rustc 1.100.0` · `rustfmt 1.11.0-stable` · `clippy 0.1.100` (`linux/aarch64`)

## 1. Formatting Policy

- Mechanical `cargo fmt` rewrites are isolated from behavioral changes so diffs remain auditable.
- **v1.3.6 / Pre-Phase 4 Baseline:** 124 files had mechanical `rustfmt` differences under `rustfmt.toml`.
- All new modules introduced in v1.4.0 (`src/queue/`, `src/driver/interface.rs`, `src/harvest/updater/state_machine.rs`, `src/ui/app/actions.rs`, `src/ui/downloader/worker/`) are formatted cleanly with `cargo fmt`.
- To burn down legacy formatting in a dedicated formatting-only commit, run:
  ```bash
  cargo fmt --all
  cargo fmt --all -- --check
  ```

## 2. Clippy Warning Triage

### Hard-Denied in CI (0 allowed)
CI enforces:
```bash
cargo clippy --locked --all-targets -- \
  -A clippy::all \
  -D clippy::correctness \
  -D clippy::suspicious \
  -D unused_variables \
  -D unused_imports \
  -D dead_code
```
All correctness, suspicious, unused-import, unused-variable, dead-code, and `result_large_err` warnings have been resolved (**0 remaining**).

### Triaged Style/Complexity Baseline (Ceiling: 147 distinct locations)
Enforced via `scripts/check_clippy_baseline.sh` so **no new unreviewed warnings** can enter the repository:

| Lint | Count | Disposition | Rationale |
|---|---:|---|---|
| `clippy::needless_range_loop` | 38 | **Accepted / Gradual** | Frequently clearer in multi-buffer DSP and Braille grid indexing (`grid[y][x]`). |
| `clippy::manual_range_contains` | 13 | **Deferred style PR** | Mechanical readability refactor; zero behavioral impact. |
| `clippy::needless_return` | 11 | **Deferred style PR** | Mechanical style cleanup in legacy modules. |
| `clippy::excessive_precision` | 9 | **Accepted DSP** | Filter coefficients (`f32` truncated from double-precision design tables). |
| `clippy::too_many_arguments` | 7 | **Accepted / Gradual** | Legacy canvas/plot helpers; reduced as panels are extracted. |
| `clippy::let_unit_value` | 7 | **Deferred style PR** | Explicit `let _ = cfg.save();` calls on unit-returning methods. |
| `clippy::manual_checked_ops` | 6 | **Deferred style PR** | Explicit denominator guards in DSP/UI math. |
| `clippy::unnecessary_sort_by` | 5 | **Deferred style PR** | Mechanical `sort_by_key` cleanup. |
| `clippy::if_same_then_else` | 5 | **Deferred style PR** | Intentional clarity branches in scoring/display heuristics. |
| `clippy::manual_is_multiple_of` | 5 | **Deferred style PR** | Requires recent MSRV; mechanical cleanup. |
| `clippy::map_clone` | 5 | **Deferred style PR** | Mechanical `.copied()` / `.cloned()` cleanup. |
| `clippy::new_without_default` | 5 | **Deferred style PR** | Add `Default` where meaningful. |
| `clippy::chunks_exact_to_as_chunks` | 4 | **Deferred style PR** | Requires newer MSRV; mechanical cleanup. |
| `clippy::field_reassign_with_default` | 3 | **Deferred style PR** | Test setup structs. |
| Remaining 18 single/pair style lints | 24 | **Deferred style PR** | Style/idiom lints (`derivable_impls`, `type_complexity`, `collapsible_if`, `items_after_test_module`, etc.). |

## 3. Architecture Dependency Enforcement

CI runs `bash scripts/check_architecture.sh` on every push and PR, enforcing:
1. Non-UI domain modules (`src/dsp/`, `src/harvest/`, `src/queue/`, `src/driver/`, `src/autoeq/`) never import `crate::ui`, `ratatui`, or `crossterm`.
2. Pure real-time DSP modules (`biquad`, `limiter`, `resampler`, `telemetry`, `test_signals`, `servo`, `callback_metrics`, `analysis_worker`, `enhancer/*`) never import UI, network, disk, process, device (`cpal`), or acquisition modules.
3. `src/queue/` remains completely terminal-free, audio-device-free, and HTTP-free.
