# Gamification (phase 7)

XP, levels, achievements, the wardrobe, seasonal items and user pack import.
Code: `crates/rewards` (rules and commands), `crates/store/src/rewards.rs` and
migration 5 (storage), `crates/character` (item art, compositing, import).

The rules follow the plan: XP comes only from meaningful work, every grant is
deduplicated, nothing is ever taken away, and there is no pressure to come
back or to chat. A missed day simply ends a streak; it costs nothing.

## Progress is global

XP, achievements and the wardrobe are stored without a workspace id (plan,
section 6: "shared character, wardrobe and non-sensitive preferences only").
Switching workspace or character keeps them, and they survive restarts like
any other table. What a character *wears* is stored per character pack, since
an item that suits the walrus may not suit the dog; each character keeps its
own outfit.

The tables hold no project text: XP rows are keyed by a task or journal entry
id (random hex) or a date, plus fixed achievement and item ids and pack ids.

## XP

| Source | XP | Rule |
|---|---|---|
| Task completed | 10 | Once per task id: reopening and completing again earns nothing. The task must exist in the workspace and be done. |
| Journal entry | 3 | Each entry once; at most 5 entries a day earn XP (later ones are still counted, for 0 XP). |
| Report drafted | 5 | Once a day (`/report`, or the model's report tool). |
| Daily streak | 2 per day of the streak, at most 10 | Once a day, on the first XP of a day that continues a streak of 2 or more days. |

A day is the user's local date (the app's time zone). A streak is the number
of consecutive days with any XP; it ends quietly after a day without.

### Levels

Level 2 needs 50 XP; each further level asks 25 XP more than the one before
(50, 75, 100, ...). Total XP for level L is `50(L-1) + 25(L-1)(L-2)/2`:
level 3 at 125, 5 at 350, 10 at 1350. Ten completed tasks a day reach level
5 in about four days and level 10 in about two weeks. Levels stop at 99.

A level-up returns `Reward::LevelUp`; `celebration()` turns it into
`Input::Dance` (an achievement or new item into `Input::Celebrate`), with an
event id that is stable per level, so the behaviour engine never repeats it.

## Achievements

| Id | Name | How |
|---|---|---|
| `first_task` | First task | complete a task (unlocks the party hat) |
| `ten_tasks` | Ten down | complete 10 tasks |
| `hundred_tasks` | Century | complete 100 tasks |
| `first_journal` | Dear journal | write a journal entry |
| `first_decision` | Decider | record a journal entry of kind `decision` (unlocks the round glasses) |
| `first_report` | Reporter | draft a report (unlocks the bow tie) |
| `streak_3` | Three in a row | 3-day streak |
| `streak_5` | Five in a row | 5-day streak (unlocks the cozy scarf) |
| `level_5` | Level 5 | reach level 5 |
| `level_10` | Level 10 | reach level 10 |
| `dressed_up` | Dressed up | wear any item |
| `in_season` | In season | wear a seasonal item in its season |

## Wardrobe

| Item | Slot | Unlocked by |
|---|---|---|
| Party hat | head | First task |
| Beanie | head | level 3 |
| Round glasses | face | Decider |
| Bow tie | neck (`waist`) | Reporter |
| Cozy scarf | neck (`waist`) | Five in a row |
| Coffee mug | feet (prop) | level 5 |
| Winter hat (Santa style) | head | winter season |
| Ugly Christmas sweater | body | winter season |
| Witch hat | head | Halloween season |
| Flower crown | head | spring season |
| Hanukkah scarf (blue and white) | neck (`waist`) | Hanukkah season |
| Dreidel | feet (prop) | Hanukkah season |

One item per slot per character. Level and achievement items are unlocked
for good. Unlocks are re-checked on every award, so items added to the
catalog later reach users who already qualify.

### Seasons

Computed from the local date; the same windows every year (northern
hemisphere):

| Season | Window | Items |
|---|---|---|
| Winter | 1 December to 6 January | Winter hat, ugly Christmas sweater |
| Halloween | October | Witch hat |
| Spring | March to May | Flower crown |
| Hanukkah | 1 December to 2 January | Hanukkah scarf, dreidel |

Hanukkah's dates follow the Hebrew calendar. The window holds every night in
most years (the eighth night ends by 2 January at the latest); in the rare
years it starts in late November the first nights fall before it. A fixed window keeps the rule simple and testable without a calendar
library.

**Seasonal rule (decision):** a seasonal item appears in the wardrobe when its
season starts (on the first award of the season, or when the app calls
`refresh_season` at start-up). In season it can be worn by any character.
**Wearing it once in season keeps it for good**: from then on it can be worn
all year. An item never worn in its season goes quiet when the season ends
(`/wardrobe` lists it under "Still to find" with its window) and comes back
next year. So nobody loses an item they chose, and nothing nags anyone to
log in during a season.

### Commands

Handled by `littleguy_rewards::run_command` (call it before
`littleguy_work::run_command`, which answers unknown commands with an error):

- `/xp` or `/level`: level, XP bar, streak and counts, next level unlock.
- `/wardrobe`: opens the wardrobe window (below). `/wardrobe list` answers in
  words: what the current character wears, owned items by slot, in-season
  items, and what is still to find with how.
