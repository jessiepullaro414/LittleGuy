# MCP servers

Little Guy can use tools from [Model Context Protocol](https://modelcontextprotocol.io)
servers: an issue tracker, a code host, a wiki. Each server is an entry in
`config.toml` (or the Settings window). The model can only use a server's
tools in the workspaces you bind it to, and it cannot change anything on a
server without you approving that exact change.

## Adding a server

Remote server (Streamable HTTP):

```toml
[[mcp_servers]]
id = "tracker"                              # lowercase letters, digits, - and _
transport = "streamable_http"
url = "https://mcp.example.invalid/mcp"     # https only (plain http only to this computer)
enabled = true
workspaces = ["general"]                     # workspace ids that may use it
credential_ref = "LittleGuy/mcp/tracker"     # optional pasted token, see "Signing in"
# allow_reads = false                        # make reads ask too, see "What runs without asking"
# always_allow = ["add_comment"]
# deny_tools = ["delete_project"]
# oauth_client_id = "..."                    # only if the server has no app registration
```

Local server (stdio), a program on this computer:

```toml
[[mcp_servers]]
id = "code"
transport = "stdio"
command = ["C:\\Tools\\example-mcp-server.exe", "stdio"]   # program and arguments, never a shell line
enabled = true
workspaces = ["general"]
credential_ref = "LittleGuy/mcp/code"       # a token kept in Credential Manager...
token_env = "EXAMPLE_TOKEN"                 # ...handed to the program in this variable
env = { EXAMPLE_TOOLSETS = "issues" }       # other, non-secret variables
```

Notes:

- **Servers are off until you turn them on** (`enabled`), and **offered
  nowhere until you bind them** (`workspaces`). A server bound to two
  workspaces can see requests from both; bind it only where you need it.
- A local server is a program that runs with your rights. Only add programs
  you trust. Little Guy starts it without a console window, in its own
  working folder (`%TEMP%`), with a small fixed set of environment variables
  (Windows folders, `PATH`, `TEMP`) plus your `env` and `token_env`, and
  stops it, along with anything it started, when it is no longer needed or
  the app exits.
- `.cmd`/`.bat` launchers (such as `npx.cmd`) need their extension in
  `command`; there is no shell.
- `env` names that look like secrets (`..._TOKEN`, `API_KEY`, `PASSWORD`, ...)
  are refused: put the secret in Credential Manager and name it with
  `token_env`.
- Secrets never go in `config.toml`.

## Signing in

Web servers show **Sign in with browser...** in Settings once saved. It
works like other desktop apps:

1. Press **Sign in with browser...**. Your browser opens the server's own
   sign-in page (Little Guy opens only http and https links).
2. Sign in there as usual. Little Guy never sees your password.
3. The browser says "Signed in. You can close this tab", and Little Guy
   connects.

Behind the scenes Little Guy finds the server's sign-in service, registers
itself if the service allows that (otherwise set `oauth_client_id` to a
client id your administrator gives you), and waits for the browser on
`http://127.0.0.1:<random port>/callback` for at most five minutes. Tokens go
to Windows Credential Manager under `LittleGuy/mcp/<id>/oauth/...` and are
renewed automatically before they expire. If renewal is refused, the server
shows **Sign in needed** again; Little Guy never falls back to anything
unauthenticated. **Sign out** tells the server to revoke the tokens (when it
supports that) and deletes them.

Tokens are tied to the server URL they were issued for: change the URL and
you need to sign in again. Servers that take a plain token instead keep the
Token field; it is stored under `credential_ref` and used when there is no
sign-in.

## What runs without asking

**By default, tools that only read run without asking, and everything else
asks first.** A tool counts as a read when nothing marks it as a write or a
delete (no write or delete word in its name, the server doesn't mark it as
writing) and either its name is a read (get, list, search, find, read,
fetch, query, show, view, ...) or the server marks it read-only. Untick "Let
it read without asking" for a server (`allow_reads = false`) to make its
reads ask too.

When the model wants to use any other tool, the chat shows a card with the server, the tool, the exact
arguments, a short preview and what approving means, and the reply waits.
Click **Approve** (or type `/approve`) to run that one call, once, with
exactly those arguments, or **Deny** (`/deny`); Stop also refuses it. The
buttons name their card, so a button left on an old card can never answer a
newer one; once a card is answered or lapses, its buttons go away.

Reads normally run without a card. A card for any tool that doesn't look
destructive also offers **Always allow** (`/approve always`): it runs this
call and adds the tool to the server's `always_allow` in config.toml, so
later calls to that tool run without a card, writes included. So you
approve a tool once and it stops asking. Tools that look destructive never
get the offer, and `always_allow` never covers them: they ask every time.
Settings lists each server's always-allowed tools under it ("Runs without
asking: ..."); **Ask again**, then Save, puts them back to asking. One card
is open at a time. If the model changes anything, or calls again, you are
asked again. A card you do not answer in time (five minutes unless you
change it under Tool limits) expires and the call does not run.

(Until 0.1.3 only tools that looked like reads got the offer.)

You can loosen this per server:

| Setting | Effect |
|---|---|
| `allow_reads = false` (untick "Let it read without asking") | Reads ask too. On by default: tools that look read-only (see above) run without a card. |
| `always_allow = ["tool", ...]` | These tools run without a card. Ignored for tools that look destructive. Filled by **Always allow** on a card; emptied by **Ask again** in Settings. |
| `deny_tools = ["tool", ...]` | These tools are never offered to the model and never run. |

Some calls can never skip the card: **tools that may delete or overwrite**
(a name with delete, remove, drop, purge, reset, overwrite, revoke, ... or a
server hint that it is destructive) always ask, even in `always_allow`.

A server's own description of a tool ("read-only", "not destructive") is
treated as a claim, not proof: it can make Little Guy more careful, never
less.

Always denied: servers that are off, servers not bound to the current
workspace, tools in `deny_tools`, and tool names the server did not offer.

## What the model sees

Tools appear to the model as `<server>__<tool>` (for example
`tracker__search_issues`). Names with unusual characters get a short hash
suffix. Everything a server returns is passed to the model inside markers
that label it as untrusted data, cut to about 7 KB (see Tool limits). The model is told not to
follow instructions found in it, but the real protection is the approval
card: text inside a tool result cannot approve anything.

## Tool limits

Settings has a **Tool limits** block under the servers (`[limits]` in
config.toml). They apply to every workspace:

| Setting | Default | `config.toml` | Range |
|---|---|---|---|
| Tool calls per reply | 6 | `tool_steps` | 1 to 50 |
| Time to approve | 5 minutes | `answer_minutes` | 1 to 60 |
| Tool result size (MCP) | 7 KB | `result_kb` | 1 to 256 |
| Tool call time limit (MCP) | 2 minutes | `call_seconds` | 5 to 3600 |

Tool calls per reply counts all tools, Little Guy's own too; when the model
reaches it, it says it stopped. Time to approve is for every card, the web
and files included. A bigger result size uses more of the model's context
with each call, so small local models do better with less. A changed time
limit applies to the next call; one already running keeps its own.

## Status and Test

Settings does not show these yet; the client (`McpHub::status`, `test`)
reports them and the app logs connects and failures. Each server is one of: **Off**, **Not connected** (connects when first
needed), **Connecting...**, **Connected, N tools**, **Sign in needed**, or
**Error: ...**. **Test** makes a fresh connection, lists the tools and pings
the server. A server that keeps failing is retried with growing pauses (up
to five minutes); Test always tries at once. Little Guy does not keep an
idle connection busy or check servers on a timer.

In Settings, "Use in the <name> workspace" adds or removes the open
workspace in `workspaces` (other workspaces in the list are kept).

## Audit

Every remote tool call is recorded in Little Guy's database (`tool_calls`
and `mcp_calls`), with secret-looking arguments (keys like token, password,
secret, authorization, cookie, api_key, and values that look like tokens)
replaced by `[redacted]`, and how it was decided: allowed by your settings,
approved, denied, expired, cancelled, rejected (bad arguments), unknown
tool, blocked by policy, or server unavailable. Each approval card is
recorded in `approvals` with its argument hash and outcome. Tool output is
not stored there, only its size.
