# ADR 0009: the notes folder

Accepted 2026-12-11.

## Context

The owner asked for a folder of Markdown files, set up the way AI tools like
it, with what has been happening and what they might need to care about.

## Decision

- **Files for reading, the database for truth.** Tasks, the journal and
  memories stay in SQLite; the pages show them in marked parts that are
  rewritten. What is learned from chats lives only in the files, where the
  user can correct it.
- **An index, then a file for each topic.** A model is given the index and
  what needs the user, and opens the rest when it needs to. The whole folder
  in every prompt would not fit a small local model, and one long file would
  have to be read whole.
- **`AGENTS.md` at the top** (with a `CLAUDE.md` that points to it), because
  that is where AI tools look first.
- **A folder for each workspace**, since workspaces are kept apart.
- **The app does what it can without the model.** The model only writes up
  chats, in one request once the chat is quiet, with no tools: it answers in
  labelled lines that the app files. Small models manage that where they fail
  at calling a tool at the right time. Sending a message cancels it, so a
  local model with one slot isn't kept busy.
- **No approval cards** for the two notes tools. They reach one folder, which
  the user turned on for this, and they can't delete; a replaced note is kept
  in `archive`.

## Consequences

- Text the model reads (a web page, a ticket) could end up in a note, and so
  in later prompts. The notes are given to it as JSON labelled as data, each
  line is capped, and what the model may *do* is still decided by the approval
  gate. The user can see and delete anything in there.
- About 250 tokens of tool descriptions, and up to 600 of notes, in each
  message while it is on. Nothing while it is off.
- Two copies of Little Guy with the same folder (on two PCs, through a synced
  drive) would both write to it. Nothing breaks, but the marked parts would
  flip between them.
