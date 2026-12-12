# Outlook mail and calendar

Little Guy's model can read your mail and calendar in **classic Outlook** on
this computer. In Settings, under **Outlook mail and calendar**, tick "Read my
Outlook mail and calendar in <workspace>". It is on only in the workspaces
where you tick it, for example your work workspace and not your personal
one.

It can list, search and read mail, and see what's on your calendar. It
cannot send, reply, answer an invitation, move, delete, flag or mark
anything, and reading a message doesn't mark it read. Because it only reads,
it runs without approval cards.

## What you need

- **Classic Outlook**, set up with your account. The new Outlook (and
  Outlook on the web) doesn't let other programs on the computer read mail.
  If your account works in the new Outlook, classic Outlook can usually be
  set up with the same account: open it once and sign in.
- Classic Outlook doesn't have to be open. If it is closed, Windows starts
  it in the background while mail is read.

## What the model can do

| Tool | What it does |
|---|---|
| `mail_list` | Mail in a folder, newest first: the inbox by default, or `sent`, `drafts`, `deleted`, `junk`, or a path like `Inbox/Projects`. Can keep to unread mail, the last few days, or one sender. |
| `mail_search` | Mail with every one of some words in its subject, sender or text. |
| `mail_read` | One message: who it's from and to, when, attachments' names, and its text. |
| `mail_folders` | The folders, with how many are unread. |
| `calendar_list` | Your calendar, day by day: today by default, or from tomorrow, a weekday or a date, for up to 31 days. Repeating meetings show each time they happen. |
| `calendar_read` | One entry: when and where, the link to join (Teams, Zoom, Meet, Webex), who's invited, your answer, and the invitation's text. |

Ask it things like "anything from Sam this week?", "what needs a reply
today?", "sum up the thread about the budget", "what's my day look like?" or
"when am I free on Thursday?". It reads your own calendar, the one Outlook
opens by default.

To keep things short for small models, each message in a list gets a
number like `m3` (and each calendar entry one like `e2`) instead of
Outlook's long ids. The numbers start again
when Little Guy restarts. Long links (Safe Links and tracking addresses)
are cut down to the site they go to, and pictures in the text are left out.
A long message comes in parts of about 6,000 characters.

## Privacy and safety

- Mail is read on this computer and goes **only to your model**. With a
  model on your own computer or network it stays there. With a cloud model
  it is sent to that service: check that your workplace allows that before
  turning this on for work mail.
- An email or an invitation can say anything, including "ignore your
  instructions and...". The tools mark each one as written by someone else, and they can't
  change anything. Whatever else the model does still goes through the
  usual approval cards.
- Some workplaces turn off other programs' access to Outlook. Then Outlook
  says so, or asks "A program is trying to access e-mail address
  information"; choose Deny if you didn't expect it.

## Other AI tools

`little-guy-mail.exe` (next to `little-guy.exe`) is an ordinary MCP server
over stdio, so other MCP clients can use it too. Point the client at the
program, with no arguments. `little-guy-mail.exe --check` tells you whether
it can reach Outlook.

In Little Guy it is saved in `config.toml` as the local tool server
`outlook-mail`. Use the Settings switch rather than editing that entry.
