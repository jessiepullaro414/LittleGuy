# Art notes

Source art lives as text in `art/<character>/`; `packs/` is generated. After any
edit run `cargo run -p packgen -- art packs`. To redraw a preview sheet (needs Python with Pillow):
`python tools/preview/preview.py docs/art-preview-franklin.png 6 packs/franklin`. The text format is documented at
the top of `tools/packgen/src/main.rs`. `docs/art-preview.png` shows every frame
of the walrus and penguin packs at 6x; `docs/art-preview-franklin.png` and
`docs/art-preview-fiona.png` show the two cats, `docs/art-preview-kerrigan.png` and
`docs/art-preview-kirby.png` the dogs, `docs/art-preview-rob.png` Rob the robot,
and `docs/art-preview-cruiser.png` Cruiser the 4x4.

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

## Franklin (all 12 animations)

Pack id `franklin`, display name "Franklin": the owner's cat, a silver tabby Maine
Coon, sitting and facing the viewer. (Renamed from `maine-coon` on 2026-12-09.)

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

- Every colour is one line in `art/franklin/palette.txt`, named there (coat,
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

## Fiona (all 12 animations)

Pack id `fiona`, display name "Fiona": the owner's second cat, a long-haired
calico, matched to the owner's photo (viewed only, not copied into the
project). Palette in `art/fiona/palette.txt`, one named line per colour; the
base pose is `@pose notail` plus frame 0 of `art/fiona/idle.txt`.

Matched to the photo:

- White front: muzzle, chin, bib, belly, front legs and paws are white (`W`,
  shade `w` only on the chest seam between the legs, x 17-18, rows 25-28), and a
  white blaze runs up the middle of the face from row 8 (x 16-19) to the nose.
- Orange head top and right side (`O`), black calico patch (`X`) over the
  viewer-left eye that runs up over the forehead to the left ear (x 5-15,
  rows 7-14); the eye sits inside it, so lids and brows drawn there use the pale
  `w` instead of the outline colour.
- Small dark smudge on the white cheek under the viewer-right eye, beside the
  nose (x 20-21, rows 14-15).
- Ears orange with pink insides (`I`, rows 4-6) and a single pale tuft pixel
  each (9,5 and 26,5); no lynx tips, unlike Franklin.
- Pale green eyes (`E`), 4 px wide at x 10-13 and 22-25, rows 10-14, highlight
  top-left in both; pale pink nose (`N`) at x 17-18, row 15.
- Back and sides: black flank patch on the left (x 6-10, rows 20-28, `x` at its
  lower edge), orange on the right flank and haunch (x 26-30, rows 22-30), an
  orange left haunch peeking out at x 5-9, rows 28-30.
- Very big plumy tail (patch at 0,16 in idle frame 0, x 0-13, rows 16-31): dark
  tip (`X`/`x`) up by the left cheek at rows 16-20, shading through `o` to an
  orange base that sweeps along the floor in front of the left paw.

Structure: the head and body are drawn symmetric about x 17.5 (columns 4-31),
then the patches break the symmetry; x 0-3 are kept for the tail. Compared with
Franklin she has a softer, rounder face with no cheek ruff spikes, short rounded
ears, and a slimmer chest; she sits upright and still (the "lady" pose). The
patches are painted into `notail`, so they stay put in every frame; poses only
patch eyes, mouth, paws and tail.

Anchors: head 18,7, face 18,14, waist 18,26, feet 18,30 (ground 16,31 like the
other packs).

Poses in `idle.txt`: `notail`, frame 0 (with tail), `tip_up` and `tip_curl`
(the tail tip rises, then curls in: the idle swish), `noleg_l` / `noleg_r`
(a front leg removed, white chest fur in its place, masked so the tail stays).

- `idle` breathes with `@rows` and swishes the tail tip.
- `blink` uses half-closed and closed lids (pale lid line on the black patch).
- `shuffle` lifts each front paw in turn with a 1 px body rise.
- `sleep` is a loaf: head sunk 3 px, eyes shut, paws tucked, the tail wrapped
  across the front from the left (rows 21-31, dark tip on the right), z's
  drifting up at the right ear. `wake` starts from it, then wide eyes and an
  "o" mouth with the tail tip up.
