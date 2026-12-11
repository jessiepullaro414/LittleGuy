# The web, files and GitHub Actions

Little Guy can open web pages, save files, and read and write files on your
computer. There are two ways in: commands you type, which just do it, and
tools the model uses, which ask you first.

The code is `crates/reach` (what can be reached, and what never is),
`crates/desktop/src/reach.rs` (the commands) and `reach_tools.rs` (the
model's tools).

## Files from a GitHub Actions run

| Command | Does |
|---|---|
| `/watch gh owner/repo` | Tells you when the run that is going now finishes (or how the last one ended, if none is). |
| `/watch gh owner/repo then get files` | The same, and if it passes, saves the files (artifacts) it left in Downloads. |
| `/watch gh owner/repo release.yml then get my-app` | Only that workflow, and only the artifact called `my-app` (`*` is anything). |
| `/watch https://github.com/owner/repo/actions/runs/123 then get files` | One run, by its address. |
| `/watch gh owner/repo then get https://example.com/app.zip` | Saves that file once the run has passed. |
| `... then get files to C:\builds` | Saves in that folder instead of Downloads. |
| `/watch gh then get files` | The repository you watched last. |
| `/get https://github.com/owner/repo/actions/runs/123` | The files of a run that has finished. |

`curl`, `download` and `save` mean the same as `get`.

- It needs GitHub's own `gh` program, signed in: `winget install GitHub.cli`,
  then `gh auth login`. Little Guy never sees the token.
- A run's files go in a new folder, such as `Downloads\app-run-123`. Nothing
  is ever replaced or opened.
- A run only has files if its workflow uploads them (with
  `actions/upload-artifact`). GitHub deletes them after a while.
- If a run fails, nothing is saved, and you get the run's address.
- If you type it straight after a push, GitHub may not have started the new
  run yet, so check the title it tells you.
- It looks every 15 seconds, for up to a day. These are watches like the
  others ([helpers.md](helpers.md)): `/watch` lists them, `/watch stop 1`
  stops one.

## Files from the web: `/get`

`/get https://example.com/file.zip` saves it in Downloads, and
`/get https://example.com/file.zip to C:\tools` somewhere else. Files up to
4 GB. They are marked as coming from the internet, so Windows warns you before
running one, as it does for a browser's downloads.

## What the model can do

| Tool | Does | Asks |
|---|---|---|
| `web_fetch` | Reads a web page | once per site, if you choose **Always allow** |
| `list_folder`, `read_file` | Looks in a folder, reads a text file | once per folder, if you choose **Always allow** |
| `github_runs` | Lists a repository's runs | as `web_fetch`, for github.com |
| `github_watch` | Watches a run | the same; every time if it will save files |
| `download_file` | Saves a file from the web | every time |
| `write_file` | Writes a text file | every time; the card says so if it replaces one |

Nothing deletes files or sends anything but a request for a page. Scheduled
jobs don't get these tools.

The tools take about 750 tokens of every message. Turning off what you don't
use gives them back.

## `/reach`

| Command | Does |
|---|---|
| `/reach` | Shows what is on, and what opens without asking. |
| `/reach web off` · `/reach files off` | Turns the model's tools off (`on` turns them on). With the web off, `/get` and `/watch gh` are off too. |
| `/reach allow github.com` | Pages there open without asking. |
| `/reach allow C:\work` | Files there, and in the folders inside it, are read without asking. |
| `/reach forget github.com` | Asks again. |

The same, in `config.toml`:

```toml
[reach]
web = true
files = true
sites = ["github.com"]
folders = ['C:\work']
```

## What is never opened

Whatever you allow:

- Files that hold passwords or keys: `.ssh`, `.env`, key files, browsers' and
  password managers' data, Windows' own stores, and Little Guy's data.
- Network folders and devices, and links that lead to any of these.
- Web addresses that aren't `https`, that hold a password, that are on this
  computer, or that are a bare number instead of a name.

And never written: programs and scripts, and the folders where Windows and
programs keep their own files (a model that could write there could make
something run). Scripts have their own, approved, way in
([scripts.md](scripts.md)).

Every call the model makes is kept in the audit, without the text of files
written or what follows `?` in an address.
