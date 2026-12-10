//! Tasks and task dependencies.

use crate::error::{Result, StoreError};
use crate::model::{invalid, Due, NewTask, Task, TaskDep, TaskFilter, TaskPatch, TaskStatus};
use crate::Store;
use rusqlite::{params, OptionalExtension, Row};

const TASK_COLS: &str = "id, workspace_id, seq, title, description, requester, source, status, \
     priority, due_ms, due_is_date, tags, external_id, created_ms, updated_ms, completed_ms";

fn task_row(r: &Row<'_>) -> rusqlite::Result<Task> {
    let due_ms: Option<i64> = r.get(9)?;
    let due_is_date = r.get::<_, i64>(10)? != 0;
    let tags: String = r.get(11)?;
    Ok(Task {
        id: r.get(0)?,
        workspace_id: r.get(1)?,
        seq: r.get(2)?,
        title: r.get(3)?,
        description: r.get(4)?,
        requester: r.get(5)?,
        source: r.get(6)?,
        status: r.get(7)?,
        priority: r.get(8)?,
        due: due_ms.map(|ms| Due {
            ms,
            is_date: due_is_date,
        }),
        tags: serde_json::from_str(&tags).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(11, rusqlite::types::Type::Text, e.into())
        })?,
        external_id: r.get(12)?,
        created_ms: r.get(13)?,
        updated_ms: r.get(14)?,
        completed_ms: r.get(15)?,
    })
}

/// Tags are stored lowercase, trimmed of `#`, de-duplicated, order kept.
pub(crate) fn normalize_tags(tags: &[String]) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for t in tags {
        let t = t.trim().trim_start_matches('#').to_lowercase();
        if t.is_empty() {
            continue;
        }
        if t.chars().count() > 40 || t.chars().any(char::is_whitespace) {
            return Err(invalid(format!("tag \"{t}\" must be one short word")));
        }
        if !out.contains(&t) {
            out.push(t);
        }
    }
    Ok(out)
}

fn check_title(title: &str) -> Result<&str> {
    let t = title.trim();
    if t.is_empty() {
        return Err(invalid("a task needs a title"));
    }
    if t.chars().count() > 500 {
        return Err(invalid("that title is too long (500 characters at most)"));
    }
    Ok(t)
}

fn due_parts(due: Option<Due>) -> (Option<i64>, i64) {
    match due {
        Some(d) => (Some(d.ms), i64::from(d.is_date)),
        None => (None, 0),
    }
}

impl Store {
    /// Create a task with the next `#n` of its workspace.
    pub fn create_task(&self, workspace_id: &str, new: &NewTask, now_ms: i64) -> Result<Task> {
        let title = check_title(&new.title)?.to_owned();
        let tags = normalize_tags(&new.tags)?;
        if new.source.trim().is_empty() {
            return Err(invalid("task source is required"));
        }
        let task = self.atomically(|s| -> Result<Task> {
            let task = Task {
                id: s.new_id()?,
                workspace_id: workspace_id.to_owned(),
                seq: s.next_seq(workspace_id, "task")?,
                title,
                description: new.description.trim().to_owned(),
                requester: new.requester.clone(),
                source: new.source.clone(),
                status: TaskStatus::Open,
                priority: new.priority,
                due: new.due,
                tags,
                external_id: new.external_id.clone(),
                created_ms: now_ms,
                updated_ms: now_ms,
                completed_ms: None,
            };
            let (due_ms, due_is_date) = due_parts(task.due);
            s.conn().execute(
                &format!(
                    "INSERT INTO tasks ({TASK_COLS}) VALUES
                     (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)"
                ),
                params![
                    task.id,
                    task.workspace_id,
                    task.seq,
                    task.title,
                    task.description,
                    task.requester,
                    task.source,
                    task.status,
                    task.priority,
                    due_ms,
                    due_is_date,
                    serde_json::to_string(&task.tags)?,
                    task.external_id,
                    task.created_ms,
                    task.updated_ms,
                    task.completed_ms,
                ],
            )?;
            Ok(task)
        })?;
        tracing::debug!(workspace = workspace_id, seq = task.seq, "task created");
        Ok(task)
    }

