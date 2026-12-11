//! The fixed lists: wardrobe items, achievements and seasons.

use littleguy_character::Slot;
use littleguy_work::jiff::civil::Date;

/// A seasonal window, computed from the local date (northern-hemisphere
/// seasons; the windows are the same every year).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Season {
    /// 1 December to 6 January.
    Winter,
    /// 1 to 31 October.
    Halloween,
    /// 1 March to 31 May.
    Spring,
    /// 1 December to 2 January. Hanukkah's dates move with the Hebrew
    /// calendar; this window holds every night of it in most years (its
    /// eighth night ends by 2 January at the latest).
    Hanukkah,
    /// February.
    Valentines,
    /// 1 June to 31 August.
    Summer,
}

impl Season {
    pub const ALL: [Season; 6] = [
        Season::Winter,
        Season::Halloween,
        Season::Spring,
        Season::Hanukkah,
        Season::Valentines,
        Season::Summer,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Season::Winter => "winter",
            Season::Halloween => "Halloween",
            Season::Spring => "spring",
            Season::Hanukkah => "Hanukkah",
            Season::Valentines => "Valentine's",
            Season::Summer => "summer",
        }
    }

    /// The window in words, for the wardrobe listing.
    pub fn window(self) -> &'static str {
        match self {
            Season::Winter => "1 Dec to 6 Jan",
            Season::Halloween => "October",
            Season::Spring => "March to May",
            Season::Hanukkah => "1 Dec to 2 Jan",
            Season::Valentines => "February",
            Season::Summer => "June to August",
        }
    }

    /// Whether `date` (the user's local date) is in this season.
    pub fn contains(self, date: Date) -> bool {
        let (m, d) = (date.month(), date.day());
        match self {
            Season::Winter => m == 12 || (m == 1 && d <= 6),
            Season::Halloween => m == 10,
            Season::Spring => (3..=5).contains(&m),
            Season::Hanukkah => m == 12 || (m == 1 && d <= 2),
            Season::Valentines => m == 2,
            Season::Summer => (6..=8).contains(&m),
        }
    }
}

/// How an item is unlocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unlock {
    /// On reaching this level; level 1 is everyone's from the start.
    Level(u32),
    /// With this achievement (an id from [`ACHIEVEMENTS`]).
    Achievement(&'static str),
    /// Available in this season; kept for good once worn in season.
    Season(Season),
}

/// A wardrobe item. The art is `packs/items/<id>/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemDef {
    pub id: &'static str,
    pub name: &'static str,
    pub slot: Slot,
    pub unlock: Unlock,
}

impl ItemDef {
    pub fn season(&self) -> Option<Season> {
        match self.unlock {
            Unlock::Season(s) => Some(s),
            _ => None,
        }
    }
}

const fn thing(id: &'static str, name: &'static str, slot: Slot, unlock: Unlock) -> ItemDef {
    ItemDef {
        id,
        name,
        slot,
        unlock,
    }
}

