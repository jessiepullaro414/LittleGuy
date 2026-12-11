# Gamification (phase 7)

XP, levels, achievements, the wardrobe, seasonal items and user pack import.
Code: `crates/rewards` (rules and commands), `crates/store/src/rewards.rs` and
migrations 5 to 7 (storage), `crates/character` (item art, compositing, import).

The rules: everything you do with Little Guy earns a little (every message
at least 1 XP), real work earns a lot more, every grant is deduplicated, and
nothing is ever taken away. A missed day simply ends a streak; it costs
nothing. XP is only ever worth hats: the model isn't told about it, and
deleting things never earns any.

## Progress is global

XP, achievements and the wardrobe are stored without a workspace id (plan,
section 6: "shared character, wardrobe and non-sensitive preferences only").
Switching workspace or character keeps them, and they survive restarts like
any other table. What a character *wears* is stored per character pack, since
an item that suits the walrus may not suit the dog; each character keeps its
own outfit.

The tables hold no project text: XP rows are keyed by a task, journal entry
or tool call id (random hex), a time, a date or a hash, plus fixed achievement
and item ids and pack ids. Totals by kind are kept by a trigger
(`xp_totals`), so a message costs about a millisecond however long the
history is.

## XP

| Source | XP | Rule |
|---|---|---|
| Message | 1 or more | Everything sent in the chat, commands and buttons included. +1 from 200 characters, +1 more from 600, +1 for mentioning a ticket (`OPS-12`) or linking an issue or pull request. About one in twenty is lucky: +5. |
| First message of the day | 5 | Once a day. |
| A busy chat | 5, 10, 15 | At 10, 25 and 50 messages in a day. |
| Task completed | 10 | Once per task id: reopening and completing again earns nothing. The task must exist in the workspace and be done. +5 if its priority is high. |
| Journal entry | 3 | Each entry once; at most 5 entries a day earn XP. |
| Report drafted | 5 | Once a day (`/report`, or the model's report tool). |
| Focus session finished | 1 per 5 minutes | At most 12. One that was stopped earns only its journal entry. |
| Commit | 5 | Each once, when `/digest` (or the digest job) sees it; at most 10 a day. |
| Daily quest | 15 | Three a day, and 25 more for all three. |
| Achievement | 10, 25, 50 or 100 | Bronze, silver, gold or platinum, once. |
| Daily streak | 2 per day of the streak, at most 10 | Once a day, on the first XP of a day that continues a streak of 2 or more days. |

And for what is done through connected tools (Jira, GitHub, GitLab,
Confluence, ...):

| Tool call | XP | Earning per day |
|---|---|---|
| Pull request opened, or merged | 20 | 5 each |
| Review | 15 | 8 |
| Wiki page written | 10 | 5 |
| Ticket or issue opened | 8 | 10 |
| Branch, file or push | 6 | 10 |
| Ticket moved, edited or assigned | 5 | 15 |
| Comment | 4 | 15 |
| Any other write | 2 | 20 |
| Looking something up | 1 | 25 |
| Anything destructive | 0 | |

Past a daily number things still count (for achievements and quests), for 0
XP. The source is the tool audit (`mcp_calls`): after a chat reply ends, each
call that ran and succeeded is awarded once. What it was is worked out from
the tool's name (`crates/rewards/src/tools.rs`), since every server names
things its own way. Approval works exactly as before and doesn't look at any
of this.

A plain message's point and a look-up's only float up as a "+1" (below);
the rest gets a line under the reply too.

A day is the user's local date (the app's time zone). A streak is the number
of days in a row with any XP but an achievement's or a cheat code's; a weekend off doesn't
break it. It ends quietly after a working day without.

Cheat codes give XP too, as often as they are typed: [cheats.md](cheats.md).
`/xp` shows it apart.

### The chat's header

After the title, two circles. Pointing at one says what it counts; a click
asks for more (and earns no XP, unlike a message).

