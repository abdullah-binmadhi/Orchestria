# Orchestria Soulseek sharing and download queue

Implementation plan for the Downloads workspace and Soulseek Manager

## What the user should be able to do

1. Enter `jane remover` in Artist and `push` in Track. See **jane remover - push** immediately and throughout the search, even if metadata lookup fails.
2. Start three searches, select any row with the mouse or keyboard, and see what that job needs next. A result arriving for another job leaves the current selection in place.
3. Leave the Soulseek release picker, work on another job, then return to the same results and selected release without running another swarm.
4. See which files peers can browse, whether they can connect, how many are downloading, and who is waiting. Adjust upload capacity without interrupting a transfer.

The queue fixes come first. The sharing work follows in stages so the connection check, upload controls and optional background sharing can ship independently. The sketches use sample values. The proposed queue retains results for the running Orchestria session. Closing a picker, switching tabs and changing workspaces all fall within that session.

## 1. Select a download and see its next action

### Wide terminal

```text
╭─ Downloads Queue (3) ───────────────────────────────────────────────────────╮
│   Job  Artist - Track           Format   Status                 Action      │
│   #1   Radiohead - Creep        FLAC     62% · 1.4 MB/s · 0:12  [Details]   │
│ > #2   jane remover - push      FLAC     8 results ready        [Choose]    │
│   #3   Pink Floyd - Time        FLAC     Searching · 4 found    [Details]   │
│                                                                             │
│ ↑↓ or j/k Select    Enter Open    S New search    D Remove                  │
╰─────────────────────────────────────────────────────────────────────────────╯
╭─ #2  jane remover - push ───────────────────────────────────────────────────╮
│ 8 lossless results saved · Last search 14:32                                │
│ [Choose release]    [Search more]                                           │
╰─────────────────────────────────────────────────────────────────────────────╯
```

### Narrow terminal

```text
╭─ Downloads Queue (3) ──────────────────╮
│   #1 Radiohead - Creep                 │
│      62% · 1.4 MB/s         [Details]  │
│ > #2 jane remover - push               │
│      8 results               [Choose]  │
│   #3 Pink Floyd - Time                 │
│      Searching              [Details]  │
│ ↑↓ Select    Enter Open    S Search    │
╰────────────────────────────────────────╯
```

The selected row uses the existing accent color, a visible `>` and a full-row highlight. The action button stays visible at the right edge. A single click anywhere else on the row selects it. Clicking the action, double-clicking the row or pressing Enter opens the same job. The details pane follows the selection immediately. Use the existing theme for borders, text and focus, including when the terminal background is transparent.

### Current behavior and changes

The queue already handles arrow keys, `j/k`, clicks, double-clicks and Enter. The screenshot shows a waiting job with a repeated quality prompt, a 25% bar and an empty ETA. The worker uses 25% as a search milestone. Display a decision prompt while waiting and reserve transfer progress for active work.

| Phase | Row status | Enter, double-click or action button |
| --- | --- | --- |
| Queued, searching, downloading or auditing | Current stage and available progress | Open job details with the current query, transfer or verification status |
| Awaiting selection with results | Count of available releases | Open saved results with **Choose** |
| Below the search target | Count found and target | Open **Review** with Use current and Search more |
| No results or query override | Refine search | Open the saved query editor |
| Completed | Saved | Open the existing player or album destination |
| Failed | Short reason | Show the full error and an explicit retry action |

Keep `S` for a new search in Downloads. An empty queue can still open Search & Download on Enter. A failed job or a job without saved results should explain its state before offering a new search.

### Implementation

