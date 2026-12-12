# ADR 0012: the calendar, from an ICS link or file

Accepted 2026-12-12.

## Context

People asked for their meetings: a nudge before one, the join link, the day
at a glance. Calendars live in Outlook (work) or Google (home).

## Decision

- **An ICS link or file, not an account.** Both Outlook and Google publish a
  calendar as an iCalendar link that needs no sign-in, and any calendar can
  be saved as an `.ics` file. That works the same for every calendar, needs
  no app registration or OAuth consent at an employer, and only ever reads.
  Microsoft Graph or Google's API would give more (accepted or declined), at
  the cost of a sign-in per service and permissions an employer may not
  grant.
- **The link is a secret.** It reads the whole calendar without a sign-in, so
  it is kept in Credential Manager like an API key, typed into a password
  field, and never logged or put in an error or in `config.toml`.
- **Our own reader.** A small crate (`littleguy-calendar`) on `jiff`, which
  the workspace already uses, reads the events, the repeats people use, and
  Windows zone names. No network or disk in it, so it is tested with
  calendars written in the tests.
- **Every 15 minutes, only when on.** A read on a thread; one timer for the
  next nudge. Nothing runs while it is off.
- **Titles are data.** Invitations are written by others, so the model gets
  them through a read-only tool, marked as untrusted, and links are only
  opened for Teams, Zoom, Meet and Webex.

## Consequences

- Up to 15 minutes late for a change made in the calendar (`/meetings update`
  reads it at once). Outlook's published calendars can lag further.
- No "accepted/declined": a declined meeting is still nudged.
- A link copied somewhere else (a chat, a ticket) gives that calendar away;
  the docs say how to reset it.
