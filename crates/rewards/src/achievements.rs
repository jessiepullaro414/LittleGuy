//! The achievements: what there is to earn, and how far along the user is.

use std::collections::HashSet;

use littleguy_store::{Store, XpKind};

use crate::{progress, Progress, Result};

/// How big an achievement is, which decides the XP it gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    Bronze,
    Silver,
    Gold,
    Platinum,
}

impl Tier {
    pub fn name(self) -> &'static str {
        match self {
            Tier::Bronze => "bronze",
            Tier::Silver => "silver",
            Tier::Gold => "gold",
            Tier::Platinum => "platinum",
        }
    }

    /// XP for earning one, once.
    pub fn xp(self) -> u32 {
        match self {
            Tier::Bronze => 10,
            Tier::Silver => 25,
            Tier::Gold => 50,
            Tier::Platinum => 100,
        }
    }
}

/// The section of the list an achievement is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Chat,
    Tasks,
    Tickets,
    Code,
    Levels,
    Style,
    /// Not described until earned.
    Secret,
}

impl Group {
    pub const ALL: [Group; 7] = [
        Group::Chat,
        Group::Tasks,
        Group::Tickets,
        Group::Code,
        Group::Levels,
        Group::Style,
        Group::Secret,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Group::Chat => "Chat",
            Group::Tasks => "Tasks and focus",
            Group::Tickets => "Tickets",
            Group::Code => "Code",
            Group::Levels => "Levels and streaks",
            Group::Style => "Style",
            Group::Secret => "Secret",
        }
    }

    /// From what the user typed after `/achievements`.
    pub fn find(text: &str) -> Option<Group> {
        match text.trim().to_lowercase().as_str() {
            "chat" | "messages" => Some(Group::Chat),
            "tasks" | "task" | "focus" | "journal" => Some(Group::Tasks),
            "tickets" | "ticket" | "jira" | "issues" => Some(Group::Tickets),
            "code" | "github" | "git" | "gitlab" | "prs" => Some(Group::Code),
            "levels" | "level" | "streaks" | "streak" | "quests" => Some(Group::Levels),
            "style" | "wardrobe" => Some(Group::Style),
            "secret" | "secrets" => Some(Group::Secret),
            _ => None,
        }
    }
}

/// What earns an achievement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Goal {
    /// Do this, this many times.
    Count(XpKind, u64),
    /// This many times in one day.
    InADay(XpKind, u64),
    /// Each of these in one day.
    AllInADay(&'static [XpKind]),
    /// Be active this many working days in a row.
    Streak(u32),
    /// Reach this level.
    Level(u32),
    /// Own this many wardrobe items.
    Items(u64),
    /// The code says when ([`crate::unlock`]).
    Special,
}

/// An achievement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AchievementDef {
    pub id: &'static str,
    pub name: &'static str,
    pub tier: Tier,
    pub group: Group,
    /// How to earn it, as a short phrase.
    pub hint: &'static str,
    pub goal: Goal,
}

