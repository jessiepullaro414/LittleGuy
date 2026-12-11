//! Little Guy: XP, achievements and the wardrobe (phase 7). See
//! `docs/gamification.md`.
//!
//! Progress is global (not per workspace) and lives in the store, so it
//! survives workspace switches, character switches and restarts. Worn items
//! are kept per character, since the fit differs.
//!
//! - [`award`] turns a domain event (a completed task, a journal entry, a
//!   drafted report) into XP, level-ups, achievements and unlocked items.
//!   [`award_action`] does the same for a [`littleguy_work::Action`].
//! - [`celebration`] says which animation to play for a list of rewards
//!   (a level-up dances).
//! - [`progress`], [`inventory`], [`equip`], [`unequip`], [`equipped`] and
//!   [`outfit`] are the wardrobe; [`run_command`] handles `/xp`, `/level`,
//!   `/wardrobe`, `/wear`, `/unwear`, `/outfit`, `/surprise` and
//!   `/achievements`.
//! - [`dress`], [`save_outfit`] and [`surprise`] put on several at once.
//!
//! Time is injected (`now` plus the user's time zone); seasons and streaks
//! use the local date.

mod catalog;
mod commands;
mod outfits;

pub use catalog::{
    achievement, find_item, find_slot, item, AchievementDef, Goal, ItemDef, Season, Unlock,
    ACHIEVEMENTS, CATALOG,
};
pub use commands::{run_command, run_command_for, CHARACTER_SETTING};
pub use outfits::{
    delete_outfit, dress, find_outfit, save_outfit, saved_outfits, surprise, undress, Dressed,
    SavedOutfit,
};

use littleguy_character::{Input, Item, Outfit, Slot};
use littleguy_store::{JournalKind, Store, StoreError, TaskStatus, XpKind};
use littleguy_work::jiff::civil::Date;
use littleguy_work::jiff::tz::TimeZone;
use littleguy_work::jiff::Timestamp;
use littleguy_work::Action;

/// XP for a completed task (once per task id).
pub const TASK_XP: u32 = 10;
/// XP for a journal entry ...
pub const JOURNAL_XP: u32 = 3;
/// ... for at most this many entries a day.
pub const JOURNAL_DAILY_CAP: u64 = 5;
/// XP for drafting a report, once a day.
pub const REPORT_XP: u32 = 5;
/// Streak bonus per day of the streak (from the second day), capped at
/// [`STREAK_BONUS_MAX`].
pub const STREAK_BONUS_PER_DAY: u32 = 2;
/// Largest daily streak bonus (reached on day 5).
pub const STREAK_BONUS_MAX: u32 = 10;
/// Levels stop counting here.
pub const MAX_LEVEL: u32 = 99;

/// A domain event that may earn XP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RewardEvent<'a> {
    /// A task was completed. Earns XP once per task id: reopening and
    /// completing it again earns nothing.
    TaskCompleted { task_id: &'a str },
    /// A journal entry was added.
    JournalAdded { entry_id: &'a str },
    /// A report was drafted.
    ReportDrafted,
}

impl<'a> RewardEvent<'a> {
    /// The event behind an action from `littleguy_work`, if it is one.
    pub fn from_action(action: &'a Action) -> Option<Self> {
        match action {
            Action::TaskCompleted { task_id } => Some(Self::TaskCompleted { task_id }),
            Action::JournalAdded { entry_id } => Some(Self::JournalAdded { entry_id }),
            Action::ReportDrafted => Some(Self::ReportDrafted),
            _ => None,
        }
    }
}

/// Why XP was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XpReason {
    Task,
    Journal,
    Report,
    /// Consecutive active days, today included.
    Streak {
        days: u32,
    },
}

/// Something to tell (and maybe celebrate with) the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reward {
    Xp {
        amount: u32,
        reason: XpReason,
    },
    /// Reached a new level: dance ([`celebration`]).
    LevelUp {
        level: u32,
    },
    Achievement {
        id: &'static str,
        name: &'static str,
    },
    /// A new wardrobe item. `season` is set for a seasonal item (wearable in
    /// season; kept for good once worn in season).
    ItemUnlocked {
        id: &'static str,
        name: &'static str,
        season: Option<Season>,
    },
}

