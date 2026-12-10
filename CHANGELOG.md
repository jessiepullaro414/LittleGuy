# Changelog

## 0.1.0 - 2026-12-09 (unreleased)

Phase 1 foundation, the first phase 2 deliverable, and the start of phase 3.

- Model chat (`crates/agent`, ADR 0004): OpenAI-compatible chat completions
  with SSE streaming, separate reasoning text, cancellation, connect/first
  answer/idle timeouts, plain-language errors with keys scrubbed, no redirects,
  Windows' certificate store; context budgeting drops the oldest turns first.
  The bubble streams replies, shows Stop, and the character thinks while the
  model does. Tested against a real llama.cpp server (Qwen4-35B-A3B) on the LAN.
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
- Maine Coon pack (`maine-coon`, all 12 animations): a silver tabby matched to the
  owner's cat, original art; preview in `docs/art-preview-cat.png`.