- In [submit.rs](../src/ui/downloader/submit.rs), submission currently updates the Ratatui list selection without updating the index used by the row marker, details pane and Enter. In [state/jobs.rs](../src/ui/downloader/state/jobs.rs), centralize selection and scrolling. Use one selected job ID as the source of truth, resolve its current index for rendering and synchronize the list cursor. An empty queue has no selection.
- Select the newly submitted job on explicit submission. Preserve the selected ID when progress arrives, another job finishes, or a row above it disappears. When the selected job is removed, select the next row or the preceding row at the end.
- In [render_main.rs](../src/ui/downloader/render_main.rs), use the same selection for the marker, highlight, details and scroll offset. Size columns by terminal cell width. Keep the title stable, truncate long names with an ellipsis and show the full name in details. Adapt the existing scrolling-title test to the new layout. Use a second line on compact screens and keep the action visible.
- Rebuild visible row and button hitboxes on each render, accounting for scroll offset, wrapped messages, clipping and resize. Clear them when the queue is empty or hidden. Associate each hitbox with a job ID. A double-click must resolve to the same job both times.
- Route [keyboard input](../src/ui/downloader/input.rs), [mouse input](../src/ui/app/input_mouse/downloader.rs) and [context actions](../src/ui/app/commands.rs) through one open-by-ID operation. Resolve the ID again at activation. If the job disappeared, show a short message and leave the current job alone. Update [keybind help](../src/ui/keybinds_modal.rs) and [context menu](../src/ui/context_menu.rs).
- Verify the actual app event path with [keyboard routing](../src/ui/app/input_keys.rs) and [mouse routing](../src/ui/app/input_mouse.rs). A visible overlay owns its input. After closing the last overlay, Queue receives navigation immediately. Check both terminal mouse capture and keyboard navigation when reproducing the report.

## 2. Return to Soulseek results without a new swarm

### Release picker

```text
╭─ #2  jane remover - push · Soulseek ────────────────────────────────────────╮
│ [Track]  Album    Filter [flac       ]     8 results     [Search more]      │
│                                                                             │
│   Peer       File               Format         Size      Queue              │
│   peer_a     push.flac          16-bit FLAC    31 MB     2 ahead            │
│ > peer_b     04 - push.flac     24-bit FLAC    54 MB     Free               │
│   peer_c     push.flac          16-bit FLAC    29 MB     1 ahead            │
│                                                                             │
│ [Esc Back to queue]       [Check quality]       [Enter Download]            │
╰─────────────────────────────────────────────────────────────────────────────╯
```

### When the search finds only a few releases

```text
╭─ #2  jane remover - push ───────────────────────────────╮
│ 3 lossless results · Search target 20                   │
│ [U Use current]  [P Search more]  [Esc Back to queue]   │
╰─────────────────────────────────────────────────────────╯
```

**Example flow.** Select #2, open the picker, filter for FLAC and highlight `peer_b`. Press Esc or click Back. Open #3, then return to #2 and press Enter. The filter, highlighted file, scope and results return. Only **Search more**, a submitted query edit or an explicit retry starts another search.

### Why the existing path can fail

[JobPhase::AwaitingSelection](../src/ui/downloader/types.rs) already carries candidates and all peer files. [open_picker_for_job](../src/ui/downloader/state/picker.rs) can reopen that phase, but it resets the cursor and reconstructs the target from the display label. [poll_updates](../src/ui/downloader/worker/events.rs) can replace the shared picker or open another prompt when a different job finishes. The context action falls back to a new search when it cannot open the picker. Esc currently clears a filter first, and the seed and query prompts can mark a job failed when dismissed.

These are specific failure paths to test. The screenshot alone cannot identify which input path failed during the reported session.

### Make each job own its results

| Owner | Data |
| --- | --- |
| Download job | Stable ID, original request, current query, search attempt, phase and progress |
| Waiting job | Lossless candidates, all peer files for album browsing, result timestamp, search target and duration |
| Saved picker view | Track or album, filter, sort, highlighted peer and full remote path, album directory, scroll position and swarm depth |
| Active overlay | Job ID, focus, temporary editor state, confirmation warnings and the active deep-search handle |

