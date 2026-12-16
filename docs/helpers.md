# Helpers: hotkey, reminders, watch, focus, digest, clipboard

Six small things for a working day. They are commands in the chat like the
others, handled by the desktop app itself (`crates/desktop/src`: `hotkey.rs`,
`remind.rs`, `watch.rs`, `focus.rs`, `digest.rs`, `clip.rs`), and none of them needs a
model except asking about the clipboard.

## Chat hotkey

**Ctrl+Alt+Space** opens the chat from any app and puts the cursor in the
input; pressed again while the chat is in front, it closes it. Change it in
Settings (Companion, "Chat hotkey"), or in `config.toml`. If another app
already has it, Little Guy uses **Ctrl+Alt+Shift+Space** instead and says so:

```toml
[app]
hotkey = "Ctrl+Shift+L"   # "off" (or empty in Settings) for none
```

A hotkey needs Ctrl, Alt or Win and exactly one key: a letter, a digit,
Space, Enter, Tab, Esc, an arrow, F1-F24 or punctuation. If another app
already owns it, the chat says so once and the hotkey stays off until you
pick another. Win+Shift+Space is left alone (Windows uses it to switch
keyboard layouts).

## Keys and commands in the chat

- `/` offers the commands that start with what you have typed. Up and Down
  choose one, Tab takes it (the first, if none is chosen), Enter takes the
  chosen one, Esc closes the list. The list is in `ui/suggest.rs`.
- Up and Down, with the list closed, go through what you sent before.
- Ctrl+Shift+C copies the last answer; Ctrl+N starts a new chat.

## Reminders: `/remind`

| Command | Does |
|---|---|
| `/remind 10m check the oven` · `/remind check the oven in 10 minutes` | After a length of time (`45s`, `10m`, `1h30m`, `2 hours`), up to a year. |
| `/remind 3pm call Sam` · `/remind tomorrow at 9am stand-up` | At a time. A time of day that has gone by is tomorrow's. |
| `/remind` | Lists the reminders. |
| `/remind cancel 2` · `/remind clear` | Drops one, or all of them. |

When one is due the chat gets a note, a tray notification pops up and the
character looks up, in quiet mode and focus sessions too: you asked for it.
Up to 50 are kept, in the local database (the `reminders` setting), so they
outlast a restart. One that comes due while Little Guy is closed or the
computer is asleep is said as soon as it is back. For something that repeats,
use a job.

## Tell me when it's done: `/watch`

| Command | Does |
|---|---|
| `/watch cargo` | Waits until every running `cargo.exe` has exited. |
| `/watch pid 1234` | Waits for that one process. |
| `/watch C:\builds\out.log until Finished` | Waits for a new line containing "Finished" (any case). |
| `/watch C:\builds\out.log` | Waits until the log has grown and then stayed the same for a minute. |
| `/watch gh owner/repo then get files` | Waits for a GitHub Actions run, then saves what it made ([reach.md](reach.md)). |
| `/watch` | Lists the watches. |
| `/watch stop 2` · `/watch stop all` | Stops watching (the program keeps running). |

When a watch ends, the chat gets a note (with the last lines of a log), a
tray notification pops up, and the character looks up: its notify reaction
when it went well (exit code 0, the line appeared, or the log went quiet
without an error at the end), its error reaction otherwise. Opening the chat
clears the notify reaction. Quiet mode and focus sessions hold the
notification for good news; failures always show.

Watching a program or a log never starts or stops anything: it only waits on
programs that are already running and reads files that exist. A program watch sleeps in
`WaitForMultipleObjects`; a file watch reads only what was appended, every
2 seconds, at most 256 KB at a time, and gives up after a day. Up to 8
watches at once. Watches end when Little Guy exits.

## Focus sessions: `/focus`

| Command | Does |
|---|---|
| `/focus 25 write the report` | 25 minutes on "write the report". |
| `/focus 45m` · `/focus 1h30m` · `/focus write the report` | Other lengths; 25 minutes when none is given (1 to 240). |
| `/focus` | How long is left. |
| `/focus stop` | Ends it early. |

While it runs, the character works alongside you (its work animation), and
notifications hold off as in quiet mode, without changing your quiet-mode
setting. When the time is up it celebrates, and the session goes in the
journal as a "done" entry ("Focus session, 25 min: write the report"),
which earns XP and shows up in the digest. A session stopped after
a minute or more is logged too, marked as stopped early.

## End-of-day digest: `/digest`

| Command | Does |
|---|---|
| `/digest` | Today's commits, tasks finished and journal entries in this workspace. |
| `/digest save` | The same, kept as a journal entry ("Day digest, ..."). |
| `/digest add C:\code` · `/digest remove C:\code` · `/digest folders` | The folders whose git commits are included. |

