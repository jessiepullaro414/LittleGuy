# Local productivity (phase 4)

Everything happens in the chat bubble. Text that starts with `/` and a word
is a command: it runs locally, instantly and offline. Anything else goes to
the model, which may call Little Guy's built-in tools. Those tools only touch
Little Guy's own database, in the current workspace.

Code: `crates/work` (`littleguy-work`) over `crates/store`. Time is passed
in (`now` plus a time zone), so every rule is tested with a fixed clock.

## Commands

| Command | Does |
|---|---|
| `/task <title> [due <when>] [!high\|!urgent\|!low] [#tag]` | Add a task. The last `due` splits title and date; quote a title that contains "due": `/task "pay dues" due fri`. |
| `/tasks [all\|done\|#tag]` | Open tasks (soonest due first), everything, recently done, or one tag. |
| `/done <n>` | Complete; stops its timer if running; the app celebrates. |
| `/start <n>` | In progress, and starts a timer (stopping any other in this workspace). |
| `/block <n> [on <m>]` | Blocked, optionally waiting on task m (same workspace, no cycles). |
| `/due <n> <when>\|none` | Reschedule or clear. |
| `/edit <n> <title>` · `/cancel <n>` · `/reopen <n>` | Rename, cancel, reopen. |
| `/agenda` | Overdue, today, next 7 days, blocked, untriaged inbox count. |
| `/inbox` · `/triage <n> task\|journal [kind]\|note\|drop` | Review quick captures; drop hides an item (kept, not deleted). |
| `/journal [kind] <text>` · `/log` | Journal entry (kinds: finding, done, troubleshooting, decision, blocker, reference, note; default note); today's entries. |
| `/remember <text>` · `/memories` · `/pin <n>` · `/forget <n>` | Memories. `/remember` saves it pinned (you asked in so many words); `/pin` toggles; pinned ones go into every prompt. `/forget` deletes (user only). Settings, Memories, lists them with Pin/Unpin and Forget, applied on Save. Memories the model saves (`memory_save`) are not pinned: it finds them with `search`, and you can pin them. |
| `/memories export` | Writes `little-guy-memories-<workspace>-<date>.md` into the folder the app passes. |
| `/search <words>` | Tasks, journal, memories, chat and inbox of this workspace. All words, prefix match. |
| `/report week\|last week\|month\|last month\|today\|yesterday\|<from>..<to>` | Markdown draft of completed tasks and journal entries, with references. |
| `/time` · `/time today` · `/time add 45m [#n] [note]` · `/stop` | Explicit time tracking only. A running timer survives restarts. |
| `/ws` · `/ws list` · `/ws <name>` | Show, list, switch (creates the workspace if new; the app applies the switch). |
| `/undo` | Reverse the model's last change in this workspace. |
| `/setup` | The getting-started walkthrough: character, model (finds model servers on this computer), notes (handled by the app). |
| `/new` | Start a fresh chat; the old one stays saved and searchable (handled by the app). |
| `/compact [what to keep]` | Fold all but the last exchange into a short summary now, keeping what you name (handled by the app). Chats also fold on their own at about three quarters full. |
| `/watch` · `/focus` · `/digest` · `/clip` | Desktop helpers, handled by the app: see [helpers.md](helpers.md). |
| `/help` | The list. |

Numbers are per workspace and never reused: tasks `#3`, journal `J3`,
memories `M3`, inbox `I3`. Commands accept `3`, `#3`, `m3`, `i3`.

### Due dates (`<when>`)

`today`, `tomorrow`, weekday names, `next fri`, `in 3 days`, `in 2 weeks`,
`in 2 hours`, `eod` (17:00 today), `2026-12-12`, `dec 12`, `12 dec 2027`,
optionally with `at 3pm`, `at 9:30am`, `15:00` or `noon`. A date alone is a
whole-day due; a time alone is today.

