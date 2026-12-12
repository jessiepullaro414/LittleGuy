# ADR 0010: updates from GitHub Releases

Accepted 2026-12-12.

## Context

Little Guy is being shared, and everyone had to reinstall by hand to get a
new version.

## Decision

- **GitHub Releases, nothing else.** The repository already holds the code
  and CI, and its API answers without an account. A tag builds and publishes
  the installer (`release.yml`).
- **Look daily, install when asked.** A daily look costs one small request on
  a thread; nothing is downloaded until the user says `/update install` or
  picks the tray item. On by default, one tick to turn off.
- **The release's own SHA-256.** GitHub records a SHA-256 for each release
  file. The download must match it and the listed size, come from the
  repository's own release downloads, and be named for the tag. A release
  without a digest is refused rather than trusted.
- **Run the installer after closing.** The app lets go of its single-instance
  mutex, then starts the installer with `/SILENT /SUPPRESSMSGBOXES
  /NORESTART /CLOSEAPPLICATIONS`; a `[Run]` entry for silent installs starts
  the new copy.

## Consequences

- Whoever controls the GitHub account controls updates. Signing the installer
  would limit that to whoever holds the signing key; it is the owner's call
  (it needs a certificate).
- Nobody gets an update until the first release is published.