- `/wear <item>`: by id or name, any case (`/wear santa hat`, `/wear Winter hat`).
- `/unwear <slot|item>`: `head`, `face`, `neck` (or `waist`), `body` (or
  `sweater`), `feet`, or the item.
- `/achievements`: earned and still to earn.
- `/treat [what]`: a treat for a job well done (`/treat`, `/treat a biscuit`).
  The character celebrates and thanks you in its own words (the pack's
  `treat` personality line), and the reply counts its treats (kept per
  character in the `treats.<pack id>` setting). Treats earn no XP: XP follows
  the work itself, and a treat is free to give.

`/wear` and `/unwear` return `Action::WardrobeChanged { character_id }`;
`/treat` returns `Action::Treat { character_id, count }`, which the app turns
into the celebrate animation.

## The wardrobe window

`crates/desktop/src/ui/wardrobe.rs`, opened by `/wardrobe` and the tray's
"Wardrobe..." item: the character in its outfit (its idle animation) and a
tile for every item, in slot order. A click wears an item or takes it off
at once (`equip` / `unequip`, the same rules as the commands); a locked one
says how to get it. "Take it all off" clears every slot. Arrow keys move
around the tiles, Enter or Space picks, Esc closes. The window follows
`/wear`, `/unwear`, a character switch and new unlocks while it is open.

## Wardrobe art and compositing

Item art is text pixel art in `art/items/` (format: `tools/packgen/src/items.rs`
and the wardrobe section of [art-notes.md](art-notes.md)); packgen writes
`packs/items/<id>/`. Each item names a slot and an anchor, a pivot (the item
pixel placed on the anchor) and optional per-pack fits: a nudge, or a whole
drawing for packs whose eyes or heads differ.

`littleguy_character::Outfit` draws the worn items over each frame at that
frame's anchors (they move in sleep, dance and drag), in the order body,
neck, face, head, feet. A per-pack fit can list `in_front` colours: pixels of
the frame in those colours stay on top of the item, so the sweater keeps
each pack's outline (arms read over the knit), the laptop in the work pose
and the walrus's tusks in front. `compose_into` writes into a caller-kept buffer the size of
the frame, clipping anything outside it; after the first frame it allocates
nothing. `Outfit::margins(pack)` reports how far the items reach outside the
frame over every animation (only hats, upwards, at most 6 px with the bundled
art, in the penguin's celebration jump); `compose_padded_into` draws on a
canvas grown by those margins so tall hats are never cut.

Preview of every item on every pack: `docs/art-preview-wardrobe.png`
(`python tools/preview/wardrobe.py docs/art-preview-wardrobe.png 3 packs/items
packs/walrus packs/penguin packs/franklin packs/fiona packs/kerrigan
packs/kirby packs/rob`).

## Pack import

`littleguy_character::import_pack(source, user_dir, bundled_ids, replace)`
installs a user character pack from a folder or a `.zip` into the user packs
folder (`%LOCALAPPDATA%\LittleGuy\packs`) as `<user_dir>/<id>/`.

1. The source is read with the pack loader's own collectors. A `.zip` is read
   whole (at most 32 MiB) and checked entry by entry before anything is
   inflated, then inflated through size-limited readers that count the real
   bytes as they stream, never trusting the headers.
2. Only the accepted files are written into a staging folder,
   `<user_dir>/.import-staging/<unique>/`, which holds no `character.toml`
   itself, so pack discovery never lists it. Leftovers older than ten minutes
   are removed on the next import.
3. The staged folder is loaded with `CharacterPack::load` (the full manifest,
   PNG and anchor validation).
4. The id is checked: a bundled id is refused (a user pack never shadows a
   built-in), and so are Windows device names. If a user pack with that id
   exists (a folder of that name, or any folder or zip whose manifest has that
   id), nothing changes and `ImportOutcome::ConfirmReplace` asks the app to
   confirm; calling again with `replace = true` swaps it in (old folder moved
   aside, new one renamed into place, old one deleted; on failure the old one
   is put back) and removes any other copy with that id.

### Safety limits

| Check | Limit or rule |
|---|---|
| Paths | Flat names only: no `..`, no absolute paths, no drive letters or `:`, no `\`, no NUL or control characters, no Windows device names, at most 64 bytes. A zip may hold its files at the root or inside one top-level folder, nothing deeper. |
| Links | Symlinks in a zip (Unix mode) and symlinks, junctions or other reparse points in a folder are refused; the source itself must not be a link. |
| File types | `.png`, `.toml`, `.txt` and a bare `LICENSE` only (the loader also allows `.md`; import does not). Anything else, including files with no extension, is refused. |
| Entries | At most 64. |
| One file | At most 4 MiB inflated. |
| Total | At most 16 MiB inflated; the zip file itself at most 32 MiB. |
| Zip bombs | Declared size at most 100x the compressed size, checked before inflating; while inflating, a file is cut off at its budget (the smaller of 4 MiB and what is left of the total) and the real inflated size is checked against the same 100:1 ratio, so headers that lie are caught. |
| Encryption | Encrypted entries are refused. |
| PNGs | At most 4096x4096; sheet sizes must match the manifest exactly. |

Tests: `crates/character/tests/import.rs` has one per refusal, including a
zip whose headers claim 1000 bytes for 8 MiB of zeros.
