# Teams chats (experimental)

> **Experimental: use at your own risk.** It hasn't been tried against a real
> workplace yet, Microsoft may change what it allows, and your workplace may
> not allow it at all. Check your workplace's rules before using it with work
> chats.

Little Guy's model can read your Teams chats: one-to-one chats, group chats
and meeting chats. It reads through Microsoft Graph, after you sign in to
Microsoft in the browser. Teams has no way for programs on the computer to
read it the way classic Outlook does, so this is the only way in.

It only reads. It cannot send, reply, edit, react, or mark anything as
read. Channel posts in teams aren't included, because reading them always
needs an IT admin's approval.

## Setting it up

You need your own **app registration** at Microsoft: it is what you sign in
to. It takes about five minutes.

1. Open the Microsoft Entra admin center (entra.microsoft.com) or the Azure
   portal and sign in with your work account. Go to **App registrations**,
   then **New registration**.
   - Name: anything, for example "Little Guy Teams reader".
   - Supported account types: **Accounts in this organizational directory
     only**.
   - Redirect URI: choose **Public client/native (mobile & desktop)** and
     type `http://localhost`.
   - Click **Register**.
2. In the new app's **API permissions**, click **Add a permission**, then
   **Microsoft Graph**, then **Delegated permissions**. Add `Chat.Read` and
   `User.Read` (`offline_access` is asked for at sign-in). Nothing that says
   "Application permissions" is needed.
3. Copy the **Application (client) ID** and the **Directory (tenant) ID**
   from the app's Overview page.
4. In Little Guy, open Settings and find **Teams chats (experimental)**.
   Paste the first into **App (client) ID** and the second into
   **Directory**. Your company's domain works in Directory too. Leave it
   empty only if you registered the app for any organization's accounts.
   Tick "Read my Teams chats in <workspace>" and Save.
5. Ask something like "anything new in Teams?". The first time, a browser
   window opens with Microsoft's sign-in. Sign in, agree to what it asks,
   and ask again.

If your workplace doesn't let you register apps, or Microsoft says an admin
has to approve the app, that is your IT department's call. Show them this
page: the app asks only for `Chat.Read`, `User.Read` and `offline_access`,
and only for your own chats.

## What the model can do

| Tool | What it does |
|---|---|
| `teams_chats` | Your chats, most recently active first, with who's in each, the last message, and whether it's unread. |
| `teams_messages` | The latest messages of one chat (up to 50), oldest first, with files and cards named. |

Each chat gets a short number like `c2` instead of Microsoft's long ids. The
numbers start again when Little Guy restarts.

## Privacy and safety

- Chats go **only to your model**. With a cloud model they leave the
  computer. Check that your workplace allows that.
- Anyone in a chat can write anything, including text meant to fool the
  model. The messages are marked as written by other people, and the tools
  can't change anything. Whatever else the model does still goes through
  the usual approval cards.
- The sign-in is kept in Windows Credential Manager, under
  `LittleGuy/mcp/teams-chats/oauth`. Little Guy deletes it when you untick
  Teams in every workspace. `little-guy-teams.exe --sign-out` deletes it as
  well, and so does removing Little Guy's data when you uninstall.
- The app registration is yours. Deleting it in the portal stops all of
  this for good.