1. Extend [DownloadJob and JobPhase](../src/ui/downloader/types.rs) and [DownloaderState](../src/ui/downloader/state.rs). Keep one authoritative result set per job. Reuse the waiting-phase payload and store small view preferences alongside it. Let the picker and seed prompt read that payload by ID. Avoid copying the entire candidate list on each update.
2. Store a result on its job before deciding whether to show a prompt. Permit automatic opening only for the foreground request while the user is still waiting on it in Queue and no other overlay is active. Revoke that permission on navigation, new input or dismissal. Other arrivals update their rows and leave the active picker, filter and deep search alone.
3. Use one opening path for automatic display, keyboard, button, double-click and right-click. Load the saved job's scope, target and view. Match track selection by peer and full remote path, album selection by peer and directory. Restore the visible position after filtering or sorting. If a result disappears, highlight the nearest available row and clear any previous confirmation.
4. Make Esc and a clickable **Back to queue** use one close path. Esc first closes a nested editor or dropdown, then returns from the picker. Keep the applied filter. Give clearing the filter its own control. Save the view, stop any active deep search, retain already merged results and focus that job in Queue. Show `Results saved · Enter to choose`. Clear temporary authenticity confirmations on close and job changes.
5. In [input.rs](../src/ui/downloader/input.rs) and [modal mouse handling](../src/ui/app/input_mouse/modals.rs), distinguish Back from explicit Abort or Remove. Preserve a below-target decision and a query-override draft on Back. Use current opens the existing results. A zero-result job opens the query editor. Pressing Enter on an empty filtered view should offer Clear filter.
6. In [transfer/search.rs](../src/ui/downloader/worker/transfer/search.rs), bind every search, retry and incremental update to a job ID and attempt number. Use the existing deep-search generation and cancellation mechanism. Ignore late events for deleted or superseded attempts. Store search targets per job so extending #2 by ten seeds leaves #3's target alone. Retain the previous results until a replacement search succeeds.
7. In [transfer.rs](../src/ui/downloader/worker/transfer.rs), validate the selected job and candidate before starting a transfer. Transition out of the waiting phase synchronously on confirmation to prevent duplicate submissions. Preserve the existing suspicious-file warning, album validation and failover. If a peer goes offline, offer the saved alternatives and explicit refresh. Keep completed and active transfers accessible through their row actions.

### State transitions

```text
Submit → Searching → Results saved ────────→ Choose release → Transfer → Complete
             │            ↑                         │            │
             │            └──── Back to queue ──────┘            └→ Error details
             │
             ├→ Few results → Review → Use current → Choose release
             └→ No results  → Edit query → Submit revision → Searching

Reopen saved results → Read local job state → Restore view
Search more          → Start a new attempt  → Merge results for that job
```

## 3. Preserve artist and title from the form

### Where the name gets lost

In [submit_unified_search_modal](../src/ui/downloader/submit.rs), the form joins Artist and Track with a space. The background worker passes `jane remover push` to [clean_title](../src/harvest/title_cleaner.rs). That parser recognizes spaced separators such as ` - ` and treats undelimited text as a title. If [MusicBrainz lookup](../src/harvest/musicbrainz.rs) fails, the worker substitutes `Unknown` and sends `RESOLVED_TITLE:Unknown - jane remover push`. The event handler then overwrites the queue label. The shared picker receives the original fields separately, so it can disagree with the queue.

```text
╭─ Search & Download ─────────────────────────────────────╮
│ Artist   [jane remover                                ] │
│ Track    [push                                        ] │
│ Album    [                                            ] │
│                                                         │
│ Queue    jane remover - push                            │
│ Search   jane remover push                              │
│                              [Enter Search Soulseek]    │
╰─────────────────────────────────────────────────────────╯
```

### Request and display rules

| Input | Queue label | Search behavior |
| --- | --- | --- |
| Artist `jane remover`, Track `push` | `jane remover - push` | Search `jane remover push`, then use `push` for a broader query |
| Artist and Album, empty Track | `[ALBUM] artist - album` | Search the album and start in album scope |
| Artist, Track and Album | `artist - track` | Use album as additional search context |
| Track only | `push` | Use the title and offer refinement |
| Free text `jane remover push` | `jane remover push` | Search the phrase and offer separate fields for ambiguous input |
| Free text `jane remover - push` | `jane remover - push` | Use the existing delimiter parser |
| URL or playlist | Resolved name when available | Preserve the original URL and existing URL or playlist dispatch |

