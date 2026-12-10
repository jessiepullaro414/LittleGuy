# ADR 0001: Win32 for the sprite and a plain Win32 chat shell for now

Date: 2026-12-09. Status: accepted for phase 2; the chat UI decision is ADR 0003.

**Context.** The plan asks for a native, lightweight app (no Electron), idle CPU
under 1 % and idle memory under 100 MB, and says to choose the chat/settings
toolkit after a prototype.

**Decision.** The sprite uses a Win32 layered window directly (`windows` crate):
per-pixel alpha with click-through, no toolkit can do it cheaper. The phase 2
chat panel is plain Win32 controls (EDIT + button): zero extra dependencies,
system font at the monitor DPI, accessible by default, plain text only so no
markup can ever execute.

**Consequences.** Markdown, code blocks, links and streaming (phase 3) need more
than an EDIT control. Before phase 3, prototype the panel in one or two
lightweight toolkits (candidates: a RichEdit control fed sanitised RTF, or a
Rust-native GPU-light toolkit) and measure memory/CPU against the targets before
choosing. The `chat` module is the only code that would change.