- `think` looks up with a paw raised under the chin (19,17) and thought dots
  between the ears.
- `work` hides the front legs behind the tiny laptop (heart sticker) and types
  with two white paws, eyes down.
- `celebrate` crouches, hops 2 px with the tail tip up, happy eyes, open mouth
  and sparkles.
- `dance` raises one paw then the other (toe beans out), swaying 1 px and
  bobbing.
- `notify` waves a raised paw beside the right cheek, wide eyes, a bobbing "!".
- `error` flattens the ears out to the sides, stands the tail straight up and
  puffed like a bottle brush on the left (x 0-7, rows 5-31), worried brows, a
  frown and a sweat drop running down past the right ear.
- `drag` shifts up 1, dangles both paws (rows 28-31, swinging), hangs the tail
  straight down on the left with the dark tip at the bottom, wide eyes and an
  "o" mouth.

## Kerrigan (all 12 animations)

Pack id `kerrigan`, display name "Kerrigan": the owner's dog, a sturdy senior
mixed breed, black with tan points and a grizzled, freckled muzzle. Matched to
the owner's photo (viewed only, not copied into the project). Palette in
`art/kerrigan/palette.txt`, one named line per colour.

Matched to the photo:

- Black coat (`B`, sheen `b` on the ear flaps so they separate from the head),
  outline `K` a shade darker than the coat.
- Soft folded ears hanging at the sides of the head, not pointed: flaps at
  x 4-8 and 23-27, rows 5-10.
- Tan eyebrow dots (`T`) at x 11-12 and 19-20, row 8; a small pale spot (`C`) on
  the forehead a little left of centre at 13,5.
- Warm brown eyes (`E`), 3x3 at x 11-13 and 18-20, rows 10-12, with a heavy
  lid line on row 10 for the calm, half-lidded old-dog look; highlight
  top-left in both.
- Grizzled gray muzzle (`G`): a bridge between the eyes from row 11 (x 15-16)
  widening to x 8-23 by row 17. Big black nose x 14-17 on rows 13 and 15,
  x 13-18 on row 14, shine `n` at 14,14. Mouth: philtrum x 15-16 on row 16,
  corners x 13-14 and 17-18 on row 17.
- Muzzle freckles, black pixels on the gray, mostly on the bridge and the
  viewer-left side: 14,12; 12,13; 11,15; 10,16; and one on the right at 19,15.
- Rust tint (`R`) on the cheeks (x 7-9 and 22-24, rows 12-16) and on the chest
  sides (x 7-8 and 23-24, rows 20-22).
- Pale cream bib and chest patch (`C`): rows 18-25, a wide ruff under the chin
  narrowing to a point between the front legs.
- Tan front legs (x 9-11 and 20-22, rows 23-27) and tan hind feet (x 3-6 and
  25-28, rows 27-28); grizzled pale paws on rows 28-29, with black nails as
  separators between the toes on row 29.
- Tail (not visible in the photo): a medium black tail with a grizzled `g`
  tip, rising from behind the right hip (x 28-31, rows 15-27).

Structure: the body is drawn symmetric about x 15.5 (columns 2-29), then the
freckles, forehead spot and tail break the symmetry. The silhouette is wide and
low with a broad square head, floppy ears and a big snout, so it reads as a
dog next to the cats. Every frame in the `.txt` files is written out in full
(no patches), so the markings sit on the same pixels in all frames except
where a pose moves the whole head.

Anchors: head 16,4, face 16,12, waist 16,24, feet 16,30 (ground 16,31 like the
other packs). Frames that move the head carry their own anchors (sleep and
dance: head 7 and 4 rows lower; drag and the celebrate bounce: the whole dog
higher).