1. Capture trimmed form fields before clearing the form. Pass a structured request into submission and the worker. Keep the raw source, optional artist, track and album, and intended scope. Preserve the current link-versus-form precedence. Keep full text in state and shorten it only during rendering.
2. Use one display formatter and a separate search-query builder. For structured input, send artist and track separately to metadata lookup. Use the existing `build_nicotine_query` for the peer query. Keep the raw URL for web fallback. For free text, use the existing parser and avoid guessing how many words belong to each field.
3. Give explicit fields priority. Let successful metadata enrich missing information. Keep typed spelling and case on the queue. On lookup failure, use the available fields without an invented artist. Store the selected peer filename and resolved file tags separately from the requested label.
4. Replace the string-encoded title update with a typed job metadata event in [worker/events.rs](../src/ui/downloader/worker/events.rs). Apply it only to the matching attempt. Keep metadata, search messages and audio quality verdicts independent.
5. Read the target from the job when reopening, expanding seeds, searching deeper or editing a query. Use explicit scope instead of parsing `[ALBUM]` from a label. Review [single-track confirmation](../src/ui/downloader/worker/transfer/single.rs) and [album confirmation](../src/ui/downloader/worker/transfer/album.rs), which currently replace the display name with a peer filename or directory. Keep the requested identity visible and show the chosen file in details.

## 4. Make Polite sharing easier for peers

### Soulseek Manager and Sharing screen

```text
╭─ Soulseek Manager ──────────────────────────────────────────────────────────╮
│ Account    Online · Verified               [S Polite / Off]  [H Sharing]    │
│ Sharing    ~/Music · 33 files · 2 slots    1 uploading · 1 waiting          │
│ Incoming   TCP 2234 · Check available      [Test connection]                │
╰─────────────────────────────────────────────────────────────────────────────╯

╭─ Sharing · Polite ──────────────────────────────────────────────────────────╮
│ Folder     ~/Music                      [Browse shared files]  [R Refresh]  │
│ Indexed    33 files · Last scan 14:32                                       │
│ Incoming   TCP 2234 · Reachable at 14:34                    [T Test again]  │
│ Uploads    2 of 2 slots in use          [−] 2 [+]       Total 1.2 MB/s      │
│ Limit      Unlimited                                           [L Limit]    │
│                                                                             │
│ Peer       File                         Progress       Speed       Status   │
│ peer_a     01 - Track.flac              18 / 32 MB     800 KB/s    Sending  │
│ peer_b     07 - Track.flac               4 / 41 MB     400 KB/s    Sending  │
│ peer_c     02 - Track.flac                  0 / 28 MB        —       Next   │
│                                                                             │
│ [Esc Back]         [S Turn sharing off]           [B Files]  [R Refresh]    │
╰─────────────────────────────────────────────────────────────────────────────╯
```

Use `H` for Sharing inside the account manager and a clickable Sharing button. Keep `S` scoped to Polite / Off there. Open the details as a subview of the existing manager. On narrow screens, stack folder, connection and upload controls above a scrollable list. Only show controls backed by the active implementation.

### 4.1 Report the actual share

- Use [SharePolicy](../src/harvest/soulseek/backend.rs), the [orchestrator](../src/harvest/soulseek/orchestrator.rs) and the existing [account modal](../src/ui/nicotine_modal.rs). Show desired mode, applying state and confirmed backend state. Today the toggle reports success before the asynchronous apply finishes. Serialize changes and report errors. A rapid On → Off sequence must finish with Off applied.
- Expose a sharing snapshot through the backend interface. Include active backend, session, effective folders, indexed counts, last successful scan, actual listening port, upload capacity and transfers. Use native `shared_counts()`, `shared_listing()`, `listen_port()` and `uploads()` through the existing [actor](../src/harvest/soulseek/native.rs). Poll while visible, cache the preview and avoid scanning the disk on each frame.
- Show peer-facing paths from the actual index. The native scanner includes regular files in subfolders, including playlists. The preview should make that visible. Show separate states for missing folder, empty share, scan running and scan failed. Keep the last successful count with its timestamp during a refresh.
- Route manual Refresh through `trigger_shares_scan`. Reuse the refreshes already triggered by successful single and album downloads. Coalesce overlapping requests. Exclude incomplete files, including Orchestria's `.part.<pid>.<token>` staging names, from the published share. Verify the backend's filtering with fixtures before relying on it.
- For [slskd](../src/harvest/soulseek/slskd_backend.rs), verify what the bundled version can report through its local API. The existing config writer changes the shares block and requests a scan when enabling. Confirm that the running daemon has applied the change, including Off. If a restart is required, explain the interruption and let the user schedule it. Show unavailable fields explicitly.

