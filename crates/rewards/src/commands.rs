//! Slash commands: `/xp` (or `/level`), `/wardrobe`, `/wear <item>`,
//! `/unwear <slot|item>`, `/outfit [save|delete] <name>`, `/surprise`,
//! `/achievements [all|tickets|code|...]`, `/quests`, `/treat [what]`.

use std::fmt::Write as _;

use littleguy_character::Slot;
use littleguy_store::{Store, XpKind};
use littleguy_work::fmt::md;
use littleguy_work::{Action, Ctx, Reply};

use crate::achievements::{earned, Stats};
use crate::{
    delete_outfit, dress, equip, equipped, find_item, find_outfit, find_slot, inventory,
    local_date, progress, quests, rank, save_outfit, saved_outfits, surprise, unequip, unlock,
    unlock_hint, AchievementDef, Dressed, Group, ItemDef, ItemState, Result, Reward, RewardsError,
    Unlock, ACHIEVEMENTS, CATALOG, QUEST_XP, SWEEP_XP,
};

/// The setting the desktop keeps the current character's pack id in.
pub const CHARACTER_SETTING: &str = "character";
const DEFAULT_CHARACTER: &str = "walrus";

fn ok(markdown: String) -> Reply {
    Reply {
        markdown,
        actions: Vec::new(),
        is_error: false,
        buttons: Vec::new(),
    }
}

fn err(markdown: String) -> Reply {
    Reply {
        markdown,
        actions: Vec::new(),
        is_error: true,
        buttons: Vec::new(),
    }
}

/// Handles the rewards commands for the current character (the
/// `character` setting, else the walrus). Returns `None` for any other
/// text, so the caller can try `littleguy_work::run_command` next.
pub fn run_command(store: &Store, ctx: &Ctx<'_>, text: &str) -> Option<Reply> {
    command_name(text)?;
    let character = store
        .get_setting(CHARACTER_SETTING)
        .ok()
        .flatten()
        .unwrap_or_else(|| DEFAULT_CHARACTER.to_string());
    run_command_for(store, ctx, &character, text)
}

fn command_name(text: &str) -> Option<&str> {
    let rest = text.trim().strip_prefix('/')?;
    let name = rest.split(char::is_whitespace).next()?;
    matches!(
        name,
        "xp" | "level"
            | "wardrobe"
            | "wear"
            | "unwear"
            | "outfit"
            | "outfits"
            | "surprise"
            | "achievements"
            | "quest"
            | "quests"
            | "treat"
    )
    .then_some(name)
}

/// [`run_command`] for an explicit character pack id.
pub fn run_command_for(
    store: &Store,
    ctx: &Ctx<'_>,
    character_id: &str,
    text: &str,
) -> Option<Reply> {
    let name = command_name(text)?;
    let arg = text.trim()[1 + name.len()..].trim();
    let r = match name {
        "xp" | "level" => xp(store, ctx),
        "wardrobe" => wardrobe(store, ctx, character_id),
        "wear" => wear(store, ctx, character_id, arg),
        "unwear" => unwear(store, character_id, arg),
        "outfit" | "outfits" => outfits(store, ctx, character_id, arg),
        "surprise" => {
            let seed = ctx.now.as_nanosecond() as u64;
            surprise(store, character_id, seed, ctx.now, ctx.tz)
                .map(|d| dressed(character_id, &d, "Ta-da!"))
        }
        "treat" => treat(store, ctx, character_id, arg),
        "quest" | "quests" => quest_list(store, ctx),
        _ => achievements(store, ctx, arg),
    };
    Some(r.unwrap_or_else(|e: RewardsError| err(e.message())))
}

