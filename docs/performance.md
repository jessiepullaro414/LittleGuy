# Performance

Targets from the plan (section 9): idle CPU under 1% on average, idle memory
under 100 MB for the native UI, offline quick capture durable within 250 ms,
and a UI that stays responsive while the model or tools work.

## How it is measured

`tools\perf\measure.ps1 -Exe target\release\little-guy.exe -Home_ <empty folder>`
starts a release build against a scratch data folder, waits 20 s, then samples
the process's CPU time and memory over 60 s with the bubble closed and 30 s
with it open. It refuses to run while any copy of Little Guy is running,
because it finds windows by class name and would otherwise drive that copy.

## Results

Windows 11 desktop, release build, scratch data folder:

| State | CPU (one core) | Working set | Private | Threads |
|---|---|---|---|---|
| Idle, bubble closed (60 s) | 0.000% | 19.6 MB | 8.5 MB | 2 |
| Idle, bubble open (30 s) | 0.000% | 34.0 MB | 13.2 MB | 9 |

0.000% means the process used less CPU time than Windows' 15.6 ms accounting
tick over the whole window: the character only redraws when its animation
frame changes (a few times a second at most), and nothing polls.

## Why it is cheap

- One UI thread with a plain message loop; timers only for the next animation
  frame or behaviour wake-up, never a fixed tick.
- The sprite is a layered window updated with `UpdateLayeredWindow` only when
  the frame changes.
- Full-screen detection listens to foreground-window changes instead of
  polling.
- The chat bubble's Direct2D resources are created when it first opens.
- The model client's tokio runtime starts on the first message.
- UI Automation snapshots are only built while a screen reader or other UIA
  client is listening.
- The daily backup runs once on a background thread only when one is due.
