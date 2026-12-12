# ADR 0011: reading Outlook mail

Accepted 2026-12-12.

## Context

The owner wanted Little Guy to read their work mail. Their work computer has
both classic Outlook and the new Outlook.

## Decision

- **Classic Outlook's object model (COM), not Microsoft Graph.** It needs no
  sign-in, no app registration and no consent from an IT admin, works with
  any account classic Outlook has, and reads what is already on the computer.
  The new Outlook has no such interface; Graph would be the only way in, so
  it waits until someone needs it.
- **A separate program speaking MCP** (`little-guy-mail.exe`, crate
  `crates/mail`), started like any local tool server. COM objects and
  Outlook's own threading stay out of the app, a stuck Outlook can't freeze
  the companion, and other MCP clients can use it too.
- **Read-only, so no approval cards.** There are six tools: list, search
  and read mail, list folders, list and read calendar entries. None of them can change anything, which follows the owner's
  rule that reads run and writes ask. Sending or moving mail, or answering
  an invitation, would be a separate decision, with cards.
- **The calendar from the same program** (added the same day, at the
  owner's request). Calendar filters are written in the computer's own date
  format, as Outlook reads them, and the results are checked again against
  the window.
- **On per workspace.** The Settings switch adds the open workspace to an
  ordinary `[[mcp_servers]]` entry, so the existing binding, policy, audit
  and process handling apply unchanged.
- **Small answers.** Short numbers instead of Outlook's ids, one line per
  message, long links cut to their site, bodies in parts. Small local models
  pay for every token.
- **Outlook isn't touched until a tool runs.** Starting the server only
  answers `initialize` and `tools/list`, so turning mail on doesn't start
  Outlook or show its setup.