    /// One task by id, within a workspace.
    pub fn get_task(&self, workspace_id: &str, id: &str) -> Result<Option<Task>> {
        Ok(self
            .conn()
            .query_row(
                &format!("SELECT {TASK_COLS} FROM tasks WHERE workspace_id = ?1 AND id = ?2"),
                params![workspace_id, id],
                task_row,
            )
            .optional()?)
    }

    /// One task by its `#n`.
    pub fn get_task_by_seq(&self, workspace_id: &str, seq: i64) -> Result<Option<Task>> {
        Ok(self
            .conn()
            .query_row(
                &format!("SELECT {TASK_COLS} FROM tasks WHERE workspace_id = ?1 AND seq = ?2"),
                params![workspace_id, seq],
                task_row,
            )
            .optional()?)
    }

    /// Tasks of a workspace matching `filter`, ordered by number.
    pub fn list_tasks(&self, workspace_id: &str, filter: &TaskFilter) -> Result<Vec<Task>> {
        let statuses: Vec<&str> = filter.statuses.iter().map(|s| s.as_str()).collect();
        let statuses_json = serde_json::to_string(&statuses)?;
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {TASK_COLS} FROM tasks
             WHERE workspace_id = ?1
               AND (?2 = '[]' OR status IN (SELECT value FROM json_each(?2)))
               AND (?3 IS NULL OR EXISTS (SELECT 1 FROM json_each(tasks.tags) WHERE value = ?3))
             ORDER BY seq"
        ))?;
        let tag = filter
            .tag
            .as_deref()
            .map(|t| t.trim_start_matches('#').to_lowercase());
        let rows = stmt.query_map(params![workspace_id, statuses_json, tag], task_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Tasks marked done with `completed_ms` in `[from_ms, to_ms)`, oldest
    /// completion first.
    pub fn tasks_completed_between(
        &self,
        workspace_id: &str,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<Vec<Task>> {
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {TASK_COLS} FROM tasks
             WHERE workspace_id = ?1 AND status = 'done'
               AND completed_ms >= ?2 AND completed_ms < ?3
             ORDER BY completed_ms, seq"
        ))?;
        let rows = stmt.query_map(params![workspace_id, from_ms, to_ms], task_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Apply a patch. Moving to done stamps `completed_ms = now_ms`; moving
    /// away from done clears it. Returns the updated task.
    pub fn update_task(
        &self,
        workspace_id: &str,
        id: &str,
        patch: &TaskPatch,
        now_ms: i64,
    ) -> Result<Task> {
        let mut t = self
            .get_task(workspace_id, id)?
            .ok_or(StoreError::NotFound("task"))?;
        if let Some(title) = &patch.title {
            t.title = check_title(title)?.to_owned();
        }
        if let Some(d) = &patch.description {
            t.description = d.trim().to_owned();
        }
        if let Some(due) = patch.due {
            t.due = due;
        }
        if let Some(p) = patch.priority {
            t.priority = p;
        }
        if let Some(r) = &patch.requester {
            t.requester.clone_from(r);
        }
        if let Some(tags) = &patch.tags {
            t.tags = normalize_tags(tags)?;
        }
        if let Some(st) = patch.status {
            if st == TaskStatus::Done && t.status != TaskStatus::Done {
                t.completed_ms = Some(now_ms);
            } else if st != TaskStatus::Done {
                t.completed_ms = None;
            }
            t.status = st;
        }
        t.updated_ms = now_ms;
        self.write_task(&t)?;
        Ok(t)
    }

    /// Overwrite every mutable field of a task with `t` (used by undo). The
    /// task must exist in `t.workspace_id`.
    pub fn restore_task(&self, t: &Task) -> Result<()> {
        check_title(&t.title)?;
        self.write_task(t)
    }

    fn write_task(&self, t: &Task) -> Result<()> {
        let (due_ms, due_is_date) = due_parts(t.due);
        let n = self.conn().execute(
            "UPDATE tasks SET title = ?3, description = ?4, requester = ?5, status = ?6,
                 priority = ?7, due_ms = ?8, due_is_date = ?9, tags = ?10, external_id = ?11,
                 updated_ms = ?12, completed_ms = ?13
             WHERE workspace_id = ?1 AND id = ?2",
            params![
                t.workspace_id,
                t.id,
                t.title,
                t.description,
                t.requester,
                t.status,
                t.priority,
                due_ms,
                due_is_date,
                serde_json::to_string(&t.tags)?,
                t.external_id,
                t.updated_ms,
                t.completed_ms,
            ],
        )?;
        if n == 0 {
            return Err(StoreError::NotFound("task"));
        }
        Ok(())
    }

    /// Delete a task (used to undo a creation; not offered to the model).
    /// Its dependency edges go with it; journal and time entries keep their
    /// text and lose the link. Returns whether it existed.
    pub fn delete_task(&self, workspace_id: &str, id: &str) -> Result<bool> {
        Ok(self.conn().execute(
            "DELETE FROM tasks WHERE workspace_id = ?1 AND id = ?2",
            params![workspace_id, id],
        )? > 0)
    }

    /// Record that `task_id` waits on `depends_on_id`. Both must be in this
    /// workspace; self-dependencies and cycles are refused. Adding an edge
    /// that exists is a no-op returning `false`.
    pub fn add_task_dep(
        &self,
        workspace_id: &str,
        task_id: &str,
        depends_on_id: &str,
        now_ms: i64,
    ) -> Result<bool> {
        self.atomically(|s| -> Result<bool> {
            for id in [task_id, depends_on_id] {
                if s.get_task(workspace_id, id)?.is_none() {
                    return Err(StoreError::NotFound("task"));
                }
            }
            if task_id == depends_on_id {
                return Err(invalid("a task cannot wait on itself"));
            }
            // Would depends_on_id (transitively) wait on task_id?
            let cycle: bool = s.conn().query_row(
                "WITH RECURSIVE r(id) AS (
                     SELECT ?1
                     UNION
                     SELECT d.depends_on_id FROM task_deps d JOIN r ON d.task_id = r.id
                     WHERE d.workspace_id = ?3
                 )
                 SELECT EXISTS (SELECT 1 FROM r WHERE id = ?2)",
                params![depends_on_id, task_id, workspace_id],
                |r| r.get(0),
            )?;
            if cycle {
                return Err(invalid("that would make the tasks wait on each other"));
            }
            let n = s.conn().execute(
                "INSERT INTO task_deps (workspace_id, task_id, depends_on_id) VALUES (?1, ?2, ?3)
                 ON CONFLICT DO NOTHING",
                params![workspace_id, task_id, depends_on_id],
            )?;
            if n > 0 {
                s.touch_task(workspace_id, task_id, now_ms)?;
            }
            Ok(n > 0)
        })
    }

    /// Remove a dependency edge. Returns whether it existed.
    pub fn remove_task_dep(
        &self,
        workspace_id: &str,
        task_id: &str,
        depends_on_id: &str,
        now_ms: i64,
    ) -> Result<bool> {
        self.atomically(|s| -> Result<bool> {
            let n = s.conn().execute(
                "DELETE FROM task_deps
                 WHERE workspace_id = ?1 AND task_id = ?2 AND depends_on_id = ?3",
                params![workspace_id, task_id, depends_on_id],
            )?;
            if n > 0 {
                s.touch_task(workspace_id, task_id, now_ms)?;
            }
            Ok(n > 0)
        })
    }

    fn touch_task(&self, workspace_id: &str, id: &str, now_ms: i64) -> Result<()> {
        self.conn().execute(
            "UPDATE tasks SET updated_ms = ?3 WHERE workspace_id = ?1 AND id = ?2",
            params![workspace_id, id, now_ms],
        )?;
        Ok(())
    }

    /// Tasks that `task_id` waits on, by number.
    pub fn task_dependencies(&self, workspace_id: &str, task_id: &str) -> Result<Vec<Task>> {
        let cols = TASK_COLS
            .split(", ")
            .map(|c| format!("t.{c}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {cols} FROM task_deps d JOIN tasks t ON t.id = d.depends_on_id
             WHERE d.workspace_id = ?1 AND d.task_id = ?2 AND t.workspace_id = ?1
             ORDER BY t.seq"
        ))?;
        let rows = stmt.query_map(params![workspace_id, task_id], task_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Every dependency edge in a workspace.
    pub fn list_task_deps(&self, workspace_id: &str) -> Result<Vec<TaskDep>> {
        let mut stmt = self.conn().prepare(
            "SELECT task_id, depends_on_id FROM task_deps WHERE workspace_id = ?1
             ORDER BY rowid",
        )?;
        let rows = stmt.query_map([workspace_id], |r| {
            Ok(TaskDep {
                task_id: r.get(0)?,
                depends_on_id: r.get(1)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }
}
