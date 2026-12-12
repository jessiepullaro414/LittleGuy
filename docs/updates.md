# Updates

Little Guy looks for a new version once a day and tells you when one is out.
It never installs one until you ask.

- **Settings > Companion > "Check for updates once a day"** turns the daily
  look on or off (on unless you turn it off; `/update off` does the same).
- `/update` looks now. When a newer version is out, the chat says so once,
  with a link to what's new, and the tray menu gets **Install update X**.
- `/update install` (or that menu item) downloads the installer, checks it,
  closes Little Guy and runs the installer. Its progress window shows, and
  Little Guy starts again when it's done. Your data and settings stay.
- `/update skip` skips that version. You hear about the next one.

## Where it looks

The newest release of github.com/jessiepullaro414/LittleGuy, through
GitHub's API (`api.github.com`), at most once every 20 hours. GitHub sees
your IP address and that the request came from Little Guy, and nothing else
is sent. Drafts and pre-releases are never offered.

## What is checked

- The release must have an installer named `LittleGuy-Setup-<version>.exe`,
  matching its tag, downloaded from that repository's own release page
  (`https://github.com/<repo>/releases/download/...`), over https with the
  certificate checked.
- GitHub lists a SHA-256 for every file in a release. The download must have
  exactly that SHA-256 and size, or it is deleted and nothing runs. A release
  without one is refused.
- The installer is saved in `%LOCALAPPDATA%\LittleGuy\updates` and runs only
  after Little Guy has closed. Old installers are deleted on the next look.

Once it has passed the check, the "downloaded from the internet" mark is
taken off, so Windows doesn't stop a silent install to ask about it. The
installer isn't code-signed (see the [user guide](user-guide.md)): the check
shows that the file is the one the release lists, which is as far as trust in
the GitHub account goes.

## Making a release

Bump `version` in the workspace `Cargo.toml`, commit, and push a tag that
matches it:

```powershell
git tag v0.2.0
git push origin v0.2.0
```

`.github/workflows/release.yml` checks the tag against `Cargo.toml`, runs the
tests, builds the installer with Inno Setup and publishes it as the release.
