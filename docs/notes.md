# The notes folder

Little Guy can keep a folder of Markdown files: what has been happening, what
needs you, and what it has learned. You can read and edit them in anything
(Notepad, Obsidian, VS Code), and so can other AI tools.

It is off until you turn it on: Settings, **Notes**, "Keep notes in a
folder", or `/notes on`. They go in `Little Guy` in your user folder unless
you choose another. (Not in Documents, which OneDrive may copy to the
internet.) Choosing another folder later doesn't move what is there.

## What is in it

```text
Little Guy\
  AGENTS.md            how the folder works, for any AI (CLAUDE.md points to it)
  General\             one folder for each workspace
    NOW.md             what needs you
    INDEX.md           a line about each note
    MEMORY.md          what /remember keeps
    daily\2026-12-11.md   what happened that day
    projects\  people\  notes\   a file for each topic
    archive\           notes as they were before they were replaced
```

It is laid out for an AI to use without reading all of it: `NOW.md` and
`INDEX.md` are short, and say which of the rest to open.

- **`NOW.md`** has a list of heads-ups with a box for each, and what is
  overdue, due or waiting. Tick a box, or delete its line, when it's dealt
  with. A ticked one moves to that day's page.
- **The days' pages** have what happened (chats, reminders, jobs, what
  `/watch` saw), and the tasks done and journal entries.
- **Topics** are kept for good, a file for each project, person or subject.

The files are yours. Little Guy rewrites only `INDEX.md`, `MEMORY.md`, and
the parts of other pages between `<!-- little-guy: ... -->` and
`<!-- /little-guy -->`. It adds lines to the rest, and never deletes a file.

## How it is kept up

**By the app, with no model:** a few seconds after something changes, the
pages it knows about (tasks, journal, memories, events) are brought up to
date. A page that wouldn't change isn't written.

**By the model:**

- When a chat has been quiet for 5 minutes, the model is asked once what in
  it is worth keeping, and Little Guy files the answer. Short chats wait until
  there is more. Untick "Let the model write up each chat" to stop this (it
  costs a request to your model each time). `/notes update` asks for it now.
- In a chat, a model with tools can open and write notes by itself
  (`notes_read`, `notes_write`). These reach nothing outside the workspace's
  own folder, and can't delete. No card is shown: turning notes on is the yes.
- The heads-ups, the latest events and the list of notes go with each message,
  in at most 2,400 characters, so it knows what is there.

Chats from before you turned notes on aren't written up.

## `/notes`

| Type | What it does |
|---|---|
| `/notes` | Shows what needs you. |
| `/notes open` | Opens the folder. |
| `/notes today` | Shows today's page. |
| `/notes add call Sam by Friday` | Adds a heads-up. |
| `/notes done 1` | Takes one off the list. |
| `/notes update` | Writes up the chat now. |
| `/notes on` · `/notes off` | Starts and stops. What is there stays. |

## Privacy

They are plain files. Anyone who can open the folder can read them, and if it
is in a folder that is synced or backed up, so are they. What looks like a
password or a key is taken out before anything is written, but that can miss
one.

What is in the notes goes to your model with your messages, like the chat
itself.

The code is `crates/notes` (the pages) and `crates/desktop/src/notes.rs` (the
rest). Why it is like this is in [ADR 0009](adr/0009-notes-folder.md).
