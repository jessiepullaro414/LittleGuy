//! Cheat codes, typed in Settings. Some are only for show, some give a
//! wardrobe item nothing else does, and some give XP. `docs/cheats.md` has
//! the list, for those who would rather not guess.

use crate::catalog::{item, Unlock, CATALOG};
use crate::{level_for, local_date, settle, user, xp_for_level};
use crate::{Result, Reward, XpReason, MAX_LEVEL};
use littleguy_store::{Store, XpKind};
use littleguy_work::jiff::tz::TimeZone;
use littleguy_work::jiff::Timestamp;

/// Something a code changes about how the character looks, until it is
/// typed again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    Giant,
    Tiny,
    BigHead,
    Rainbow,
    Disco,
    UpsideDown,
    /// The "+1"s come in every colour.
    RainbowOnes,
}

/// What a code does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheatKind {
    Effect(Effect),
    /// A wardrobe item nothing else gives.
    Item(&'static str),
    /// Every wardrobe item.
    EveryItem,
    /// This much XP, every time.
    Xp(u32),
    /// What is missing to the next level.
    LevelUp,
}

/// A cheat code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cheat {
    /// As [`find_cheat`] compares it: capital letters and digits. It is kept
    /// in the settings, so don't change one.
    pub code: &'static str,
    /// What the list of found ones calls it.
    pub name: &'static str,
    pub kind: CheatKind,
}

impl Cheat {
    pub fn effect(&self) -> Option<Effect> {
        match self.kind {
            CheatKind::Effect(e) => Some(e),
            _ => None,
        }
    }
}

const fn cheat(code: &'static str, name: &'static str, kind: CheatKind) -> Cheat {
    Cheat { code, name, kind }
}

/// Every code, in the order of the list of found ones.
pub const CHEATS: &[Cheat] = &[
    cheat("BIGGUY", "Giant", CheatKind::Effect(Effect::Giant)),
    cheat("LILGUY", "Tiny", CheatKind::Effect(Effect::Tiny)),
    cheat("BIGHEAD", "Big head", CheatKind::Effect(Effect::BigHead)),
    cheat(
        "DOUBLERAINBOW",
        "Rainbow",
        CheatKind::Effect(Effect::Rainbow),
    ),
    cheat("DISCO", "Disco", CheatKind::Effect(Effect::Disco)),
    cheat(
        "UPSIDEDOWN",
        "Upside down",
        CheatKind::Effect(Effect::UpsideDown),
    ),
    cheat(
        "ONEUP",
        "Rainbow +1s",
        CheatKind::Effect(Effect::RainbowOnes),
    ),
    cheat(
        "DEALWITHIT",
        "Pixel shades",
        CheatKind::Item("pixel_shades"),
    ),
    cheat("INSERTCOIN", "Pixel crown", CheatKind::Item("pixel_crown")),
    cheat("SUPERSTAR", "Star cape", CheatKind::Item("star_cape")),
    cheat("EXTRALIFE", "Pixel heart", CheatKind::Item("pixel_heart")),
    cheat("OPENSESAME", "The whole wardrobe", CheatKind::EveryItem),
    cheat("UUDDLRLRBA", "30 XP", CheatKind::Xp(30)),
    cheat("ROSEBUD", "50 XP", CheatKind::Xp(50)),
    cheat("MOTHERLODE", "500 XP", CheatKind::Xp(500)),
    cheat("LEVELUP", "The next level", CheatKind::LevelUp),
];

/// The code the user typed, whatever the case, spaces and punctuation. The
/// one of all arrows and letters can be spelt out, or be real arrows.
pub fn find_cheat(typed: &str) -> Option<&'static Cheat> {
    let mut code = String::new();
    for c in typed.chars().take(200) {
        match c {
            '\u{2191}' => code.push('U'),
            '\u{2193}' => code.push('D'),
            '\u{2190}' => code.push('L'),
            '\u{2192}' => code.push('R'),
            c if c.is_ascii_alphanumeric() => code.push(c.to_ascii_uppercase()),
            _ => {}
        }
    }
    if code == "UPUPDOWNDOWNLEFTRIGHTLEFTRIGHTBA" {
        code = "UUDDLRLRBA".into();
    }
    CHEATS.iter().find(|c| c.code == code)
}

