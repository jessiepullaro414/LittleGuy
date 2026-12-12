# Character packs (format v1)

> **Make one from a picture:** `/make` in the chat, or the tray menu's
> **Character > Make one from a picture...**, turns a picture of your pet into
> a pack (see [Making a character from a picture](#making-a-character-from-a-picture)).
> The rest of this page is the format, for drawing packs by hand.

A character pack is **data only**: a folder or a `.zip` holding one
`character.toml` manifest, PNG sprite sheets and an optional licence text.
Nothing in a pack is ever executed.

```
walrus/
  character.toml
  idle.png
  blink.png
  ...
  LICENSE.txt        (optional)
```

## Manifest

```toml
format = 1                 # pack format version; only 1 is accepted
id = "walrus"              # [a-z0-9_-], 1..=32 chars, unique per install
name = "Walrus"            # display name, 1..=48 chars
version = "0.1.0"          # free text, <= 16 chars
author = "Little Guy project"
license = "CC0-1.0"        # free text, <= 64 chars

frame_width = 32           # px, 8..=256
frame_height = 32          # px, 8..=256

[ground]                   # the point that sits on the "floor" (feet), in frame px
x = 16
y = 31

[personality]              # optional, flavour text only (never instructions to a model)
greeting = "Ahoy."         # <= 200 chars each, at most 8 keys
treat = "A herring? For me?"  # said in the chat when given a `/treat`

[animations.idle]          # REQUIRED
sheet = "idle.png"         # horizontal strip: frames left to right, no gaps
frames = 4                 # 1..=64; sheet width must equal frames * frame_width
frame_ms = 220             # either one number for every frame ...
# frame_ms = [400, 120, 120, 400]   # ... or one per frame, each 16..=10000
loop = true                # default true; false = hold last frame then report finished

[animations.idle.anchors]  # optional accessory anchors, one [x, y] per frame
head  = [[16, 6], [16, 6], [16, 7], [16, 6]]
waist = [[16, 22], [16, 22], [16, 22], [16, 22]]
face  = [[16, 12], [16, 12], [16, 13], [16, 12]]
```

### Animation names

`idle` is required. These names are known to the behaviour engine:

| name | used for |
|---|---|
| `idle` | resting loop |
| `blink` | short idle variation |
| `shuffle` | small idle step left/right (the window moves a few px) |
| `sleep` | after a long time without interaction |
| `wake` | leaving sleep |
| `think` | waiting on the model |
| `work` | running a tool or job |
| `celebrate` | a meaningful task completed |
| `dance` | wardrobe / XP celebration (optional) |
| `notify` | something needs the user's attention |
| `error` | something failed |
| `drag` | being carried by the mouse |

Any known animation a pack leaves out **falls back to `idle`**. Unknown animation
names are rejected (so typos are caught at import, not at runtime).

### Anchors

Anchor names: `head`, `face`, `neck`, `waist`, `body`, `feet`. Each list must have
exactly `frames` entries and each point must lie inside the frame. Wardrobe items
(phase 7) attach to these. An item whose anchor is missing is simply not drawn.

## Validation and limits

The loader rejects the whole pack (with a reason) if any rule fails:

- manifest is UTF-8 TOML, at most 64 KiB, unknown keys rejected;
- every file referenced is a plain relative name: no `..`, no absolute path,
  no drive letter, no `\`, no leading `/`, no NUL, at most 64 bytes;
- only `.toml`, `.png`, `.txt` and `.md` files and a bare `LICENSE` may exist in
  the pack (folder or zip); anything else (`.exe`, `.dll`, `.ps1`, `.js`, ...)
  rejects the pack. Importing a pack is stricter (no `.md`), see
  [gamification.md](gamification.md);
- folder packs: no symlinks or junctions; every path resolves inside the pack root;
- zip packs: at most 64 entries, each at most 4 MiB uncompressed, at most 16 MiB in
  total, compression ratio at most 100:1, no encrypted entries, no nested directories
  (all files at the archive root, or all inside one top-level folder);
- PNGs: at most 4 MiB on disk, at most 4096x4096, decoded to RGBA8; sheet size must
  match `frames * frame_width` by `frame_height` exactly.

## Pixels

Packs are pixel art. The desktop app scales them by a whole number (nearest
neighbour) chosen from the monitor DPI, so a 32 px frame is 96-160 px on screen.
Fully transparent pixels let clicks through to whatever is underneath.

## Making a character from a picture

The "Make a character" window (`/make`, or the tray's Character menu) does
it all on this computer; the picture never leaves it and isn't kept.

1. **Choose picture...** reads any picture Windows can open (PNG, JPEG, HEIC
   with its extension, ...). A plain background, the whole pet in view and
   facing you work best.
2. **Background**: *Remove* takes away whatever is the colour of the
   picture's edges and touches them; *Remove more* also takes colours further
   from it; *Keep* uses the whole picture. A picture that is already
   see-through keeps its own transparency.
3. The pet is cropped, shrunk to fit a 32 px (*Small*) or 48 px (*Big*) frame
   with room to jump, given a few colours and, unless you pick *None*, a dark
   outline.
4. Every animation is drawn from that in code: a breath, a blink (if its eyes
   can be found; otherwise a nod), a shuffle, sleep with Zzz, waking, thinking
   dots, work, a celebration jump with sparkles, a dance, a "!" for notices, a
   scribble for errors, and being carried. Anchors for the wardrobe are set
   from its shape.
5. **Make it** writes an ordinary pack and installs it like an imported one,
   under an id made from its name.

The code is `littleguy_character::maker`. To look at the result outside the
app: `LITTLEGUY_PICTURE=<picture> LITTLEGUY_OUT=<folder> cargo test -p
little-guy make_from_a_picture -- --ignored`.