impl Reward {
    /// One short line for a toast or the chat.
    pub fn message(&self) -> String {
        match self {
            Reward::Xp { amount, reason } => match reason {
                XpReason::Task => format!("+{amount} XP for finishing a task"),
                XpReason::Journal => format!("+{amount} XP for the journal entry"),
                XpReason::Report => format!("+{amount} XP for the report"),
                XpReason::Streak { days } => format!("+{amount} XP: {days}-day streak"),
            },
            Reward::LevelUp { level } => format!("Level up! Now level {level}."),
            Reward::Achievement { name, .. } => format!("Achievement: {name}"),
            Reward::ItemUnlocked {
                name,
                season: Some(s),
                ..
            } => format!(
                "In season: {name} ({}). Wear it in season to keep it.",
                s.window()
            ),
            Reward::ItemUnlocked { name, .. } => format!("New in the wardrobe: {name}"),
        }
    }
}

/// Errors from this crate.
#[derive(Debug)]
pub enum RewardsError {
    /// A message for the user (unknown item, locked, out of season ...).
    User(String),
    /// Database failure.
    Store(StoreError),
}

impl From<StoreError> for RewardsError {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::Invalid(m) => RewardsError::User(m),
            e => RewardsError::Store(e),
        }
    }
}

impl std::fmt::Display for RewardsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RewardsError::User(m) => f.write_str(m),
            RewardsError::Store(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for RewardsError {}

impl RewardsError {
    /// Text safe to show: user errors verbatim, store failures generic.
    pub fn message(&self) -> String {
        match self {
            RewardsError::User(m) => m.clone(),
            RewardsError::Store(e) => {
                tracing::warn!(error = %e, "rewards: database error");
                "Something went wrong with the local database; nothing was changed.".into()
            }
        }
    }
}

type Result<T> = std::result::Result<T, RewardsError>;

fn user(msg: impl Into<String>) -> RewardsError {
    RewardsError::User(msg.into())
}

/// The user's local date.
pub fn local_date(now: Timestamp, tz: &TimeZone) -> Date {
    tz.to_datetime(now).date()
}

// ---------------------------------------------------------------------------
// Levels
// ---------------------------------------------------------------------------

/// Total XP needed to reach `level` (level 1 needs 0). Each level asks 25 XP
/// more than the one before: 50 to reach level 2, then 75, 100, ...
pub fn xp_for_level(level: u32) -> u64 {
    let n = u64::from(level.clamp(1, MAX_LEVEL) - 1);
    50 * n + 25 * n * n.saturating_sub(1) / 2
}

/// The level for a total of `xp`.
pub fn level_for(xp: u64) -> u32 {
    let mut level = 1;
    while level < MAX_LEVEL && xp >= xp_for_level(level + 1) {
        level += 1;
    }
    level
}

/// Where the user stands. Global: the same for every workspace and
/// character.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    pub xp: u64,
    pub level: u32,
    /// XP earned inside the current level.
    pub level_xp: u64,
    /// XP the current level takes in all (`level_xp` of it is done);
    /// 0 at [`MAX_LEVEL`].
    pub level_span: u64,
    pub tasks: u64,
    pub journal_entries: u64,
    pub reports: u64,
    /// Consecutive active days ending on `last_active_day`.
    pub streak_days: u32,
    pub last_active_day: Option<Date>,
}

impl Progress {
    /// The streak as of `today`: `streak_days` if the user was active today
    /// or yesterday (the streak can still continue), else 0.
    pub fn streak_on(&self, today: Date) -> u32 {
        match self.last_active_day {
            Some(d) if d == today || Some(d) == today.yesterday().ok() => self.streak_days,
            _ => 0,
        }
    }
}

fn parse_day(s: &str) -> Option<Date> {
    s.parse().ok()
}

/// Consecutive days ending at the newest active day, and that day.
fn streak(store: &Store) -> Result<(u32, Option<Date>)> {
    let days = store.xp_days(400)?;
    let mut parsed = days.iter().filter_map(|d| parse_day(d));
    let Some(last) = parsed.next() else {
        return Ok((0, None));
    };
    let mut n = 1;
    let mut prev = last;
    for d in parsed {
        if prev.yesterday().ok() == Some(d) {
            n += 1;
            prev = d;
        } else {
            break;
        }
    }
    Ok((n, Some(last)))
}

/// The user's progress.
pub fn progress(store: &Store) -> Result<Progress> {
    let xp = store.total_xp()?;
    let level = level_for(xp);
    let base = xp_for_level(level);
    let (streak_days, last_active_day) = streak(store)?;
    Ok(Progress {
        xp,
        level,
        level_xp: xp - base,
        level_span: if level >= MAX_LEVEL {
            0
        } else {
            xp_for_level(level + 1) - base
        },
        tasks: store.count_xp_events(XpKind::Task)?,
        journal_entries: store.count_xp_events(XpKind::Journal)?,
        reports: store.count_xp_events(XpKind::Report)?,
        streak_days,
        last_active_day,
    })
}