fn display_name(character_id: &str) -> String {
    let mut c = character_id.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

fn xp(store: &Store, ctx: &Ctx<'_>) -> Result<Reply> {
    let p = progress(store)?;
    let today = local_date(ctx.now, ctx.tz);
    let day = today.to_string();
    let mut s = format!("**Level {}: {}** · {} XP\n\n", p.level, rank(p.level), p.xp);
    if let Some(tenths) = (p.level_xp * 10).checked_div(p.level_span) {
        let filled = tenths.min(10) as usize;
        let _ = writeln!(
            s,
            "`[{}{}]` {} / {} XP to level {}",
            "#".repeat(filled),
            "-".repeat(10 - filled),
            p.level_xp,
            p.level_span,
            p.level + 1
        );
    }
    let earned_today: u64 = store.xp_tally(Some(&day))?.iter().map(|t| t.xp).sum();
    let _ = writeln!(
        s,
        "\nToday: +{earned_today} XP · Streak: {} · Achievements: {} of {}",
        match p.streak_on(today) {
            0 => "none yet".to_string(),
            1 => "1 day".to_string(),
            n => format!("{n} days"),
        },
        earned(store)?.len(),
        ACHIEVEMENTS.len(),
    );
    s.push_str("\n**Today's quests**\n");
    s.push_str(&quest_lines(store, ctx)?);
    let from = sources(store)?;
    if !from.is_empty() {
        let _ = writeln!(s, "\nAll your XP: {from}.");
    }
    if let Some(next) = CATALOG
        .iter()
        .filter_map(|i| match i.unlock {
            Unlock::Level(l) if l > p.level => Some((l, i)),
            _ => None,
        })
        .min_by_key(|(l, _)| *l)
    {
        let _ = writeln!(s, "\nNext unlock: {} at level {}.", next.1.name, next.0);
    }
    let mut reply = ok(s);
    reply.buttons = vec![littleguy_work::Button {
        label: "Achievements".into(),
        command: "/achievements".into(),
    }];
    Ok(reply)
}

/// Where the XP came from, biggest first: "Messages 120, Tasks 90".
fn sources(store: &Store) -> Result<String> {
    let mut by: Vec<(&str, u64)> = Vec::new();
    for t in store.xp_tally(None)? {
        let name = match t.kind {
            XpKind::Message | XpKind::Bonus => "messages",
            XpKind::Task => "tasks",
            XpKind::Journal => "journal",
            XpKind::Report => "reports",
            XpKind::Focus => "focus",
            XpKind::Streak => "streaks",
            XpKind::Quest | XpKind::Sweep => "quests",
            XpKind::Achievement => "achievements",
            XpKind::Commit
            | XpKind::PullRequest
            | XpKind::Merge
            | XpKind::Review
            | XpKind::Code => "code",
            XpKind::Ticket | XpKind::TicketUpdate | XpKind::Comment | XpKind::Page => "tickets",
            XpKind::Lookup | XpKind::Tool => "tools",
            XpKind::Cheat => "cheat codes",
        };
        match by.iter_mut().find(|(n, _)| *n == name) {
            Some((_, xp)) => *xp += t.xp,
            None => by.push((name, t.xp)),
        }
    }
    by.retain(|(_, xp)| *xp > 0);
    by.sort_by_key(|(n, xp)| (std::cmp::Reverse(*xp), *n));
    let parts: Vec<String> = by.iter().map(|(n, xp)| format!("{n} {xp}")).collect();
    Ok(parts.join(", "))
}

fn quest_lines(store: &Store, ctx: &Ctx<'_>) -> Result<String> {
    let mut s = String::from("\n");
    for q in quests(store, local_date(ctx.now, ctx.tz))? {
        let _ = if q.done() {
            writeln!(s, "- **Done:** {}", q.def.what)
        } else {
            let (have, need) = (q.have, q.def.need);
            writeln!(s, "- {} ({have}/{need})", q.def.what)
        };
    }
    Ok(s)
}

/// `/quests`
fn quest_list(store: &Store, ctx: &Ctx<'_>) -> Result<Reply> {
    let lines = quest_lines(store, ctx)?;
    Ok(ok(format!(
        "**Today's quests**\n{lines}\n{QUEST_XP} XP each, and {SWEEP_XP} more for all three. \
         Tomorrow brings new ones."
    )))
}

fn wardrobe(store: &Store, ctx: &Ctx<'_>, character_id: &str) -> Result<Reply> {
    let inv = inventory(store, ctx.now, ctx.tz)?;
    let worn = equipped(store, character_id)?;
    let mut s = format!("**Wardrobe** ({} is wearing ", display_name(character_id));
    if worn.is_empty() {
        s.push_str("nothing)\n\n");
    } else {
        let names: Vec<_> = worn.iter().map(|e| e.def.name).collect();
        let _ = writeln!(s, "{})\n", names.join(", "));
    }
    let mut any = false;
    for slot in Slot::ALL {
        let here: Vec<String> = inv
            .iter()
            .filter(|w| w.def.slot == slot && w.wearable())
            .map(|w| {
                let wearing = worn.iter().any(|e| e.def.id == w.def.id);
                let mut t = if wearing {
                    format!("**{}** (wearing)", w.def.name)
                } else {
                    w.def.name.to_string()
                };
                if w.state == ItemState::InSeason {
                    let window = w.def.season().map_or("", |s| s.window());
                    let _ = write!(t, " (in season {window}; wear it to keep it)");
                }
                t
            })
            .collect();
        if !here.is_empty() {
            any = true;
            let _ = writeln!(s, "- {}: {}", slot_label(slot), here.join(", "));
        }
    }
    if !any {
        s.push_str("Nothing to wear yet. Finish a task to unlock the first item.\n");
    }
    let locked: Vec<String> = inv
        .iter()
        .filter(|w| !w.wearable())
        .map(|w| format!("{} ({})", w.def.name, unlock_hint(w.def)))
        .collect();
    if !locked.is_empty() {
        let _ = writeln!(s, "\nStill to find: {}.", locked.join(", "));
    }
    // Suggest something actually wearable (and not already worn).
    let example = inv
        .iter()
        .find(|w| w.wearable() && !worn.iter().any(|e| e.def.id == w.def.id))
        .map(|w| w.def.name.to_lowercase());
    match example {
        Some(name) => {
            let _ = write!(s, "\n`/wear {name}` · `/unwear head`");
        }
        None if !worn.is_empty() => s.push_str("\n`/unwear head`"),
        None => {}
    }
    Ok(ok(s))
}

fn slot_label(slot: Slot) -> &'static str {
    match slot {
        Slot::Head => "Head",
        Slot::Face => "Face",
        Slot::Waist => "Neck",
        Slot::Feet => "Feet",
        Slot::Body => "Body",
        Slot::Back => "Back",
    }
}

