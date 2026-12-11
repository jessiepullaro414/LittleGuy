//! Daily quests: three small things a day, worked out from the date, so
//! there is nothing to store but the ones finished. Missing them costs
//! nothing; tomorrow has three others.

use littleguy_store::{Store, XpKind};
use littleguy_work::jiff::civil::Date;

use crate::Result;

/// XP for a quest, and for all three in a day.
pub const QUEST_XP: u32 = 15;
pub const SWEEP_XP: u32 = 25;
/// Quests a day.
pub const PER_DAY: usize = 3;

/// A quest: do `kind` `need` times today.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuestDef {
    pub what: &'static str,
    pub kind: XpKind,
    pub need: u64,
}

const fn q(what: &'static str, kind: XpKind, need: u64) -> QuestDef {
    QuestDef { what, kind, need }
}

/// Anyone can do these.
const EVERYDAY: &[QuestDef] = &[
    q("Send 10 messages", XpKind::Message, 10),
    q("Send 20 messages", XpKind::Message, 20),
    q("Finish a task", XpKind::Task, 1),
    q("Finish 3 tasks", XpKind::Task, 3),
    q("Write in the journal", XpKind::Journal, 1),
    q("Write 2 journal entries", XpKind::Journal, 2),
    q("Finish a focus session", XpKind::Focus, 1),
    q("Draft a report", XpKind::Report, 1),
];

/// These need a tool server or a git folder, so they come up only for
/// someone who has done that kind of thing before.
const WORK: &[QuestDef] = &[
    q("Look up 3 things in your tools", XpKind::Lookup, 3),
    q("Look up 8 things in your tools", XpKind::Lookup, 8),
    q("Open a ticket", XpKind::Ticket, 1),
    q("Move or update a ticket", XpKind::TicketUpdate, 1),
    q("Move or update 3 tickets", XpKind::TicketUpdate, 3),
    q("Comment on a ticket or pull request", XpKind::Comment, 1),
    q("Review a pull request", XpKind::Review, 1),
    q("Open a pull request", XpKind::PullRequest, 1),
    q("Make a commit", XpKind::Commit, 1),
    q("Make 5 commits", XpKind::Commit, 5),
];

/// A quest and how far along it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quest {
    pub def: QuestDef,
    /// Done so far, at most `def.need`.
    pub have: u64,
}

impl Quest {
    pub fn done(&self) -> bool {
        self.have >= self.def.need
    }
}

/// The three quests of `today`, the same all day.
pub fn quests(store: &Store, today: Date) -> Result<Vec<Quest>> {
    let day = today.to_string();
    let mut work = Vec::new();
    for d in WORK {
        if store.has_xp_before(d.kind, &day)? {
            work.push(*d);
        }
    }
    let mut seed = day.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    let mut draw = |pool: &mut Vec<QuestDef>| {
        seed ^= seed >> 33;
        seed = seed.wrapping_mul(0xff51_afd7_ed55_8ccd);
        seed ^= seed >> 33;
        let i = (seed % pool.len() as u64) as usize;
        pool.swap_remove(i)
    };
    // Up to two of work, the rest everyday; never two of a kind.
    let mut everyday = EVERYDAY.to_vec();
    let mut picked: Vec<QuestDef> = Vec::new();
    while picked.len() < PER_DAY {
        let pool = if picked.len() + 1 < PER_DAY && !work.is_empty() {
            &mut work
        } else {
            &mut everyday
        };
        let one = draw(pool);
        work.retain(|d| d.kind != one.kind);
        everyday.retain(|d| d.kind != one.kind);
        picked.push(one);
    }
    let tally = store.xp_tally(Some(&day))?;
    Ok(picked
        .into_iter()
        .map(|def| {
            let n = tally
                .iter()
                .find(|t| t.kind == def.kind)
                .map_or(0, |t| t.count);
            Quest {
                def,
                have: n.min(def.need),
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use littleguy_work::jiff::civil::date;
    use littleguy_work::jiff::ToSpan;

    #[test]
    fn three_a_day_of_different_kinds() {
        let s = Store::open_in_memory().unwrap();
        let d = date(2026, 12, 10);
        let mut seen = std::collections::HashSet::new();
        for i in 0..60 {
            let d = d.checked_add(i.days()).unwrap();
            let q = quests(&s, d).unwrap();
            assert_eq!(q.len(), PER_DAY);
            let mut kinds: Vec<_> = q.iter().map(|q| q.def.kind.as_str()).collect();
            kinds.sort_unstable();
            kinds.dedup();
            assert_eq!(kinds.len(), PER_DAY, "{q:?}");
            // Nothing that needs a tool nobody has connected.
            assert!(q.iter().all(|q| EVERYDAY.contains(&q.def)), "{q:?}");
            assert!(q.iter().all(|q| q.have == 0 && !q.done()));
            seen.extend(q.iter().map(|q| q.def.what));
        }
        assert_eq!(seen.len(), EVERYDAY.len(), "each comes up some day");
    }

    #[test]
    fn work_quests_come_once_there_is_work() {
        let s = Store::open_in_memory().unwrap();
        let d = date(2026, 12, 10);
        for k in [XpKind::Lookup, XpKind::Ticket, XpKind::Comment] {
            s.record_xp(k.as_str(), k, 1, "2026-12-09", 1).unwrap();
        }
        let q = quests(&s, d).unwrap();
        let work = q.iter().filter(|q| WORK.contains(&q.def)).count();
        assert_eq!(work, 2, "{q:?}");
        // What is done today moves them along without changing them.
        let first = q[0].def;
        for i in 0..first.need {
            let k = format!("x{i}");
            s.record_xp(&k, first.kind, 1, "2026-12-10", 1).unwrap();
        }
        s.record_xp("c", XpKind::Commit, 1, "2026-12-10", 1)
            .unwrap();
        let again = quests(&s, d).unwrap();
        assert!(again[0].done());
        let defs = |q: &[Quest]| q.iter().map(|q| q.def).collect::<Vec<_>>();
        assert_eq!(defs(&again), defs(&q));
    }
}
