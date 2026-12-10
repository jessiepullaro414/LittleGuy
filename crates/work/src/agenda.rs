//! The agenda: overdue, today, the next 7 days, blocked, untriaged inbox.

use crate::when::{add_days, due_date, due_sort_ms, is_overdue, local_date};
use crate::WorkError;
use jiff::tz::TimeZone;
use jiff::Timestamp;
use littleguy_store::{Store, Task, TaskFilter, TaskStatus};
use std::collections::HashMap;

/// Days after today that count as "upcoming".
pub const UPCOMING_DAYS: i64 = 7;

/// A blocked task and the numbers of the open tasks it waits on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockedTask {
    /// The task.
    pub task: Task,
    /// `#n` of active tasks it depends on.
    pub waiting_on: Vec<i64>,
}

/// Agenda buckets. A task appears in exactly one of them, or in none
/// (no due date, or due more than a week out).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Agenda {
    /// Due before now (whole-day: before today).
    pub overdue: Vec<Task>,
    /// Due today and not yet overdue.
    pub today: Vec<Task>,
    /// Due tomorrow through today + 7.
    pub upcoming: Vec<Task>,
    /// Status blocked, or waiting on an active task. Not repeated in the
    /// due buckets.
    pub blocked: Vec<BlockedTask>,
    /// Active tasks with no due date (not blocked).
    pub no_due: usize,
    /// Untriaged inbox items.
    pub inbox_untriaged: i64,
}

impl Agenda {
    /// Nothing to show.
    pub fn is_empty(&self) -> bool {
        self.overdue.is_empty()
            && self.today.is_empty()
            && self.upcoming.is_empty()
            && self.blocked.is_empty()
            && self.inbox_untriaged == 0
    }
}

/// Active tasks' open dependencies: task id -> `#n` of active tasks it waits on.
pub(crate) fn open_waits(
    store: &Store,
    ws: &str,
    active: &[Task],
) -> Result<HashMap<String, Vec<i64>>, WorkError> {
    let by_id: HashMap<&str, &Task> = active.iter().map(|t| (t.id.as_str(), t)).collect();
    let mut waits: HashMap<String, Vec<i64>> = HashMap::new();
    for d in store.list_task_deps(ws)? {
        if let (Some(_), Some(on)) = (
            by_id.get(d.task_id.as_str()),
            by_id.get(d.depends_on_id.as_str()),
        ) {
            waits.entry(d.task_id).or_default().push(on.seq);
        }
    }
    for v in waits.values_mut() {
        v.sort_unstable();
    }
    Ok(waits)
}

/// Sort: earliest due first, then higher priority, then number.
pub(crate) fn sort_by_due(tasks: &mut [Task], tz: &TimeZone) {
    tasks.sort_by_key(|t| {
        (
            t.due.map_or(i64::MAX, |d| due_sort_ms(d, tz)),
            std::cmp::Reverse(priority_rank(t)),
            t.seq,
        )
    });
}

pub(crate) fn priority_rank(t: &Task) -> u8 {
    match t.priority {
        littleguy_store::Priority::Low => 0,
        littleguy_store::Priority::Normal => 1,
        littleguy_store::Priority::High => 2,
        littleguy_store::Priority::Urgent => 3,
    }
}

/// Build the agenda of one workspace.
pub fn agenda(store: &Store, ws: &str, now: Timestamp, tz: &TimeZone) -> Result<Agenda, WorkError> {
    let active = store.list_tasks(ws, &TaskFilter::active())?;
    let waits = open_waits(store, ws, &active)?;
    let today = local_date(now, tz);
    let horizon = add_days(today, UPCOMING_DAYS);
    let mut a = Agenda {
        inbox_untriaged: store.count_untriaged_inbox(ws)?,
        ..Agenda::default()
    };
    for t in active {
        let w = waits.get(&t.id).cloned().unwrap_or_default();
        if t.status == TaskStatus::Blocked || !w.is_empty() {
            a.blocked.push(BlockedTask {
                task: t,
                waiting_on: w,
            });
            continue;
        }
        let Some(d) = t.due else {
            a.no_due += 1;
            continue;
        };
        let date = due_date(d, tz);
        if is_overdue(d, now, tz) {
            a.overdue.push(t);
        } else if date == today {
            a.today.push(t);
        } else if date > today && date <= horizon {
            a.upcoming.push(t);
        }
    }
    sort_by_due(&mut a.overdue, tz);
    sort_by_due(&mut a.today, tz);
    sort_by_due(&mut a.upcoming, tz);
    a.blocked.sort_by_key(|b| b.task.seq);
    Ok(a)
}
