# Little Guy

A lightweight Windows desktop companion for an integration engineer: a friendly
8-bit walrus (or any character pack) that lives in a corner of the screen.
Click it to open a chat bubble and talk to your model (any OpenAI-compatible
endpoint); drag it anywhere. With no model set up, what you type is saved to a
local inbox instead.

The full plan is in [docs/plan.md](docs/plan.md). This is **phase 1 (foundation)
plus the first deliverable of phase 2**: the draggable walrus, click-to-open chat
shell, interchangeable character packs, and tests for the pack loader and the
behaviour state machine, plus the start of **phase 3**: streamed chat with a
model, Stop, a connection test, and standing instructions from `AGENTS.md`.
Tools (Jira, GitHub, files) are not connected yet (phase 5).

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

- **Click** the character: open or close the chat bubble, which pops up above
  it (or below, near the top of the screen) with its tail pointing at it.
  Enter sends, Shift+Enter starts a new line, Esc closes. **Drag**: move it; it
  snaps to the nearest corner or edge and remembers where it was per monitor.
- **Right-click** it, or use the tray icon: hide/show, settings, quiet mode,
  reduced motion, switch character, preview any animation, open the data
  folder, exit.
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
  back after a restart; `/new` starts a fresh one. When one outgrows the
  model's context, its oldest messages are folded into a short summary.
  "Test connection" in Settings checks the profile as typed, saved or not.
  With no profile, messages go to the inbox instead.
- **Commands** start with `/` and work without a model: `/task Renew cert due
  fri !high`, `/done 3`, `/agenda`, `/journal decision ...`, `/remember ...`,
  `/search ...`, `/report week`, `/ws <name>` and more; `/help` lists them.
  See [docs/productivity.md](docs/productivity.md).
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
| `crates/store` | SQLite with versioned migrations, inbox capture, settings, window state, backup |
| `crates/desktop` | the `little-guy` exe: Win32 layered sprite window, chat bubble and settings (Direct2D, `src/ui`), tray |
| `tools/packgen` | turns the text pixel art in `art/` into packs in `packs/` |
| `docs/` | plan, architecture, decisions (ADRs), threat model, pack format |

Later crates from the plan (`agent`, `tools`, `policy`, `scheduler`) arrive with
their phases.