/// Every wardrobe item, in display order.
pub const CATALOG: &[ItemDef] = &[
    ItemDef {
        id: "party_hat",
        name: "Party hat",
        slot: Slot::Head,
        unlock: Unlock::Achievement("first_task"),
    },
    ItemDef {
        id: "beanie",
        name: "Beanie",
        slot: Slot::Head,
        unlock: Unlock::Level(3),
    },
    ItemDef {
        id: "round_glasses",
        name: "Round glasses",
        slot: Slot::Face,
        unlock: Unlock::Achievement("first_decision"),
    },
    ItemDef {
        id: "bow_tie",
        name: "Bow tie",
        slot: Slot::Waist,
        unlock: Unlock::Achievement("first_report"),
    },
    ItemDef {
        id: "cozy_scarf",
        name: "Cozy scarf",
        slot: Slot::Waist,
        unlock: Unlock::Achievement("streak_5"),
    },
    ItemDef {
        id: "coffee_mug",
        name: "Coffee mug",
        slot: Slot::Feet,
        unlock: Unlock::Level(5),
    },
    ItemDef {
        id: "santa_hat",
        name: "Winter hat",
        slot: Slot::Head,
        unlock: Unlock::Season(Season::Winter),
    },
    ItemDef {
        id: "ugly_sweater",
        name: "Ugly Christmas sweater",
        slot: Slot::Body,
        unlock: Unlock::Season(Season::Winter),
    },
    ItemDef {
        id: "witch_hat",
        name: "Witch hat",
        slot: Slot::Head,
        unlock: Unlock::Season(Season::Halloween),
    },
    ItemDef {
        id: "flower_crown",
        name: "Flower crown",
        slot: Slot::Head,
        unlock: Unlock::Season(Season::Spring),
    },
    ItemDef {
        id: "hanukkah_scarf",
        name: "Hanukkah scarf",
        slot: Slot::Waist,
        unlock: Unlock::Season(Season::Hanukkah),
    },
    ItemDef {
        id: "dreidel",
        name: "Dreidel",
        slot: Slot::Feet,
        unlock: Unlock::Season(Season::Hanukkah),
    },
    thing(
        "propeller_cap",
        "Propeller cap",
        Slot::Head,
        Unlock::Level(1),
    ),
    thing("bandana", "Bandana", Slot::Waist, Unlock::Level(1)),
    thing("rubber_duck", "Rubber duck", Slot::Feet, Unlock::Level(1)),
    thing("balloon", "Balloon", Slot::Back, Unlock::Level(1)),
    thing(
        "cool_shades",
        "Cool shades",
        Slot::Face,
        Unlock::Achievement("dressed_up"),
    ),
    thing("cowboy_hat", "Cowboy hat", Slot::Head, Unlock::Level(2)),
    thing("moustache", "Moustache", Slot::Face, Unlock::Level(2)),
    thing(
        "cupcake",
        "Cupcake",
        Slot::Feet,
        Unlock::Achievement("first_journal"),
    ),
    thing("striped_tee", "Striped tee", Slot::Body, Unlock::Level(3)),
    thing(
        "game_controller",
        "Game controller",
        Slot::Feet,
        Unlock::Level(3),
    ),
    thing(
        "chef_hat",
        "Chef hat",
        Slot::Head,
        Unlock::Achievement("streak_3"),
    ),
    thing("headphones", "Headphones", Slot::Head, Unlock::Level(4)),
    thing("necktie", "Necktie", Slot::Waist, Unlock::Level(4)),
    thing("movie_glasses", "3D glasses", Slot::Face, Unlock::Level(4)),
    thing(
        "top_hat",
        "Top hat",
        Slot::Head,
        Unlock::Achievement("ten_tasks"),
    ),
    thing("cape", "Hero cape", Slot::Back, Unlock::Level(5)),
    thing("traffic_cone", "Traffic cone", Slot::Head, Unlock::Level(5)),
    thing("hi_vis_vest", "Hi-vis vest", Slot::Body, Unlock::Level(5)),
    thing(
        "viking_helmet",
        "Viking helmet",
        Slot::Head,
        Unlock::Level(6),
    ),
    thing("eye_patch", "Eye patch", Slot::Face, Unlock::Level(6)),
    thing("boombox", "Boombox", Slot::Feet, Unlock::Level(6)),
    thing("pirate_hat", "Pirate hat", Slot::Head, Unlock::Level(7)),
    thing("gold_chain", "Gold chain", Slot::Waist, Unlock::Level(7)),
    thing("tuxedo", "Tuxedo", Slot::Body, Unlock::Level(8)),
    thing("jetpack", "Jetpack", Slot::Back, Unlock::Level(8)),
    thing("swag_bag", "Bag of swag", Slot::Feet, Unlock::Level(8)),
    thing("crown", "Crown", Slot::Head, Unlock::Level(9)),
    thing("angel_wings", "Angel wings", Slot::Back, Unlock::Level(10)),
    thing(
        "trophy",
        "Trophy",
        Slot::Feet,
        Unlock::Achievement("level_10"),
    ),
    thing(
        "halo",
        "Halo",
        Slot::Head,
        Unlock::Achievement("hundred_tasks"),
    ),
    thing(
        "antlers",
        "Reindeer antlers",
        Slot::Head,
        Unlock::Season(Season::Winter),
    ),
    thing(
        "elf_hat",
        "Elf hat",
        Slot::Head,
        Unlock::Season(Season::Winter),
    ),
    thing(
        "fairy_lights",
        "Fairy lights",
        Slot::Waist,
        Unlock::Season(Season::Winter),
    ),
    thing(
        "candy_cane",
        "Candy cane",
        Slot::Feet,
        Unlock::Season(Season::Winter),
    ),
    thing(
        "menorah",
        "Menorah",
        Slot::Feet,
        Unlock::Season(Season::Hanukkah),
    ),
    thing(
        "pumpkin_hat",
        "Pumpkin hat",
        Slot::Head,
        Unlock::Season(Season::Halloween),
    ),
    thing(
        "skeleton_suit",
        "Skeleton suit",
        Slot::Body,
        Unlock::Season(Season::Halloween),
    ),
    thing(
        "bat_wings",
        "Bat wings",
        Slot::Back,
        Unlock::Season(Season::Halloween),
    ),
    thing(
        "bunny_ears",
        "Bunny ears",
        Slot::Head,
        Unlock::Season(Season::Spring),
    ),
    thing(
        "heart_glasses",
        "Heart glasses",
        Slot::Face,
        Unlock::Season(Season::Valentines),
    ),
    thing(
        "flower_lei",
        "Flower lei",
        Slot::Waist,
        Unlock::Season(Season::Summer),
    ),
    thing(
        "aloha_shirt",
        "Aloha shirt",
        Slot::Body,
        Unlock::Season(Season::Summer),
    ),
];