### 4.2 Check whether peers can connect

The native client prefers TCP `2234` and can fall back to a system-assigned port. The [generated slskd configuration](../src/harvest/slskd/config.rs) uses peer port `50300`. Read the active listener and distinguish it from the local HTTP management port. A verified account confirms login. Incoming reachability needs a separate check.

```text
╭─ Incoming connection ───────────────────────────────────╮
│ Listening on TCP 49172 · 2234 was busy                  │
│ External check timed out                                │
│ Check your firewall and router forwarding for TCP 49172.│
│ [Test again]     [Choose listening port]     [Back]     │
╰─────────────────────────────────────────────────────────╯
```

1. Show the bound port and a local listener check immediately. Offer a preferred port setting and explain when applying it requires reconnecting. Invalidate old results on a port, network, account or backend change.
2. Add an on-demand external TCP test using a supported Soulseek check or an independently hosted probe. Verify the service and its response format before integration. If a separate service is needed, identify it and the public endpoint it receives before running the test. Send only the minimum connection information.
3. Use distinct states for Untested, Checking, Reachable, Timed out and Test unavailable. A timeout gives the user a reason to inspect forwarding or firewall settings. A failed probe service leaves reachability unknown. Record the tested port and time. Keep the UI responsive and discard late results for an old session.
4. Verify with a second client on a different network using a small test file. Check browsing, search visibility, download completion and byte equality. Include a case where the preferred port is occupied.

### 4.3 Let more peers download

- Propose **two simultaneous uploads** for Polite mode, adjustable from one to four. Preserve explicit preferences and existing Off settings. Keep the selected slot count across Off → Polite and restarts. Extend the [INI persistence](../src/harvest/nicotine.rs) with validated optional settings alongside the existing mode. Older configurations should load without a migration prompt.
- Apply native slot changes with `set_upload_slots`. Lowering the count lets current uploads finish and limits new starts. Test raising the count with peers already waiting. Confirm the queue starts the next eligible upload promptly. Verify supported slskd settings before presenting equivalent controls.
- Display live speed, bytes sent, total size, waiting order and recent failures. Count active transfers separately from finished history. Show queue position only when the backend supplies reliable ordering. Use the existing upload event stream for short transfers that polling could miss.
- Remove the hard-coded `250 KB/s` claim from the native label. The current policy stores that value, but the native actor only applies the directory and slot count. Show an explicit limit only after the backend confirms enforcement. Display the measured combined rate separately.
- For an optional cap, use one shared byte budget across all active transfers. Check for a supported transport-level limiter first. If the native library lacks one, implement it at the upload writer through a maintained dependency change. Keep the limit editor unavailable until supported. Test one and two simultaneous uploads against the same total budget, including changing the cap mid-transfer.
- Turning sharing Off should stop new offers, clear queued requests and withdraw the published listing. Specify how active transfers finish in the UI and confirm the backend behavior. Test that download-only operation still works and that reconnecting or switching backends honors Off.

### 4.4 Optional sharing after exit

On Unix, a local helper owns the native Soulseek connection from sign-in. The exit dialog offers background sharing when Polite mode is online. The helper keeps the same listening port, file index, upload queue and rate limit. It closes unfinished downloads and searches when the TUI exits.

```text
╭─ Exit Orchestria ───────────────────────────────────────╮
│ 2 uploads active · 1 peer waiting                       │
│ [B Keep sharing in background]   [Y Stop sharing & quit]│
│ [Esc Return to Orchestria]                              │
╰─────────────────────────────────────────────────────────╯
```

Press **Q** to open the exit dialog. Choose **B** to keep sharing this time, **Y** to stop sharing and quit, or **Esc** to stay. Closing the UI with Ctrl+C or `:q` stops sharing. Relaunch Orchestria to reconnect to the existing session or run `orchestria sharing stop` while the UI is closed. Logging out, removing the account or switching sharing Off ends background sharing. A second window cannot take control from the first.

