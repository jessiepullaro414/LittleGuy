# Changelog

## 0.1.0 - 2026-12-09 (unreleased)

Phase 1 foundation, the first phase 2 deliverable, and the start of phase 3.

- Phase 4 in the app: everything happens in the chat bubble. Slash commands run
  locally; a model with "Supports tools" uses the local tools (one-line notes
  in the bubble, `/undo`), sees a compact summary of the workspace, and its
  conversations are saved per workspace and reloaded at start. `/ws` switches
  workspace, `/new` starts a fresh chat, old turns are folded into a summary
  when the context fills up. Checked on screen against the LAN Qwen4 server.
- "Use this profile for chat" picks the chat model when there are several
  (`app.chat_model`; default the first profile).
- Local productivity data layer (phase 4, `crates/work` and store migration
  0002): tasks with per-workspace numbers, due
  dates, priorities, tags and dependencies; inbox triage; work journal with
  evidence (user, tool, inference); memories with pinning and Markdown export;
  explicit time tracking that survives restarts; conversations and messages;
  FTS5 search; workspaces. Slash commands (`/task`, `/agenda`, `/report`,
  `/undo` and more, see docs/productivity.md) run offline. Ten local model
  tools with strict argument validation, JSON results labelled as data, a
  `tool_calls` audit and `/undo` that refuses to overwrite later user edits.
  A size-bounded context block for the system prompt.
- Model chat (`crates/agent`, ADR 0004): OpenAI-compatible chat completions
  with SSE streaming, separate reasoning text, cancellation, connect/first
  answer/idle timeouts, plain-language errors with keys scrubbed, no redirects,
  Windows' certificate store; context budgeting drops the oldest turns first.
  The bubble streams replies, shows Stop, and the character thinks while the
  model does. Tested against a real llama.cpp server (Qwen4-35B-A3B) on the LAN.
- Tool calling and summaries in the model client (`crates/agent`, ADR 0005): a
  tool loop (`ToolExecutor`, up to 6 steps, results capped at 8 KB and counted
  against the context, bad calls answered as errors, Stop works mid-tool, tool
  results and records are treated as data) and attributed summaries of turns
  that no longer fit. Checked against the LAN Qwen4 server.
- `allow_http = true` on a model profile permits plain HTTP to a private-network
  IP address (checkbox in Settings); hostnames and public addresses still need
  HTTPS.
- `AGENTS.md` (also `agents.md`, `agent.md`) in the data folder: standing
  instructions sent after Little Guy's own rules, re-read when the file changes,
  HTML comments not sent, 32 KB limit. Settings has "Edit instructions...".
- Settings: "Test connection" checks the profile as typed (model listed,
  streaming, the server's context size).

- Chat is now a chat bubble (Direct2D/DirectWrite, ported from the
  `prototypes/chat-win32` prototype): a rounded panel with a tail that points
  at the character, above it or below it depending on room, re-anchored after
  a drag or DPI change; Markdown replies (code blocks with copy, lists, quotes,
  links behind a confirmation); light/dark follows Windows; no idle timers.
- Settings window (gear in the bubble, "Settings..." in the tray): model
  profiles, MCP tool servers over HTTP and companion options; validates on
  Save and highlights the field at fault; API keys and tokens go to Windows
  Credential Manager, never to `config.toml`; a broken `config.toml` is
  reported and replaced only on an explicit Save.
- `little-guy --snapshot <out.png>` renders the bubble and the settings window
  to PNGs for visual checks.
- Config errors are shown and logged on one line without the quoted source
  line (it could hold a pasted secret).

- Cargo workspace: `core`, `character`, `store`, `desktop`, `tools/packgen`.
- Config file with validation; inline secrets are rejected; credentials are
  Credential Manager references.
- Typed domain events with random 128-bit ids; `Secret` and `UserText` wrappers
  keep sensitive values out of logs; daily-rolled file logs.
- SQLite store: migrations tracked by `user_version`, newer schema refused,
  WAL, foreign keys, inbox capture, settings, per-monitor window state,
  append-only event log with id dedup, online backup.
- Character packs (folder or zip, data only) with strict validation; idle fallback.
- Animation player and deterministic behaviour state machine (idle, blink,
  shuffle, sleep, wake, think, work, celebrate, dance, notify, error, drag).
- Desktop: per-pixel-alpha sprite window (click-through transparency), drag with
  corner snapping, per-monitor DPI scaling, position memory, chat shell that
  saves to the inbox, tray menu, quiet mode, reduced motion, full-screen hiding,
  single instance, embedded manifest (common controls v6, per-monitor DPI v2, asInvoker).
- Walrus (full) and penguin (partial, to exercise fallback) packs, original art.
- Franklin pack (`franklin`, all 12 animations): a silver tabby Maine Coon
  drawn from a photo of the owner's cat, original art; preview in
  `docs/art-preview-franklin.png`. (Was `maine-coon`.)
- Fiona pack (`fiona`, all 12 animations): a long-haired calico (white front,
  black patch over one eye, orange and black back, big plumy tail) drawn from a
  photo of the owner's cat, original art; preview in `docs/art-preview-fiona.png`.
- Kerrigan pack (`kerrigan`, all 12 animations): a senior dog, black with tan
  points, a grizzled freckled muzzle and floppy ears, drawn from a photo of the
  owner's dog, original art; preview in `docs/art-preview-kerrigan.png`.