/// An item by id.
pub fn item(id: &str) -> Option<&'static ItemDef> {
    CATALOG.iter().find(|i| i.id == id)
}

fn norm(s: &str) -> String {
    s.trim()
        .to_lowercase()
        .chars()
        .map(|c| if c == ' ' || c == '-' { '_' } else { c })
        .collect()
}

/// An item from what the user typed: its id or name, any case, spaces,
/// hyphens or underscores (`santa hat`, `Winter hat`, `round-glasses`).
pub fn find_item(query: &str) -> Option<&'static ItemDef> {
    let q = norm(query);
    let q = q.strip_prefix("the_").unwrap_or(&q);
    CATALOG.iter().find(|i| i.id == q || norm(i.name) == q)
}

/// A slot from what the user typed: the slot name or a common word for it.
pub fn find_slot(query: &str) -> Option<Slot> {
    match norm(query).as_str() {
        "head" | "hat" => Some(Slot::Head),
        "face" | "glasses" | "eyes" => Some(Slot::Face),
        "waist" | "neck" | "scarf" | "tie" => Some(Slot::Waist),
        "feet" | "prop" | "shoes" => Some(Slot::Feet),
        "body" | "sweater" | "jumper" | "top" | "shirt" => Some(Slot::Body),
        "back" | "wings" => Some(Slot::Back),
        _ => None,
    }
}

/// What earns an achievement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Goal {
    /// Complete this many tasks.
    Tasks(u64),
    /// Write this many journal entries.
    Journal(u64),
    /// Record a journal entry of kind `decision`.
    Decision,
    /// Draft this many reports (counted once a day).
    Reports(u64),
    /// Be active (earn XP) this many days in a row.
    Streak(u32),
    /// Reach this level.
    Level(u32),
    /// Wear any item.
    WearItem,
    /// Wear a seasonal item in its season.
    WearInSeason,
}

/// An achievement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AchievementDef {
    pub id: &'static str,
    pub name: &'static str,
    /// How to earn it, as a short phrase.
    pub hint: &'static str,
    pub goal: Goal,
}

