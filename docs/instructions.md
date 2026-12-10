# Instructions (AGENTS.md)

Little Guy sends your standing instructions with every chat message. Put them
in `AGENTS.md` in the data folder (`%LOCALAPPDATA%\LittleGuy\`, or
`LITTLEGUY_HOME`). `agents.md` and `agent.md` also work, in any case; if there
are several, `AGENTS.md` wins. Settings, "Edit instructions...", creates the
file (with hints inside comments) and opens it in Notepad.

- **Where it goes:** one system message: Little Guy's fixed rules first
  (`crates/agent/src/policy.rs`), then a heading saying the user wrote what
  follows, then your file. One message because several chat templates
  (Qwen's among them) reject a second system message.
- **What it can do:** tone, format, names, background about your systems and
  team. **What it can't:** approvals and permissions are enforced by the app's
  code, not by the prompt, so nothing in the file can switch them off.
- **Comments:** anything inside `<!-- ... -->` is removed before sending, so
  notes to yourself cost no tokens. The starter file is all comments and
  sends only its title.
- **Reloading:** the file is checked before each message (one directory read;
  it is re-read only when its name, size or modified time changes). No restart.
- **Limits:** 32 KB, UTF-8 (a BOM is fine). A file that is too big, not UTF-8,
  or does not fit the model's context is not sent, and the chat says why.
  Instructions count against the context budget: older turns are dropped
  first, never your new message.
- **Privacy:** it is your own file, sent to the model you configured; it is
  never logged (the log records only whether instructions were included).

Per-workspace instructions come with workspaces (phase 4).

Code: loader `crates/core/src/instructions.rs`, prompt assembly
`crates/agent/src/policy.rs` and `budget.rs`, wiring `crates/desktop/src/app.rs`.
