# Chat panel prototypes (phase 3 prep, ADR 0001 follow-up)

Two throwaway prototypes of the same chat panel, measured the same way, to pick
the toolkit for the real one. Neither is wired into `crates/desktop`.

| prototype | approach |
|---|---|
| `chat-win32` | Custom-drawn Win32: a borderless popup with Windows 11 rounded corners and shadow (DWM), plus a small layered window for the bubble's tail. The messages are drawn with Direct2D + DirectWrite. The input is a native multi-line EDIT child. Markdown is parsed with pulldown-cmark. |
| `chat-egui` | `eframe`/`egui` with the glow (OpenGL) renderer, in a transparent borderless window. The bubble, including its tail, is painted with egui. Markdown is parsed with pulldown-cmark and laid out with egui widgets. |

(RichEdit was the first candidate, but it was dropped when the owner asked for a
chat-bubble look: RichEdit lays out a document, not message bubbles.)

## Look: a speech bubble from the character

The owner wants the panel to look like a chat bubble coming from the walrus, not a
plain window. Both prototypes must look like this:

- **Panel.** No title bar or system frame. The panel is a rounded rectangle, radius about 14 DIP, with a soft shadow if the toolkit makes that cheap.
  - It has a **tail**: a triangle about 18 DIP wide and 12 DIP tall on the bottom edge, 48 DIP from the right, pointing down towards where the walrus sits under the panel.
  - Outside the bubble the window is transparent. Note in the report whether clicks pass through those transparent areas.
- **Header row inside the bubble:**
  - "Little Guy" in semibold.
  - On the right, a **gear button** (Segoe Fluent Icons / Segoe MDL2 Assets glyph U+E713; if neither font exists, draw a simple gear) and a close × button.
  - Clicking the gear shows the assistant line "(settings window comes next)". Close hides the panel; in the prototype it exits.
  - Dragging the header may move the panel, but doesn't have to.
- **Message bubbles:**
  - User messages are right-aligned in a warm accent fill, taken from the walrus palette: #8a5a3b with light text, or a softer tan with dark text, whichever reads better.
  - Assistant messages are left-aligned on a light neutral surface.
  - Each bubble has a radius of about 12 DIP, a maximum width of about 82% of the panel, comfortable padding, and about 8 DIP between bubbles.
  - Code blocks inside an assistant bubble get a slightly darker inset with monospace text (Cascadia Mono, falling back to Consolas).
- **Input:**
  - A rounded "pill" input at the bottom of the bubble with the hint text "Message Little Guy…".
  - A round send button with an arrow glyph. While a reply is streaming, it turns into a **Stop** button (a square glyph).
- **Theme.** Light by default. Follow the Windows app theme (dark mode) if it's cheap: read `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\AppsUseLightTheme`.
- Keep it calm: no gradients or glow, and no emoji used as UI icons.

## What both must do (same features, same content)

1. A window of about 420 x 560 (96-DPI units) titled "Little Guy (prototype: <name>)", with per-monitor DPI v2 awareness and the system UI font.
2. The history shows the conversation in `sample.md`, which uses the format below. Messages are separated by a line `--- user` or `--- assistant`. Assistant messages are Markdown and must render these:
   - headings
   - **bold**, *italic* and `inline code`
   - fenced code blocks: monospace on a tinted background; long lines scroll or wrap, but text is never lost
   - bullet and numbered lists
   - block quotes
   - links: the link text is styled; clicking opens the URL only if it is `https://` or `http://`, and only after a confirmation that shows the full URL. Any other scheme does nothing.
   - tables: plain monospace text is acceptable
3. User messages are plain text and never parsed as Markdown.
4. **Never interpret markup.** Raw HTML in Markdown (`<b>`, `<script>`, `<img onerror>`) is shown as literal text. Text that looks like RTF (`{\rtf1 ...}`) is shown as literal text.
5. **Streaming.** On start, after the window is shown, the final assistant message of `sample.md` is streamed in:
   - Chunk boundaries are at most 6 characters, on character boundaries.
   - One chunk arrives every 15 ms, driven by a background thread that sends chunks over a channel and wakes the UI.
   - The UI must not block and must not redraw on a timer when idle.
   - The Markdown is re-rendered or extended as it arrives; partial Markdown such as an unclosed code fence must look sensible.
   - The view auto-scrolls to the bottom while streaming, unless the user has scrolled up.
   - A **Stop** button cancels the stream. After that, no more chunks are applied.
6. **Input.** A multi-line text box: Enter sends, Shift+Enter adds a new line. Sending appends a user message and then an assistant line, "(prototype: no model)".
7. Copying: at minimum, each message can be copied as a whole (right-click → Copy, or a small copy button on hover), and every code block has its own copy button. Selecting text inside a message with the mouse is a plus; say whether you got it.
8. **Accessibility.** Note in your report what a screen reader would see. Don't build anything extra for it.

## Benchmark mode (shared, see `common/bench.rs`)

`<exe> --bench <out.json>` runs this exact script and then exits on its own:

| step | what happens | mark recorded |
|---|---|---|
| 1 | first frame painted | `"ready"` |
| 2 | wait 1000 ms idle | `"idle_before"` |
| 3 | stream the final message (as in point 5), then wait until it is fully rendered | `"streamed"` |
| 4 | wait 10000 ms with nothing happening | `"idle_after"` |
| 5 | write the JSON and exit | |

Include the module with `#[path = "../../common/bench.rs"] mod bench;`. Call `Bench::start()` as the first line of `main`, `mark("name")` at each step, and `write(path)` before exiting. The module records elapsed time, CPU time, working set, private bytes and peak working set. Use `prototypes/bench.ps1` to run both and print a comparison table.