fn wear(store: &Store, ctx: &Ctx<'_>, character_id: &str, arg: &str) -> Result<Reply> {
    if arg.is_empty() {
        return Ok(err(
            "Wear what? Try `/wear party hat`; `/wardrobe` lists what you have.".into(),
        ));
    }
    let Some(def) = find_item(arg) else {
        return Ok(err(format!(
            "There's no \"{}\" in the wardrobe. `/wardrobe` lists the items.",
            md(arg)
        )));
    };
    let rewards = equip(store, character_id, def.id, ctx.now, ctx.tz)?;
    let mut s = format!(
        "{} is wearing the **{}**.",
        display_name(character_id),
        def.name
    );
    for r in &rewards {
        if let Reward::Achievement { .. } | Reward::ItemUnlocked { .. } = r {
            let _ = write!(s, "\n\n{}", r.message());
        }
    }
    let mut reply = ok(s);
    reply.actions.push(Action::WardrobeChanged {
        character_id: character_id.to_string(),
    });
    Ok(reply)
}

fn unwear(store: &Store, character_id: &str, arg: &str) -> Result<Reply> {
    let slot = find_slot(arg).or_else(|| find_item(arg).map(|d| d.slot));
    let Some(slot) = slot else {
        return Ok(err(
            "Take off what? Try `/unwear head` (or face, neck, body, feet, back), or an item's name."
                .into(),
        ));
    };
    match unequip(store, character_id, slot)? {
        Some(def) => {
            let mut reply = ok(format!("Took off the **{}**.", def.name));
            reply.actions.push(Action::WardrobeChanged {
                character_id: character_id.to_string(),
            });
            Ok(reply)
        }
        None => Ok(ok(format!(
            "{} isn't wearing anything there.",
            display_name(character_id)
        ))),
    }
}

