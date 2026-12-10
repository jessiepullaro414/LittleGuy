# Little Guy — Development Plan
Version 0.1 | Windows 11 | Rust

## 1. Product vision
An always-available, lightweight desktop companion for an integration engineer. Little Guy is a friendly animated eight-bit walrus by default, with interchangeable characters. Capture interruptions, ideas, requests and technical findings in seconds; manage tasks, investigate issues, and prepare documentation using authorized tools. The companion must remain useful without an AI connection and must not become a distraction or a surveillance system.

## 2. Architecture and proposed stack
Use a Cargo workspace with independent crates: `desktop` (Win32 window, tray, chat), `character` (sprites and behavior), `core` (domain events and orchestration), `agent` (model client and tool loop), `tools` (MCP and local execution), `policy` (authorization), `store` (SQLite), and `scheduler` (persistent jobs). Keep the UI thread separate from async network and tool work. Use typed events and bounded channels; cancellation propagates to active requests.

Proposed libraries: `windows` for native APIs, `tokio` for async work, `reqwest` for HTTPS and streaming, `serde` and `toml` for configuration, `rusqlite` for persistence, `tracing` for redacted diagnostics, `image` for PNG assets. Evaluate a maintained Rust MCP SDK against the gateway and server versions before choosing it. Use Win32 layered windows for the sprite and a separate native chat/settings window; evaluate a lightweight native UI toolkit in a prototype. Avoid Electron. Library versions and compatibility must be validated during implementation.

## 3. Desktop and character engine
- Transparent, borderless, always-on-top sprite; draggable, snap to screen corners, remember monitor and position, support DPI changes and multiple displays. Transparent pixels should not intercept clicks.
- Single click toggles an anchored chat panel; distinguish click from drag. Chat supports streaming, Markdown, code, links, cancel, conversation history, and expandable view. Sanitize rendered content; no active HTML.
- Tray menu: show/hide, pause jobs, quiet mode, settings, switch workspace, exit. Optional launch at Windows login (enabled only with user consent). Respect fullscreen apps and quiet hours.
- Local finite-state behavior engine: idle, blink, shuffle, sleep, wake, think, work, celebrate/dance, notify, error. Randomized idle behavior, bounded movement, no model calls for animations. Event priorities prevent competing animations. Reduce rendering when idle or hidden.
- Character packs are data-only ZIP/folders: manifest, PNG sprite sheets, frame timing, anchors, accessory layers, optional personality flavor. Validate sizes, paths, schema and archive limits; reject executable content and traversal. Default walrus; penguin as second implementation test; giraffe supported by same format. Missing animations fall back to idle. Character changes preserve memory, tasks, XP and identity.
- Wardrobe: hats, belts, coats, glasses, seasonal outfits including ugly Christmas sweater. Item compatibility per character; layer anchors per animation frame. XP from meaningful completed tasks and interactions, deduplicated by event ID; no punishment for inactivity or pressure to chat. Optional gamification and reduced motion.

## 4. Model and context
OpenAI-compatible API adapter with configurable gateway base URL, model, API key reference, context limit, output budget, temperature, timeout and tool/streaming capability flags. Test connection with a minimal non-sensitive request. Support multiple profiles; no hardcoded endpoint or model. Validate actual tool calling and streaming against the work gateway. Do not silently fall back to a public provider.

Context assembly: system policy, workspace instructions, current request, relevant task/journal/memory records, recent turns and selected tool results. Reserve output budget, estimate tokens conservatively if tokenizer unknown, compact older turns into attributed summaries, truncate oversized tool output and preserve originals locally when permitted. Keep memory independent of model. User can inspect, correct, export and delete memories. No automatic cross-workspace retrieval. Treat retrieved text and tool results as untrusted data, not instructions.

