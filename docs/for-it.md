# Little Guy: notes for IT and security review

Little Guy is an open-source desktop companion for Windows: a small animated
character with a chat window, tasks and notes, and an optional chat model.
This page lists what it installs, what it runs and where it connects, so
a security team can decide whether to allow it. If your endpoint protection
blocked it, please send this page to your IT department rather than trying
to get around the block.

- Source: https://github.com/jessiepullaro414/LittleGuy (Rust, MIT licence)
- Releases: https://github.com/jessiepullaro414/LittleGuy/releases, built on
  GitHub Actions from the tagged commit by `.github/workflows/release.yml`.
  GitHub shows each release file's SHA-256 next to it.
- **Not code-signed yet.** The publisher shows as unknown, which is a common
  reason for a block. Checking the SHA-256 against the release page is the
  way to confirm a file is the published one.

## What the installer does

An Inno Setup installer, **per user, no admin rights**:

| What | Where |
|---|---|
| Programs | `%LOCALAPPDATA%\Programs\Little Guy\` |
| Data (SQLite database, logs, settings `config.toml`) | `%LOCALAPPDATA%\LittleGuy\` |
| Start menu shortcut | the user's Start menu |
| Start at sign-in (only if ticked in the installer) | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value `LittleGuy` |
| Secrets (model API keys, sign-ins, a calendar link) | Windows Credential Manager, names starting `LittleGuy/` |

Nothing goes in `Program Files`, `HKLM`, services, drivers or scheduled
tasks. Uninstalling from Settings > Apps removes the programs, and offers to
remove the data.

## The programs

| File | What it is |
|---|---|
| `little-guy.exe` | The app: the character, chat, Settings, tray icon. One copy per user (mutex `Local\LittleGuy.SingleInstance`). |
| `little-guy-mail.exe` | Only started when the user turns on "Read my Outlook mail and calendar". Talks to the user's own classic Outlook through COM (`Outlook.Application`) and **only reads**: list, search and read mail, list calendar entries. It never sends, moves or deletes. It speaks the Model Context Protocol over its standard input and output to `little-guy.exe`, and makes no network connections itself. |
| `little-guy-teams.exe` | Experimental, only started when the user turns on Teams chats. Reads the user's own Teams chats through Microsoft Graph with an app registration the user (or IT) creates, delegated `Chat.Read` and `User.Read` only. To sign in it opens Microsoft's sign-in page in the browser and listens on `127.0.0.1` / `::1` on a random port for the sign-in redirect, for at most 5 minutes. |

Endpoint tools may notice that `little-guy-mail.exe` automates Outlook from
another process. That is its whole job and it is read-only; the source is
`crates/mail` in the repository.

## Network connections

None by default except the update check. All others are only what the user
sets up:

| To | When |
|---|---|
| `api.github.com`, `github.com` (and GitHub's download hosts it redirects to, under `githubusercontent.com`) | The update check, at most once a day (can be turned off in Settings), and downloading an update when the user asks for it. |
| The chat model's address (often `localhost`) | When the user chats, if they set up a model. |
| Tool servers, Jira, GitHub | Only those the user adds in Settings. |
| `login.microsoftonline.com`, `graph.microsoft.com` | Only with Teams chats turned on. |
| A calendar link | Only if the user gives one. |
| Web pages and files | Only when the user asks (`/get`, or the model opening a page the user allowed). |

Every connection is HTTPS with the certificate checked. Plain `http://` is
refused except to the same computer, or to a private-network address the
user explicitly allows (a model server on the home or office network).
There is no telemetry.

## Behaviour a security tool may flag

- **Window pictures.** When the user presses the screen hotkey
  (Ctrl+Alt+Shift+S by default, can be turned off in Settings) or types
  `/screen`, Little Guy takes a picture of one window (`PrintWindow`, or a
  screen copy of that window's area) to send to the user's chat model. If
  that model doesn't take pictures, Windows' own OCR (`Windows.Media.Ocr`)
  reads the text in it on the computer. Nothing is captured in the
  background.
- **Dropped files.** A file dropped on Little Guy is read (text, office
  documents, spreadsheets, slides, PDF, email, ebooks, zip listings or a
  picture) and sent to the user's chat model with their next message.
  Documents are read by a child copy of the app,
  `little-guy.exe --read-file <path>`, started without a window at below-normal
  priority; it prints the text on a pipe and exits, and is killed after 30
  seconds. That keeps a damaged file from crashing the app. A security tool
  will see little-guy.exe start little-guy.exe each time a document is
  dropped.

- **Updates.** When the user chooses to install an update, Little Guy
  downloads the installer from the GitHub release, checks its SHA-256
  against the one GitHub lists, removes the "downloaded from the internet"
  mark so the silent install is not interrupted, then runs it with
  `/SILENT` (Inno Setup's progress window shows) after the app closes. Turning off "Check for updates once a
  day" stops all of this; IT can then hand out new versions themselves.
- **Scripts.** The user can save PowerShell or Python scripts in Little Guy
  and run them, by hand or on a schedule. They run as the user, only after
  the user approves the exact text, and are not sandboxed.
- **Reading the clipboard and opening files** happen only when the user asks.

## Checking a copy

The SHA-256 of an installer:

```powershell
Get-FileHash .\LittleGuy-Setup-0.1.4.exe -Algorithm SHA256
```

It should match the one on the release page. For 0.1.4 that is
`84d93a1c6c90ec6fed8e088532bbaec1c74a0fbc42d528889689b32b7f96f4c5`.
