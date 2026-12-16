# Changelog

## 0.1.4 - 2026-12-16

- **Drop a file on the pet**: text files, Word (`.docx` and old `.doc`),
  RTF, OpenDocument, spreadsheets (`.xlsx`, `.xls`, `.xlsb`, `.ods`), slides
  (`.pptx`, `.odp`, with speaker notes), PDFs, saved web pages, emails
  (`.eml`, `.msg`), ebooks (`.epub`), notebooks (`.ipynb`), a zip's list of
  contents and pictures, dropped on the character or the chat, go with your
  next message, to ask about. Files that look like they hold keys or
  passwords are refused. Documents are read in a short-lived child copy of
  the app, so a damaged file can't crash it.
- **Ask about my screen**: **Ctrl+Alt+Shift+S** (or `/screen`) takes a
  picture of the window you're in for the next message. A model without
  pictures gets the text Windows reads in it, on this computer. Only when you
  press it. `/detach` drops what's waiting.
- **Memories**: `/remember` now keeps the fact in every chat in the
  workspace (pinned), and Settings lists the memories, to pin, unpin or
  forget.

## 0.1.3 - 2026-12-14

- **Always allow, for changes too**: an approval card now offers **Always
  allow** for any tool that doesn't look like it deletes, not only for reads.
  Approve it once and it stops asking. Tools that may delete still ask every
  time. Settings shows each server's always-allowed tools, and **Ask again**
  puts them back to asking.
- **Tool limits in Settings**: tool calls per reply, time to approve a card,
  how much of a tool's answer the model reads, and how long a tool call may
  run (`[limits]` in config.toml).

## 0.1.2 - 2026-12-12

- **Getting started**: on the first start, the chat opens with a short
  walkthrough: pick who keeps you company, pick a model (model servers
  running on this computer, such as Ollama, LM Studio, llama.cpp or Jan, are
  found by asking them), and turn on the notes folder. `/setup` runs it
  again.
- **Notes for IT** (`docs/for-it.md`): what Little Guy installs, runs and
  connects to, for workplaces whose security tools block it.

## 0.1.1 - 2026-12-12

- **Chats fold sooner**: once a chat fills about three quarters of the
  model's context, the oldest messages are folded into a short summary after
  the reply, instead of waiting until a message has to leave them out.
- **`/compact`**: fold everything but the last exchange now. Add what to
  keep, like `/compact keep the SQL details`, and the summary keeps it.

## 0.1.0 - 2026-12-12

All eight phases of docs/plan.md: the companion, chat with a model, local
productivity, MCP tool servers, scheduled jobs and scripts, rewards, and an
installer.

- **Calendar**: turn it on in Settings with your calendar's ICS link (kept
  in Windows Credential Manager, never in config.toml or the logs) or an
  .ics file. Today's meetings show in `/meetings` and `/agenda` and on the
  notes' daily page, a nudge comes 5 minutes before each with its Teams,
  Zoom, Meet or Webex link (`/meetings join`), and the model can look with
  the read-only `calendar_today`. Repeats, moved and cancelled meetings and
  Windows zone names are understood. (`docs/calendar.md`, ADR 0012)
- **Make your own pet**: `/make` or the tray's Character menu turns a picture
  of your pet into a pixel-art character with every animation (a breath, a
  blink, Zzz, a dance...). Pick its size, how much background to take away
  and whether it has an outline, watch the animations, and it's on screen.
  (`docs/character-packs.md`)
- **Updates**: Little Guy looks for a new version once a day and says when
  one is out. `/update install` (or the tray menu) downloads it, checks it
  against the release's SHA-256, and installs it. Pushing a `v*` tag
  publishes a release. (`docs/updates.md`)
- **Teams chats (experimental: use at your own risk)**: with an app you
  register at Microsoft, the model can list your Teams chats and read their
  messages, after you sign in in the browser. It only reads. Your workplace
  may not allow it. (`docs/teams.md`)
- **Outlook mail and calendar**: tick "Read my Outlook mail and calendar" in
  Settings and the model can list, search and read your mail and see your
  calendar in classic Outlook, in that workspace. It only reads: nothing is
  sent, answered, moved, deleted or marked read. It's also an MCP
  server other AI tools can use (`little-guy-mail.exe`). (`docs/mail.md`)
- **Notes in a folder**: turn it on in Settings and Little Guy keeps Markdown
  files of what's been happening, what needs you and what it has learned,
  laid out so that you and any AI can use them. `/notes` shows what needs
  you. (`docs/notes.md`)
- **The web, your files and GitHub Actions**: `/watch gh owner/repo then get
  files` waits for a run to finish and saves what it made in Downloads, and
  `/get <address>` saves a file from the web. The model can open pages and
  files too, if you let it: `/reach`. (`docs/reach.md`)
- Starts faster: the pictures are read several at a time.
- If another app already has Ctrl+Alt+Space, Ctrl+Alt+Shift+Space opens the
  chat. It says so once, not at every start.
- The chat keeps its latest 150 or so messages on screen, so it stays quick
  to resize after a long day. The rest are saved as before.
- Left running for days, it still makes its daily backup and unlocks the
  season's things.
