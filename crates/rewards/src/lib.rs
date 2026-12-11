//! Little Guy: XP, achievements and the wardrobe (phase 7). See
//! `docs/gamification.md`.
//!
//! Progress is global (not per workspace) and lives in the store, so it
//! survives workspace switches, character switches and restarts. Worn items
//! are kept per character, since the fit differs.
//!
//! - [`award`] turns an event (a message, a completed task, a tool call to
//!   Jira or GitHub, a commit, ...) into XP, level-ups, quests, achievements
//!   and unlocked items. [`award_action`] does the same for a
//!   [`littleguy_work::Action`], and [`award_calls`] for the tool calls in
//!   the audit.
//! - [`quests`] are the day's three; [`rank`] is a level's title.
//! - [`celebration`] says which animation to play for a list of rewards
//!   (a level-up dances).
//! - [`progress`], [`inventory`], [`equip`], [`unequip`], [`equipped`] and
//!   [`outfit`] are the wardrobe; [`run_command`] handles `/xp`, `/level`,
//!   `/wardrobe`, `/wear`, `/unwear`, `/outfit`, `/surprise`, `/quests`
//!   and `/achievements`.
//! - [`find_cheat`] and [`use_cheat`] are the cheat codes.
//! - [`dress`], [`save_outfit`] and [`surprise`] put on several at once.
//!
//! Time is injected (`now` plus the user's time zone); seasons and streaks
//! use the local date.

mod achievements;
mod catalog;
mod cheats;
mod commands;
mod outfits;
mod quests;
mod tools;

pub use achievements::{achievement, AchievementDef, Goal, Group, Tier, ACHIEVEMENTS};
pub use catalog::{find_item, find_slot, item, ItemDef, Season, Unlock, CATALOG};
pub use cheats::{find_cheat, use_cheat, Cheat, CheatKind, Cheated, Effect, CHEATS};
pub use commands::{run_command, run_command_for, CHARACTER_SETTING};
pub use outfits::{
    delete_outfit, dress, find_outfit, save_outfit, saved_outfits, surprise, undress, Dressed,
    SavedOutfit,
};

pub use quests::{quests, Quest, QuestDef, QUEST_XP, SWEEP_XP};
pub use tools::{kind_of, mentions_work};

use achievements::Stats;
use littleguy_character::{Input, Item, Outfit, Slot};
use littleguy_store::{JournalKind, Priority, Store, StoreError, TaskStatus, XpKind};
use littleguy_work::jiff::civil::{Date, Weekday};
use littleguy_work::jiff::tz::TimeZone;
use littleguy_work::jiff::Timestamp;
use littleguy_work::Action;

