# Little Guy

A lightweight Windows desktop companion for an integration engineer: a friendly
8-bit walrus (or any character pack) that lives in a corner of the screen.
Click it to open a chat bubble and talk to your model (any OpenAI-compatible
endpoint); drag it anywhere. With no model set up, what you type is saved to a
local inbox instead.

The full plan is in [docs/plan.md](docs/plan.md); all eight phases are in:
the companion and its packs, streamed chat with a model, local tasks, notes
and reports, MCP tool servers with browser sign-in and approval cards,
scheduled jobs and scripts, XP and a wardrobe, and a per-user installer.
The [user guide](docs/user-guide.md) covers installing, backups and
accessibility. Binaries are not code-signed, so Windows SmartScreen warns
on first run.

## Build and run

Needs Rust (MSVC toolchain) and the Visual Studio C++ Build Tools.

```powershell
cargo run -p little-guy            # debug build, console attached
cargo build -p little-guy --release
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo run -p packgen -- art packs  # rebuild the character packs from the text art
```

A dev build finds the bundled `packs/` folder by walking up from the exe. A
release install puts `packs/` next to `little-guy.exe`.

## Using it

- **The first start** opens the chat with a short walkthrough: pick a
  character, pick a model (it finds Ollama, LM Studio, llama.cpp, Jan and
  similar servers running on your computer), and turn on notes. `/setup`
  runs it again.
- **Click** the character: open or close the chat bubble, which pops up above
  it (or below, near the top of the screen) with its tail pointing at it.
  Enter sends, Shift+Enter starts a new line, Up recalls what you sent
  before, Esc closes. **Drag**: move it; it
  snaps to the nearest corner or edge and remembers where it was per monitor.
- **Right-click** it, or use the tray icon: hide/show, settings, quiet mode,
  reduced motion, switch character, preview any animation, open the data
  folder, exit.
