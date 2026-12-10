# Art notes

Source art lives as text in `art/<character>/`; `packs/` is generated. After any
edit run `cargo run -p packgen -- art packs`. To redraw a preview sheet (needs Python with Pillow):
`python tools/preview/preview.py docs/art-preview-cat.png 6 packs/maine-coon`. The text format is documented at
the top of `tools/packgen/src/main.rs`. `docs/art-preview.png` shows every frame
of the walrus and penguin packs at 6x; `docs/art-preview-cat.png` shows the Maine Coon.

All art is original to this project (CC0-1.0), not based on any game or mascot.

## Walrus (all 12 animations)

- Frame 0 of `idle.txt` is the hand-drawn base; the other animations copy it and
  patch the face, flippers or props. `celebrate`, `dance`, `notify` and `drag`
  build their poses as named `@pose`s at the top of their file.
- Feature coordinates in the base (x, y of the top-left corner):
  left eye block 9,12 and right eye block 19,12 (4x3, pupils 2x3 with a
  highlight top-left); mouth 14,21 (4x2); side flippers x 1-2 / 29-30, rows 23-27;
  tuft rows 4-6; tusks rows 21-25.
- Eye sets used: open, half (`KKKK` lid), closed (flat line), asleep (`u`),
  happy (`^`), wide (4x4, wake and drag), looking up (think), looking down (work).
- Breathing is `@rows 0 26 -1` / `+1`: everything above the belly moves 1 px.

## Penguin (idle, blink, think, celebrate only)

Deliberately partial so the "missing animation falls back to idle" path is
tested. Eyes are 4x4 at 9,12 and 19,12 (highlight inside, since they sit on the
white face), beak 14,15.

## Maine Coon (all 12 animations)

Pack id `maine-coon`. A silver tabby Maine Coon, sitting and facing the viewer.

**Matched to the owner's cat photo** (2026-12-09). From the photo: pale cool silver
coat with crisp black tabby markings (no beige), bold black forehead "M" stripes,
black "mascara" lines running from the outer eye corners down the cheeks, dotted
whisker pads, big round green-gold eyes with large pupils, peachy-pink nose,
white muzzle and chin, tall pointed ears with pale pink insides, lynx tufts plus
pale wisps fanning sideways out of the ears, a huge white ruff with fluffy
cheeks, black bracelets on pale forelegs and pale paws. Not from the photo: the
tail (not visible there; drawn long, bushy, silver with black rings and a dark
tip), the chibi proportions (big head and eyes, like the walrus) and the poses.
Long white whiskers were tried as white lines on the face but read as teeth at
32 px, so the mascara lines and pad dots carry that area instead.

- Every colour is one line in `art/maine-coon/palette.txt`, named there (coat,
  stripes, ruff, muzzle, nose, inner ear, ear wisps `F`, eyes `E`...).
- The cat is symmetric about x = 13.5 (columns 0-27), with the tail on the right.
  So the anchors sit at x 14 (head 14,7, face 14,14, waist 14,26, feet 14,30),
  two pixels left of the walrus; the pack's ground point stays 16,31.
- `idle.txt` holds the body without a tail as the hand-drawn pose `notail`;
  frame 0 is `notail` plus the tail patch at 19,7. `sleep`, `error` and `drag`
  start from `idle:notail` and draw their own tail.
- Feature coordinates in idle frame 0 (x, y of the top-left corner):
  - ears: left x 3-8, right x 19-24, rows 2-7 (pink `I` inside); lynx tufts
    x 3 and x 24, rows 0-1; ear wisps `F` at 0,3 1,4 0,5 2,5 1-2,6 0-1,7 and
    mirrored (27,3 ... 26-27,7);
  - forehead M: three black crown stripes, x 10 / 13-14 / 17 on rows 8-9,
    closing in to x 11 and 16 on row 10;
  - eyes: 4x5 blocks at 6,10 and 18,10 (`BKKB / EWKE / EKKE / EKKE / BEEB`,
    highlight top-left in both);
  - mascara lines: 5,14 to 3,16 and 22,14 to 24,16;
  - nose 13-14,15; mouth (a "w") rows 16-17, x 11-16; whisker-pad dots `D` at
    10,16 9,17 and 17,16 18,17; white muzzle x 9-18, rows 14-21;
  - ruff (`C`) rows 17-27 across x 0-27, spiky edge at x 0 rows 17-23 (the
    right edge is behind the tail);
  - forelegs x 5-11 and x 16-22, rows 26-28, black bracelets on rows 27-28;
    paws rows 29-30 (toe lines on row 30), floor outline row 31; the right paw's
    outer half is behind the tail;
  - tail (patch at 19,7): rows 7-17 sit behind the head (visible x 28-31, dark
    tip rows 7-10); from row 18 it is drawn in front of the ruff and right haunch,
    up to 9 px of fur wide (x 21-31 at its fullest, rows 19-27), fluffy jagged
    edges, slanted black rings (`S` with a `D` lead-in) on rows 14-15, 19-20,
    24-25 and 28-29, and its base wraps forward round the right paw (x 20-29,
    rows 28-31).
- Eye sets used: open, half (`KKKK` lid), closed (line on row 13), asleep
  (curve), looking up (think), looking down (work), happy `^` (celebrate, dance),
  wide 4x6 at 6,9 / 18,9 (wake, notify, drag).
- Idle breathing is `@rows 0 25 -1` / `+1`. The tail swish is two idle poses:
  `tail_up` (patch at 27,6, tip one pixel higher) and `tail_lean` (patch at 27,7,
  tip flicks out to the right). Other animations reuse them (`idle:tail_up` in
  wake and celebrate; notify and dance repeat the same tip patch on top of a
  `noleg_*` pose).
- Raised paws: idle poses `noleg_l` / `noleg_r` replace a front leg with chest
  fur (patches at 5,26 and 14,26; the right one stops at the tail). A raised paw
  with toe beans is a 6x7 patch at 0,14 (left, dance) or 22,14 (right, dance and
  notify).
- `think`: eyes up, thought dots between the ears, and the right paw (from
  `noleg_r`) resting against the jaw under the right eye: a round white paw with
  one pink bean on a short pale-silver foreleg with one bracelet, 6x9 patch at
  17,16.
- `work` covers the forelegs with chest fur (patch at 2,26, stopping at the
  tail) and puts the laptop at 8,24 with typing paws above it.
- `sleep` is a loaf: the head sinks 3 px with `@rows 0 25 3`, rows 0-2 are
  cleared (the shift repeats the tuft row), then the tail (patch at 0,20) comes
  round from behind on the right (x 22-30, rows 20-27) and wraps across the
  front on rows 27-31, under the tucked white paws (x 4-10 and 13-19, rows 25-27),
  dark tip curling up at x 0-3. `wake` starts from it.
- `error` flattens the ears out sideways (patches at 0,0 and 18,0) and stands
  the tail straight up, puffed like a bottle brush (patch at 22,1: spiky tip
  above the right ear, behind the head on rows 7-17, in front of the haunch
  below), plus worried brows, a frown and a sweat drop sliding down over the
  left ear (x 4-8).
- `drag` shifts up 1, stretches the forelegs so the paws dangle (rows 28-31),
  hangs the tail straight down in front of the right haunch (patch at 22,15,
  dark tip at rows 29-31) and swings the paws.

## Anchors

head = where a hat brim centre sits, face = between the eyes at nose height,
waist = belt centre, feet = between the feet. Derived frames inherit anchors and
they follow `@shift`, `@rows` and `@flip`; set `@anchor` only where a prop moves
a body part (drag's dangling feet). In `work` the waist sits behind the laptop.