type Row = (&'static str, &'static str, Tier, &'static str, Goal);

const fn def(group: Group, r: Row) -> AchievementDef {
    AchievementDef {
        id: r.0,
        name: r.1,
        tier: r.2,
        group,
        hint: r.3,
        goal: r.4,
    }
}

const COUNT: usize = CHAT.len()
    + TASKS.len()
    + TICKETS.len()
    + CODE.len()
    + LEVELS.len()
    + STYLE.len()
    + SECRET.len();

/// Every achievement, in display order.
pub const ACHIEVEMENTS: &[AchievementDef] = &all();

const fn all() -> [AchievementDef; COUNT] {
    let mut out = [def(Group::Chat, CHAT[0]); COUNT];
    let groups: [(Group, &[Row]); 7] = [
        (Group::Chat, CHAT),
        (Group::Tasks, TASKS),
        (Group::Tickets, TICKETS),
        (Group::Code, CODE),
        (Group::Levels, LEVELS),
        (Group::Style, STYLE),
        (Group::Secret, SECRET),
    ];
    let (mut n, mut g) = (0, 0);
    while g < groups.len() {
        let mut i = 0;
        while i < groups[g].1.len() {
            out[n] = def(groups[g].0, groups[g].1[i]);
            n += 1;
            i += 1;
        }
        g += 1;
    }
    out
}

use Goal::{AllInADay, Count, InADay, Items, Level, Special, Streak};
use Tier::{Bronze, Gold, Platinum, Silver};
use XpKind as K;

#[rustfmt::skip]
const CHAT: &[Row] = &[
    ("first_message", "Hello, world", Bronze, "send a message", Count(K::Message, 1)),
    ("messages_100", "Chatterbox", Silver, "send 100 messages", Count(K::Message, 100)),
    ("messages_500", "Pen pals", Gold, "send 500 messages", Count(K::Message, 500)),
    ("messages_2000", "Thick as thieves", Platinum, "send 2,000 messages", Count(K::Message, 2000)),
    ("messages_day", "On a roll", Silver, "send 50 messages in a day", InADay(K::Message, 50)),
    ("lookups_25", "Detective", Bronze, "look up 25 things in your tools", Count(K::Lookup, 25)),
    ("lookups_250", "Archaeologist", Gold, "look up 250 things in your tools", Count(K::Lookup, 250)),
];

#[rustfmt::skip]
const TASKS: &[Row] = &[
    ("first_task", "First task", Bronze, "complete a task", Count(K::Task, 1)),
    ("ten_tasks", "Ten down", Silver, "complete 10 tasks", Count(K::Task, 10)),
    ("fifty_tasks", "Half century", Silver, "complete 50 tasks", Count(K::Task, 50)),
    ("hundred_tasks", "Century", Gold, "complete 100 tasks", Count(K::Task, 100)),
    ("tasks_500", "Task titan", Platinum, "complete 500 tasks", Count(K::Task, 500)),
    ("tasks_day_3", "Hat trick", Silver, "complete 3 tasks in a day", InADay(K::Task, 3)),
    ("tasks_day_10", "Unstoppable", Gold, "complete 10 tasks in a day", InADay(K::Task, 10)),
    ("big_fish", "Big fish", Silver, "complete a high-priority task", Special),
    ("buzzer_beater", "Buzzer beater", Silver, "complete a task on the day it's due", Special),
    ("first_focus", "In the zone", Bronze, "finish a focus session", Count(K::Focus, 1)),
    ("focus_10", "Deep work", Silver, "finish 10 focus sessions", Count(K::Focus, 10)),
    ("focus_50", "Monk mode", Gold, "finish 50 focus sessions", Count(K::Focus, 50)),
    ("first_journal", "Dear journal", Bronze, "write a journal entry", Count(K::Journal, 1)),
    ("journal_50", "Storyteller", Silver, "write 50 journal entries", Count(K::Journal, 50)),
    ("first_decision", "Decider", Bronze, "record a decision in the journal", Special),
    ("first_report", "Reporter", Bronze, "draft a report", Count(K::Report, 1)),
    ("reports_10", "Newsroom", Silver, "draft reports on 10 days", Count(K::Report, 10)),
];

#[rustfmt::skip]
const TICKETS: &[Row] = &[
    ("first_ticket", "Ticket to ride", Bronze, "open a ticket or issue", Count(K::Ticket, 1)),
    ("tickets_25", "Ticket machine", Silver, "open 25 tickets", Count(K::Ticket, 25)),
    ("tickets_100", "Backlog architect", Gold, "open 100 tickets", Count(K::Ticket, 100)),
    ("first_move", "Moving along", Bronze, "move or update a ticket", Count(K::TicketUpdate, 1)),
    ("moves_50", "Conveyor belt", Silver, "move or update tickets 50 times", Count(K::TicketUpdate, 50)),
    ("moves_250", "Board marshal", Gold, "move or update tickets 250 times", Count(K::TicketUpdate, 250)),
    ("first_comment", "Two cents", Bronze, "comment on a ticket or pull request", Count(K::Comment, 1)),
    ("comments_50", "Town crier", Silver, "comment 50 times", Count(K::Comment, 50)),
    ("comments_250", "The last word", Gold, "comment 250 times", Count(K::Comment, 250)),
    ("first_page", "Read the manual", Bronze, "write or update a wiki page", Count(K::Page, 1)),
    ("pages_10", "Librarian", Silver, "write or update 10 wiki pages", Count(K::Page, 10)),
];

#[rustfmt::skip]
const CODE: &[Row] = &[
    ("first_commit", "It compiles", Bronze, "make a commit", Count(K::Commit, 1)),
    ("commits_50", "Committed", Silver, "make 50 commits", Count(K::Commit, 50)),
    ("commits_250", "Deeply committed", Gold, "make 250 commits", Count(K::Commit, 250)),
    ("commits_1000", "Git wizard", Platinum, "make 1,000 commits", Count(K::Commit, 1000)),
    ("first_pr", "Open for business", Bronze, "open a pull request", Count(K::PullRequest, 1)),
    ("prs_10", "Pulling your weight", Silver, "open 10 pull requests", Count(K::PullRequest, 10)),
    ("prs_50", "Pull request machine", Gold, "open 50 pull requests", Count(K::PullRequest, 50)),
    ("first_review", "Looks good to me", Bronze, "review a pull request", Count(K::Review, 1)),
    ("reviews_10", "Second pair of eyes", Silver, "review 10 pull requests", Count(K::Review, 10)),
    ("reviews_50", "Gatekeeper", Gold, "review 50 pull requests", Count(K::Review, 50)),
    ("first_merge", "Ship it", Bronze, "merge a pull request", Count(K::Merge, 1)),
    ("merges_10", "Merge lane", Silver, "merge 10 pull requests", Count(K::Merge, 10)),
    ("merges_50", "Release train", Gold, "merge 50 pull requests", Count(K::Merge, 50)),
    ("full_circle", "Full circle", Gold, "open, review and merge pull requests in one day",
        AllInADay(&[K::PullRequest, K::Review, K::Merge])),
];

#[rustfmt::skip]
const LEVELS: &[Row] = &[
    ("level_5", "Level 5", Bronze, "reach level 5", Level(5)),
    ("level_10", "Level 10", Silver, "reach level 10", Level(10)),
    ("level_20", "Level 20", Gold, "reach level 20", Level(20)),
    ("level_35", "Level 35", Gold, "reach level 35", Level(35)),
    ("level_50", "Level 50", Platinum, "reach level 50", Level(50)),
    ("streak_3", "Three in a row", Bronze, "get something done 3 working days in a row", Streak(3)),
    ("streak_5", "Five in a row", Silver, "get something done 5 working days in a row", Streak(5)),
    ("streak_10", "Two solid weeks", Silver, "get something done 10 working days in a row", Streak(10)),
    ("streak_20", "Month of momentum", Gold, "get something done 20 working days in a row", Streak(20)),
    ("streak_60", "Perfect quarter", Platinum, "get something done 60 working days in a row", Streak(60)),
    ("first_quest", "Errand runner", Bronze, "finish a daily quest", Count(K::Quest, 1)),
    ("first_sweep", "Clean sweep", Silver, "finish all three quests in a day", Count(K::Sweep, 1)),
    ("sweeps_10", "Broom closet", Gold, "finish all three quests on 10 days", Count(K::Sweep, 10)),
    ("sweeps_50", "Quest master", Platinum, "finish all three quests on 50 days", Count(K::Sweep, 50)),
];

#[rustfmt::skip]
const STYLE: &[Row] = &[
    ("dressed_up", "Dressed up", Bronze, "wear something from the wardrobe", Special),
    ("in_season", "In season", Bronze, "wear a seasonal item in its season", Special),
    ("nines", "Dressed to the nines", Silver, "wear something in all six spots at once", Special),
    ("items_25", "Collector", Silver, "own 25 wardrobe items", Items(25)),
    ("items_50", "Walk-in closet", Gold, "own 50 wardrobe items", Items(50)),
    ("spoiled", "Spoiled rotten", Silver, "give a character 10 treats", Special),
];

#[rustfmt::skip]
const SECRET: &[Row] = &[
    ("lucky", "Lucky duck", Silver, "sent a lucky message", Special),
    ("early_bird", "Early bird", Bronze, "said something before 7 in the morning", Special),
    ("night_owl", "Go to bed", Bronze, "still here after 11 at night", Special),
    ("friday_merge", "Living dangerously", Gold, "merged a pull request on a Friday afternoon", Special),
    ("trust_issues", "Trust issues", Bronze, "said no to a tool call", Special),
    ("name_dropper", "Name dropper", Bronze, "mentioned a ticket by its number", Special),
];

/// An achievement by id.
pub fn achievement(id: &str) -> Option<&'static AchievementDef> {
    ACHIEVEMENTS.iter().find(|a| a.id == id)
}

