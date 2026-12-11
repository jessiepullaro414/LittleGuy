//! Whole outfits: saved by name, put on at once, or picked at random.

use littleguy_character::Slot;
use littleguy_store::Store;
use littleguy_work::jiff::tz::TimeZone;
use littleguy_work::jiff::Timestamp;

use crate::{equip, equipped, inventory, item, unequip, user, ItemDef, Result, Reward};

/// The setting they are saved in: a line each, `name<TAB>id,id`. Saved
/// outfits belong to the user, so every character can wear them.
const SETTING: &str = "outfits";
const MAX_OUTFITS: usize = 30;
const MAX_NAME: usize = 24;

/// A saved outfit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedOutfit {
    pub name: String,
    pub items: Vec<&'static ItemDef>,
}

/// What happened when several items were put on.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Dressed {
    pub on: Vec<&'static ItemDef>,
    /// Locked or out of season, so left off.
    pub missing: Vec<&'static ItemDef>,
    pub rewards: Vec<Reward>,
}

/// An outfit's name as it is kept: lower case, single spaces.
fn clean_name(name: &str) -> Result<String> {
    let name = name
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    if name.is_empty() {
        return Err(user(
            "What should I call it? Try `/outfit save movie night`.",
        ));
    }
    let fine = |c: char| c.is_alphanumeric() || " '-".contains(c);
    if name.chars().count() > MAX_NAME || !name.chars().all(fine) {
        return Err(user(format!(
            "An outfit's name is up to {MAX_NAME} letters, digits and spaces."
        )));
    }
    if ["save", "delete", "list"].contains(&name.as_str()) {
        return Err(user("That name is a command; pick another."));
    }
    Ok(name)
}

/// Every saved outfit, oldest first.
pub fn saved_outfits(store: &Store) -> Result<Vec<SavedOutfit>> {
    let text = store.get_setting(SETTING)?.unwrap_or_default();
    Ok(text
        .lines()
        .filter_map(|l| {
            let (name, ids) = l.split_once('\t')?;
            Some(SavedOutfit {
                name: name.to_string(),
                items: ids.split(',').filter_map(item).collect(),
            })
        })
        .collect())
}

fn store_outfits(store: &Store, all: &[SavedOutfit]) -> Result<()> {
    let lines: Vec<String> = all
        .iter()
        .map(|o| {
            let ids: Vec<&str> = o.items.iter().map(|d| d.id).collect();
            format!("{}\t{}", o.name, ids.join(","))
        })
        .collect();
    store.set_setting(SETTING, &lines.join("\n"))?;
    Ok(())
}

/// Saves what `character_id` is wearing as `name` (replacing an outfit of
/// that name).
pub fn save_outfit(store: &Store, character_id: &str, name: &str) -> Result<SavedOutfit> {
    let name = clean_name(name)?;
    let items: Vec<_> = equipped(store, character_id)?
        .iter()
        .map(|e| e.def)
        .collect();
    if items.is_empty() {
        return Err(user("Nothing is being worn, so there's no outfit to save."));
    }
    let mut all = saved_outfits(store)?;
    let new = SavedOutfit { name, items };
    let full = all.len() >= MAX_OUTFITS;
    match all.iter_mut().find(|o| o.name == new.name) {
        Some(o) => *o = new.clone(),
        None if full => {
            return Err(user(format!(
                "That's {MAX_OUTFITS} outfits already. `/outfit delete` one first."
            )))
        }
        None => all.push(new.clone()),
    }
    store_outfits(store, &all)?;
    Ok(new)
}

/// Forgets an outfit; false if there was none of that name.
pub fn delete_outfit(store: &Store, name: &str) -> Result<bool> {
    let name = clean_name(name)?;
    let mut all = saved_outfits(store)?;
    let before = all.len();
    all.retain(|o| o.name != name);
    store_outfits(store, &all)?;
    Ok(all.len() < before)
}

/// The outfit called `name`.
pub fn find_outfit(store: &Store, name: &str) -> Result<SavedOutfit> {
    let name = clean_name(name)?;
    let found = saved_outfits(store)?.into_iter().find(|o| o.name == name);
    found.ok_or_else(|| {
        user(format!(
            "There's no outfit called \"{name}\". `/outfit` lists them."
        ))
    })
}

/// Takes everything off `character_id`; true if it wore anything.
pub fn undress(store: &Store, character_id: &str) -> Result<bool> {
    let worn = equipped(store, character_id)?;
    for e in &worn {
        unequip(store, character_id, e.slot)?;
    }
    Ok(!worn.is_empty())
}

/// Puts on `items` and nothing else. What can't be worn today is left off.
pub fn dress(
    store: &Store,
    character_id: &str,
    items: &[&'static ItemDef],
    now: Timestamp,
    tz: &TimeZone,
) -> Result<Dressed> {
    let have = inventory(store, now, tz)?;
    let can = |d: &ItemDef| have.iter().any(|w| w.def.id == d.id && w.wearable());
    let (on, missing): (Vec<&ItemDef>, Vec<&ItemDef>) = items.iter().copied().partition(|d| can(d));
    undress(store, character_id)?;
    let mut rewards = Vec::new();
    for d in &on {
        rewards.extend(equip(store, character_id, d.id, now, tz)?);
    }
    Ok(Dressed {
        on,
        missing,
        rewards,
    })
}

/// A surprise: something for about two spots in three, at least one thing
/// in all, from what can be worn today. The same `seed` picks the same.
pub fn surprise(
    store: &Store,
    character_id: &str,
    seed: u64,
    now: Timestamp,
    tz: &TimeZone,
) -> Result<Dressed> {
    let have = inventory(store, now, tz)?;
    let worn: Vec<&str> = equipped(store, character_id)?
        .iter()
        .map(|e| e.def.id)
        .collect();
    let mut state = seed;
    // SplitMix64, as the behaviour engine uses.
    let mut next = |n: usize| {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % n.max(1) as u64) as usize
    };
    let mut picks = Vec::new();
    let mut spare = Vec::new();
    for slot in Slot::ALL {
        let all: Vec<_> = have
            .iter()
            .filter(|w| w.def.slot == slot && w.wearable())
            .map(|w| w.def)
            .collect();
        // Something else than what is on, where there is a choice.
        let fresh: Vec<_> = all
            .iter()
            .copied()
            .filter(|d| !worn.contains(&d.id))
            .collect();
        let from = if fresh.is_empty() { &all } else { &fresh };
        if from.is_empty() {
            continue;
        }
        let pick = from[next(from.len())];
        if next(3) < 2 {
            picks.push(pick);
        } else {
            spare.push(pick);
        }
    }
    if picks.is_empty() {
        match spare.first() {
            Some(d) => picks.push(d),
            None => {
                return Err(user(
                    "There's nothing to wear yet. Finish a task to unlock the first item.",
                ))
            }
        }
    }
    dress(store, character_id, &picks, now, tz)
}