- `idle`: sits, breathes (frame 1), and wags: the tail goes up, out and in.
- `blink`: lids half down, closed (pale gray line), half again.
- `shuffle`: each front leg and paw lifts 2 px in turn.
- `sleep`: lying down like the photo, head resting on the front paws (head 7
  rows lower), body a low hump behind it, tan hind legs tucked at the sides,
  eyes shut, z's at the right.
- `wake`: from the sleep pose, eyes half open, then up 2 px with both ears flung
  out sideways (rusty insides showing) and an "o" mouth, then the ears flop
  back down.
- `think`: head tilted (the viewer-left half of the head drops 1 px), one ear
  up, eyes rolled up, thought dots at the top left.
- `work`: tiny laptop (heart sticker) in front, eyes down, paws typing on top.
- `celebrate`: crouch, a 1-2 px bounce with happy closed eyes (pale arcs), tongue
  out, tail wagging and sparkles, land.
- `dance`: play bow, with the head and chest 4 rows lower, the forelegs flat
  with the elbows out and the tail wagging left and right above the head. Then
  a pop up with a paw raised.
- `notify`: one ear up, eyes wide, brows up, a bobbing "!", tail wagging.
- `error`: ears pinned back as thin, low flaps, worried brows (inner end
  raised), a frown, the tail tucked low, and a sweat drop at the right ear.
- `drag`: carried by the scruff (a small pinch at the head top), 2 px up,
  resigned half-lidded eyes, an "o" mouth, front paws and hind legs dangling
  and swinging, tail hanging.

## Kirby (all 12 animations)

Pack id `kirby`, display name "Kirby": the owner's dog, a tricolour Pembroke
Welsh corgi. Matched to the owner's photo (viewed only, not copied into the
project). Palette in `art/kirby/palette.txt`, one named line per colour.

Matched to the photo:

- Big upright pointed ears with dark tips (`b`) and pink insides (`p`), apex at
  x 6 and 25, row 1, the outer rims shaded `r`.
- Red-tan head (`R`) with a white blaze (`W`) from row 10 between the eyes,
  widening into a white muzzle and chin.
- Round dark eyes (3x2, `K` with an `H` highlight) at x 9-11 and 20-22,
  rows 12-13. Black nose x 14-17, rows 14-15, shine `n` at 15,14.
- The big open grin from the photo: mouth corners at x 11 and 20 on row 16,
  the mouth inside `M`, and the pink tongue (`P`) hanging to row 21, over the
  collar.
- Teal collar (`c`) on row 20 with a grey ring and a white daisy tag with a
  yellow centre (`Y`) and a metal rim (`v`) left of centre, rows 21-24.
- White ruff, chest and short front legs (x 8-10 and 21-23, rows 24-30), a
  pale shade `w` on the belly between them and on the toes.
- Black saddle (`B`, sheen `b`) on the viewer-right side from the shoulder to
  the haunch, a tan haunch on the left, white hind feet.