/// Every achievement, in display order.
pub const ACHIEVEMENTS: &[AchievementDef] = &[
    AchievementDef {
        id: "first_task",
        name: "First task",
        hint: "complete a task",
        goal: Goal::Tasks(1),
    },
    AchievementDef {
        id: "ten_tasks",
        name: "Ten down",
        hint: "complete 10 tasks",
        goal: Goal::Tasks(10),
    },
    AchievementDef {
        id: "hundred_tasks",
        name: "Century",
        hint: "complete 100 tasks",
        goal: Goal::Tasks(100),
    },
    AchievementDef {
        id: "first_journal",
        name: "Dear journal",
        hint: "write a journal entry",
        goal: Goal::Journal(1),
    },
    AchievementDef {
        id: "first_decision",
        name: "Decider",
        hint: "record a decision in the journal",
        goal: Goal::Decision,
    },
    AchievementDef {
        id: "first_report",
        name: "Reporter",
        hint: "draft a report",
        goal: Goal::Reports(1),
    },
    AchievementDef {
        id: "streak_3",
        name: "Three in a row",
        hint: "get something done 3 days in a row",
        goal: Goal::Streak(3),
    },
    AchievementDef {
        id: "streak_5",
        name: "Five in a row",
        hint: "get something done 5 days in a row",
        goal: Goal::Streak(5),
    },
    AchievementDef {
        id: "level_5",
        name: "Level 5",
        hint: "reach level 5",
        goal: Goal::Level(5),
    },
    AchievementDef {
        id: "level_10",
        name: "Level 10",
        hint: "reach level 10",
        goal: Goal::Level(10),
    },
    AchievementDef {
        id: "dressed_up",
        name: "Dressed up",
        hint: "wear something from the wardrobe",
        goal: Goal::WearItem,
    },
    AchievementDef {
        id: "in_season",
        name: "In season",
        hint: "wear a seasonal item in its season",
        goal: Goal::WearInSeason,
    },
];

/// An achievement by id.
pub fn achievement(id: &str) -> Option<&'static AchievementDef> {
    ACHIEVEMENTS.iter().find(|a| a.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use littleguy_work::jiff::civil::date;

    #[test]
    fn seasons_from_the_date() {
        let s = |m, d| {
            Season::ALL
                .iter()
                .filter(|x| x.contains(date(2026, m, d)))
                .map(|x| x.name())
                .collect::<Vec<_>>()
        };
        assert_eq!(s(12, 1), vec!["winter", "Hanukkah"]);
        assert_eq!(s(12, 31), vec!["winter", "Hanukkah"]);
        assert_eq!(s(1, 2), vec!["winter", "Hanukkah"]);
        assert_eq!(s(1, 3), vec!["winter"]);
        assert_eq!(s(1, 6), vec!["winter"]);
        assert!(s(1, 7).is_empty());
        assert!(s(11, 30).is_empty());
        assert_eq!(s(10, 1), vec!["Halloween"]);
        assert_eq!(s(10, 31), vec!["Halloween"]);
        assert!(s(9, 30).is_empty());
        assert_eq!(s(3, 1), vec!["spring"]);
        assert_eq!(s(5, 31), vec!["spring"]);
        assert_eq!(s(2, 28), vec!["Valentine's"]);
        assert_eq!(s(6, 1), vec!["summer"]);
        assert_eq!(s(8, 31), vec!["summer"]);
        assert!(s(9, 1).is_empty());
        // Leap day is outside spring.
        assert!(!Season::Spring.contains(date(2028, 2, 29)));
    }

    #[test]
    fn catalog_is_consistent() {
        let mut ids: Vec<_> = CATALOG.iter().map(|i| i.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), CATALOG.len(), "duplicate item id");
        let mut a: Vec<_> = ACHIEVEMENTS.iter().map(|a| a.id).collect();
        a.sort_unstable();
        a.dedup();
        assert_eq!(a.len(), ACHIEVEMENTS.len(), "duplicate achievement id");
        for i in CATALOG {
            if let Unlock::Achievement(id) = i.unlock {
                assert!(achievement(id).is_some(), "{} needs {id}", i.id);
            }
        }
        assert!(ACHIEVEMENTS.len() >= 12);
    }

    #[test]
    fn finds_items_and_slots_from_typed_text() {
        assert_eq!(find_item("santa hat").unwrap().id, "santa_hat");
        assert_eq!(find_item("Winter hat").unwrap().id, "santa_hat");
        assert_eq!(find_item(" round-glasses ").unwrap().id, "round_glasses");
        assert_eq!(find_item("the beanie").unwrap().id, "beanie");
        assert!(find_item("sombrero").is_none());
        assert_eq!(find_slot("Hat"), Some(Slot::Head));
        assert_eq!(find_slot("neck"), Some(Slot::Waist));
        assert_eq!(find_slot("back"), Some(Slot::Back));
        assert_eq!(find_slot("tail"), None);
    }
}
