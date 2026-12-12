# Architecture

Status: phases 1-8. Updated 2026-12-09.

```
desktop (exe, UI thread)
  |- character  (packs, player, behaviour, outfit compositing, pack import)
  |- agent      (model client, tool loop; owns the tokio runtime)
  |- mcp        (MCP transports, OAuth, policy, approvals, audit; runs on agent's runtime)
  |- jobs       (schedules, runs, script runner)
  |- notes      (the notes folder's Markdown pages: layout, index, write-ups)
  |- rewards    (XP, achievements, wardrobe)
  |- work       (slash commands, local model tools, agenda, reports: pure over store, time injected)
  |    '- store (SQLite)
  '- core       (config, events, paths, logging, redaction)
```

Worker threads talk to the UI thread by queues, waking it with
`PostMessageW(WM_APP + n)` to the sprite window; cancellation tokens flow from
the UI to every request.

## UI thread and timing

The sprite is a `WS_EX_LAYERED` popup updated with `UpdateLayeredWindow` from a
32-bit premultiplied DIB. Fully transparent pixels are not part of the window, so
clicks fall through them. Pixel art is scaled by a whole number chosen from the
monitor DPI (about 3x at 100 %), so it stays crisp.

There is no frame loop. After every change the app asks two pure components
when they next need attention: the animation player (`next_change_ms`, `None`
for a still frame) and the behaviour engine (`wake_at_ms`, the next idle
variation or the sleep deadline). One `SetTimer` is set for the earliest; when
hidden, no timer runs at all. Full-screen detection is driven by a
`EVENT_SYSTEM_FOREGROUND` WinEvent hook plus one re-check 1.5 s later, not by polling.

App state is a thread-local `RefCell`. Window procedures use `try_borrow_mut`;
a message that arrives re-entrantly while state is borrowed goes to
`DefWindowProcW`. Modal loops (the tray menu) run with nothing borrowed.

## Behaviour engine

Layers, highest first: drag > error > notify > celebrate/dance (one-shot) >
think > work > wake (one-shot) > idle family (idle, blink, shuffle, sleep).
Time and randomness are injected (ms since start, seeded SplitMix64), so every
rule is unit-tested deterministically. No model calls drive animation.

## Persistence (`crates/store`)

`%LOCALAPPDATA%\LittleGuy\littleguy.db`. Migrations are embedded SQL files,
tracked by `PRAGMA user_version`, one transaction each; a database newer than the
binary is refused untouched. Settings changed from the tray (character, quiet,
reduced motion) live in the `settings` table, which stays their source of truth.
`config.toml` is rewritten only when the user presses Save in the settings
window (atomically, after `AppConfig::validate`); character, quiet mode and
reduced motion in the file are left as they were and go to the `settings`
table through the same code paths as the tray.

Migration 0002 adds the phase 4 tables: conversations and messages, tasks and
task dependencies, journal entries, memories, time entries, the model
tool-call audit (`tool_calls`, with an undo payload per write), per-workspace
counters for the short numbers users type (`#3`, `J3`, `M3`, `I3`), inbox
triage columns, and FTS5 search (rusqlite's bundled SQLite has FTS5) kept in
sync by triggers. Every project table carries `workspace_id`; every `Store`
method for project records takes one and filters on it; triggers refuse
cross-workspace links and changes of `workspace_id`. Phase 4 methods take
`now_ms` from the caller. Multi-row writes use named savepoints, and
`Store::atomically` lets the domain layer group writes (a model's write and
its audit row commit together). The FTS indexes are keyed on rowid, so run
`Store::rebuild_search_index` after any `VACUUM`. `rusqlite::Connection` is
`Send` but not `Sync`: a worker thread that runs tools needs its own `Store`
(WAL allows it) or a mutex.

## Local productivity (`crates/work`)

Commands, tools, agenda, reports and the prompt context block are synchronous
functions over `&Store` with `now` and a `jiff` time zone passed in (jiff reads
Windows' zone and ships the IANA database). `run_command` returns `None` for
text that is not a slash command, so the app sends it to the model. Replies
are short Markdown with user text escaped, plus actions for the app
(switch workspace, task completed, file written). See
[productivity.md](productivity.md).

## Chat bubble and settings window (`crates/desktop/src/ui`)

Both are drawn with Direct2D (software) and DirectWrite on the UI thread; the
factories are created on first use (`ui::gfx::shared`), so a session that never
opens either pays nothing. Each window paints through a DC render target bound
to the paint DC (`BindDC` on `rcPaint`), which keeps no window-sized buffer
between paints: measured, two retained HWND targets left about 8 MB of private
memory behind after the settings window closed, and the chat's left about 3 MB.

- **Chat bubble** (`ui::chat`, painting in `ui::bubble`, Markdown in `ui::md`):
  a borderless DWM-rounded popup plus a small layered, click-through tail window
  (`ui::tail`, premultiplied BGRA, mirrored for the top edge or a left lean).
  `geometry::anchor_bubble` (pure, unit-tested) places it above the sprite with
  the tail on the bottom edge when there is room, otherwise below with the tail
  on top; the tail tip points at the sprite's centre, clamped clear of the
  rounded corners, and the bubble shrinks (to a minimum) when neither side has
  room. It is re-anchored after a drag, a DPI or work-area change. Input is a
  native multi-line EDIT (Enter sends, Shift+Enter is a newline). Messages are
  parsed with pulldown-cmark into a small block model: no HTML is ever rendered,
  images are shown as their alt text, and a link opens only after a
  confirmation, and only for http/https. The transcript is in memory only.
  The theme follows `AppsUseLightTheme`, read each time the bubble opens.
  No timers run; the streaming append API (`begin_reply`/`append_reply`) is in
  place for phase 3 but not called yet.
- **Settings** (`ui::settings`, form model in `ui::form`): opened from the
  bubble's gear or the tray's "Settings...", one instance. Native EDIT,
  password EDIT, checkbox and combobox controls sit on drawn rounded fields in
  a scrolling child window; buttons are owner-drawn native buttons, so Tab,
  Enter (Save) and Esc (Cancel) work through `IsDialogMessageW`. `ui::form` is
  pure: it turns `AppConfig` into form values and back, maps
  `AppConfig::validate` messages to the field to highlight, and plans the
  Credential Manager work (`SecretOp`) that Save carries out.
- `little-guy.exe --snapshot <out.png> [--scale <n>]` renders both with their
  real paint code into offscreen WIC bitmaps (native controls drawn as
  stand-ins), writes PNGs and exits, without touching the data folder.

## Model chat (`crates/agent`, wired in `crates/desktop/src/app.rs`)

The agent crate owns a tokio runtime on its own worker thread (`AgentHandle`);
the UI thread never blocks on the network. Sending a message builds the
request on the UI thread (`build_request`: policy + `AGENTS.md` in one system
message, as many recent turns as fit, the new message), loads the key from
Credential Manager into a `Secret`, and queues a `ChatJob`. The worker posts
`WM_AGENT` to the sprite window only when its event queue goes from empty to
non-empty; the app drains the whole queue with `try_recv` and turns events
into panel updates (`UiOp`), applied after the app's borrow is released. If
the app is mid-borrow at that moment, a 30 ms one-shot timer retries, since no
new wake would come for a queue that is already non-empty.

Reasoning deltas keep the character in its think state and are not shown;
the first answer text ends it. Stop cancels the job's token (the socket is
closed). Settings' "Test connection" uses the same handle and reports back
through `settings::on_test_result`. See ADR 0004 and
[instructions.md](instructions.md).

Phase 4 glue (all in `app.rs` plus `local_tools.rs`):

- Text starting with `/` goes to `littleguy_work::run_command` on the UI
  thread's `Store` (`/new` is the app's own). The command and its reply are
  saved as messages (the command with `meta = {"kind":"command"}`), so they
  come back in the transcript but are never sent to the model.