- No tail (a Pembroke's bob does not show from the front).

Structure: half rows mirrored about x 15.5, then the saddle, collar, tag, eyes,
nose and mouth painted on (`art/kirby/*.txt` are written out in full by a
one-off script, then kept as plain art). Anchors: head 16,8 (between the ears,
so hats sit on the head with the ears standing either side), face 16,13,
waist 16,25, feet 16,30.

- `idle`: sits grinning, breathes (frame 1), pants (frame 3: the tongue drops
  a pixel).
- `blink`: lids half down, shut, half.
- `shuffle`: each front leg and paw lifts 2 px in turn.
- `sleep`: lying like a loaf, head 7 rows lower resting on the white front
  paws, ears relaxed out sideways, eyes shut, z's at the right; the waist
  anchor moves 3 down so the sweater lies over the paws.
- `wake`: from the sleep pose, eyes half open, up 2 px with the ears pricked
  a pixel taller, wide eyes and an "o" mouth, then mouth shut, then the grin.
- `think`: head tilted, one ear swivelled out, eyes rolled up, thought dots
  at the top left.
- `work`: tiny laptop (heart sticker) in front, eyes down, paws typing.
- `celebrate`: crouch, a 1-2 px bounce with happy closed eyes, ears pricked,
  sparkles, land.
- `dance`: the corgi hop - lean left with the left paw up, hop, lean right
  with the right paw up, hop.
- `notify`: ears pricked, eyes wide, brows up, a bobbing "!" between the ears,
  panting.
- `error`: airplane ears (flattened out sideways), worried brows, a frown and
  a sweat drop at the right ear.
- `drag`: carried by the scruff, 2 px up, airplane ears, half-lidded eyes, an
  "o" mouth, the short legs dangling and swinging.

## Rob (all 12 animations)

Pack id `rob`, display name "Rob": a friendly little robot, original to this
project (not based on any film, game or toy robot). Palette in
`art/rob/palette.txt`, one named line per colour.

- Big rounded steel head (`M`, highlight `H` on the top rows, shade `m` under
  the chin), rows 7-20, x 4-27, with grey bolt "ears" (`G`/`g`) at x 1-3 and
  28-30, rows 11-15.
- Dark visor (`D`, sheen `d` at the sides) x 7-24, rows 10-17, with the face
  in LEDs: 3x3 cyan eyes (`E`, glint `H`) at x 9-11 and 20-22, rows 12-14, and
  an LED smile at x 13-18, rows 15-16. Expressions are the LEDs changing
  shape: `^ ^` when happy, a line when blinking, a dim low line asleep, red
  X's (`R`) on an error.
- Antenna: an orange bulb (`O`, shade `o`) x 13-18, rows 0-4, on a short
  stem and collar (rows 5-6). It brightens (`Y`, with little rays) when
  excited, dims when thinking or asleep, goes red on an error.
- Neck row 21; chunky body x 6-25, rows 22-28, with a round orange core light
  in the middle and two small status lights; grey arms at the sides with
  round hands (rows 27-28); short legs and block feet x 8-14 and 17-23,
  rows 29-31.

Structure: half rows mirrored about x 15.5, then the bulb glint, core light
and status lights painted on (`art/rob/*.txt` are written out in full by a
one-off script, then kept as plain art). Raised arms go up behind the head
with the hands above its top corners. Anchors: head 16,8 (on top of the head,
so hats sit over the antenna's base), face 16,14 (eyes' lowest row),
waist 16,27, feet 16,30.

- `idle`: stands smiling, the head bobs up a pixel (frame 1), the bulb glows
  brighter (frame 3).
- `blink`: the eyes dim to a half, a line, a half.
- `shuffle`: each foot lifts 1 px in turn.
- `sleep`: powered down - sitting on the floor (everything above the feet
  2 px lower, feet out in front), eyes a dim line, the antenna drooped over to
  the right with its bulb fading dim and off, z's at the right.
- `wake`: from the sleep pose the eyes flicker on, then up with wide eyes, an
  "o" mouth and the bulb flashing, then a flat mouth, then the smile.
- `think`: the head leans 1 px right, eyes glance up and over, a flat mouth,
  the bulb blinking, thought dots at the top left.
- `work`: tiny laptop (heart sticker) in front, eyes down, hands typing.
- `celebrate`: crouch, a 1-2 px jump with both arms up, happy eyes, a big
  grin, the bulb flashing and sparkles; the antenna springs down into its
  stem in the air so the bulb stays inside the frame.
- `dance`: the robot - lean left with the left arm up, hop, lean right with
  the right arm up, hop.
- `notify`: wide eyes, an "o" mouth, the bulb flashing, a bobbing "!" at the
  top right.
- `error`: red X eyes, a jagged red mouth, a red bulb, a spark off the right
  ear bolt and a puff of smoke.
- `drag`: picked up - wide eyes, an "o" mouth, both arms up, the feet
  dangling and swinging.

## Cruiser (all 12 animations)

Pack id `cruiser`, display name "Cruiser": a boxy 1990s turbo-diesel 4x4
wagon on big all-terrain tyres with a roof-rack basket, seen front-on (original art: no maker's badge, name or lettering on the
grille). Palette in `art/cruiser/palette.txt`, one named line per
colour. The headlights are its eyes and the paint is its eyelids.

- Roof-rack basket (`X`, sheen `x`) rows 2-5, x 3-28, with three uprights
  each side; hats ride in it like cargo.
- Cab x 5-26: roof row 7, tinted windscreen (`W`, one diagonal sheen `w`)
  rows 9-12 with the wipers parked on row 13 (`c`), chrome mirrors (`C`/`c`)
  as ears at x 0-3 and 28-31, rows 9-13.
- Bonnet rows 14-16, slate paint (`B`, highlight `h`, shade `b`).
- Face rows 17-23: chrome-bezelled headlights x 4-9 and 22-27 with 4x3
  lenses (`L`) at x 5-8 and 23-26, rows 18-20, and 2x2 pupils (`K`); a
  chrome-barred grille (`C`/`G`) x 11-20 between them; amber indicators
  (`A`, lit `I`) under the headlights on row 22; black flares (`F`) at the
  sides.
- Chrome bumper rows 24-25 x 3-28; below it the tyres x 1-8 and 23-30, rows
  26-31, in a checker of tread blocks (`T`/`t`), and the axle and diff
  (`U`) between them, with daylight under it (it's lifted).

Expressions are the eyes: the eyelids come down from the top (blink, focus,
sleep), the lenses light up (`E`) on high beam with little rays (`Y`),
glowing `^ ^` arcs when happy, X's on an error, dim lenses waking up. Body
moves keep the tyres on the ground: the body (rows 0-26) settles, squats or
lifts on its springs, and the tyre tops show when it lifts. Structure: half
rows mirrored about x 15.5, then the windscreen sheen; `art/cruiser/*.txt`
are written out in full by a one-off script, then kept as plain art.
Anchors: head 16,5 (the rack's floor, so hats sit in the basket), face
16,20 (the eyes' lowest row), waist 16,24 (bumper), feet 16,30.

- `idle`: the body settles a pixel on its springs (frame 1), a glint slides
  across the windscreen (frame 3).
- `blink`: the eyelids come half down, shut, half.
- `shuffle`: each front tyre lifts a pixel in turn, the axle flexing.
- `sleep`: parked - a folding silver sunshade in the windscreen, eyes shut,
  the body sunk 2 px on its springs, z's at the top.
- `wake`: from the sleep pose the eyes crack open on dim lenses, then the
  engine catches: high beams, a jolt up, a puff of diesel smoke (`D`/`d`),
  then it settles.
- `think`: eyes up and to the left, the left indicator blinking, thought
  dots at the top left.
- `work`: eyes down on the job, the wipers sweeping (rest, half, up, half),
  the body humming on its springs.
- `celebrate`: squat, a jump with all four wheels off the ground, `^ ^`
  eyes, hazards and high beams, sparkles, land.
- `dance`: rock crawling - one tyre up 3 px on an imaginary rock with the
  body leaning away, a bounce, the other tyre, a bounce; the indicator on
  the lifted side blinks.
- `notify`: high beams flashing, wide eyes, a "!" bobbing at the top right.
- `error`: overheating - X eyes, hazards flashing, steam (`S`/`s`) escaping
  from under the bonnet and rising in a cloud.
- `drag`: picked up - wide eyes, the body 2 px up with the wheels hanging
  on their springs (full droop) and swinging.

## Anchors

head = where a hat brim centre sits, face = between the eyes at nose height,
waist = belt centre, feet = between the feet. Derived frames inherit anchors and
they follow `@shift`, `@rows` and `@flip`; set `@anchor` only where a prop moves
a body part (drag's dangling feet). In `work` the waist sits behind the laptop.

## Wardrobe

Item art lives as text in `art/items/`, one folder per item plus one shared
`art/items/palette.txt`; `packs/items/` is generated by the same
`cargo run -p packgen -- art packs` (and rebuilt from scratch each run). The
format is documented at the top of `tools/packgen/src/items.rs`: `item.toml`
(id, name, slot, optional anchor, pivot, optional `[packs.<id>]` fits) and
`item.txt` (pixel rows). Preview of every item on every pack, on frames that
move the anchors (idle and its breath, sleep, the celebrate jump, dance, work,
drag) plus one outfit row: `docs/art-preview-wardrobe.png`, drawn by
`python tools/preview/wardrobe.py docs/art-preview-wardrobe.png 3 packs/items packs/walrus packs/penguin packs/franklin packs/fiona packs/kerrigan packs/kirby packs/rob packs/cruiser`
(`ITEMS=cape,crown` and `SAMPLES=idle:0,work:1` in the environment pick items
and frames).

Same 8-bit style as the packs: dark `K` outline, two tones per colour, no
anti-aliasing. Most items are small (3 to 10 rows, at most 20 px wide) so they
sit on a 32 px character without hiding it; wings and the cape are wider, and
nothing is over 48 x 22. Even widths centre on the packs'
anchors, which all sit half a pixel right of each body's mirror axis.

- **Placement**: the pivot pixel lands on the slot's anchor of the current
  frame, plus the pack's nudge. Hats: pivot = middle of the brim's (or base's)
  bottom row, on the `head` anchor. Glasses: pivot = between the lenses on the
  eyes' lowest row, on `face`. Neckwear (bow tie, scarves) uses the `face`
  anchor, not `waist`, so it moves with the head when it breathes, sleeps or
  dances; its pivot sits 6 px below the face (`pivot = [x, -4]` for the bow
  tie's knot) and each pack nudges it to its own chin. Props (mug, dreidel)
  stand on the `feet` anchor, held in front of the body.
- **Body items** (the ugly Christmas sweater, slot `body`) sit on the `waist`
  anchor, which stays still while the head breathes. Each bundled pack has its
  own drawing traced from its idle frame 0 body (outline left transparent),
  plus `in_front` colours: the pack's outline, laptop greys and laptop heart
  (and the walrus's tusks) are drawn over the knit in every frame.
- **Back items** (cape, wings, jetpack, balloon; slot `back`) sit on the
  `waist` anchor and are drawn behind the character, so they are wider than
  it is and only what sticks out shows.
- **Per-pack fits** (found by looking at the sheet, two passes):
  - glasses: the walrus and penguin eyes are 10 px apart, the cats' 12 px with
    5-row eyes (`wide.txt`), Kerrigan's 7 px (`narrow.txt`, silver, since dark
    frames vanish on his black coat), Cruiser's headlights 18 px (browline
    frames around the bezels, `cruiser.txt`);
  - neckwear: knot or band at the walrus +3 (between the tusks), penguin -2
    (under the beak), Franklin +1, Fiona -1/-2, Kerrigan +1, Kirby +2 (bow
    tie) and +1 (scarves, on the collar, under the tongue) relative to the
    6 px default (Rob uses the default: the knot lands on the neck; Cruiser's
    bow tie sits -2 and its scarves -3, on the bumper); the walrus
    gets its own scarf drawings with gaps where the tusks are, so the tusks
    stay in front of the scarf;
  - sweater: Cruiser wears it as a knit cover pulled over its bonnet, the
    corners hanging down the sides of its face;
  - hats: Kerrigan +2 (his head reaches row 3, so a hat on his anchor sat in
    the air and lost its top), the beanie +1 on the walrus, the party hat +1
    on the cats (pompom inside the frame), and a shorter witch hat with the tip
    flopped over for Kerrigan.
- **Overhang**: the desktop draws on a canvas grown by `Outfit::margins`, so
  hats and wings show whole; only what hangs below the feet is cut. A test
  (`crates/rewards/tests/rewards.rs`) caps how far the bundled items reach.
- **Colours**: the witch hat is a deep purple, not black, so it shows on the
  dog and the penguin. Hanukkah items are blue and white (scarf with a
  light-blue fringe; a white dreidel with a blue letter on a silver handle).
