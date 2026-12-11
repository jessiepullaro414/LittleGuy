# ADR 0008: the web and files

Accepted 2026-12-11.

## Context

The owner asked for Little Guy to reach the internet and the local files, and
above all to fetch what a GitHub Actions run made once it finishes. A model
that can read files *and* open web addresses can be talked into leaking one
through the other, by text in any page or file it reads.

## Decision

- What the user types (`/get`, `/watch gh`) runs at once. It is their own ask,
  like a command in a terminal.
- What the model asks for goes through the approval gate MCP calls use, with
  the same record of every call. Reading can be allowed for good, one site or
  one folder at a time; saving and writing ask every time.
- ADR 0006 lets MCP reads run without a card. Not here: an MCP server is one
  the user added, for a workspace they chose, while this would be every site
  and every file at once. Asking once per site and folder is the middle way.
- Some places are refused whatever is allowed (`reach::files::secret`,
  `unwritable`, `reach::web::check`), because a card is easy to click through.
- GitHub goes through the user's `gh`. It is signed in already, handles
  companies' own GitHub, and keeps the token out of Little Guy. The cost is
  one more program to install.
- The server's column of the audit holds `web:<site>` or `files:<folder>`, so
  nothing new was needed in the database. An MCP server's id can't hold a
  colon.

## Consequences

- With a folder and a site both always allowed, a hostile page or file could
  get the model to put what it reads there in an address on that site, with no
  card. A site that only serves its own pages (github.com) is a smaller risk
  than one anyone can log requests on. `/reach` shows what is allowed.
- A name that leads to an address on the local network is not caught, only
  bare addresses are. It can only be read, over `https`, with a certificate
  that checks out.
- About 750 tokens of tool descriptions in each message; `/reach web off` and
  `/reach files off` give them back.
