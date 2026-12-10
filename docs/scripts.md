# Scripts (phase 6)

Little Guy keeps a library of PowerShell and Python scripts per workspace.
You can run them by hand (`/script run 2`) or from a job
(`/job add every monday at 9am : /script 2`).

## Scripts are not sandboxed

**A script runs as you.** It can read and change your files, use the
network, start programs and do anything else your Windows account can do.
The runner limits *how* it starts (below), not *what it can do*. Nothing
here is a sandbox, and nothing in Little Guy should call it one.

So every script needs your review and approval, and every change needs it
again.

## Review and approval

| Command | Does |
|---|---|
| `/script add powershell <name>` (body on the following lines) | Save a script. It starts **unapproved**, even when you wrote it. |
| `/scripts` | List scripts with language and approval state. |
| `/script show <n>` | The full body and its fingerprint (first 8 hex digits of its SHA-256). |
| `/script approve <n> [fingerprint]` | Approve this exact body. With a fingerprint, approval is refused if the body changed since you looked. |
| `/script approve <n> [fingerprint] run` | Approve it and run it straight away. |
| `/script edit <n>` (new body on the following lines) | Replace the body. **Clears the approval.** |
| `/script run <n>` | Run now (approved scripts only). |
| `/script delete <n>` | Delete. User only; refused while a job uses it. |

Buttons make this two steps. Saving or editing a script replies with its
fingerprint and **Approve and run** / **Approve** buttons; `/script show`
and `/script run` on an unapproved script show the whole body with the same
buttons, and an approved one gets **Run it now**. The buttons send
`/script approve <n> <fingerprint> run` (or without `run`), so they approve
only the version that was on screen: if the script changed since, nothing is
approved and nothing runs.

The model can write scripts (`script_propose`), but they are stored
unapproved, and it may only replace scripts it wrote itself. It cannot
approve, run or delete anything.

How approval is enforced:

- The store keeps `sha256` (of the current body) and `approved_sha256`.
  A database CHECK lets `approved_sha256` be only empty or equal to
  `sha256`, and changing the body always clears it.
- The runner only accepts an `ApprovedScript` token. The only way to get
  one is `ApprovedScript::load`, which re-hashes the stored body and
  requires it to match both hashes. A token holds the approved body itself,
  so a later edit can't change what a token runs.
- A refused attempt (unapproved, changed) is recorded as a `refused` script
  run; nothing starts.

## How a script is started

- **PowerShell**: `%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe
  -NoLogo -NoProfile -NonInteractive -File <temp>.ps1 [args...]`. The file
  is written with a UTF-8 BOM so Windows PowerShell 5.1 reads non-ASCII text
  correctly.
- **Execution policy is respected.** The runner never passes
  `-ExecutionPolicy`. If a machine or user policy blocks scripts, the run
  fails and is reported as "blocked by the PowerShell execution policy";
  changing the policy is up to you or your administrator.
- **Python**: an explicit interpreter path from settings, or `py.exe`, then
  `python.exe` found on `PATH` (the Microsoft Store alias last). Started as
  `<python> -I -X utf8 <temp>.py [args...]`: isolated mode, so
  `PYTHON*` variables, the user site folder and the script's folder aren't
  on the import path.
- Arguments are passed as a list, never through a shell or a command
  string.
- The **working folder** must be inside one of the approved folders from
  settings (checked after resolving `..` and links). With none set, scripts
  start in Little Guy's own `scripts` folder (`%LOCALAPPDATA%\LittleGuy\scripts`,
  created on first use). The folder is only where a script starts: it runs
  as you either way.
- **Environment**: cleared, then only an allowlist is copied (`SystemRoot`,
  `windir`, `PATH`, `TEMP`, `TMP`, `USERPROFILE`, `APPDATA`,
  `LOCALAPPDATA`, `ProgramFiles`, and a few more system variables). Tokens
  and keys in your environment are not passed on unless you add them.
- `CREATE_NO_WINDOW`: no console flashes up.
- **Never elevated.** If Little Guy itself runs as administrator, scripts
  are refused rather than run with admin rights.
- The script file lives in a fresh temporary folder that is removed when
  the run ends.

## Limits and clean-up

- **Timeout** (default 60 s) and **cancel** (a `CancelToken` the app's Stop
  button sets).
- Each script runs in a Windows **Job Object** with
  `KILL_ON_JOB_CLOSE`. The process starts suspended, joins the job, then
  resumes, so every child and grandchild it starts is in the job too. On
  timeout, cancel, app exit (even a crash) or a normal exit, the whole tree
  is ended; nothing a script starts keeps running after it.
- stdout and stderr are each capped at 64 KB (the rest is read and
  dropped, so a chatty script can't stall) and decoded as UTF-8, lossily.
  The database keeps up to 8,192 characters of each.
- Windows PowerShell 5.1 writes native output in the console code page; a
  script that prints non-ASCII text should set
  `[Console]::OutputEncoding = [Text.Encoding]::UTF8` first.

## For the app

- `ApprovedScript` is `Send`. Load it on the UI thread
  (`ApprovedScript::load`), record the start with `begin_script_run`, run
  `run_script(&token, &config, &cancel)` on a worker thread, then hand the
  result back and call `record_script_result`, which stores the run and
  returns a `RunOutcome` for `finish`.
- `spawn_script` returns a `RunningScript` for callers that want the
  process id; dropping it ends the whole tree.