/// What [`use_cheat`] gave.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Cheated {
    pub rewards: Vec<Reward>,
    /// Wardrobe items it added.
    pub items: usize,
}

/// Gives what a code gives. An effect gives nothing: how the character looks
/// is up to the app.
pub fn use_cheat(store: &Store, cheat: &Cheat, now: Timestamp, tz: &TimeZone) -> Result<Cheated> {
    let now_ms = now.as_millisecond();
    store.atomically(|s| {
        let mut out = Cheated::default();
        match cheat.kind {
            CheatKind::Effect(_) => {}
            CheatKind::Item(id) => {
                let def = item(id).ok_or_else(|| user("That one is missing."))?;
                if s.cheat_item(id, now_ms)? {
                    out.items = 1;
                    out.rewards.push(Reward::ItemUnlocked {
                        id: def.id,
                        name: def.name,
                        season: None,
                    });
                }
            }
            CheatKind::EveryItem => {
                for def in CATALOG {
                    let new = s.cheat_item(def.id, now_ms)?;
                    // Out of season too.
                    let kept =
                        matches!(def.unlock, Unlock::Season(_)) && s.keep_item(def.id, now_ms)?;
                    out.items += usize::from(new || kept);
                }
            }
            CheatKind::Xp(_) | CheatKind::LevelUp => {
                let before = s.total_xp()?;
                let level = level_for(before);
                let xp = match cheat.kind {
                    CheatKind::Xp(n) => n,
                    _ if level >= MAX_LEVEL => 0,
                    _ => u32::try_from(xp_for_level(level + 1) - before).unwrap_or(0),
                };
                let day = local_date(now, tz).to_string();
                let key = format!("cheat:{}:{}", cheat.code, now.as_nanosecond());
                if xp > 0 && s.record_xp(&key, XpKind::Cheat, xp, &day, now_ms)? {
                    out.rewards.push(Reward::Xp {
                        amount: xp,
                        reason: XpReason::Cheat,
                    });
                    settle(s, before, &day, now_ms, &mut out.rewards)?;
                }
            }
        }
        Ok(out)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_consistent() {
        for (i, c) in CHEATS.iter().enumerate() {
            assert!(CHEATS[..i].iter().all(|o| o.code != c.code), "{}", c.code);
            assert_eq!(find_cheat(c.code), Some(c));
            assert!(c.name.len() < 30);
            if let CheatKind::Item(id) = c.kind {
                let def = item(id).unwrap_or_else(|| panic!("no {id}"));
                assert_eq!(def.unlock, Unlock::Secret);
                assert_eq!(def.name, c.name);
            }
        }
        // Every secret item has a code.
        for def in CATALOG.iter().filter(|d| d.unlock == Unlock::Secret) {
            assert!(CHEATS.iter().any(|c| c.kind == CheatKind::Item(def.id)));
        }
    }

    #[test]
    fn codes_can_be_typed_loosely() {
        let code = |s: &str| find_cheat(s).map(|c| c.code);
        assert_eq!(code(" open sesame! "), Some("OPENSESAME"));
        assert_eq!(code("Open-Sesame"), Some("OPENSESAME"));
        for s in [
            "uuddlrlrba",
            "up up down down left right left right b a",
            "\u{2191}\u{2191}\u{2193}\u{2193}\u{2190}\u{2192}\u{2190}\u{2192} B A",
        ] {
            assert_eq!(code(s), Some("UUDDLRLRBA"), "{s}");
        }
        assert_eq!(code(""), None);
        assert_eq!(code("opensesam"), None);
    }
}