fn names(items: &[&ItemDef]) -> String {
    let n: Vec<&str> = items.iter().map(|d| d.name).collect();
    n.join(", ")
}

/// The reply once several items have been put on.
fn dressed(character_id: &str, d: &Dressed, opening: &str) -> Reply {
    let who = display_name(character_id);
    let mut s = match d.on.as_slice() {
        [] => format!("{who} can't wear any of that today."),
        on => format!("{opening} {who} is wearing: **{}**.", names(on)),
    };
    if !d.missing.is_empty() {
        let _ = write!(s, "\n\nLeft off for now: {}.", names(&d.missing));
    }
    for r in &d.rewards {
        let _ = write!(s, "\n\n{}", r.message());
    }
    let mut reply = ok(s);
    reply.actions.push(Action::WardrobeChanged {
        character_id: character_id.to_string(),
    });
    reply
}

/// `/outfit` lists them, `/outfit <name>` puts one on, `/outfit save
/// <name>` keeps what is worn now, `/outfit delete <name>` forgets one.
fn outfits(store: &Store, ctx: &Ctx<'_>, character_id: &str, arg: &str) -> Result<Reply> {
    let (word, rest) = arg
        .split_once(char::is_whitespace)
        .map_or((arg, ""), |(a, b)| (a, b.trim()));
    match word.to_ascii_lowercase().as_str() {
        "" | "list" => {
            let all = saved_outfits(store)?;
            if all.is_empty() {
                return Ok(ok("No outfits saved yet. Dress up in `/wardrobe`, then \
                              `/outfit save movie night` keeps the look."
                    .into()));
            }
            let mut s = String::from("**Outfits**\n\n");
            for o in &all {
                let _ = writeln!(s, "- **{}**: {}", md(&o.name), names(&o.items));
            }
            let mut reply = ok(s);
            reply.buttons = all
                .iter()
                .take(4)
                .map(|o| littleguy_work::Button {
                    label: o.name.clone(),
                    command: format!("/outfit {}", o.name),
                })
                .collect();
            Ok(reply)
        }
        "save" => {
            let o = save_outfit(store, character_id, rest)?;
            Ok(ok(format!(
                "Saved **{}**: {}. `/outfit {}` puts it on.",
                md(&o.name),
                names(&o.items),
                o.name
            )))
        }
        "delete" => Ok(if delete_outfit(store, rest)? {
            ok("Forgot that outfit.".into())
        } else {
            err("There's no outfit of that name. `/outfit` lists them.".into())
        }),
        _ => {
            let o = find_outfit(store, arg)?;
            let d = dress(store, character_id, &o.items, ctx.now, ctx.tz)?;
            Ok(dressed(character_id, &d, "Looking good!"))
        }
    }
}

/// The setting that counts the treats a character has had.
pub fn treats_setting(character_id: &str) -> String {
    format!("treats.{character_id}")
}

/// Longest treat name kept in the reply, in characters.
const MAX_TREAT_CHARS: usize = 40;

/// `/treat [what]`: a reward for a job well done. Counts the treats per
/// character and asks the app for a celebration. No XP beyond its message's:
/// XP follows the work itself, and a treat is free to give.
fn treat(store: &Store, ctx: &Ctx<'_>, character_id: &str, what: &str) -> Result<Reply> {
    let key = treats_setting(character_id);
    let count = store
        .get_setting(&key)?
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0)
        .saturating_add(1);
    store.set_setting(&key, &count.to_string())?;
    let snack = treat_name(what);
    let verb = ["gobbles up", "happily munches", "crunches", "savours"][(count % 4) as usize];
    let total = match count {
        1 => "The first treat!".to_string(),
        n => format!("That's treat number {n}."),
    };
    let mut said = format!("*{} {verb} {snack}.* {total}", display_name(character_id));
    if count >= 10 {
        for r in unlock(store, "spoiled", ctx.now, ctx.tz)? {
            let _ = write!(said, "\n\n{}", r.message());
        }
    }
    let mut reply = ok(said);
    reply.actions.push(Action::Treat {
        character_id: character_id.to_string(),
        count,
    });
    Ok(reply)
}