- Otherwise the system message is `SYSTEM_POLICY` plus
  `littleguy_work::context_block` (the workspace summary, labelled as data),
  then `AGENTS.md`, the conversation's summary and the turns that fit. The
  history budget is reduced by `estimate_tools_tokens`.
- With "Supports tools", the job carries a `LocalTools` executor: its own
  SQLite connection (WAL) behind a mutex, bound to the current workspace and
  conversation. Tool notes go into the bubble above the streaming reply and
  are saved as `note` messages; follow-up actions (a completed task) are
  handed back through a shared `Vec` and applied when the job ends.
- The current workspace is the `workspace` setting; at start, and on `/ws`,
  the app loads that workspace's latest conversation: turns after its
  summary become the model history, the last 60 messages the transcript.
- First run (`crates/desktop/src/setup.rs`): with no model and no `setup`
  setting, the chat opens with the walkthrough. Each step is a `/setup ...`
  command whose reply carries buttons. Model servers are found with one
  plain HTTP/1.0 `GET /v1/models` per usual port on 127.0.0.1, all at once;
  choosing one re-checks it, asks Ollama's `/api/show` whether it handles
  tools, and writes a `local` profile with `edit_config`. Someone who
  already has a model is marked as set up and never sees it.
- After each reply, once the chat fills three quarters of the model's context
  (or `build_request` had to drop turns), the app folds about half of the
  history (ending on an assistant turn) with `send_summary`, and saves the
  result with `set_conversation_summary`. Folding early means a message
  rarely has to leave turns out. `/compact [what to keep]` folds all but the
  last exchange at once, passing the user's wish to the summary.

## MCP in the app (`crates/desktop/src/mcp_glue.rs`)

The `McpHub` is created on first use with the agent's runtime handle and the
config's servers; Settings' Save hands it the new list (`update_servers`) and
deletes removed servers' sign-ins (`forget_server`). `warm(workspace)` runs at
start and on `/ws`. For a chat with tools, `LocalTools` is wrapped in an
`McpExecutor` with a `StoreAudit` and a `ChatGate`.

`ChatGate::decide` runs on the tool worker thread. It puts the request in a
one-slot `Mutex<Option<Pending>>` (a second request while one is open is
refused), posts `WM_APPROVAL`, and waits on a channel, waking every 100 ms
to check Stop (the cancel token) and the request's expiry. The UI thread
shows the card as a saved note; `/approve` and `/deny` are taken by
`submit_chat` before anything else (the chat lets those two through while a
reply streams) and send the answer down the channel. The executor still
judges the decision itself (request id, argument hash, its own clock).

Sign-in and sign-out run on the hub's runtime; their events go into a queue
and `WM_MCP` wakes the UI thread, which opens http/https sign-in links with
`ShellExecuteW` and updates Settings' banner and button. On exit the hub is
shut down (servers stopped) before the agent's runtime, which would
otherwise wait on the servers' readers.

## Jobs and rewards in the app

`TIMER_JOBS` is armed for the next due run (1 s to 1 h); `jobs_tick` runs due
work after sleep (`WM_POWERBROADCAST`), clock changes (`WM_TIMECHANGE`) and
any job change. Prompt jobs are their own model requests with a scoped
`LocalTools`; scripts run on a worker thread and post `WM_SCRIPT_DONE`.
Reward awards follow each command and tool action; the outfit is composed
onto each frame in `draw()`.