// ---------------------------------------------------------------------------
// Awarding
// ---------------------------------------------------------------------------

/// Awards XP for `event`, checked against workspace `ws` (a task must exist
/// there and be done; a journal entry must exist), and returns what was
/// earned: XP, a level-up, achievements and unlocked items. A repeated or
/// unverifiable event returns nothing. Everything commits together.
pub fn award(
    store: &Store,
    ws: &str,
    event: &RewardEvent<'_>,
    now: Timestamp,
    tz: &TimeZone,
) -> Result<Vec<Reward>> {
    let today = local_date(now, tz);
    let day = today.to_string();
    let now_ms = now.as_millisecond();
    store.atomically(|s| {
        let mut out = Vec::new();
        let before = s.total_xp()?;
        let mut decision = false;
        let (key, kind, xp, reason) = match *event {
            RewardEvent::TaskCompleted { task_id } => {
                match s.get_task(ws, task_id)? {
                    Some(t) if t.status == TaskStatus::Done => {}
                    _ => return Ok(out),
                }
                (
                    format!("task:{task_id}"),
                    XpKind::Task,
                    TASK_XP,
                    XpReason::Task,
                )
            }
            RewardEvent::JournalAdded { entry_id } => {
                let Some(e) = s.get_journal(ws, entry_id)? else {
                    return Ok(out);
                };
                decision = e.kind == JournalKind::Decision;
                let xp = if s.count_xp_events_on(XpKind::Journal, &day)? < JOURNAL_DAILY_CAP {
                    JOURNAL_XP
                } else {
                    0
                };
                (
                    format!("journal:{entry_id}"),
                    XpKind::Journal,
                    xp,
                    XpReason::Journal,
                )
            }
            RewardEvent::ReportDrafted => (
                format!("report:{day}"),
                XpKind::Report,
                REPORT_XP,
                XpReason::Report,
            ),
        };
        if !s.record_xp(&key, kind, xp, &day, now_ms)? {
            return Ok(out);
        }
        if xp > 0 {
            out.push(Reward::Xp { amount: xp, reason });
        }
        let (days, _) = streak(s)?;
        if days >= 2 {
            let bonus = (STREAK_BONUS_PER_DAY * days).min(STREAK_BONUS_MAX);
            if s.record_xp(
                &format!("streak:{day}"),
                XpKind::Streak,
                bonus,
                &day,
                now_ms,
            )? {
                out.push(Reward::Xp {
                    amount: bonus,
                    reason: XpReason::Streak { days },
                });
            }
        }
        let level = level_for(s.total_xp()?);
        if level > level_for(before) {
            out.push(Reward::LevelUp { level });
        }
        if decision && s.unlock_achievement("first_decision", now_ms)? {
            push_achievement(s, "first_decision", now_ms, &mut out)?;
        }
        check_achievements(s, now_ms, &mut out)?;
        unlock_level_items(s, level, now_ms, &mut out)?;
        unlock_season_items(s, today, now_ms, &mut out)?;
        Ok(out)
    })
}

/// [`award`] for an action from `littleguy_work` (`TaskCompleted`,
/// `JournalAdded`, `ReportDrafted`); other actions give nothing.
pub fn award_action(
    store: &Store,
    ws: &str,
    action: &Action,
    now: Timestamp,
    tz: &TimeZone,
) -> Result<Vec<Reward>> {
    match RewardEvent::from_action(action) {
        Some(e) => award(store, ws, &e, now, tz),
        None => Ok(Vec::new()),
    }
}

/// Puts the items of the current season in the wardrobe (once per item)
/// and returns them. Call at start-up and when the date changes, so seasonal
/// items appear without any activity.
pub fn refresh_season(store: &Store, now: Timestamp, tz: &TimeZone) -> Result<Vec<Reward>> {
    let mut out = Vec::new();
    store.atomically(|s| {
        unlock_season_items(s, local_date(now, tz), now.as_millisecond(), &mut out)
    })?;
    Ok(out)
}

/// Unlocks what the user has earned already: items for everyone, and items
/// added to the app since they reached its level or achievement. Call at
/// start-up; returns the new ones.
pub fn catch_up(store: &Store, now: Timestamp) -> Result<Vec<Reward>> {
    let now_ms = now.as_millisecond();
    let mut out = Vec::new();
    store.atomically(|s| {
        unlock_level_items(s, progress(s)?.level, now_ms, &mut out)?;
        for (id, _) in s.achievements()? {
            unlock_achievement_items(s, &id, now_ms, &mut out)?;
        }
        Ok::<_, RewardsError>(())
    })?;
    Ok(out)
}