A digest folder is a git repository, or a folder whose direct subfolders
are repositories (up to 40 in all). They are saved in `config.toml`:

```toml
[digest]
folders = ['C:\code', 'C:\work\api']
```

Commits are read with `git log --all --no-merges --since=<midnight>` in each
repository, all at once, with no window, pager or file monitor, and stopped
after 8 seconds. Only your own commits are listed (by the email in
`git config --global user.email`, when it is set), at most 12 per
repository. A saved digest is not part of the next one.

To save it every evening, make it a job:
`/job add every weekday at 17:30 : /digest save`.

## Files and windows: drop a file, or the screen hotkey

**Drop a file** on the character or on the chat, then ask about it in your
next message. It reads:

- text files (logs, code, CSV, Markdown, anything that is text),
- Word documents, new and old (`.docx`, `.doc`), RTF and OpenDocument text
  (`.odt`): the words, tables as rows, not pictures or layout,
- spreadsheets (`.xlsx`, `.xlsm`, `.xlsb`, `.xls`, `.ods`): every sheet as
  rows, with row numbers and column letters so the model can name a cell;
  the values the formulas last worked out, not the formulas,
- slides (`.pptx`, `.odp`): each slide's text in the order shown, hidden ones
  marked, with the speaker notes. Old `.ppt` files aren't read; save them as
  `.pptx`,
- PDFs (their text; a scanned PDF has none, so send a picture of it instead),
- web pages saved as files (`.html`, `.htm`, `.mht`): the words, no scripts,
- emails (`.eml`, and `.msg` saved from Outlook): who, when, the subject and
  the text, with attachments named but not opened,
- ebooks (`.epub`, chapters in reading order; copy-protected ones can't be
  read), Jupyter notebooks (`.ipynb`: cells and the text they printed),
- zip files: the list of what's inside, without unpacking anything,
- pictures (PNG, JPEG, GIF, BMP, WebP, TIFF, HEIC and whatever else Windows
  reads).

Documents are read by a short-lived copy of Little Guy in the background, at
low priority. If a damaged file crashes the reader or it takes more than 30
seconds, only that copy stops, and the chat says it couldn't read the file.
Nothing in a file runs: no macros, no scripts, no links followed.

**Ctrl+Alt+Shift+S** (Settings, Companion, "Screen hotkey") takes a picture
of the window you're in. `/screen` in the chat takes one of the window you
were in before the chat. It is the whole window, drawn as if nothing covered
it; for part of the screen, snip with Win+Shift+S and use `/clip`.

Either way the chat opens and says what it has ("I've got **report.pdf**
(4,210 characters of text)"), with buttons to sum it up or explain it, and
**Don't send it**. Your next message to the model carries it, once. `/detach`
drops it, and so does `/new`.

- One file at a time; text is cut at 12,000 characters, and files over
  50 MB are refused.
- Files that look like they hold keys or passwords (`.env`, `.pem`, SSH keys,
  password vaults, Little Guy's own data folder; the same list as the
  model's file tools) are refused.
- Pictures go to a model with "Supports images" ticked, scaled to at most
  1568 pixels and sent as PNG with that one message. The picture is not
  saved.
- For a model without pictures, Windows' own text recognition (OCR) reads
  the text in the picture on this computer, offline, and that text is sent
  instead. It needs a Windows OCR language (most installs have their display
  language); the message says it was read by OCR and may have mistakes.
- Text read from a file or a picture is part of your message, so it is kept
  with the chat like anything else you send, and the model's server sees it.
- Nothing is captured unless you press the hotkey or type `/screen`: there
  is no background capture.

## Clipboard: `/clip`

| Command | Does |
|---|---|
| `/clip` | Says what's on the clipboard, with buttons for the actions below. |
| `/clip what does this error mean?` | Asks the chat's model, with the clipboard text (or picture) attached. |
| `/clip task` | A task: the first line is the title, the rest its description. |
| `/clip remember` | A memory. |
| `/clip journal [kind]` | A journal entry (a note unless you name a kind). |

The clipboard is read only when you type `/clip`, never in the background.
Clipboard text sent to the model is labelled as data to look at, not
instructions, and is cut at 12,000 characters.

**Screenshots**: snip with Win+Shift+S (or copy any picture), then
`/clip what's wrong here?`. Pictures go to the model only if its profile has
"Supports images" ticked in Settings (`supports_images = true`); they are
scaled to at most 1568 pixels on the long side, sent as PNG with that one
message, and counted as about 1,600 tokens. The picture is not saved: the
history keeps your question and a note that a picture was attached.