/// "biscuit" -> "the biscuit", "a biscuit" stays; escaped and shortened.
fn treat_name(what: &str) -> String {
    let what: String = what
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_TREAT_CHARS)
        .collect();
    if what.is_empty() {
        return "the treat".into();
    }
    let first = what
        .split(' ')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let determiner = matches!(
        first.as_str(),
        "a" | "an"
            | "the"
            | "some"
            | "this"
            | "that"
            | "my"
            | "your"
            | "another"
            | "one"
            | "two"
            | "three"
    );
    if determiner {
        md(&what)
    } else {
        format!("the {}", md(&what))
    }
}

/// `/achievements`: what's earned and what is nearest, a line or two for
/// each group; `/achievements tickets` (or `all`) is the full list.
fn achievements(store: &Store, ctx: &Ctx<'_>, arg: &str) -> Result<Reply> {
    let got = earned(store)?;
    let stats = Stats::read(store, &local_date(ctx.now, ctx.tz).to_string())?;
    let in_group = |g: Group| ACHIEVEMENTS.iter().filter(move |a| a.group == g);
    let is_got = |a: &AchievementDef| got.contains(a.id);

    let full: Vec<Group> =
        match arg.to_lowercase().as_str() {
            "" => Vec::new(),
            "all" => Group::ALL.to_vec(),
            other => match Group::find(other) {
                Some(g) => vec![g],
                None => return Ok(err(
                    "Try `/achievements`, `/achievements all`, or one of chat, tasks, tickets, \
                     code, levels, style or secret."
                        .into(),
                )),
            },
        };
    let count = ACHIEVEMENTS.iter().filter(|a| is_got(a)).count();
    let mut s = format!("**Achievements** ({count} of {})\n", ACHIEVEMENTS.len());
    for g in full.iter().copied() {
        let _ = write!(s, "\n**{}**\n\n", g.name());
        for a in in_group(g) {
            let tier = a.tier.name();
            let _ = if is_got(a) {
                writeln!(s, "- **{}** ({tier}): {}", a.name, a.hint)
            } else if g == Group::Secret {
                writeln!(s, "- ??? ({tier})")
            } else {
                writeln!(s, "- {} ({tier}): {}", a.name, toward(a, &stats))
            };
        }
    }
    if full.is_empty() {
        for g in Group::ALL {
            let earned: Vec<&str> = in_group(g).filter(|a| is_got(a)).map(|a| a.name).collect();
            let all = in_group(g).count();
            let _ = write!(s, "\n**{}** {} of {all}", g.name(), earned.len());
            if !earned.is_empty() {
                let _ = write!(s, ": {}", earned.join(", "));
            }
            s.push('\n');
            if g == Group::Secret {
                continue;
            }
            // The nearest, by how much of the way is done.
            let mut open: Vec<&AchievementDef> = in_group(g).filter(|a| !is_got(a)).collect();
            let part = |a: &AchievementDef| {
                let (have, need) = stats.toward(a.goal).unwrap_or((0, 1));
                have.saturating_mul(1000) / need.max(1)
            };
            open.sort_by_key(|a| std::cmp::Reverse(part(a)));
            for a in open.iter().take(2) {
                let _ = writeln!(s, "- {}: {}", a.name, toward(a, &stats));
            }
        }
        s.push_str("\n`/achievements all` lists every one, `/achievements tickets` just those.");
    }
    Ok(ok(s))
}

/// How to earn it, and how far along it is: "open 25 tickets (3/25)".
fn toward(a: &AchievementDef, stats: &Stats) -> String {
    match stats.toward(a.goal) {
        Some((have, need)) if need > 1 => format!("{} ({}/{need})", a.hint, have.min(need)),
        _ => a.hint.to_string(),
    }
}
