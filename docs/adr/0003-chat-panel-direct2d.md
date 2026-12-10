# ADR 0003: Chat panel is custom-drawn Win32 (Direct2D + DirectWrite)

Date: 2026-12-09. Status: accepted. Supersedes the "revisit" note in ADR 0001.

## Context

The owner found the plain EDIT chat window ugly and asked for a chat-bubble look
with a settings gear. Phase 3 also needs Markdown, code, links and streaming. Two
prototypes were built to one spec (`prototypes/README.md`), with the same sample
conversation and the same benchmark (`prototypes/bench.ps1`, 3 release runs each,
this PC, 2026-12-09). RichEdit was dropped before prototyping because it lays out a
document, not message bubbles.

| | chat-win32 (Direct2D, software) | chat-egui (eframe + glow) |
|---|---|---|
| first frame | 62 ms | 161 ms |
| working set at first frame | 27 MB | 142 MB |
| private bytes after the stream | 14-18 MB | 103 MB |
| CPU to stream the sample (3 s, 200 chunks) | 31-109 ms | 125-359 ms |
| CPU over 10 s idle | 0 | 0-47 ms |
| release exe | 0.5 MB | 4.5 MB |
| clicks pass through around the bubble | yes (tail is click-through; no window outside the panel) | no (the whole transparent rectangle eats clicks) |
| fits the app's existing Win32 message loop | yes, same thread | no; needs a second process or a second GUI loop |
| text rendering | ClearType, colour emoji, system fonts | grayscale, monochrome emoji |
| text selection | within one message | within one paragraph or block |
| screen reader | title + input only | title only (accesskit would add a generic tree, +2-3 MB, ~2x stream CPU) |
| code size | ~4,100 lines | ~1,580 lines |

Hardware Direct2D was also measured: 50 MB working set and ~16 ms stream CPU.
Software rendering stays the default, so the GPU is never woken for a corner companion.

## Decision

Port `prototypes/chat-win32` into `crates/desktop` as the chat panel: a borderless
popup with DWM rounded corners, a separate layered click-through tail, Direct2D
(software) + DirectWrite drawing, pulldown-cmark Markdown, a native EDIT for input.
The settings window uses the same drawing code and native EDIT controls for fields.

## Consequences

- More code to own (custom drawing, hit-testing, menus) than egui would need.
- Accessibility is the biggest gap: the drawn messages and buttons need a UI
  Automation provider before release (phase 8). Track it in the threat model and
  the release checklist rather than letting it drop.
- DWM's corner radius is fixed (~8 DIP); we accept it for the free system shadow.
- The tail needs mirrored variants so it can point at the walrus from any corner.
- egui stays a fallback if the Win32 UI work becomes unmanageable; the prototype
  remains in `prototypes/chat-egui` until the port lands.