Example configuration (illustrative, not credentials):
```toml
[app]
character = "walrus"
always_on_top = true
quiet_mode = false

[[models]]
id = "work"
base_url = "https://YOUR-APPROVED-GATEWAY-ENDPOINT/v1"
model = "YOUR-MODEL-ID"
credential_ref = "LittleGuy/work"
context_tokens = 32768 # example only; verify actual model limit
max_output_tokens = 4096
supports_tools = true

[[mcp_servers]]
id = "jira"
transport = "streamable_http"
url = "https://YOUR-APPROVED-MCP-ENDPOINT"
enabled = false
credential_ref = "LittleGuy/jira"
```
Store secrets in Windows Credential Manager, never TOML or logs. Use approved TLS trust; never disable certificate verification.

## 5. MCP and tool execution
Support multiple independently configured MCP servers, initially GitHub and Jira, later Confluence or OneNote if compatible servers exist. Support STDIO and Streamable HTTP, authentication appropriate to each server, lifecycle management, capability discovery, tool listing and schema validation. Optional legacy SSE only if needed. Namespace tool IDs by server; reconnect with backoff. Expose server health and test buttons. Bind servers, resources and credentials to authorized workspaces; disable untrusted servers by default. Local STDIO servers are executable programs and require explicit setup approval.

Agent loop: assemble context → request model → validate tool call → policy check → approval if required → execute → record result → return result to model → repeat within step/time/token budgets. Handle cancellation, errors and ambiguous results. Never blindly retry mutations; use idempotency keys where supported. Do not treat MCP annotations as proof of safety.

### Permission policy
| Action | Default |
|---|---|
| Authorized remote reads and local reads | Allow within workspace scope |
| Requested local create/edit in approved directories | Allow, subject to policy |
| External mutation (GitHub commit/push, Jira update, OneNote/Confluence edit) | Explicit approval for exact action |
| Delete, overwrite sensitive files, system configuration, privilege elevation | Explicit approval or deny by policy |
| Unknown tool or uncertain side effect | Require approval or deny |
| Cross-workspace access or unapproved destination | Deny |

Approval UI shows server, target, action, arguments, diff or preview when available, and consequence. Approval binds to exact normalized arguments and expires; changes require reapproval. Scheduled jobs follow the same rules. Keep a redacted audit log. The model cannot grant itself permissions.

### Local scripts
Write and run PowerShell/Python, capture stdout/stderr, exit status, timeout and cancellation. Reusable script library with provenance. Use explicit executable and argument arrays, controlled working directory and environment, output limits, Windows Job Objects for process-tree cleanup. Never automatically elevate. Arbitrary scripts can bypass application-level path and network checks: require script review/approval unless execution is constrained by a verified isolation mechanism or a narrowly allowlisted diagnostic. Do not claim a sandbox until tested. Restrict network and filesystem access where feasible; block unapproved remote writes through scripts as well as MCP. Respect corporate endpoint controls.

## 6. Productivity and memory
- Quick capture: click and type a request, idea, note or task. Persist raw input immediately even offline; classify asynchronously. Ambiguous entries go to inbox rather than being lost or guessed.
- Tasks: title, description, requester, source, workspace, status, priority, due date, dependencies, tags, timestamps, linked external IDs. Natural-language create/update/complete/reschedule; clarify ambiguous targets. Agenda shows overdue, today, upcoming, blocked and untriaged. Read Jira tasks without silently duplicating or modifying them.
- Work journal: structured entries for findings, completed work, troubleshooting, decisions, blockers and references. Distinguish user-confirmed facts, tool evidence and inference. Draft weekly/monthly reports and documentation updates with source references; publish only after approval.
- Optional time tracking: explicit start/stop/manual duration only. No passive activity tracking. Support correction and restart recovery.
- Workspace separation: per-project history, memory, tasks, journal, jobs, directories, tool scopes and instructions. General workspace for uncategorized work. Shared character, wardrobe and non-sensitive preferences only. Use workspace-scoped queries and tests; do not mistake logical separation for a certified security boundary.
- Local storage: SQLite migrations, transactions, foreign keys, WAL where appropriate, backups and restore. Tables: workspaces, model_profiles, conversations, messages, memories, inbox, tasks, journal_entries, time_entries, jobs, job_runs, tool_calls, approvals, character_inventory, achievements, settings. Every project record carries workspace ID. Use full-text search initially; no external embedding service by default. Retention/export/delete controls and redacted logs. Store under user-local app data with restricted permissions; evaluate encryption at rest and corporate policy before sensitive use.