/// Everything the goals are measured against.
pub(crate) struct Stats {
    progress: Progress,
    all: Vec<littleguy_store::XpTally>,
    today: Vec<littleguy_store::XpTally>,
    items: u64,
}

fn count(tally: &[littleguy_store::XpTally], kind: XpKind) -> u64 {
    tally.iter().find(|t| t.kind == kind).map_or(0, |t| t.count)
}

impl Stats {
    pub fn read(s: &Store, day: &str) -> Result<Self> {
        Ok(Stats {
            progress: progress(s)?,
            all: s.xp_tally(None)?,
            today: s.xp_tally(Some(day))?,
            items: s.inventory_items()?.iter().filter(|i| !i.cheat).count() as u64,
        })
    }

    /// How far along a goal is: (done, needed). `None` for the ones that
    /// can't be counted.
    pub fn toward(&self, goal: Goal) -> Option<(u64, u64)> {
        Some(match goal {
            Count(k, n) => (count(&self.all, k), n),
            InADay(k, n) => (count(&self.today, k), n),
            AllInADay(kinds) => {
                let done = kinds.iter().filter(|k| count(&self.today, **k) > 0);
                (done.count() as u64, kinds.len() as u64)
            }
            Streak(n) => (u64::from(self.progress.streak_days), u64::from(n)),
            Level(n) => (u64::from(self.progress.level), u64::from(n)),
            Items(n) => (self.items, n),
            Special => return None,
        })
    }