/// The animation input for a batch of rewards: `Dance` for a level-up,
/// `Celebrate` for an achievement or a new item, `None` for XP alone (the
/// app already celebrates a completed task). Event ids are stable per level,
/// achievement or item, so the behaviour engine never repeats one.
pub fn celebration(rewards: &[Reward]) -> Option<Input> {
    if let Some(level) = rewards.iter().find_map(|r| match r {
        Reward::LevelUp { level } => Some(*level),
        _ => None,
    }) {
        return Some(Input::Dance {
            event_id: event_id(&format!("level:{level}")),
        });
    }
    rewards.iter().find_map(|r| match r {
        Reward::Achievement { id, .. } => Some(Input::Celebrate {
            event_id: event_id(&format!("achievement:{id}")),
        }),
        Reward::ItemUnlocked { id, .. } => Some(Input::Celebrate {
            event_id: event_id(&format!("item:{id}")),
        }),
        _ => None,
    })
}

/// FNV-1a: a stable 64-bit id for a key.
fn event_id(key: &str) -> u64 {
    key.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

fn push_achievement(s: &Store, id: &'static str, now_ms: i64, out: &mut Vec<Reward>) -> Result<()> {
    let Some(a) = achievement(id) else {
        return Ok(());
    };
    out.push(Reward::Achievement {
        id: a.id,
        name: a.name,
    });
    unlock_achievement_items(s, id, now_ms, out)
}

fn unlock_achievement_items(s: &Store, id: &str, now_ms: i64, out: &mut Vec<Reward>) -> Result<()> {
    for i in CATALOG
        .iter()
        .filter(|i| matches!(i.unlock, Unlock::Achievement(a) if a == id))
    {
        if s.unlock_item(i.id, "achievement", now_ms)? {
            out.push(Reward::ItemUnlocked {
                id: i.id,
                name: i.name,
                season: None,
            });
        }
    }
    Ok(())
}

/// Unlocks every count-based achievement whose goal is met (idempotent).
fn check_achievements(s: &Store, now_ms: i64, out: &mut Vec<Reward>) -> Result<()> {
    let p = progress(s)?;
    for a in ACHIEVEMENTS {
        let met = match a.goal {
            Goal::Tasks(n) => p.tasks >= n,
            Goal::Journal(n) => p.journal_entries >= n,
            Goal::Reports(n) => p.reports >= n,
            Goal::Streak(n) => p.streak_days >= n,
            Goal::Level(n) => p.level >= n,
            Goal::Decision | Goal::WearItem | Goal::WearInSeason => false,
        };
        if met && s.unlock_achievement(a.id, now_ms)? {
            push_achievement(s, a.id, now_ms, out)?;
        }
    }
    Ok(())
}

fn unlock_level_items(s: &Store, level: u32, now_ms: i64, out: &mut Vec<Reward>) -> Result<()> {
    for i in CATALOG {
        if let Unlock::Level(l) = i.unlock {
            if level >= l && s.unlock_item(i.id, "level", now_ms)? {
                out.push(Reward::ItemUnlocked {
                    id: i.id,
                    name: i.name,
                    season: None,
                });
            }
        }
    }
    Ok(())
}

fn unlock_season_items(s: &Store, today: Date, now_ms: i64, out: &mut Vec<Reward>) -> Result<()> {
    for i in CATALOG {
        if let Unlock::Season(season) = i.unlock {
            if season.contains(today) && s.unlock_item(i.id, "season", now_ms)? {
                out.push(Reward::ItemUnlocked {
                    id: i.id,
                    name: i.name,
                    season: Some(season),
                });
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Wardrobe
// ---------------------------------------------------------------------------

/// Where an item stands for the user today.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemState {
    /// Not unlocked yet.
    Locked,
    /// Owned and wearable any time (a seasonal item worn in season is
    /// kept for good).
    Owned,
    /// A seasonal item in its season, not yet worn: wear it to keep it.
    InSeason,
    /// A seasonal item that was never worn in season; back next season.
    OutOfSeason,
}

/// One catalog item and its state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WardrobeItem {
    pub def: &'static ItemDef,
    pub state: ItemState,
}

impl WardrobeItem {
    /// Whether it can be put on today.
    pub fn wearable(&self) -> bool {
        matches!(self.state, ItemState::Owned | ItemState::InSeason)
    }
}

/// Every catalog item with its state on the user's local date.
pub fn inventory(store: &Store, now: Timestamp, tz: &TimeZone) -> Result<Vec<WardrobeItem>> {
    let today = local_date(now, tz);
    let owned = store.inventory_items()?;
    Ok(CATALOG
        .iter()
        .map(|def| {
            let row = owned.iter().find(|o| o.item_id == def.id);
            let state = match (def.season(), row) {
                (None, Some(_)) => ItemState::Owned,
                (None, None) => ItemState::Locked,
                (Some(_), Some(r)) if r.kept_ms.is_some() => ItemState::Owned,
                (Some(season), _) if season.contains(today) => ItemState::InSeason,
                (Some(_), Some(_)) => ItemState::OutOfSeason,
                (Some(_), None) => ItemState::Locked,
            };
            WardrobeItem { def, state }
        })
        .collect())
}

/// A worn item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Equipped {
    pub slot: Slot,
    pub def: &'static ItemDef,
}

/// Puts `item_id` on `character_id` (one item per slot; it replaces what
/// was in that slot). The item must be owned, or be seasonal and in season;
/// wearing a seasonal item in season keeps it for good. Returns any
/// achievements this earns.
pub fn equip(
    store: &Store,
    character_id: &str,
    item_id: &str,
    now: Timestamp,
    tz: &TimeZone,
) -> Result<Vec<Reward>> {
    let Some(def) = item(item_id) else {
        return Err(user("There's no such item in the wardrobe."));
    };
    let today = local_date(now, tz);
    let now_ms = now.as_millisecond();
    let state = inventory(store, now, tz)?
        .into_iter()
        .find(|w| w.def.id == def.id)
        .map_or(ItemState::Locked, |w| w.state);
    match state {
        ItemState::Owned | ItemState::InSeason => {}
        ItemState::OutOfSeason => {
            let window = def.season().map_or("", |s| s.window());
            return Err(user(format!(
                "The {} is only in season {window}.",
                def.name
            )));
        }
        ItemState::Locked => {
            return Err(user(format!(
                "The {} is still locked: {}.",
                def.name,
                unlock_hint(def)
            )))
        }
    }
    store.atomically(|s| {
        let mut out = Vec::new();
        let mut in_season = false;
        if let Some(season) = def.season() {
            if season.contains(today) {
                s.unlock_item(def.id, "season", now_ms)?;
                s.keep_item(def.id, now_ms)?;
                in_season = true;
            }
        }
        s.equip_item(character_id, def.slot.as_str(), def.id, now_ms)?;
        if s.unlock_achievement("dressed_up", now_ms)? {
            push_achievement(s, "dressed_up", now_ms, &mut out)?;
        }
        if in_season && s.unlock_achievement("in_season", now_ms)? {
            push_achievement(s, "in_season", now_ms, &mut out)?;
        }
        Ok(out)
    })
}

/// Takes off what `character_id` wears in `slot`; returns it, if anything.
pub fn unequip(store: &Store, character_id: &str, slot: Slot) -> Result<Option<&'static ItemDef>> {
    Ok(store
        .unequip_slot(character_id, slot.as_str())?
        .and_then(|id| item(&id)))
}

/// What `character_id` wears, in slot order (head, face, waist, feet,
/// body, back).
/// Rows naming items or slots this build does not know are skipped.
pub fn equipped(store: &Store, character_id: &str) -> Result<Vec<Equipped>> {
    let mut out: Vec<Equipped> = store
        .equipped_items(character_id)?
        .into_iter()
        .filter_map(|e| {
            Some(Equipped {
                slot: e.slot.parse().ok()?,
                def: item(&e.item_id)?,
            })
        })
        .collect();
    out.sort_by_key(|e| e.slot);
    Ok(out)
}

/// The [`Outfit`] to draw for `character_id`: its worn items looked up in
/// `items` (the loaded `packs/items/`). Worn items with no loaded art are
/// skipped. Rebuild it after `/wear`, `/unwear` or a character switch.
pub fn outfit(store: &Store, character_id: &str, items: &[Item]) -> Result<Outfit> {
    let worn = equipped(store, character_id)?;
    let picked: Vec<&Item> = worn
        .iter()
        .filter_map(|e| items.iter().find(|i| i.id == e.def.id))
        .collect();
    Ok(Outfit::new(character_id, &picked))
}

/// How to unlock an item, as a short phrase.
pub fn unlock_hint(def: &ItemDef) -> String {
    match def.unlock {
        Unlock::Level(1) => "yours from the start".to_string(),
        Unlock::Level(l) => format!("reach level {l}"),
        Unlock::Achievement(id) => achievement(id).map_or_else(
            || "earn an achievement".to_string(),
            |a| format!("{} ({})", a.hint, a.name),
        ),
        Unlock::Season(s) => format!("in season {}", s.window()),
    }
}