In **Soulseek Manager → H Sharing**, press **L** to set the native upload limit in KiB/s. Enter **0** for unlimited. The setting applies immediately to all active uploads and persists as `upload_kib_per_sec` in `soulseek.ini`. A single budget covers direct and brokered peer connections. The limiter grants up to one tenth of the per-second allowance every 100 ms. The displayed transfer rate is measured separately.

## 5. Implementation order and verification

| Milestone | Deliverable | Ready when |
| --- | --- | --- |
| 1. Request identity | Structured submission and stable queue labels | The example stays `jane remover - push` with successful, failed and delayed metadata |
| 2. Queue interaction | Shared selection, visible actions and responsive layouts | Three rows can be selected and opened by keyboard and mouse after scrolling and resizing |
| 3. Saved releases | Job-owned results, view restoration and isolated events | Back and reopen work repeatedly with zero additional searches |
| 4. Sharing status | Accurate mode, file preview, scan controls and upload activity | A second client sees the same published files and the UI reflects real transfers |
| 5. Peer access | Port check and configurable slots | An external client can connect and two peers can download concurrently when configured |
| 6. Optional controls | Enforced aggregate speed cap and background sharing | Measured throughput respects the cap and a transfer survives closing the interface |

### Regression tests

Use the existing [downloader tests](../src/ui/downloader/tests.rs), [app tests](../src/ui/app/tests.rs) and [Soulseek backend tests](../src/harvest/soulseek/mod.rs). Use deterministic worker events and a fake backend for the queue tests. Record calls to search, queue and cancel so tests can distinguish a local reopen from a new network operation.

| Scenario | Expected result |
| --- | --- |
| Submit three jobs, finish them in reverse order | The active job retains focus. Each row shows its own name and status. |
| Click the second row, press Down, then Up and Enter | Marker, list cursor, details and picker all identify #2. |
| Scroll past a wrapped error, resize, then click a visible action | The correct job opens. Empty space and old hitboxes do nothing. |
| Close filtered #2, open album #3, return to #2 | Track scope, filter, selected peer and scroll position return. Search call count stays constant. |
| Receive #1 results while #2 runs Deep Search | #1 updates in Queue. #2 keeps its dialog, results and search. |
| Back out of a short-result prompt or query editor | Reopen the same decision or draft. Only explicit Abort ends the search. |
| Delete a row before the selected job, then receive a late event | Selection follows the surviving ID. The deleted job stays gone. |
| Confirm a release twice in quick succession | One transfer starts. A warning override applies only to the candidate that triggered it. |
| Search with separate fields, free text, a URL and an album | Each route preserves its own input and scope. An unavailable metadata service never produces the reported label. |
| Toggle sharing rapidly, reconnect or switch backend | The final effective policy matches the last choice. A failed apply is visible. |
| Add, remove and stage test files during a refresh | The preview and peer listing agree. Partial files stay private. |
| Run two uploads and queue a third, then reduce slots | Active transfers finish. The waiting peer starts when capacity allows. |
| Set an upload limit, start a second transfer and change the limit during both | The combined rate follows the new limit and both files arrive intact. |
| Close the UI during a transfer with B, reopen and stop from the command line | The session keeps its port, the transfer completes and the helper exits on request. |

Run `cargo fmt --check`, `cargo test --locked downloader`, `cargo test --locked soulseek` and the full `cargo test --locked` suite during implementation. Update the current structured-submission test, which expects a space-joined label, and retain coverage for the existing automatic picker, seed prompt and stale deep-search events.

### Manual acceptance walkthrough

1. In Search & Download, enter Artist `jane remover` and Track `push`. Confirm the queue label immediately. Add two more jobs and wait for results in a different order.
2. Select the middle row by mouse and keyboard. Open its saved releases, apply a filter, choose a peer and return to Queue. Switch workspace, return and open the same row again. Confirm the selection and results are intact, with no new swarm.
3. Open Soulseek Manager, inspect the published files and run the incoming connection test. Use two independent peers and test files to verify simultaneous transfers. Watch a third request move from waiting to active.
4. Turn sharing Off and confirm the share is withdrawn. Turn it back on and verify the configured slot count, folder and refreshed listing. Repeat after reconnecting.