- **XP**: the level, in a ring that fills towards the next. A click is `/xp`.
- **Context**: how much of the model's context window the chat fills, in
  percent; orange from 75, red from 90. The number is the server's own count
  from the last reply when it gives one, else an estimate. A click is
  `/context`. Without a model there is no such circle.

### The "+1"s

`crates/desktop/src/ui/pops.rs`: earned XP floats up in pixel letters, a "+1"
for each point (past 30 at once, in bigger steps), and the XP ring counts up
with them; a new level says "LEVEL UP!". They rise from the ring while the
chat is open, else from the character's head (not in quiet mode or a focus
session). With reduced motion a single "+5"
shows for a moment and stays put. They are drawn
in a click-through window that exists only while something floats.

### Quests

`crates/rewards/src/quests.rs`: three a day, drawn from the date, so every
run of the app agrees without storing anything. At most two are about tools
or commits, and only of kinds already done on an earlier day, so nobody is
asked to review a pull request without a code host. Tomorrow brings others.

### Levels

Level 2 needs 50 XP; each further level asks 25 XP more than the one before
(50, 75, 100, ...). Total XP for level L is `50(L-1) + 25(L-1)(L-2)/2`:
level 3 at 125, 5 at 350, 10 at 1350, 20 at 5225. Levels stop at 99. Each has
a rank, from Intern to Office legend (`rank()`).

A level-up returns `Reward::LevelUp`; `celebration()` turns it into
`Input::Dance` (an achievement or new item into `Input::Celebrate`), with an
event id that is stable per level, so the behaviour engine never repeats it.

## Achievements

75 of them, in `crates/rewards/src/achievements.rs`: chat, tasks and focus,
tickets, code, levels and streaks, style, and a few secret ones that
`/achievements` shows only as "???". Most are counts over the XP events, so
adding one is adding a line. One added to the app later is given at the next
start to anyone who has already earned it, XP included.

Some unlock a wardrobe item: the party hat (first task), top hat (10 tasks),
halo (100), cupcake (first journal entry), round glasses (first decision),
bow tie (first report), chef hat (3-day streak), cozy scarf (5-day streak),
trophy (level 10), cool shades (wear anything), clipboard (first ticket),
magnifying glass (first review), medal (first merge) and rocket (10 merges).

## Wardrobe

64 items in six slots: head, face, neck (`waist`), body, feet (props that
stand in front) and back (behind the character).

| Unlocked by | Items |
|---|---|
| The start (level 1) | Propeller cap, bandana, rubber duck, balloon |
| Level 2 | Cowboy hat, moustache |
| Level 3 | Beanie, striped tee, game controller |
| Level 4 | Headphones, necktie, 3D glasses |
| Level 5 | Coffee mug, hero cape, traffic cone, hi-vis vest |
| Level 6 | Viking helmet, eye patch, boombox |
| Level 7 | Pirate hat, gold chain |
| Level 8 | Tuxedo, jetpack, bag of swag |
| Level 9 | Crown |
| Level 10 | Angel wings |
| Level 12 | Graduation cap |
| Level 20 | Dragon wings |
| An achievement | Party hat, round glasses, bow tie, cozy scarf, cupcake, chef hat, top hat, trophy, halo, cool shades, clipboard, magnifying glass, medal, rocket (see above for which) |
| A season | See below |
| A cheat code | Four secret ones: [cheats.md](cheats.md) |

One item per slot per character. Level and achievement items are unlocked
for good. Unlocks are re-checked on every award, so items added to the
catalog later reach users who already qualify; `catch_up` does the same at
start-up.

### Seasons

Computed from the local date; the same windows every year (northern
hemisphere):

| Season | Window | Items |
|---|---|---|
| Winter | 1 December to 6 January | Winter hat, ugly Christmas sweater, reindeer antlers, elf hat, fairy lights, candy cane |
| Halloween | October | Witch hat, pumpkin hat, skeleton suit, bat wings |
| Valentine's | February | Heart glasses |
| Spring | March to May | Flower crown, bunny ears |
| Summer | June to August | Flower lei, aloha shirt |
| Hanukkah | 1 December to 2 January | Hanukkah scarf, dreidel, menorah |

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