/// XP for a message, at least.
pub const MESSAGE_XP: u32 = 1;
/// Extra for the first message of a day.
pub const HELLO_XP: u32 = 5;
/// Extra for a lucky message, about one in [`LUCKY_ODDS`].
pub const LUCKY_XP: u32 = 5;
pub const LUCKY_ODDS: u64 = 20;
/// Extra on reaching this many messages in a day.
pub const COMBOS: &[(u64, u32)] = &[(10, 5), (25, 10), (50, 15)];
/// XP for a completed task (once per task id).
pub const TASK_XP: u32 = 10;
/// Extra when its priority is high.
pub const HIGH_PRIORITY_XP: u32 = 5;
/// XP for a commit ...
pub const COMMIT_XP: u32 = 5;
/// ... for at most this many a day.
pub const COMMIT_DAILY_CAP: u64 = 10;
/// XP for a focus session: one for each this many minutes, up to
/// [`FOCUS_XP_MAX`].
pub const FOCUS_MINUTES_PER_XP: u32 = 5;
pub const FOCUS_XP_MAX: u32 = 12;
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
    /// A message (or command) was sent in the chat. `key` is unique to it.
    Message { key: &'a str, text: &'a str },
    /// A tool call to a connected server ran and succeeded (an audit row).
    ToolCall {
        id: &'a str,
        tool: &'a str,
        class: &'a str,
        args: &'a str,
    },
    /// The user's git commits, each by an id that survives a rebase.
    Commits { ids: &'a [String] },
    /// A focus session ran to its end.
    Focus { key: &'a str, minutes: u32 },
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
    Message,
    /// A message, with luck.
    Lucky,
    /// The first message of the day.
    Hello,
    /// This many messages today.
    Combo {
        messages: u64,
    },
    /// Something done with a connected tool.
    Work(XpKind),
    Commits {
        count: u32,
    },
    Focus,
    /// A daily quest.
    Quest {
        what: &'static str,
    },
    /// All of the day's quests.
    Sweep,
    Task,
    Journal,
    Report,
    /// Consecutive active days, today included.
    Streak {
        days: u32,
    },
    Cheat,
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
        /// The XP it came with (0 if it was earned before they gave any).
        xp: u32,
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
    /// Too small and frequent for a line in the chat; the level bar shows it.
    pub fn is_quiet(&self) -> bool {
        matches!(
            self,
            Reward::Xp {
                reason: XpReason::Message | XpReason::Work(XpKind::Lookup),
                ..
            }
        )
    }

    /// One short line for a toast or the chat.
    pub fn message(&self) -> String {
        match self {
            Reward::Xp { amount, reason } => match reason {
                XpReason::Message => format!("+{amount} XP"),
                XpReason::Lucky => format!("Lucky message! +{amount} XP"),
                XpReason::Hello => format!("+{amount} XP: first message of the day"),
                XpReason::Combo { messages } => format!("+{amount} XP: {messages} messages today"),
                XpReason::Work(kind) => format!("+{amount} XP for {}", doing(*kind)),
                XpReason::Commits { count: 1 } => format!("+{amount} XP for a commit"),
                XpReason::Commits { count } => format!("+{amount} XP for {count} commits"),
                XpReason::Focus => format!("+{amount} XP for the focus session"),
                XpReason::Quest { what } => format!("Quest done: {what} (+{amount} XP)"),
                XpReason::Sweep => format!("All of today's quests! +{amount} XP"),
                XpReason::Task => format!("+{amount} XP for finishing a task"),
                XpReason::Journal => format!("+{amount} XP for the journal entry"),
                XpReason::Report => format!("+{amount} XP for the report"),
                XpReason::Streak { days } => format!("+{amount} XP: {days}-day streak"),
                XpReason::Cheat => format!("+{amount} XP from a cheat code"),
            },
            Reward::LevelUp { level } => {
                format!("Level up! Now level {level}: {}.", rank(*level))
            }
            Reward::Achievement { name, xp: 0, .. } => format!("Achievement: {name}"),
            Reward::Achievement { name, xp, .. } => format!("Achievement: {name} (+{xp} XP)"),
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

/// What a kind of tool work is called, after "XP for".
fn doing(kind: XpKind) -> &'static str {
    match kind {
        XpKind::PullRequest => "opening a pull request",
        XpKind::Merge => "merging a pull request",
        XpKind::Review => "the review",
        XpKind::Code => "the code change",
        XpKind::Ticket => "opening a ticket",
        XpKind::TicketUpdate => "updating a ticket",
        XpKind::Comment => "the comment",
        XpKind::Page => "the page",
        XpKind::Lookup => "looking things up",
        _ => "getting it done",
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

/// The title that goes with a level.
pub fn rank(level: u32) -> &'static str {
    const RANKS: &[(u32, &str)] = &[
        (1, "Intern"),
        (2, "New hire"),
        (3, "Ticket taker"),
        (5, "Bug squasher"),
        (7, "Code wrangler"),
        (9, "Merge marshal"),
        (12, "Sprint champion"),
        (15, "Backlog tamer"),
        (18, "Release captain"),
        (22, "Incident whisperer"),
        (26, "Staff sidekick"),
        (30, "Principal pal"),
        (40, "Distinguished desk mate"),
        (50, "Chief everything officer"),
        (75, "Office legend"),
    ];
    RANKS
        .iter()
        .rev()
        .find(|(l, _)| level >= *l)
        .map_or("Intern", |(_, r)| r)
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
    /// Consecutive active days ending on `last_active_day`; weekends off
    /// don't break them.
    pub streak_days: u32,
    pub last_active_day: Option<Date>,
}

impl Progress {
    /// The streak as of `today`: `streak_days` if the user was active today
    /// or on the last working day (the streak can still continue), else 0.
    pub fn streak_on(&self, today: Date) -> u32 {
        match self.last_active_day {
            Some(d) if d == today || no_workday_between(d, today) => self.streak_days,
            _ => 0,
        }
    }
}

fn parse_day(s: &str) -> Option<Date> {
    s.parse().ok()
}

/// Whether every day after `a` and before `b` is a weekend day (which
/// nobody has to work to keep a streak).
fn no_workday_between(a: Date, b: Date) -> bool {
    let mut d = a;
    // A weekend is two days; the third step is past it.
    for _ in 0..3 {
        let Ok(next) = d.tomorrow() else {
            return false;
        };
        if next == b {
            return true;
        }
        if !matches!(next.weekday(), Weekday::Saturday | Weekday::Sunday) {
            return false;
        }
        d = next;
    }
    false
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
        if no_workday_between(d, prev) {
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
    let tally = store.xp_tally(None)?;
    let count = |kind| {
        let t = tally.iter().find(|t| t.kind == kind);
        t.map_or(0, |t| t.count)
    };
    Ok(Progress {
        xp,
        level,
        level_xp: xp - base,
        level_span: if level >= MAX_LEVEL {
            0
        } else {
            xp_for_level(level + 1) - base
        },
        tasks: count(XpKind::Task),
        journal_entries: count(XpKind::Journal),
        reports: count(XpKind::Report),
        streak_days,
        last_active_day,
    })
}

// ---------------------------------------------------------------------------
// Awarding
// ---------------------------------------------------------------------------

/// What an event is worth.
struct Grant {
    key: String,
    kind: XpKind,
    xp: u32,
    reason: XpReason,
    /// Special achievements it earns.
    earns: Vec<&'static str>,
}

impl Grant {
    fn new(key: String, kind: XpKind, xp: u32, reason: XpReason) -> Self {
        Grant {
            key,
            kind,
            xp,
            reason,
            earns: Vec::new(),
        }
    }
}

/// XP keys are at most 64 bytes; an id from somewhere else may not fit.
fn key(prefix: &str, id: &str) -> String {
    let k = format!("{prefix}:{id}");
    match k.len() <= 64 && !k.chars().any(char::is_control) {
        true => k,
        false => format!("{prefix}:{:016x}", event_id(id)),
    }
}

/// Whether the message with this key is a lucky one.
pub fn is_lucky(id: &str) -> bool {
    event_id(&key("msg", id)).is_multiple_of(LUCKY_ODDS)
}

/// A message is worth a point, and a little more when there is more to it.
fn message(id: &str, text: &str, now: Timestamp, tz: &TimeZone) -> Grant {
    let text = text.trim();
    let mut g = Grant::new(
        key("msg", id),
        XpKind::Message,
        MESSAGE_XP,
        XpReason::Message,
    );
    if !text.starts_with('/') {
        let long = text.chars().count();
        g.xp += u32::from(long >= 200) + u32::from(long >= 600);
    }
    if mentions_work(text) {
        g.xp += 1;
        g.earns.push("name_dropper");
    }
    if is_lucky(id) {
        g.xp += LUCKY_XP;
        g.reason = XpReason::Lucky;
        g.earns.push("lucky");
    }
    match tz.to_datetime(now).hour() {
        4..=6 => g.earns.push("early_bird"),
        23 => g.earns.push("night_owl"),
        _ => {}
    }
    g
}

/// What `event` is worth; empty if it can't be verified.
fn grants(
    s: &Store,
    ws: &str,
    event: &RewardEvent<'_>,
    now: Timestamp,
    tz: &TimeZone,
) -> Result<Vec<Grant>> {
    let today = local_date(now, tz);
    let day = today.to_string();
    Ok(match *event {
        RewardEvent::Message { key, text } => vec![message(key, text, now, tz)],
        RewardEvent::TaskCompleted { task_id } => {
            let t = match s.get_task(ws, task_id)? {
                Some(t) if t.status == TaskStatus::Done => t,
                _ => return Ok(Vec::new()),
            };
            let mut g = Grant::new(key("task", task_id), XpKind::Task, TASK_XP, XpReason::Task);
            if t.priority == Priority::High {
                g.xp += HIGH_PRIORITY_XP;
                g.earns.push("big_fish");
            }
            if t.due
                .is_some_and(|d| littleguy_work::when::due_date(d, tz) == today)
            {
                g.earns.push("buzzer_beater");
            }
            vec![g]
        }
        RewardEvent::JournalAdded { entry_id } => {
            let Some(e) = s.get_journal(ws, entry_id)? else {
                return Ok(Vec::new());
            };
            let xp = match s.count_xp_events_on(XpKind::Journal, &day)? < JOURNAL_DAILY_CAP {
                true => JOURNAL_XP,
                false => 0,
            };
            let mut g = Grant::new(
                key("journal", entry_id),
                XpKind::Journal,
                xp,
                XpReason::Journal,
            );
            if e.kind == JournalKind::Decision {
                g.earns.push("first_decision");
            }
            vec![g]
        }
        RewardEvent::ReportDrafted => vec![Grant::new(
            format!("report:{day}"),
            XpKind::Report,
            REPORT_XP,
            XpReason::Report,
        )],
        RewardEvent::Focus { key: id, minutes } => vec![Grant::new(
            key("focus", id),
            XpKind::Focus,
            (minutes / FOCUS_MINUTES_PER_XP).clamp(1, FOCUS_XP_MAX),
            XpReason::Focus,
        )],
        RewardEvent::ToolCall {
            id,
            tool,
            class,
            args,
        } => {
            let Some(kind) = kind_of(tool, class, args) else {
                return Ok(Vec::new());
            };
            let (xp, cap) = tools::worth(kind);
            let xp = match s.count_xp_events_on(kind, &day)? < cap {
                true => xp,
                false => 0,
            };
            let mut g = Grant::new(key("tool", id), kind, xp, XpReason::Work(kind));
            let at = tz.to_datetime(now);
            if kind == XpKind::Merge && at.weekday() == Weekday::Friday && at.hour() >= 12 {
                g.earns.push("friday_merge");
            }
            vec![g]
        }
        RewardEvent::Commits { ids } => {
            let mut had = s.count_xp_events_on(XpKind::Commit, &day)?;
            let mut out = Vec::new();
            for id in ids {
                let k = key("commit", id);
                if s.has_xp_event(&k)? {
                    continue;
                }
                let xp = if had < COMMIT_DAILY_CAP { COMMIT_XP } else { 0 };
                had += 1;
                let reason = XpReason::Commits { count: 1 };
                out.push(Grant::new(k, XpKind::Commit, xp, reason));
            }
            out
        }
    })
}

/// Awards XP for `event`, checked against workspace `ws` (a task must exist
/// there and be done; a journal entry must exist), and returns what was
/// earned: XP, quests, achievements, a level-up and unlocked items. A
/// repeated or unverifiable event returns nothing. Everything commits
/// together.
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
        let mut earns = Vec::new();
        let (mut any, mut commits, mut commit_xp) = (false, 0, 0);
        for g in grants(s, ws, event, now, tz)? {
            if !s.record_xp(&g.key, g.kind, g.xp, &day, now_ms)? {
                continue;
            }
            any = true;
            earns.extend(g.earns);
            match g.reason {
                XpReason::Commits { .. } => {
                    commits += 1;
                    commit_xp += g.xp;
                }
                reason if g.xp > 0 => out.push(Reward::Xp {
                    amount: g.xp,
                    reason,
                }),
                _ => {}
            }
        }
        if !any {
            return Ok(out);
        }
        if commit_xp > 0 {
            out.push(Reward::Xp {
                amount: commit_xp,
                reason: XpReason::Commits { count: commits },
            });
        }
        // A bonus, at most once for its key.
        let bonus = |key: String, kind, amount, reason, out: &mut Vec<Reward>| {
            if s.record_xp(&key, kind, amount, &day, now_ms)? {
                out.push(Reward::Xp { amount, reason });
            }
            Ok::<_, RewardsError>(())
        };
        if let RewardEvent::Message { .. } = event {
            let n = s.count_xp_events_on(XpKind::Message, &day)?;
            if n == 1 {
                let k = format!("hello:{day}");
                bonus(k, XpKind::Bonus, HELLO_XP, XpReason::Hello, &mut out)?;
            }
            for &(messages, xp) in COMBOS {
                if n == messages {
                    let k = format!("combo:{day}:{messages}");
                    let why = XpReason::Combo { messages };
                    bonus(k, XpKind::Bonus, xp, why, &mut out)?;
                }
            }
        }
        let (days, _) = streak(s)?;
        if days >= 2 {
            let xp = STREAK_BONUS_PER_DAY
                .saturating_mul(days)
                .min(STREAK_BONUS_MAX);
            let k = format!("streak:{day}");
            bonus(k, XpKind::Streak, xp, XpReason::Streak { days }, &mut out)?;
        }
        let today_quests = quests(s, today)?;
        for q in today_quests.iter().filter(|q| q.done()) {
            let k = format!("quest:{day}:{}", q.def.kind.as_str());
            let why = XpReason::Quest { what: q.def.what };
            bonus(k, XpKind::Quest, QUEST_XP, why, &mut out)?;
        }
        if today_quests.iter().all(Quest::done) {
            let k = format!("sweep:{day}");
            bonus(k, XpKind::Sweep, SWEEP_XP, XpReason::Sweep, &mut out)?;
        }
        for id in earns {
            earn(s, id, &day, now_ms, &mut out)?;
        }
        settle(s, before, &day, now_ms, &mut out)?;
        unlock_season_items(s, today, now_ms, &mut out)?;
        Ok(out)
    })
}

/// The rest of what some new XP brings: achievements (which give XP too),
/// then a level-up from `before` and its items.
fn settle(s: &Store, before: u64, day: &str, now_ms: i64, out: &mut Vec<Reward>) -> Result<()> {
    // An achievement's XP can reach a level that is one itself, and a
    // level's items can complete a collection.
    loop {
        let n = out.len();
        unlock_level_items(s, level_for(s.total_xp()?), now_ms, out)?;
        check_achievements(s, day, now_ms, out)?;
        if out.len() == n {
            break;
        }
    }
    let level = level_for(s.total_xp()?);
    if level > level_for(before) {
        out.push(Reward::LevelUp { level });
    }
    Ok(())
}

/// Awards every tool call in the audit since `since_ms` that ran and
/// succeeded; each one once.
pub fn award_calls(
    store: &Store,
    ws: &str,
    since_ms: i64,
    now: Timestamp,
    tz: &TimeZone,
) -> Result<Vec<Reward>> {
    let mut out = Vec::new();
    for c in store.done_calls_since(since_ms)? {
        let e = RewardEvent::ToolCall {
            id: &c.id,
            tool: &c.tool,
            class: &c.class,
            args: &c.args,
        };
        out.extend(award(store, ws, &e, now, tz)?);
    }
    Ok(out)
}

/// Earns an achievement that only the app can see happen (its goal is
/// [`Goal::Special`]). Nothing if it was earned before.
pub fn unlock(store: &Store, id: &str, now: Timestamp, tz: &TimeZone) -> Result<Vec<Reward>> {
    let Some(a) = achievement(id) else {
        return Ok(Vec::new());
    };
    let day = local_date(now, tz).to_string();
    let now_ms = now.as_millisecond();
    store.atomically(|s| {
        let mut out = Vec::new();
        let before = s.total_xp()?;
        if earn(s, a.id, &day, now_ms, &mut out)? {
            settle(s, before, &day, now_ms, &mut out)?;
        }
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

/// Gives what the user has earned already: items for everyone, and
/// achievements, items and XP added to the app since they earned them. Call
/// at start-up; returns what is new.
pub fn catch_up(store: &Store, now: Timestamp, tz: &TimeZone) -> Result<Vec<Reward>> {
    let day = local_date(now, tz).to_string();
    let now_ms = now.as_millisecond();
    let mut out = Vec::new();
    store.atomically(|s| {
        let before = s.total_xp()?;
        for (id, _) in s.achievements()? {
            if let Some(a) = achievement(&id) {
                achievement_xp(s, a, &day, now_ms)?;
            }
            unlock_achievement_items(s, &id, now_ms, &mut out)?;
        }
        settle(s, before, &day, now_ms, &mut out)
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

/// Gives an achievement's XP, once. Returns how much.
fn achievement_xp(s: &Store, a: &AchievementDef, day: &str, now_ms: i64) -> Result<u32> {
    let xp = a.tier.xp();
    let k = key("achievement", a.id);
    let new = s.record_xp(&k, XpKind::Achievement, xp, day, now_ms)?;
    Ok(if new { xp } else { 0 })
}

/// Earns an achievement, with its XP and items; `false` if it was earned
/// before (or there is no such one).
fn earn(s: &Store, id: &str, day: &str, now_ms: i64, out: &mut Vec<Reward>) -> Result<bool> {
    let Some(a) = achievement(id) else {
        return Ok(false);
    };
    if !s.unlock_achievement(a.id, now_ms)? {
        return Ok(false);
    }
    let xp = achievement_xp(s, a, day, now_ms)?;
    out.push(Reward::Achievement {
        id: a.id,
        name: a.name,
        xp,
    });
    unlock_achievement_items(s, a.id, now_ms, out)?;
    Ok(true)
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

/// Earns every achievement whose goal is met.
fn check_achievements(s: &Store, day: &str, now_ms: i64, out: &mut Vec<Reward>) -> Result<()> {
    let have = achievements::earned(s)?;
    let stats = Stats::read(s, day)?;
    for a in ACHIEVEMENTS {
        if !have.contains(a.id) && stats.met(a.goal) {
            earn(s, a.id, day, now_ms, out)?;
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
            // Not news if a cheat code gave it: that one can be kept already.
            let had = season.contains(today) && s.inventory_item(i.id)?.is_some();
            if season.contains(today) && s.unlock_item(i.id, "season", now_ms)? && !had {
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

/// Every catalog item with its state on the user's local date, but for the
/// secret ones the user hasn't found.
pub fn inventory(store: &Store, now: Timestamp, tz: &TimeZone) -> Result<Vec<WardrobeItem>> {
    let today = local_date(now, tz);
    let owned = store.inventory_items()?;
    Ok(CATALOG
        .iter()
        .filter_map(|def| {
            let row = owned.iter().find(|o| o.item_id == def.id);
            if def.unlock == Unlock::Secret && row.is_none() {
                return None;
            }
            let state = match (def.season(), row) {
                (None, Some(_)) => ItemState::Owned,
                (None, None) => ItemState::Locked,
                (Some(_), Some(r)) if r.kept_ms.is_some() => ItemState::Owned,
                (Some(season), _) if season.contains(today) => ItemState::InSeason,
                (Some(_), Some(_)) => ItemState::OutOfSeason,
                (Some(_), None) => ItemState::Locked,
            };
            Some(WardrobeItem { def, state })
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
        let before = s.total_xp()?;
        let day = today.to_string();
        let mut in_season = false;
        if let Some(season) = def.season() {
            if season.contains(today) {
                s.unlock_item(def.id, "season", now_ms)?;
                s.keep_item(def.id, now_ms)?;
                in_season = true;
            }
        }
        s.equip_item(character_id, def.slot.as_str(), def.id, now_ms)?;
        earn(s, "dressed_up", &day, now_ms, &mut out)?;
        if in_season {
            earn(s, "in_season", &day, now_ms, &mut out)?;
        }
        if equipped(s, character_id)?.len() == Slot::ALL.len() {
            earn(s, "nines", &day, now_ms, &mut out)?;
        }
        settle(s, before, &day, now_ms, &mut out)?;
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
        Unlock::Secret => "it's a secret".to_string(),
    }
}
