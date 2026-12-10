//! `/undo`: reverse the model's most recent write in this workspace, using
//! the payload stored in `tool_calls.undo`. Refuses (and changes nothing)
//! when the record has been changed since, so a user's own edit is never
//! overwritten.

use crate::fmt::{clip, md};
use crate::tools::snap;
use crate::{user, WorkError};
use jiff::tz::TimeZone;
use jiff::Timestamp;
use littleguy_store::{Due, Priority, Store, Task, TaskStatus};
use serde_json::Value;

fn field<'a>(v: &'a Value, k: &str) -> Result<&'a Value, WorkError> {
    v.get(k)
        .ok_or_else(|| user("That change can't be undone (its undo record is damaged)."))
}

fn text<'a>(v: &'a Value, k: &str) -> Result<&'a str, WorkError> {
    field(v, k)?
        .as_str()
        .ok_or_else(|| user("That change can't be undone (its undo record is damaged)."))
}

/// Rebuild a task's fields from a [`snap`] value.
fn apply_snap(t: &Task, s: &Value, now_ms: i64) -> Result<Task, WorkError> {
    let bad = || user("That change can't be undone (its undo record is damaged).");
    let mut out = t.clone();
    out.title = text(s, "title")?.to_owned();
    out.description = text(s, "description")?.to_owned();
    out.requester = field(s, "requester")?.as_str().map(str::to_owned);
    out.status = TaskStatus::parse(text(s, "status")?).ok_or_else(bad)?;
    out.priority = Priority::parse(text(s, "priority")?).ok_or_else(bad)?;
    out.due = field(s, "due_ms")?.as_i64().map(|ms| Due {
        ms,
        is_date: s
            .get("due_is_date")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    });
    out.tags = field(s, "tags")?
        .as_array()
        .ok_or_else(bad)?
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    out.external_id = field(s, "external_id")?.as_str().map(str::to_owned);
    out.completed_ms = field(s, "completed_ms")?.as_i64();
    out.updated_ms = now_ms;
    Ok(out)
}

fn changed_since(t: &Task) -> WorkError {
    user(format!(
        "Can't undo: task **#{}** {} has changed since the model touched it. Fix it by hand (`/edit`, `/due`, `/cancel`...).",
        t.seq,
        md(&clip(&t.title, 60))
    ))
}

/// Undo a creation: delete the task if it is exactly as created.
fn undo_task_create(store: &Store, ws: &str, id: &str, after: &Value) -> Result<String, WorkError> {
    match store.get_task(ws, id)? {
        None => Ok("That task is already gone.".into()),
        Some(t) => {
            if &snap(&t) != after
                || !store
                    .list_task_deps(ws)?
                    .iter()
                    .all(|d| d.depends_on_id != t.id)
            {
                return Err(changed_since(&t));
            }
            store.delete_task(ws, id)?;
            Ok(format!(
                "Removed task **#{}** {}.",
                t.seq,
                md(&clip(&t.title, 80))
            ))
        }
    }
}

/// Undo the most recent undoable model tool call in `ws`. Returns a
/// Markdown line saying what was reversed.
pub fn undo_last(
    store: &Store,
    ws: &str,
    now: Timestamp,
    _tz: &TimeZone,
) -> Result<String, WorkError> {
    let Some(rec) = store.last_undoable_tool_call(ws)? else {
        return Ok("Nothing to undo: the model hasn't changed anything in this workspace.".into());
    };
    let undo: Value = serde_json::from_str(rec.undo.as_deref().unwrap_or("null"))
        .map_err(|_| user("That change can't be undone (its undo record is damaged)."))?;
    let now_ms = now.as_millisecond();
    store.atomically(|s| -> Result<String, WorkError> {
        let msg = match text(&undo, "op")? {
            "task_create" => {
                undo_task_create(s, ws, text(&undo, "task_id")?, field(&undo, "after")?)?
            }
            "task_update" => {
                let id = text(&undo, "task_id")?;
                let t = s
                    .get_task(ws, id)?
                    .ok_or_else(|| user("That task no longer exists."))?;
                let added: Vec<&str> = field(&undo, "added_deps")?
                    .as_array()
                    .map(|v| v.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                let deps = s.list_task_deps(ws)?;
                let deps_intact = added
                    .iter()
                    .all(|a| deps.iter().any(|d| d.task_id == id && d.depends_on_id == *a));
                if &snap(&t) != field(&undo, "after")? || !deps_intact {
                    return Err(changed_since(&t));
                }
                let restored = apply_snap(&t, field(&undo, "before")?, now_ms)?;
                s.restore_task(&restored)?;
                for a in added {
                    s.remove_task_dep(ws, id, a, now_ms)?;
                }
                format!(
                    "Put task **#{}** {} back the way it was.",
                    t.seq,
                    md(&clip(&restored.title, 80))
                )
            }
            "journal_add" => match s.get_journal(ws, text(&undo, "id")?)? {
                None => "That journal entry is already gone.".into(),
                Some(e) => {
                    s.delete_journal(ws, &e.id)?;
                    format!("Removed journal entry **J{}**.", e.seq)
                }
            },
            "memory_save" => match s.get_memory(ws, text(&undo, "id")?)? {
                None => "That memory is already gone.".into(),
                Some(m) => {
                    if m.pinned || m.text != text(&undo, "text")? {
                        return Err(user(format!(
                            "Can't undo: memory **M{}** was edited or pinned since. `/forget {}` removes it.",
                            m.seq, m.seq
                        )));
                    }
                    s.delete_memory(ws, &m.id)?;
                    format!("Forgot memory **M{}**.", m.seq)
                }
            },
            "inbox_triage" => {
                let inbox_id = text(&undo, "inbox_id")?;
                let item = s
                    .get_inbox_item(ws, inbox_id)?
                    .ok_or_else(|| user("That inbox item no longer exists."))?;
                let mut msg = format!("Put **I{}** back in the inbox", item.seq);
                match (
                    undo.get("created_kind").and_then(Value::as_str),
                    undo.get("created_id").and_then(Value::as_str),
                ) {
                    (Some("task"), Some(id)) => {
                        let removed = undo_task_create(s, ws, id, field(&undo, "after")?)?;
                        msg.push_str(&format!(". {removed}"));
                    }
                    (Some("journal"), Some(id)) => {
                        if let Some(e) = s.get_journal(ws, id)? {
                            s.delete_journal(ws, &e.id)?;
                            msg.push_str(&format!(" and removed journal entry **J{}**.", e.seq));
                        }
                    }
                    _ => msg.push('.'),
                }
                s.untriage_inbox(ws, inbox_id)?;
                msg
            }
            _ => return Err(user("That change can't be undone (unknown kind).")),
        };
        s.mark_tool_call_undone(ws, &rec.id)?;
        Ok(format!("Undone ({}): {msg}", rec.name))
    })
}
