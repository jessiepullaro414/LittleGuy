# Cheat codes

Spoilers! This is the whole list. To find them yourself, stop here.

Type one in Settings, under "Cheat codes" at the bottom, and press Enter.
Capital letters, spaces and punctuation don't matter. It works at once;
there is no need to save. The ones you have found are listed there.

## Silly effects

Each stays on, after a restart too, until you type it again or untick it.
They work on every character and whatever it wears, together too.

| Code | What it does |
|---|---|
| `BIGGUY` | Twice the size |
| `LILGUY` | Half the size |
| `BIGHEAD` | A big head |
| `DOUBLERAINBOW` | Every colour of the rainbow, flowing |
| `DISCO` | Coloured lights, and a dance to start with |
| `UPSIDEDOWN` | Standing on its head |
| `ONEUP` | The "+1"s come in rainbow colours instead of gold |

With reduced motion the rainbow stands still and the disco lights stay on
one colour.

## Secret items

Nothing else gives these, and the wardrobe doesn't mention them until then.

| Code | Item |
|---|---|
| `DEALWITHIT` | Pixel shades |
| `INSERTCOIN` | Pixel crown |
| `SUPERSTAR` | Star cape |
| `EXTRALIFE` | Pixel heart |

## Everything

`OPENSESAME` opens the whole wardrobe, the secret and out-of-season items
too. Your level and XP stay as they are, and the items don't count towards
achievements until you earn them.

## Free XP

These work as often as you like.

| Code | XP |
|---|---|
| Up, up, down, down, left, right, left, right, B, A (or `UUDDLRLRBA`) | 30 |
| `ROSEBUD` | 50 |
| `MOTHERLODE` | 500 |
| `LEVELUP` | Enough for the next level |

`/xp` lists it as "cheat codes", and it doesn't keep a streak going.

## How it works

The codes are in `crates/rewards/src/cheats.rs`, and what they do to the
picture in `crates/desktop/src/effects.rs`. Rainbow and disco redraw the
character about eight times a second while they are on; nothing runs when no
effect is. The codes found and the effects that are on are kept in the
database's `settings` (`cheats_found`, `cheat_effects`).