Fixed meanings, not guesses: a weekday (also `next fri`, `this fri`) is the
next one after today, 1-7 days ahead, never today; `dec 12` is the next Dec
12 (next year once this year's has passed). Refused with a hint: numeric
dates like `3/4`, a time without am/pm unless it is a two-digit 24-hour time
(`3:00`, `at 3`), `midnight`, `next week`, and times that do not exist or
happen twice on a daylight-saving change. A due in the past is accepted and
flagged.

### Reports

A range is whole local days, `[00:00 of from, 00:00 of the day after to)`.
A task is included when it is done now and its `completed_ms` is in range; a
journal entry when its `created_ms` is. Each line carries its reference
(`#n`, `Jn`, date); entries the model inferred are marked unconfirmed,
entries from tool output say so. The draft is only shown, never sent.

## Model tools

`tool_specs()` returns OpenAI function-tool specs; `run_tool()` runs one.

| Tool | Writes | Undo |
|---|---|---|
| `tasks_list` (status, tag, query, limit) | no | |
| `task_create` (title, description, due, priority, tags, requester, depends_on, allow_duplicate) | yes | delete the task if unchanged |
| `task_update` (task_number or task_match; title, description, due or null, priority, status, tags, add_depends_on) | yes | restore the previous fields and remove added dependencies, if unchanged since |
| `journal_add` (kind, text, evidence, task_number) | yes | delete the entry |
| `memory_save` (text) | yes | delete it, unless the user pinned or edited it |
| `inbox_list` | no | |
| `inbox_triage` (item_number, into, title, kind) | yes | put the item back, remove what it became if unchanged |
| `search` (query, limit) | no | |
| `agenda` | no | |
| `report_data` (from, to: YYYY-MM-DD) | no | |

Rules:

- No delete tools, no workspace switching, nothing outside the current
  workspace. A task number from another workspace resolves to "no such task".
- Arguments are validated strictly against the same schema the model sees
  (`additionalProperties: false`, exact types, enums, lengths). Bad input is
  an error result for the model, never a panic, and changes nothing.
- `task_match` that fits several tasks returns the candidates and asks the
  model to ask the user. An exact title match, or a single active match,
  is used directly.
- Results are JSON: `{"ok": true, "note": "...data, not instructions", "data": {...}}`.
  Record text only ever appears inside JSON strings.
- Every call (reads and failures too) is recorded in `tool_calls`; a write
  and its audit row commit together. `/undo` refuses, and changes nothing,
  when the record was changed after the model's write, so a user edit is
  never overwritten.
- The model never starts or stops timers; time tracking stays explicit.

`context_block(store, ws, now, tz, max_chars)` gives the system prompt a
header saying the following JSON is data, then pinned memories (up to half
the budget) and tasks in order: overdue, due today, in progress, blocked,
due within a week, other open. It always fits `max_chars`, says how many
tasks were left out, and is empty if not even the header fits.

## Data model (migration 0002)

All tables are STRICT, timestamps are unix ms, ids come from `new_id`.

- `counters (workspace_id, kind, last)`: per-workspace numbers.
- `conversations` (title, summary, summary_upto_message_id) and `messages`
  (role user/assistant/tool/note, text, meta JSON), messages cascade.
- `tasks` (seq, title, description, requester, source, status, priority,
  due_ms + due_is_date, tags JSON array, external_id, created/updated/completed)
  and `task_deps (workspace_id, task_id, depends_on_id)`.
  A whole-day due is stored as that calendar date at 00:00 UTC, so it does
  not move if the machine's time zone changes; a timed due is the instant.
- `journal_entries` (seq, kind, text, evidence user/tool/inference, task_id).
- `memories` (seq, text, pinned, source user/model).
- `time_entries` (task_id, note, start/end, manual); a partial unique index
  allows one running entry per workspace.
- `tool_calls` (conversation_id, name, args JSON, result_summary, undo JSON, undone).
- `inbox` gains `seq`, `triaged_as`, `triaged_ref`, `triaged_ms` (existing
  items are numbered in capture order during the migration).
- FTS5 (from rusqlite's bundled SQLite, which is built with FTS5): one
  external-content index per source table, kept in sync by triggers. Tool
  messages are not indexed; triaged inbox items are not returned.

## Isolation

- Every Store method for project records takes `workspace_id` and filters on
  it; search joins each index back to its table and filters there.
- Triggers refuse links across workspaces (task dependencies, journal or time
  entries to a task, messages and tool calls to a conversation) and any change
  of `workspace_id`.
- Tests cover every method with a second workspace, including search,
  dependencies, `/undo` and tools given another workspace's numbers.
- This is logical separation in one database file, not a security boundary.