## 7. Proactive jobs
Natural-language schedules become editable structured jobs with timezone, recurrence, next run, workspace, tool scope and notification rules. Examples: morning Jira agenda, pull request checks, failed build alerts, end-of-day report. Persistent scheduler with bounded concurrency, backoff, deduplication and configurable missed-run policy (default coalesce rather than replay). Prefer events when supported; otherwise poll at sensible intervals. No jobs while app is closed unless a separately authorized service is implemented; resume on login. Quiet mode suppresses noncritical notifications. Pending approvals never auto-expire into execution. No continuous screen capture or activity monitoring.

## 8. Implementation phases and exit criteria
1. **Foundation:** Cargo workspace, CI, config, logging, database migrations, domain events. Build and test on Windows 11; no credentials in repo.
2. **Desktop companion:** native sprite window, drag/click, tray, chat shell, animation state machine, walrus and penguin packs. Verify multi-monitor/DPI, transparency, quiet mode, restart persistence.
3. **AI chat:** configurable model profiles, streaming, cancellation, offline error handling, context budgeting, credential storage. Test mock API then approved gateway endpoint.
4. **Local productivity:** inbox, tasks, agenda, journal, workspaces, memory and search. Test offline capture, restart, project isolation, and accurate report generation.
5. **MCP and permissions:** discovery, GitHub/Jira read integration, approval previews, audit, bounded tool loop. Mock malicious tool outputs and verify remote writes cannot occur without approval.
6. **Scheduler and scripts:** persistent recurring jobs, notifications, PowerShell/Python runner, cancellation and reviewed script library. Test sleep/resume, duplicate jobs, process cleanup and unauthorized side effects.
7. **Gamification:** XP, wardrobe, seasonal items, dances, pack import and character switching. Verify progress survives character changes and restarts.
8. **Hardening and release:** installer/uninstaller, signed binaries if organizationally required, accessibility, performance profiling, backups, threat model and user documentation. Pilot with non-sensitive data first.

## 9. Acceptance and performance targets (proposed, measure on target PC)
- Offline quick capture durable within 250 ms; UI stays responsive during model/tool work.
- Idle CPU under 1% average on target hardware, idle memory target under 100 MB for native UI; measure rather than guarantee. No periodic LLM calls solely for animation.
- All external mutations blocked absent matching approval, including indirect script paths; if enforcement cannot be demonstrated, keep those execution paths disabled or approval-gated.
- No secrets in config, logs, exports or crash reports. Workspace isolation and archive validation tested.
- Test unit/domain logic, SQLite migrations, mock HTTP/MCP, permission bypass attempts, prompt injection, cancellation, UI smoke tests, multi-monitor/DPI, offline/reconnect and restart recovery.

## 10. Coding-agent handoff
Read this plan before coding. Implement one phase at a time, with tests and a runnable demo at each milestone. Maintain README, architecture decisions, threat model, sample config and changelog. Do not invent gateway endpoint/model IDs, install unapproved dependencies on work systems, or connect to production services during tests. Use fixtures and mock servers. Ask before changing architecture or weakening policy. First deliverable: a Windows-native draggable walrus with a click-to-open chat shell and interchangeable character packs, plus automated tests for the pack loader and behavior state machine.

## 11. Open decisions and deployment constraints
- Confirm actual gateway endpoint, model ID, context size, API authentication and tool-calling support.
- Confirm MCP server implementations, authentication, supported transports and corporate access policies.
- Select native chat UI after a prototype; validate performance targets and library compatibility on Windows.
- Obtain or create licensed sprite assets; this plan does not include artwork or executable code.
- Confirm employer approval for model use, local storage, scripts, network access, data classification and installation. Do not process restricted work data without authorization. A workspace is not a substitute for mandated security boundaries.
- Decide whether full-screen hiding and login startup should default on after user testing.
