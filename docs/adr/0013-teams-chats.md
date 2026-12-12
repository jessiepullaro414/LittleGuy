# ADR 0013: reading Teams chats (experimental)

Accepted 2026-12-12.

## Context

After the Outlook reader, the owner asked whether Little Guy could read Teams
messages too, and chose to have it built and marked "Experimental: use at
your own risk".

## Decision

- **Microsoft Graph with the user's own app registration.** Teams has no
  local interface like Outlook's COM, Teams' own files on disk are fragile
  and probably against workplace policy, and Microsoft has closed the copy
  of chats kept in the mailbox to other programs. Graph is the supported way
  in. Shipping a shared app id would make the project answerable for every
  workplace's consent, so the user registers their own.
- **Chats only, read only.** `Chat.Read`, `User.Read` and `offline_access`
  are delegated permissions that a workplace can let users grant themselves.
  Channel posts need `ChannelMessage.Read.All`, which always needs an admin,
  so they are left out. Two tools: list chats, read one chat.
- **A separate program speaking MCP** (`little-guy-teams.exe`, crate
  `crates/teams`), like the mail reader, and on per workspace through the
  same kind of Settings switch.
- **The program signs in itself.** At the first call without a sign-in it
  opens Microsoft's sign-in page in the browser (authorization code with
  PKCE, redirected to `http://localhost` on a random port, both IPv4 and
  IPv6) and answers at once that the user should sign in and ask again.
  Only one sign-in runs at a time. Tokens go to Credential Manager under
  the server's usual sign-in name, so removing the server deletes them.
- **Marked experimental** in its Settings section, its tools' descriptions,
  the docs and the changelog. It hasn't been tried against a real workplace.