- **Your own pet**: `/make` (or the tray's Character menu) turns a picture of
  your pet into a character, with every animation drawn for you. See
  [docs/character-packs.md](docs/character-packs.md#making-a-character-from-a-picture).
- **Settings** (the gear in the bubble, or "Settings..." in the tray menu): model
  profiles (base URL, model id, API key, limits), tool servers (MCP over HTTP,
  with a token) and companion options. Save checks everything first and points
  at the field that needs fixing. API keys and tokens typed there go straight
  to Windows Credential Manager (as `LittleGuy/model/<id>` and
  `LittleGuy/mcp/<id>`); they are never written to `config.toml`, never shown
  again, and "Remove key" deletes them. Local (stdio) tool servers are set up
  in `config.toml` by hand.
- **Chat** uses the model profile ticked "Use this profile for chat" (or the
  first). Replies stream into the bubble; the character plays its think
  animation until the answer starts, and the send button becomes **Stop**.
  With "Supports tools" on, the model can use Little Guy's own task, journal,
  memory, inbox and search tools (only in the current workspace, never
  deleting anything); each tool call shows as a one-line note, and `/undo`
  reverses its last change. Conversations are saved per workspace and come
  back after a restart; `/new` starts a fresh one. When one fills about
  three quarters of the model's context, its oldest messages are folded into
  a short summary; `/compact` does that at once.
  "Test connection" in Settings checks the profile as typed, saved or not.
  With no profile, messages go to the inbox instead.
- **Commands** start with `/` and work without a model: `/task Renew cert due
  fri !high`, `/done 3`, `/agenda`, `/journal decision ...`, `/remember ...`,
  `/search ...`, `/report week`, `/ws <name>` and more; `/help` lists them.
  See [docs/productivity.md](docs/productivity.md).
- **Tool servers (MCP)**: bind a server to a workspace and its tools join the
  chat there. Anything that could change data shows an approval card with the
  exact arguments first; click Approve or Deny (or type `/approve` or
  `/deny`), or **Always allow** to stop it asking about that tool (tools that
  may delete always ask). Calls that only read data run without asking. Tool
  limits (calls per reply, time to approve, result size, call time) are in
  Settings. Servers with a browser
  sign-in get **Sign in with browser...** in Settings. See
  [docs/mcp.md](docs/mcp.md).
- **Jobs and scripts**: `/job add every weekday at 9:00 : /agenda`, prompt jobs
  that ask the model on a schedule, and approved PowerShell or Python scripts
  from folders you list. See [docs/scheduler.md](docs/scheduler.md) and
  [docs/scripts.md](docs/scripts.md).
- **Helpers** ([docs/helpers.md](docs/helpers.md)): **Ctrl+Alt+Space** opens
  the chat from any app; `/remind 10m check the oven` reminds you;
  `/watch cargo` or `/watch <log> until Finished`
  tells you when a build is done; `/focus 25` is a focus session the
  character works through with you; `/digest` sums up today's commits, tasks
  and journal; `/clip` asks about, or keeps, what's on the clipboard,
  screenshots included.
- **Ask about a file or a window** ([docs/helpers.md](docs/helpers.md)):
  drop a text file, Word, Excel or PowerPoint file, PDF, email, ebook or
  picture on the character, or press
  **Ctrl+Alt+Shift+S** for a picture of the window you're in, then ask. A
  model without pictures gets the text Windows reads in it, on this PC.
- **Memories**: `/remember` keeps a fact in every chat in the workspace;
  Settings lists them, to pin or forget.
- **The web, files and GitHub Actions** ([docs/reach.md](docs/reach.md)):
  `/watch gh owner/repo then get files` waits for a run and saves what it
  made; `/get <address>` saves a file; and the model can read pages and files
  when you let it.
- **Notes** ([docs/notes.md](docs/notes.md)): turn it on in Settings and
  Little Guy keeps a folder of Markdown files, with what's been happening,
  what needs you (`/notes`) and what it has learned, laid out so that you and
  any AI can use it.
- **Updates** ([docs/updates.md](docs/updates.md)): it looks for a new
  version once a day; `/update install` or the tray menu installs it.
- **Calendar** ([docs/calendar.md](docs/calendar.md)): give Settings your
  calendar's ICS link (kept in Credential Manager) or an .ics file, and your
  meetings show in `/meetings` and `/agenda`, with a nudge and the Teams,
  Zoom or Meet link a few minutes before each.
- **Outlook mail and calendar** ([docs/mail.md](docs/mail.md)): tick "Read
  my Outlook mail and calendar" in Settings and the model can read your mail
  and calendar in classic Outlook, only in that workspace and only reading.
- **Teams chats** ([docs/teams.md](docs/teams.md)), **experimental: use at
  your own risk**: with an app you register at Microsoft, the model can read
  your Teams chats. Only reading; your workplace may not allow it.
- **Rewards**: every message earns XP, and finishing tasks, opening tickets
  and merging pull requests earn more. Levels, 75 achievements, three quests
  a day and a wardrobe to unlock: `/xp`, `/quests`, `/achievements`,
  `/wardrobe`, and `/treat` when it did a good job. See
  [docs/gamification.md](docs/gamification.md).
- **Instructions**: put standing instructions in `AGENTS.md` in the data folder
  (Settings, "Edit instructions..." creates one and opens it in Notepad). See
  [docs/instructions.md](docs/instructions.md).
- It hides itself while a full-screen app or presentation is in front.

## Where things live

`%LOCALAPPDATA%\LittleGuy\` (override with `LITTLEGUY_HOME`):
`config.toml` (see [config.example.toml](config.example.toml)), `AGENTS.md`
(optional instructions), `littleguy.db`
(SQLite), `logs\`, and `packs\` for extra character packs (folders or .zip).
Secrets never go in `config.toml`; models and MCP servers name a Windows
Credential Manager entry instead (the settings window fills it in for you).

`little-guy --snapshot out.png` draws the chat bubble and the settings window
to `out-*.png` files and exits, to check the look without clicking.

## Layout

| path | what |
|---|---|
| `crates/core` | config, typed domain events, redaction wrappers, app paths, logging |
| `crates/character` | pack loader and validation, animation player, behaviour state machine |
| `crates/calendar` | reads iCalendar meetings: zones, repeats, join links |
| `crates/mail` | `little-guy-mail.exe`: read-only Outlook mail and calendar as an MCP server over stdio |
| `crates/teams` | `little-guy-teams.exe` (experimental): read-only Teams chats through Microsoft Graph, as an MCP server over stdio |
| `crates/store` | SQLite with versioned migrations, inbox capture, settings, window state, backup |
| `crates/work` | slash commands, local tasks/journal/inbox/memories, local model tools, reports |
| `crates/agent` | OpenAI-compatible model client: streaming, tool loop, budgets, summaries |
| `crates/mcp` | MCP client: transports, OAuth sign-in, policy, approvals, audit |
| `crates/reach` | web pages, downloads, files and GitHub runs, and what is never opened |
| `crates/notes` | the notes folder's Markdown pages |
| `crates/jobs` | scheduler and script runner |
| `crates/rewards` | XP, achievements, wardrobe |
| `crates/desktop` | the `little-guy` exe: Win32 layered sprite window, chat bubble and settings (Direct2D, `src/ui`), tray, UI Automation |
| `installer/` | Inno Setup script and `build.ps1` |
| `tools/packgen` | turns the text pixel art in `art/` into packs in `packs/` |
| `docs/` | plan, architecture, decisions (ADRs), threat model, pack format |

The plan's `tools`, `policy` and `scheduler` crates became `mcp` (which holds
the policy and approvals) and `jobs`.