- Fixed: a reminder or job that came due while a message box was open could
  stop all later ones until a restart.
- Fixed: `/digest` listed a repository twice if its parent folder was listed
  too.
- Fixed: in Settings, clicking a cheat code's name rather than its box
  moved the tick but left the code on.
- **Cheat codes**: type one at the bottom of Settings. Sixteen to find:
  silly effects, secret things to wear, and free XP. (`docs/cheats.md` has
  them all.)
- **Every message earns XP**, and work earns more: opening a pull request or
  merging one 20, a review 15, a ticket 8, a comment 4, a commit 5, and so
  on, from what Little Guy does for you in Jira, GitHub and the like. It
  floats up as "+1"s, one for each point, like in an old game.
- **Bigger text**: Ctrl and + or - in the chat, or Settings (Companion), up
  to 200%; it starts at Windows' own text size. Drag the chat's edges to
  resize it. Ctrl+0 puts both back.
- Fixed: saving Settings turned off "Launch at Windows login", and the box
  for it couldn't be ticked.
- **Two circles at the top of the chat**: your level and how close the next
  one is, and how full the model's context is. Click one for more
  (`/xp`, `/context`).
- **75 achievements** (there were 12), in bronze, silver, gold and platinum,
  worth XP themselves. `/achievements` shows how close the next ones are;
  some are secret. Ones already earned are given at the next start.
- **Daily quests**: three small ones a day, `/quests`. And every level has a
  rank, a weekend off no longer ends a streak, and there are six new things
  to wear.
- **42 new things to wear**, 54 in all: capes, wings, a jetpack, a crown, a
  traffic cone, shades, a tuxedo, a bag of swag, and things for Halloween,
  Christmas, Hanukkah, Valentine's, spring and summer. There is a new spot
  to wear them, the back. Four are free from the start; the rest come with
  levels, achievements and seasons, and anything already earned unlocks by
  itself.
- **The wardrobe window has tabs**, one per spot, and "Surprise me", which
  picks an outfit. `/surprise` does it from the chat.
- **Outfits**: `/outfit save movie night` keeps the look, `/outfit movie
  night` puts it back on.
- **Commands as you type**: `/` in the chat offers the commands. Up and Down
  choose, Tab takes one.
- **Reminders**: `/remind 10m check the oven`, `/remind 3pm call Sam`. They
  outlast a restart.
- Ctrl+Shift+C copies the last answer and Ctrl+N starts a new chat.
- For fun: `/dance`, `/roll 2d6`, `/flip`, `/pick pizza, tacos or sushi` and
  `/8ball`.
- Hats and wings show whole on the desktop instead of being cut off at the
  edge of the character, and the chat opens above a tall hat.
- Fixed: the ugly Christmas sweater could not be worn. The database refused
  anything on the body.
- **Up arrow in the chat** brings back what you sent before, to edit and send
  again; Down comes forward to what you were typing. It remembers the last 50
  messages, per workspace.
- **The wardrobe is a window**: `/wardrobe`, or "Wardrobe..." in the tray
  menu, shows the character and everything there is to wear. Click to put
  something on or take it off; locked items say how to get them.
  `/wardrobe list` is the list in words.
- Settings scrolls cleanly. The controls used to move one at a time, so on
  some screens and mice they lagged behind the page and left pieces of each
  other in the wrong place; now the page moves as one, about three times
  faster. The wheel over the profile list no longer changes the profile.
- Five helpers ([docs/helpers.md](docs/helpers.md)):
  - **Chat hotkey**: Ctrl+Alt+Space opens the chat from any app (pressed
    again, it closes it). Change it or turn it off in Settings (Companion).
  - **`/watch`**: tells you when a running program exits (`/watch cargo`,
    `/watch pid 1234`) or a log shows a line or stops growing
    (`/watch C:\builds\out.log until Finished`), with a note, a tray
    notification and the character's notify or error reaction.
  - **`/focus 25 [label]`**: a focus session. The character works alongside
    you, notifications wait, and at the end it celebrates and logs the
    session in the journal.
  - **`/digest`**: today's git commits (from folders added with
    `/digest add`), finished tasks and journal; `/digest save` keeps it in
    the journal, and a job can do that every evening
    (`/job add every weekday at 17:30 : /digest save`).
  - **`/clip`**: ask the model about the clipboard, or make it a task, a
    memory or a journal entry. Screenshots (Win+Shift+S) work with models
    marked "Supports images" (new checkbox in Settings).
- Settings picks the character from a grid of portrait tiles instead of a
  drop-down, like a game's character select: the chosen one has a check
  badge and plays its idle animation (it stays still with reduced motion on), and
  its greeting shows below. Click a tile, or Tab to the grid and use the
  arrow keys.
