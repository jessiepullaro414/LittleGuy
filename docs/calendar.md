# Calendar

Little Guy can read your calendar and tell you about your meetings: today's
in `/agenda` and `/meetings`, a nudge a few minutes before each one (with its
Teams, Zoom, Meet or Webex link), and the day's meetings on the notes' daily
page. It only reads. It is off until you turn it on.

This works with any calendar that can give an ICS link or file. Separately,
with classic Outlook on this computer, "Read my Outlook mail and calendar"
lets the model look through your Outlook calendar itself
([mail.md](mail.md)); that one doesn't nudge you.

## Turning it on

Settings > **Calendar**: tick "Show my meetings and nudge me before them" and
give it one of these:

- **A link** to the calendar in iCalendar (ICS) form.
  - Outlook on the web: Settings > Calendar > Shared calendars > *Publish a
    calendar*, pick the calendar and "Can view all details", then copy the
    **ICS** link.
  - Google Calendar: the calendar's settings > *Integrate calendar* >
    **Secret address in iCal format**.
  - `webcal://` links work too (they are read as `https://`).
- **Or a file**: an `.ics` file on this computer (Browse...). Little Guy reads
  it again every 15 minutes, so a file another program keeps up to date works.

When both are set, the link wins. `/meetings on` and `/meetings off` turn it
on and off once one is set.

### The link is a secret

Anyone who has a calendar's ICS link can read that calendar, without signing
in. So Little Guy treats it like a password:

- It is kept in Windows Credential Manager (`LittleGuy/calendar`), for your
  Windows account on this computer, never in `config.toml` (which refuses a
  link in `[calendar] file`).
- It is never logged, shown, or put in an error: "I couldn't reach it" says
  why without the address, and a link that sends Little Guy elsewhere is
  refused without saying where.
- It is only fetched over `https`, with certificates checked, and never from
  an address on this computer.
- "Forget link" in Settings deletes it. Uninstalling with "delete my data"
  deletes it too.

If a link has been shared by mistake, reset it in Outlook ("Reset links") or
Google ("Reset" next to the secret address) and give Little Guy the new one.

## What it does

| Where | What |
|---|---|
| `/meetings` | Today's meetings: time, title, Teams/Zoom/Meet/Webex or the place, and which one is on now. |
| `/meetings tomorrow` | Tomorrow's. |
| `/meetings join` | Opens the link of the meeting on now (or starting in the next 10 minutes), else the next one today. Only links to those services are opened. |
| `/meetings update` | Reads the calendar again now. |
| `/agenda` | Starts with today's meetings. |
| The nudge | 5 minutes before a meeting (`[calendar] nudge_minutes` in `config.toml`; 0 for none): a note in the chat and a Windows notification. Like reminders, it shows in quiet mode and a focus session. All-day events aren't nudged. |
| The model | A read-only tool, `calendar_today` (today or tomorrow), so "what's my afternoon like?" works. Titles and places are given to it marked as data from the calendar: whoever sent an invitation wrote them. |
| Notes | The daily page gets a "Meetings" section (times and titles, no links). |

With the calendar on, Little Guy reads it once when it starts, then every 15
minutes. With it off, nothing is read and no timer runs.

## What it understands

The events of an iCalendar file (RFC 5545):

- Start and end (`DTSTART`, `DTEND` or `DURATION`), whole days, and times in
  UTC, in a named zone or with no zone (your own).
- Zone names from the IANA list (`Europe/Berlin`) and Windows' own names,
  which Outlook writes (`W. Europe Standard Time`); for a name it doesn't
  know, the file's own `VTIMEZONE` (without its summer time).
- Repeats (`RRULE`): daily, weekly, monthly and yearly, with `INTERVAL`,
  `COUNT`, `UNTIL`, `BYDAY` (including "the second Tuesday" and "the last
  Friday"), `BYMONTHDAY`, `BYMONTH` and `BYSETPOS`. A repeating meeting stays
  at its own time through a change of clocks.
- Skipped times (`EXDATE`), one time moved or changed (`RECURRENCE-ID`), and
  cancelled meetings (`STATUS:CANCELLED`).

Not understood: hourly or minutely repeats, `RDATE`, and whether you accepted
or declined (a published calendar doesn't say). A calendar of up to 16 MB and
50,000 events is read.

The reader is the `littleguy-calendar` crate: it reaches neither the network
nor the disk, so all of it is tested with calendars written in the tests.
