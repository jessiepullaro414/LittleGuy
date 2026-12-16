# Little Guy user guide

The README covers day-to-day use (clicking, chat, commands, settings). This
page covers installing, keeping your data safe, and accessibility.

## Install

Run `LittleGuy-Setup-<version>.exe`. It installs for your Windows account only
(no administrator prompt) into `%LOCALAPPDATA%\Programs\Little Guy`, adds a
Start menu entry, and offers two options:

- **Start Little Guy when I sign in to Windows** (the same switch as
  "Launch at Windows login" in Settings, which you can change later)
- **Create a desktop shortcut**

The first time Little Guy starts, the chat opens with a short walkthrough:
pick a character, pick a model, and turn on notes. To find a model it asks
the usual ports on your own computer (Ollama 11434, LM Studio 1234,
llama.cpp 8080, Jan 1337, KoboldCpp 5001, vLLM 8000, GPT4All 4891) for their
model list; nothing leaves the computer. An online model is added in
Settings. `/setup` runs the walkthrough again.

Installing a newer version over an older one keeps your data and settings. If
Little Guy is running, setup asks you to close it first. Little Guy also
looks for new versions itself and installs one when you say `/update install`:
see [updates.md](updates.md).

To build the installer yourself: install [Inno Setup 6](https://jrsoftware.org/isinfo.php),
then run `installer\build.ps1`. It builds a release exe and writes
`target\installer\LittleGuy-Setup-<version>.exe`.

The exe is not code-signed, so Windows SmartScreen may warn the first time it
runs. Signing needs a certificate (the plan makes it an organisational
choice); Inno Setup's `SignTool` directive is where it would go.

On a work computer, endpoint protection (CrowdStrike, Defender for Endpoint
and the like) may block it. Don't try to get around that: send your IT team
[for-it.md](for-it.md), which lists what Little Guy installs, runs and
connects to.

## Uninstall

Use **Settings > Apps > Installed apps > Little Guy > Uninstall** (or the
Start menu). Close Little Guy first; the uninstaller checks.

It then asks **"Also delete your Little Guy data?"** The default is **No**,
which keeps everything so a reinstall picks up where you left off. **Yes**
removes the data folder (`%LOCALAPPDATA%\LittleGuy`: settings, chats, tasks,
journal, backups, logs) and deletes every `LittleGuy/...` entry Little Guy
stored in Windows Credential Manager (model keys, tool tokens, sign-ins).

To remove only the stored secrets, without uninstalling:

```powershell
& "$env:LOCALAPPDATA\Programs\Little Guy\little-guy.exe" --forget-credentials
```

## Backups

Once a day, the first time Little Guy starts that day, it copies its database
to `%LOCALAPPDATA%\LittleGuy\backups\littleguy-YYYY-MM-DD.db` in the
background. It keeps the 7 newest copies. Backups never contain API keys or
tokens, because those live in Credential Manager, not the database.

To restore one, close Little Guy and run:

```powershell
& "$env:LOCALAPPDATA\Programs\Little Guy\little-guy.exe" --restore "$env:LOCALAPPDATA\LittleGuy\backups\littleguy-2026-12-09.db"
```

Restore first checks that the file is a Little Guy database it can open. Then
it saves your current database as `backups\pre-restore-<date-time>.db` and puts
the backup in its place, so a restore can itself be undone the same way.

## Accessibility

- **Screen readers** (Narrator, NVDA, JAWS): the chat bubble exposes each
  message as text ("You: ..." / "Little Guy: ..."), in order and with its
  position on screen, and the input box is a named edit field ("Message
  Little Guy"). A finished reply, and each tool note, is announced as it
  arrives, so you hear it without moving focus.
- **Keyboard**: Enter sends, Shift+Enter makes a new line, Up brings back
  what you sent before (to edit and send again) and Down comes forward to
  what you were typing, Esc closes the bubble, and Tab moves through the settings window (in the character
  grid, the arrow keys pick a character). The bubble's own
  buttons (Stop, the gear) are mouse-only for now; Settings is also in the
  tray menu (Win+B, then arrow to the icon and press the menu key).
- **Reduced motion** (tray menu) keeps the character still apart from small
  idle changes. Until you use that switch, Little Guy follows Windows'
  "Animation effects" setting (Accessibility > Visual effects).
- **Quiet mode** (tray menu) stops anything Little Guy would start on its own.
- **Text size**: Ctrl and + or - in the chat (or Ctrl and the mouse wheel,
  `/text 150`, or Settings, Companion) makes the text and everything around
  it up to twice as big, in the chat, Settings and the wardrobe. At first it
  follows Windows' own text size (Settings > Accessibility > Text size).
- **Chat size**: drag the chat's edges that face away from the character, or
  the corner with the two little lines. Ctrl+0 puts both sizes back.
- Text follows the display's scaling (DPI), and the bubble's colours follow
  Windows' light or dark app mode.

## Tool servers, jobs and the wardrobe

- **Tool servers** ([mcp.md](mcp.md)): add a web server in Settings, tick
  "Enabled" and "Use in the ... workspace", Save, then **Sign in with
  browser...** if it uses a sign-in. Tools that only read data run without
  asking. When the model wants to change something, the chat shows what it
  would send; click **Approve** or **Deny** (or type `/approve` / `/deny`).
- **Jobs** ([scheduler.md](scheduler.md)): `/jobs` lists them; the model can
  propose one and you confirm it. "Pause scheduled jobs" in the tray stops
  them all.
- **Scripts** ([scripts.md](scripts.md)): `/script add powershell <name>`
  with the script on the next lines, then click **Approve and run**. They run
  only after you approve that exact version, in Little Guy's `scripts`
  folder (or the folders in `[scripts] approved_dirs` in `config.toml`).
- **Your own pet** ([character-packs.md](character-packs.md#making-a-character-from-a-picture)):
  `/make` (or Character > "Make one from a picture..." in the tray menu)
  opens a window: choose a picture of your pet, give it a name, pick Small or
  Big, and watch every animation before you click **Make it**. It becomes a
  character like any other, ready to dress up.
- **Wardrobe** ([gamification.md](gamification.md)): `/wardrobe` (or
  "Wardrobe..." in the tray menu) opens a window with everything there is to
  wear. Click something to put it on, click it again to take it off; the
  character on your desktop changes at once. `/wear` and `/unwear` do the
  same from the chat. "Surprise me" picks an outfit for you, and `/outfit
  save <name>` keeps a look to put on again.
- **Cheat codes**: at the bottom of Settings there is a box to type one in.
  Try a few. ([cheats.md](cheats.md) gives them all away.)
- **Treats**: `/treat` (or `/treat a biscuit`) when Little Guy did a good job:
  it celebrates and thanks you in its own words.
  Tray > Character > Import character (.zip)... adds a character pack.

## Helpers

See [helpers.md](helpers.md).

- **Ctrl+Alt+Space** opens the chat from any app (Settings, Companion, "Chat
  hotkey" changes it). If another app has it, **Ctrl+Alt+Shift+Space** does.
- Type `/` in the chat for the commands (Up and Down choose, Tab takes one).
  Up and Down otherwise bring back what you sent before. Ctrl+Shift+C copies
  the last answer, Ctrl+N starts a new chat.
- `/remind 10m check the oven`, `/remind 3pm call Sam`: a reminder, even if
  Little Guy is restarted before then. `/remind` lists them.
- For fun: `/dance`, `/roll 2d6`, `/flip`, `/pick pizza, tacos or sushi`,
  `/8ball will it work?`.
- `/watch cargo` (a running program) or `/watch C:\builds\out.log until
  Finished` (a log): Little Guy tells you when it's done, and looks worried
  if it failed.
- `/watch gh owner/repo then get files`: waits for a GitHub Actions run and
  saves what it made in Downloads. `/get <address>` saves a file from the web.
- `/focus 25 write the report`: a focus session. Notifications wait, the
  character works with you, and it goes in the journal when the time is up.
- `/digest`: today's commits, finished tasks and journal. `/digest add
  C:\code` adds a folder of git repositories; `/digest save` keeps it.
- `/clip`: what's on the clipboard, with buttons to make it a task, a memory
  or a journal entry. `/clip what does this mean?` asks the model. For a
  screenshot, snip with Win+Shift+S first; the model's profile needs
  "Supports images" ticked.
- **Drop a file** (text, Word, Excel, PowerPoint, PDF, email, ebook, a
  zip's list or a picture; the full list is in docs/helpers.md) on the character or the
  chat, then ask about it. **Ctrl+Alt+Shift+S** does the same with a
  picture of the window you're in (`/screen` from the chat). A model without
  pictures gets the text Windows reads in it. `/detach` drops it.
- `/remember Sam owns the build box` keeps a fact in every chat in this
  workspace. Settings, Memories, lists them, to pin or forget.

## The web and your files

See [reach.md](reach.md). The model can open web pages and read and write
files, and asks first. **Always allow** on a card stops it asking about that
site or folder; saving and writing ask every time. `/reach` shows what is
allowed, and `/reach web off` and `/reach files off` turn it off. Files that
hold passwords or keys are never opened.

## Notes

See [notes.md](notes.md). Tick "Keep notes in a folder" in Settings and Little
Guy keeps Markdown files of what's been happening, what needs you, and what
it has learned. `/notes` shows what needs you and `/notes open` opens the
folder. Edit anything in there: it only rewrites the parts that are marked.

## Calendar

See [calendar.md](calendar.md). In Settings, under Calendar, give your
calendar's ICS link (from Outlook's "Publish a calendar" or Google's "Secret
address in iCal format") or an .ics file, and tick "Show my meetings".
`/meetings` lists today's, `/meetings join` opens the next one's Teams, Zoom
or Meet link, `/agenda` starts with them, and a nudge comes 5 minutes before
each. The link is kept in Credential Manager: anyone with it can read the
calendar.

## Privacy, in one paragraph

Everything stays on your PC except what you send to the model endpoint and
tool servers you configure, and the addresses of the web pages and files you
let it open, and the calendar link you give it. The notes folder, if you turn it on, is plain files. Secrets go to Windows Credential Manager, never to
`config.toml`, the database, logs or backups. Logs redact keys and tokens. The
threat model is in [threat-model.md](threat-model.md).