- Tool calls that only read data now run without asking by default ("Let
  it read without asking" is on for every server, and a read name or the
  server's read-only mark is enough); writes, deletes and unclear tools
  still ask. Untick the setting for a server to make its reads ask too.
- The character no longer stays "sweating" after something goes wrong: the
  error reaction plays once and clears (within 4 s at most). Before, it
  stayed on until restart after any failed command, even a typo.
- Easier approvals. Approval cards and script replies have buttons
  (Approve, Deny, Approve and run, Run it now) that send the same command
  you could type; a button names its card or the script's fingerprint, so a
  stale one can't approve something newer. A tool call that only reads data
  can be **always allowed** from its card (`/approve always`), which adds
  the tool to the server's `always_allow`; writes and deletes still ask
  every time. `/script approve <n> run` approves and runs in one step, and
  scripts start in Little Guy's own `scripts` folder when no approved
  folders are set.
- Cruiser pack (`cruiser`, all 12 animations): a boxy 1990s turbo-diesel
  4x4 on big all-terrain tyres with a roof-rack basket, front-on. The
  headlights are its eyes (paint-coloured eyelids blink, high beams flash
  on a notification, `^ ^` glows when happy), a sunshade goes up when it
  sleeps, the engine starts with a puff of diesel smoke when it wakes, the
  wipers sweep while it works, it overheats in a cloud of steam on an error,
  rock-crawls with a tyre in the air when it dances and droops its wheels
  when picked up. Hats ride in the roof rack; it has its own glasses
  (around the headlights) and sweater (a knit bonnet cover). Original art,
  no maker's badge; preview in `docs/art-preview-cruiser.png`.
- Rob pack (`rob`, all 12 animations): a friendly little robot with a big
  steel head, a dark visor with LED eyes and an LED smile that change shape
  with the mood (`^ ^` happy, red X's on an error), an antenna bulb that
  flashes, dims and droops, bolt ears and a glowing core; original art,
  preview in `docs/art-preview-rob.png`. Every wardrobe item fits (a sweater
  drawing of its own).
- `/treat` (or `/treat a biscuit`): give the character a treat for a job well
  done. It celebrates, thanks you in its own words (a new `treat` personality
  line in every bundled pack) and counts its treats. No XP.
- Kirby pack (`kirby`, all 12 animations): a tricolour Pembroke Welsh corgi
  with big upright ears, a white blaze, the open grin with the tongue out, a
  teal collar with a daisy tag and a black saddle, drawn from a photo of the
  owner's dog, original art; preview in `docs/art-preview-kirby.png`. Every
  wardrobe item fits (neckwear on the collar, a sweater drawing of its own).
- Model server errors show just the server's own message, not the raw JSON
  body; HTTP 502/503/504 say the server is busy or down and to try again.
- Ugly Christmas sweater (winter season): a new `body` slot, worn under a
  scarf or bow tie, drawn for each bundled character. Items can list
  `in_front` colours per pack (outline, laptop, tusks) that stay on top.
- Phase 5 in the app: MCP servers bound to the open workspace add their tools
  to the chat (connected in the background at start and on `/ws`). A tool
  call that needs approval shows a card in the chat (server, tool, preview,
  what approving means, the exact arguments) and waits; `/approve` runs it
  once with exactly those arguments, `/deny`, Stop or five minutes refuse it.
  Settings gains, per web server, "Use in the <name> workspace", "Let it
  read without asking" and **Sign in with browser...** / **Sign out** (opens
  the server's own sign-in page; only http/https links are opened). Removing
  a server deletes its sign-in. Approvals left open by a crash are marked
  expired at start. MCP servers are stopped before the model client on exit.
  Checked on a test copy against the mock stdio server and a stand-in model.
- Phase 5 (`crates/mcp`): Streamable HTTP and stdio transports, OAuth sign-in
  with PKCE (S256 only) and tokens in Credential Manager, per-workspace
  binding, tool classification and a policy that asks before any write,
  single-use approvals bound to the exact arguments, untrusted-data labels
  on results, and an audit trail (`approvals`, `mcp_calls`). See docs/mcp.md
  and docs/mcp-auth.md.
- Phase 6 (`crates/jobs`): plain-English schedules with time zones and DST
  rules, missed-run policies, claimed runs with a concurrency limit and
  backoff; built-in, prompt and script actions; `/jobs` and `/scripts`; model
  tools that only propose. Scripts need approval of their exact content and
  run windowless in approved folders (`[scripts] approved_dirs`) with a
  minimal environment, a timeout, output caps and a Job Object. In the app:
  one timer for the next due run, a fresh look after sleep or a clock change,
  results in the tray and the chat, and "Pause scheduled jobs" in the tray.
  See docs/scheduler.md and docs/scripts.md.
- Phase 7 (`crates/rewards`): deduplicated XP, a gentle level curve, 12
  achievements, 11 original pixel-art items (some seasonal) worn per
  character, `/xp`, `/wardrobe`, `/wear`, `/unwear`, `/achievements`; a dance
  on level-up; packs imported from a folder or .zip (tray: Character >
  Import character (.zip)...) through a staging folder that refuses path
  tricks, links and zip bombs. See docs/gamification.md.
- Phase 8: per-user Inno Setup installer (no admin), launch at login, daily
  database backups and `--restore`, `--forget-credentials`, UI Automation for
  the chat bubble (screen readers hear new replies), Windows' animation
  setting followed, idle cost measured (docs/performance.md), user guide.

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
