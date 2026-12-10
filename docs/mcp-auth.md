# MCP sign-in

Owner request (2026-12-09): MCP servers should work "kinda like Zed": each
server in Settings has a **Sign in** button that opens the browser to the
server's own sign-in page, and Little Guy finishes the rest. Built in phase 5
(`crates/mcp/src/auth`); decisions in ADR 0006, user-facing text in
docs/mcp.md.

As built, following the MCP authorization spec (OAuth 2.1):

- **Discovery.** Little Guy calls the server (an `initialize` POST). On `401`
  it reads `WWW-Authenticate` for `resource_metadata` and `scope`, else tries
  the well-known protected-resource paths (RFC 9728, path-aware, then root).
  The metadata's `resource` must cover the server URL. Then the authorization
  server's metadata: RFC 8414 well-known paths, then OpenID discovery; its
  `issuer` must match the one asked for, `S256` must be listed (otherwise
  sign-in is refused), and every endpoint must be https (http only to the
  loopback address, the same rule as the server URL). A server without
  protected-resource metadata falls back to its own origin as the
  authorization server. No URLs typed by hand beyond the server URL.
  Discovery requests follow no redirects and are size- and time-capped.
- **Client.** Dynamic client registration (RFC 7591) when the server offers
  it, as a public client (`token_endpoint_auth_method = none`) with exactly
  the loopback redirect URI of this attempt; otherwise `oauth_client_id` from
  the server's config entry. No client secret. A missing client id gives a
  clear error.
- **Browser step.** Authorization code + PKCE (S256, 32 random bytes),
  `state` (32 random bytes) checked, `resource` set to the server URL
  (RFC 8707), `scope` from the challenge or the metadata, `iss` checked when
  the server sends it (RFC 9207). Redirect to a loopback listener
  `http://127.0.0.1:<random port>/callback`: other paths get 404, a callback
  with the wrong `state` or an `error` ends the attempt, the first valid
  callback is accepted and the listener closes. The page it shows is fixed
  text that echoes nothing. Timeout five minutes; the app can cancel. The
  app opens the URL with the default browser (ShellExecute); Little Guy never
  sees the password.
- **Tokens.** Access token, refresh token, expiry, the token endpoint,
  revocation endpoint, client id, resource and the server URL they were
  issued for, as one JSON value in Windows Credential Manager, split over
  numbered entries `LittleGuy/mcp/<id>/oauth/0`, `/1`, ... (at most 2,048
  bytes each, core's cap below the OS's 2,560; at most 16 entries). Entry 0
  carries `lgparts1 <count> <length> <sha256>` and is written last, so a
  half-written or damaged value reads as "not signed in". DPAPI files in the
  data folder were the alternative; rejected so that secrets live in one
  place and backups of the data folder cannot carry them. A 4 KB access
  token is tested against a mock store and (ignored test, run by hand) the
  real Credential Manager. Tokens never appear in config, logs, errors or the
  audit; `TokenSet`'s Debug output hides them. Tokens for a different URL
  than the configured one are ignored.
- **Refresh** happens just before use when less than 60 s are left, and once
  after a `401` (the request is then sent again; a 401 means it was not
  processed). Rotated refresh tokens are saved. A refused refresh marks the
  server **Sign in needed**; there is no unauthenticated fallback. A network
  error during refresh is reported as an error and retried on next use.
- **Settings card:** status from `McpHub::auth_status`: "Not signed in",
  "Signed in" (with expiry, and whether it renews itself) or "Expired";
  **Sign in**, **Sign out** (revokes the refresh token, else the access
  token, per RFC 7009 when the server has a revocation endpoint, then deletes
  every entry; deletion happens even if revocation fails). "Signed in as
  ..." is not shown: MCP has no standard way to ask who the user is.
  Servers that take a pasted token keep the Token field (`credential_ref`);
  a sign-in takes precedence over it for the same URL.
- **Tests** (`crates/mcp/tests/auth.rs`): a mock authorization server + MCP
  server on 127.0.0.1 covering discovery, registration, the full browser
  flow, PKCE mismatch, state mismatch, timeout and cancel, refresh before
  expiry, refresh after 401, refused refresh, a 4 KB token, sign-out with
  revocation, a configured client id, tokens not sent to another URL, and
  plain-http metadata refused.
