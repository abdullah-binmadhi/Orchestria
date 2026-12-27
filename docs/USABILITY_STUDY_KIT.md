# Orchestria Usability Study Kit (`v1.5.0`)

**Status:** **Pending human recruitment & observed sessions (`0 / 15` completed)**  
**Target Message Under Test:** *“Tune your headphones across apps. Play and organize your music from the terminal.”*  
**Scope Note:** This protocol checks **first-time usability and safety** (not broader market demand). Do not publish pass claims until actual human sessions are observed and logged below.

---

## 1. Recruitment Quota & Eligibility

Recruit **15 first-time Orchestria users** (**5 per OS**) with zero prior coaching on Orchestria:

| OS | Quota | Target Device Mix | Recruited | Completed |
|---|---:|---|---:|---:|
| macOS (Apple Silicon & Intel) | 5 | Built-in, USB DAC, AirPods / Bluetooth | 0 | 0 |
| Windows 10/11 (x64) | 5 | Built-in, USB DAC, Bluetooth | 0 | 0 |
| Linux (PipeWire / PulseAudio) | 5 | Built-in, USB DAC, Bluetooth | 0 | 0 |
| **Total** | **15** | Balanced headphone/IEM & speaker users | **0** | **0** |

Inclusion rules:
- Has never installed or used Orchestria before.
- Uses headphones, earbuds/IEMs, or desktop speakers daily.
- Uses a clean user account or machine where Orchestria is not pre-installed.

---

## 2. Session Rules (Zero Coaching)

1. Read only the neutral task prompt for each step; **do not** point at keys, menus, or buttons.
2. Start **two separate timers**:
   - **Install Timer (`T_install`):** starts when the user copies/runs the install command; stops when `orchestria` launches to the first screen.
   - **Core Workflow Timer (`T_core`):** starts **after** installation completes; stops when Tasks 2–6 finish (target **<= 180 seconds**).
3. Record exact confusion points, misclicks, misunderstood terms, and recovery steps — never interrupt unless there is risk of damaging files or leaving audio muted after the session ends.
4. Immediately after the session, confirm audio works normally outside Orchestria.

---

## 3. Observed Task Checklist

| # | Task | Neutral Moderator Prompt | Pass Criterion (Unaided) | Timer |
|---|---|---|---|---|
| 1 | Clean installation | “Please install Orchestria using the README instructions and launch it.” | Installs and opens TUI without moderator help | `T_install` (recorded separately) |
| 2 | Output & mode choice | “Choose whether you want to tune only Orchestria or all apps on your computer, and tell me which speaker/headphone output is selected.” | Chooses `[1] App-Only` or `[2] System-Wide` and reads the displayed output name accurately | `T_core` |
| 3 | Track playback | “Play a song inside Orchestria.” | Plays a local track, downloaded track, or Stream queue item and hears audio | `T_core` |
| 4 | Level-matched EQ comparison | “Compare sound with EQ on and off, and tell me whether the difference sounded louder or just differently tuned.” | Uses `[C]` in Setup or `[B]` bypass in EQ and understands the comparison is level-matched | `T_core` |
| 5 | Source identification | “For a song from a Spotify or Apple Music playlist, tell me where the playlist came from and where the actual audio comes from, plus its measured format.” | Distinguishes playlist origin from `yt-dlp` / local cache source and locates `[A]` alternative matches | `T_core` |
| 6 | Route restoration | “Restore your computer’s original sound output so audio plays normally without Orchestria.” | Restores original output via `[O]`, `[X]`, quit `[Q]`, or `orchestria doctor --fix` — **15/15 required** | `T_core` |

---

## 4. Participant Observation Log (`0 / 15` Completed)

| ID | OS / Arch | Device Class | `T_install` (s) | `T_core` (s) | Mode Chosen | Tasks 2–5 Unaided? | Task 6 Restored? | Failures / Notes | 1-Week Repeat Use? |
|---|---|---|---:|---:|---|:---:|:---:|---|:---:|
| P01 | macOS | pending | — | — | pending | pending | pending | pending | pending |
| P02 | macOS | pending | — | — | pending | pending | pending | pending | pending |
| P03 | macOS | pending | — | — | pending | pending | pending | pending | pending |
| P04 | macOS | pending | — | — | pending | pending | pending | pending | pending |
| P05 | macOS | pending | — | — | pending | pending | pending | pending | pending |
| P06 | Windows | pending | — | — | pending | pending | pending | pending | pending |
| P07 | Windows | pending | — | — | pending | pending | pending | pending | pending |
| P08 | Windows | pending | — | — | pending | pending | pending | pending | pending |
| P09 | Windows | pending | — | — | pending | pending | pending | pending | pending |
| P10 | Windows | pending | — | — | pending | pending | pending | pending | pending |
| P11 | Linux | pending | — | — | pending | pending | pending | pending | pending |
| P12 | Linux | pending | — | — | pending | pending | pending | pending | pending |
| P13 | Linux | pending | — | — | pending | pending | pending | pending | pending |
| P14 | Linux | pending | — | — | pending | pending | pending | pending | pending |
| P15 | Linux | pending | — | — | pending | pending | pending | pending | pending |

---

## 5. 1-Week Repeat-Use Follow-Up

Send 7 days after each session:

1. Did you open Orchestria again during the past week? (`Yes` / `No`)
2. If yes, roughly how many days, and which workspace did you use most (`Downloads`, `EQ & Sound`, or `Stream`)?
3. If no, what stopped you from opening it again?
4. Did you run into any audio routing, helper install, or sound quality surprises?
5. In your own words, how would you explain what Orchestria does to a friend?

---

## 6. Exit Gate Tally & Re-Test Policy

- **Core playback & tuning unaided in <= 3 minutes after install:** `0 / 15` (target: **`>= 13 / 15`**)
- **Original sound route restored cleanly:** `0 / 15` (target: **`15 / 15`**)
- **Failure rule:** Investigate every failure, fix the root cause in onboarding or UI copy, and **repeat the affected tasks with fresh participants** who have never seen Orchestria before.
