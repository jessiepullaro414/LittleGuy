# MCP sign-in (phase 5 design note)

Owner request (2026-12-09): MCP servers should work "kinda like Zed": each
server in Settings has a **Sign in** button that opens the browser to the
server's own sign-in page, and Little Guy finishes the rest.

Plan, following the MCP authorization spec (OAuth 2.1):

- **Discovery.** Call the server; on `401` read `WWW-Authenticate` for the
  protected-resource metadata URL (RFC 9728), then the authorization server's
  metadata (RFC 8414 / OpenID discovery). No URLs typed by hand beyond the
  server URL.
- **Client.** Dynamic client registration (RFC 7591) when the server offers
  it; otherwise a client id entered in Settings. Public client, no secret.
- **Browser step.** Authorization code + PKCE (S256), `state` checked,
  `resource` parameter set to the server URL (RFC 8707). Redirect to a
  loopback listener `http://127.0.0.1:<random port>/callback` that accepts
  exactly one request, then closes. The URL is opened with the default
  browser (ShellExecute); the app never sees the password.
- **Tokens.** Access + refresh tokens in Windows Credential Manager under
  `LittleGuy/mcp/<id>`, never in config or logs. A generic credential blob is
  limited to 2,560 bytes and JWTs can be bigger: store large tokens split over
  numbered entries (`LittleGuy/mcp/<id>#1`, `#2`, ...) or DPAPI-encrypt them
  into the data folder. Decide when implementing; test with a 4 KB token.
- **Refresh** silently before expiry; on failure show "Sign in again" on the
  server card and in the chat, never fall back to anything unauthenticated.
- **Settings card:** status ("Not signed in" / "Signed in as ..." / "Expired"),
  **Sign in**, **Sign out** (revokes when the server supports it, then deletes
  the stored tokens). Token-header servers keep the plain Token field.
- **Tests:** a mock authorization server + MCP server on 127.0.0.1 covering
  discovery, registration, PKCE mismatch, state mismatch, expired and refreshed
  tokens, and a token larger than one credential blob.