- `/xp` or `/level`: level and rank, XP bar, today's XP, streak, quests, where
  the XP came from, next level unlock.
- `/quests`: today's three.
- `/wardrobe`: opens the wardrobe window (below). `/wardrobe list` answers in
  words: what the current character wears, owned items by slot, in-season
  items, and what is still to find with how.
- `/wear <item>`: by id or name, any case (`/wear santa hat`, `/wear Winter hat`).
- `/unwear <slot|item>`: `head`, `face`, `neck` (or `waist`), `body` (or
  `sweater`), `feet`, `back`, or the item.
- `/outfit`: the saved outfits. `/outfit save <name>` keeps what the character
  is wearing, `/outfit <name>` puts it on (any character), `/outfit delete
  <name>` forgets it.
- `/surprise`: a random outfit from what is unlocked.
- `/achievements`: earned, and the nearest of each group. `/achievements all`
  lists every one with progress; `/achievements tickets` (or `jira`, `code`,
  `github`, `chat`, `tasks`, `levels`, `style`, `secret`) just those.
- `/treat [what]`: a treat for a job well done (`/treat`, `/treat a biscuit`).
  The character celebrates and thanks you in its own words (the pack's
  `treat` personality line), and the reply counts its treats (kept per
  character in the `treats.<pack id>` setting). A treat earns no more than any message: XP
  follows the work itself, and a treat is free to give.

`/wear` and `/unwear` return `Action::WardrobeChanged { character_id }`;
`/treat` returns `Action::Treat { character_id, count }`, which the app turns
into the celebrate animation.

## The wardrobe window

`crates/desktop/src/ui/wardrobe.rs`, opened by `/wardrobe` and the tray's
"Wardrobe..." item: the character in its outfit (its idle animation), a tab
for each slot (a dot marks one with something worn) and a tile for every item
on the open tab. A click wears an item or takes it off
at once (`equip` / `unequip`, the same rules as the commands); a locked one
says how to get it. "Surprise me" picks an outfit; "Take it all off" clears
every slot. Arrow keys move
around the tiles, Enter or Space picks, Esc closes. The window follows
`/wear`, `/unwear`, a character switch and new unlocks while it is open.

## Wardrobe art and compositing

Item art is text pixel art in `art/items/` (format: `tools/packgen/src/items.rs`
and the wardrobe section of [art-notes.md](art-notes.md)); packgen writes
`packs/items/<id>/`. Each item names a slot and an anchor, a pivot (the item
pixel placed on the anchor) and optional per-pack fits: a nudge, or a whole
drawing for packs whose eyes or heads differ.

`littleguy_character::Outfit` draws the worn items over each frame at that
frame's anchors (they move in sleep, dance and drag): the back first, behind
the character, then body, neck, face, head, feet over it. A per-pack fit can list `in_front` colours: pixels of
the frame in those colours stay on top of the item, so the sweater keeps
each pack's outline (arms read over the knit), the laptop in the work pose
and the walrus's tusks in front. `compose_into` writes into a caller-kept buffer the size of
the frame, clipping anything outside it; after the first frame it allocates
nothing. `Outfit::margins(pack)` reports how far the items reach outside the
frame over every animation; `compose_padded_into` draws on a canvas grown by
those margins, which is what the desktop does, so tall hats and wings are
never cut (except below the feet, where the taskbar often is).
`Outfit::hat_height(pack)` is how far a hat rises above the frame, so the
chat can open above it.

Preview of every item on every pack: `docs/art-preview-wardrobe.png`
(`python tools/preview/wardrobe.py docs/art-preview-wardrobe.png 3 packs/items
packs/walrus packs/penguin packs/franklin packs/fiona packs/kerrigan
packs/kirby packs/rob packs/cruiser`).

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
