//! The end-of-day digest (`/digest`): today's git commits (gathered by the
//! app from the folders in `[digest]`), the tasks finished today, and
//! today's journal (focus sessions included). `/digest save` keeps it as a
//! journal entry, so `/report` and later searches find it.

use crate::fmt::{clip, md, plural};
use crate::when::{add_days, local_date, start_of_day_ms};
use crate::{Action, Ctx, Reply, WorkError};
use littleguy_store::{Evidence, JournalKind, Store};
use std::fmt::Write as _;

/// Saved digests start with this, so a later digest leaves them out.
pub const SAVED_PREFIX: &str = "Day digest";
/// Commits listed per repository.
const MAX_COMMITS: usize = 12;

/// Today's commits in one repository.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RepoLog {
    /// Folder name.
    pub name: String,
    /// Commit subjects, newest first.
    pub commits: Vec<String>,
    /// An id for each commit that outlives a rebase, to count each once.
    pub ids: Vec<String>,
    /// Why it could not be read (git missing, not a repository, ...).
    pub error: Option<String>,
}

/// The start of today in the app's time zone, as an ISO 8601 time with its
/// offset (for `git log --since`).
pub fn since_iso(ctx: &Ctx<'_>) -> String {
    match local_date(ctx.now, ctx.tz).to_zoned_datetime(ctx.tz.clone()) {
        Ok(z) => z.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string(),
        Err(_) => "midnight".into(),
    }
}

struct Day {
    title: String,
    commits: Vec<(String, Vec<String>)>,
    problems: Vec<String>,
    tasks: Vec<(i64, String)>,
    journal: Vec<(JournalKind, String)>,
}

fn gather(store: &Store, ctx: &Ctx<'_>, repos: &[RepoLog]) -> Result<Day, WorkError> {
    let today = local_date(ctx.now, ctx.tz);
    let from = start_of_day_ms(today, ctx.tz);
    let to = start_of_day_ms(add_days(today, 1), ctx.tz);
    let ws = ctx.workspace_id;
    let tasks = store
        .tasks_completed_between(ws, from, to)?
        .into_iter()
        .map(|t| (t.seq, t.title))
        .collect();
    let journal = store
        .list_journal_between(ws, from, to)?
        .into_iter()
        .filter(|e| !e.text.starts_with(SAVED_PREFIX))
        .map(|e| (e.kind, e.text))
        .collect();
    let commits = repos
        .iter()
        .filter(|r| !r.commits.is_empty())
        .map(|r| (r.name.clone(), r.commits.clone()))
        .collect();
    let problems = repos
        .iter()
        .filter_map(|r| r.error.as_ref().map(|e| format!("{}: {e}", r.name)))
        .collect();
    Ok(Day {
        title: today.strftime("%a %-d %b").to_string(),
        commits,
        problems,
        tasks,
        journal,
    })
}

impl Day {
    fn is_empty(&self) -> bool {
        self.commits.is_empty() && self.tasks.is_empty() && self.journal.is_empty()
    }

    fn commit_count(&self) -> usize {
        self.commits.iter().map(|(_, c)| c.len()).sum()
    }

    fn markdown(&self, folders_set: bool) -> String {
        let mut s = format!("**Today, {}**\n", self.title);
        if self.is_empty() {
            s.push_str("\nNothing yet: no finished tasks, nothing in the journal");
            s.push_str(if folders_set {
                ", and no commits in your digest folders."
            } else {
                "."
            });
        }
        if !self.commits.is_empty() {
            let _ = write!(s, "\n**Commits** ({})\n", self.commit_count());
            for (repo, commits) in &self.commits {
                for c in commits.iter().take(MAX_COMMITS) {
                    let _ = writeln!(s, "- {}: {}", md(repo), md(&clip(c, 120)));
                }
                if commits.len() > MAX_COMMITS {
                    let _ = writeln!(
                        s,
                        "- {}: and {} more",
                        md(repo),
                        commits.len() - MAX_COMMITS
                    );
                }
            }
        }
        if !self.tasks.is_empty() {
            let _ = write!(s, "\n**Tasks done** ({})\n", self.tasks.len());
            for (seq, title) in &self.tasks {
                let _ = writeln!(s, "- #{seq} {}", md(&clip(title, 120)));
            }
        }
        if !self.journal.is_empty() {
            let _ = write!(s, "\n**Journal** ({})\n", self.journal.len());
            for (kind, text) in &self.journal {
                let _ = writeln!(s, "- {kind}: {}", md(&clip(text, 160)));
            }
        }
        for p in &self.problems {
            let _ = write!(s, "\n_Couldn't read {}_", md(p));
        }
        if !folders_set {
            s.push_str("\n\n`/digest add C:\\path\\to\\code` adds today's git commits from a folder of repositories.");
        } else if !self.is_empty() {
            s.push_str("\n\n`/digest save` keeps this in the journal.");
        }
        s.trim_end().to_string()
    }

    /// Plain text for the journal (it is shown escaped later).
    fn journal_text(&self) -> String {
        let mut s = format!("{SAVED_PREFIX}, {}", self.title);
        let mut parts = Vec::new();
        if !self.commits.is_empty() {
            parts.push(plural(self.commit_count(), "commit", "commits"));
        }
        if !self.tasks.is_empty() {
            parts.push(plural(self.tasks.len(), "task done", "tasks done"));
        }
        if !self.journal.is_empty() {
            parts.push(plural(
                self.journal.len(),
                "journal entry",
                "journal entries",
            ));
        }
        let _ = write!(s, ": {}.", parts.join(", "));
        for (repo, commits) in &self.commits {
            for c in commits.iter().take(MAX_COMMITS) {
                let _ = write!(s, "\n- {repo}: {}", clip(c, 120));
            }
        }
        for (seq, title) in &self.tasks {
            let _ = write!(s, "\n- done #{seq} {}", clip(title, 120));
        }
        for (kind, text) in &self.journal {
            let _ = write!(s, "\n- {kind}: {}", clip(text, 160));
        }
        // Within the journal's 8,000 characters, lines kept.
        s.chars().take(7900).collect()
    }
}

/// `/digest`: today's digest. `folders_set` says whether `[digest]` lists
/// any folders (otherwise the reply says how to add one).
pub fn show(store: &Store, ctx: &Ctx<'_>, repos: &[RepoLog], folders_set: bool) -> Reply {
    match gather(store, ctx, repos) {
        Ok(day) => Reply::ok(day.markdown(folders_set)),
        Err(e) => Reply::err(e.message()),
    }
}

/// `/digest save`: keep today's digest as a journal entry.
pub fn save(store: &Store, ctx: &Ctx<'_>, repos: &[RepoLog], folders_set: bool) -> Reply {
    let day = match gather(store, ctx, repos) {
        Ok(d) => d,
        Err(e) => return Reply::err(e.message()),
    };
    if day.is_empty() {
        return Reply::ok(day.markdown(folders_set));
    }
    let now_ms = ctx.now.as_millisecond();
    match store.add_journal(
        ctx.workspace_id,
        JournalKind::Done,
        &day.journal_text(),
        Evidence::Tool,
        None,
        now_ms,
    ) {
        Ok(e) => Reply::ok(format!(
            "{}\n\nSaved in the journal as **J{}**.",
            day.markdown(folders_set)
                .trim_end_matches("`/digest save` keeps this in the journal.")
                .trim_end(),
            e.seq
        ))
        .with(Action::JournalAdded { entry_id: e.id }),
        Err(e) => Reply::err(format!("I couldn't save the digest: {e}")),
    }
}