    pub fn met(&self, goal: Goal) -> bool {
        self.toward(goal).is_some_and(|(have, need)| have >= need)
    }
}

/// The ids already earned.
pub(crate) fn earned(s: &Store) -> Result<HashSet<String>> {
    Ok(s.achievements()?.into_iter().map(|(id, _)| id).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_consistent() {
        let mut ids: Vec<_> = ACHIEVEMENTS.iter().map(|a| a.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), ACHIEVEMENTS.len(), "duplicate id");
        let mut names: Vec<_> = ACHIEVEMENTS.iter().map(|a| a.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), ACHIEVEMENTS.len(), "duplicate name");
        for g in Group::ALL {
            assert!(ACHIEVEMENTS.iter().any(|a| a.group == g), "{g:?}");
        }
        for a in ACHIEVEMENTS {
            assert!(a.id.len() <= 50, "the XP key must fit");
            assert_eq!(achievement(a.id), Some(a));
            if a.group == Group::Secret {
                assert_eq!(a.goal, Special, "{}: its progress would show", a.id);
            }
        }
        assert!(achievement("nope").is_none());
    }

    #[test]
    fn groups_by_the_words_people_use() {
        assert_eq!(Group::find("Jira"), Some(Group::Tickets));
        assert_eq!(Group::find(" github "), Some(Group::Code));
        assert_eq!(Group::find("everything"), None);
    }
}
