//! Phase 4 store tests: migration 1 -> 2 with data, restart persistence,
//! workspace isolation, FTS sync and the one-open-timer rule.

use littleguy_store::{
    Due, Evidence, JournalKind, MemorySource, MessageRole, NewTask, Priority, SearchKind, Store,
    StoreError, TaskFilter, TaskPatch, TaskStatus, TriageTarget, GENERAL_WORKSPACE, MIGRATIONS,
};
use rusqlite::Connection;

const T0: i64 = 1_765_000_000_000;

fn two_workspaces() -> Store {
    let s = Store::open_in_memory().unwrap();
    s.create_workspace_at("w2", "Other", T0).unwrap();
    s
}

#[test]
fn migrates_v1_database_keeping_data() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v1.db");
    {
        let s = Store::open_with_migrations(&path, &MIGRATIONS[..1]).unwrap();
        assert_eq!(s.schema_version().unwrap(), 1);
        s.create_workspace("w2", "Other").unwrap();
        s.set_setting("character", "walrus").unwrap();
        s.save_window_state("m1", 10, 20, Some("bottom-right"))
            .unwrap();
        let c = Connection::open(&path).unwrap();
        for (ws, text, at) in [
            (GENERAL_WORKSPACE, "renew the gateway cert", 3),
            (GENERAL_WORKSPACE, "ask Sam about retries", 1),
            ("w2", "other project note", 2),
        ] {
            c.execute(
                "INSERT INTO inbox (id, workspace_id, raw_text, source, created_ms, triaged)
                 VALUES (lower(hex(randomblob(16))), ?1, ?2, 'chat', ?3, 0)",
                rusqlite::params![ws, text, at],
            )
            .unwrap();
        }
    }
    let s = Store::open(&path).unwrap();
    assert_eq!(
        s.schema_version().unwrap(),
        littleguy_store::MIGRATIONS.last().unwrap().version
    );
    assert_eq!(
        s.get_setting("character").unwrap().as_deref(),
        Some("walrus")
    );
    let w = s.load_window_state("m1").unwrap().unwrap();
    assert_eq!(
        (w.x, w.y, w.corner.as_deref()),
        (10, 20, Some("bottom-right"))
    );

    // Existing items numbered per workspace in capture order.
    let g = s.list_untriaged_inbox(GENERAL_WORKSPACE).unwrap();
    let texts: Vec<_> = g.iter().map(|i| (i.seq, i.raw_text.as_str())).collect();
    assert_eq!(
        texts,
        vec![(1, "ask Sam about retries"), (2, "renew the gateway cert")]
    );
    assert_eq!(s.list_untriaged_inbox("w2").unwrap()[0].seq, 1);
    // Counters continue after the backfill.
    assert_eq!(
        s.capture_inbox_at(GENERAL_WORKSPACE, "new", "chat", T0)
            .unwrap()
            .seq,
        3
    );
    assert_eq!(s.capture_inbox_at("w2", "new", "chat", T0).unwrap().seq, 2);
    // Old inbox text is searchable.
    let hits = s.search(GENERAL_WORKSPACE, "gateway", 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].kind, SearchKind::Inbox);
    assert!(s.search("w2", "gateway", 10).unwrap().is_empty());
}

#[test]
fn everything_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lg.db");
    let ws = GENERAL_WORKSPACE;
    let (task_id, conv_id) = {
        let s = Store::open(&path).unwrap();
        let mut nt = NewTask::titled("Write the runbook", "command");
        nt.priority = Priority::High;
        nt.tags = vec!["#Docs".into(), "docs".into(), "ops".into()];
        nt.due = Some(Due {
            ms: 1_765_497_600_000,
            is_date: true,
        });
        let t = s.create_task(ws, &nt, T0).unwrap();
        s.add_journal(
            ws,
            JournalKind::Decision,
            "use retries with jitter",
            Evidence::User,
            Some(&t.id),
            T0,
        )
        .unwrap();
        let m = s
            .add_memory(ws, "Sam owns the build box", MemorySource::User, T0)
            .unwrap();
        s.set_memory_pinned(ws, &m.id, true, T0 + 1).unwrap();
        s.start_timer(ws, Some(&t.id), "", T0 + 5).unwrap();
        let c = s.create_conversation(ws, "Morning", T0).unwrap();
        s.add_message(ws, &c.id, MessageRole::User, "hello", None, T0)
            .unwrap();
        s.add_message(
            ws,
            &c.id,
            MessageRole::Assistant,
            "hi",
            Some(r#"{"model":"x"}"#),
            T0 + 1,
        )
        .unwrap();
        (t.id, c.id)
        // dropped without any explicit close
    };
    let s = Store::open(&path).unwrap();
    let t = s.get_task_by_seq(ws, 1).unwrap().unwrap();
    assert_eq!(t.id, task_id);
    assert_eq!(t.tags, vec!["docs", "ops"]);
    assert_eq!(t.priority, Priority::High);
    assert_eq!(
        t.due,
        Some(Due {
            ms: 1_765_497_600_000,
            is_date: true
        })
    );
    let j = s.list_journal_between(ws, T0, T0 + 1).unwrap();
    assert_eq!(j.len(), 1);
    assert_eq!(j[0].task_id.as_deref(), Some(task_id.as_str()));
    let m = s.list_memories(ws).unwrap();
    assert!(m[0].pinned);
    let open = s.open_time_entry(ws).unwrap().unwrap();
    assert_eq!(open.start_ms, T0 + 5);
    assert_eq!(open.task_id.as_deref(), Some(task_id.as_str()));
    let msgs = s.recent_messages(ws, &conv_id, 10).unwrap();
    assert_eq!(
        msgs.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
        vec!["hello", "hi"]
    );
    assert_eq!(msgs[1].meta.as_deref(), Some(r#"{"model":"x"}"#));
    // A new task continues the numbering.
    assert_eq!(
        s.create_task(ws, &NewTask::titled("next", "command"), T0)
            .unwrap()
            .seq,
        2
    );
}

#[test]
fn no_method_crosses_workspaces() {
    let s = two_workspaces();
    let g = GENERAL_WORKSPACE;
    let a = s
        .create_task(g, &NewTask::titled("alpha cert", "t"), T0)
        .unwrap();
    let a2 = s
        .create_task(g, &NewTask::titled("alpha two", "t"), T0)
        .unwrap();
    let b = s
        .create_task("w2", &NewTask::titled("beta cert", "t"), T0)
        .unwrap();
    // Both workspaces have their own #1.
    assert_eq!((a.seq, b.seq), (1, 1));
    assert_eq!(s.get_task_by_seq("w2", 1).unwrap().unwrap().id, b.id);
    assert!(s.get_task("w2", &a.id).unwrap().is_none());
    assert!(s.get_task_by_seq("w2", 2).unwrap().is_none());
    assert_eq!(s.list_tasks("w2", &TaskFilter::default()).unwrap().len(), 1);
    assert!(matches!(
        s.update_task(
            "w2",
            &a.id,
            &TaskPatch {
                title: Some("x".into()),
                ..TaskPatch::default()
            },
            T0
        ),
        Err(StoreError::NotFound(_))
    ));
    assert!(!s.delete_task("w2", &a.id).unwrap());

    // Dependencies.
    assert!(matches!(
        s.add_task_dep(g, &a.id, &b.id, T0),
        Err(StoreError::NotFound(_))
    ));
    assert!(matches!(
        s.add_task_dep("w2", &b.id, &a.id, T0),
        Err(StoreError::NotFound(_))
    ));
    s.add_task_dep(g, &a.id, &a2.id, T0).unwrap();
    assert!(s.list_task_deps("w2").unwrap().is_empty());
    assert!(s.task_dependencies("w2", &a.id).unwrap().is_empty());
    assert_eq!(s.list_task_deps(g).unwrap().len(), 1);

    // Journal, memory, time, inbox, conversations.
    assert!(matches!(
        s.add_journal(
            "w2",
            JournalKind::Note,
            "x",
            Evidence::User,
            Some(&a.id),
            T0
        ),
        Err(StoreError::NotFound(_))
    ));
    let j = s
        .add_journal(
            g,
            JournalKind::Finding,
            "alpha finding",
            Evidence::Tool,
            None,
            T0,
        )
        .unwrap();
    assert!(s.get_journal("w2", &j.id).unwrap().is_none());
    assert!(s
        .list_journal_between("w2", 0, i64::MAX)
        .unwrap()
        .is_empty());
    let m = s
        .add_memory(g, "alpha memory", MemorySource::User, T0)
        .unwrap();
    assert!(s.list_memories("w2").unwrap().is_empty());
    assert!(!s.delete_memory("w2", &m.id).unwrap());
    assert!(s.set_memory_pinned("w2", &m.id, true, T0).is_err());
    assert!(matches!(
        s.start_timer("w2", Some(&a.id), "", T0),
        Err(StoreError::NotFound(_))
    ));
    let i = s.capture_inbox_at(g, "alpha inbox", "t", T0).unwrap();
    assert!(matches!(
        s.mark_inbox_triaged("w2", &i.id, TriageTarget::Drop, None, T0),
        Err(StoreError::NotFound(_))
    ));
    assert!(!s.delete_inbox_item("w2", &i.id).unwrap());
    assert_eq!(s.count_untriaged_inbox("w2").unwrap(), 0);
    let c = s.create_conversation(g, "c", T0).unwrap();
    assert!(matches!(
        s.add_message("w2", &c.id, MessageRole::User, "alpha message", None, T0),
        Err(StoreError::NotFound(_))
    ));
    s.add_message(g, &c.id, MessageRole::User, "alpha message", None, T0)
        .unwrap();
    assert!(s.recent_messages("w2", &c.id, 10).unwrap().is_empty());
    assert!(s.list_conversations("w2", 10).unwrap().is_empty());
    assert!(s
        .record_tool_call("w2", Some(&c.id), "x", "{}", "", None, T0)
        .is_err());
    s.record_tool_call(g, Some(&c.id), "x", "{}", "", Some("{}"), T0)
        .unwrap();
    assert!(s.last_undoable_tool_call("w2").unwrap().is_none());

    // Search.
    assert_eq!(s.search(g, "alpha", 20).unwrap().len(), 6);
    assert!(s.search("w2", "alpha", 20).unwrap().is_empty());
    let hits = s.search("w2", "cert", 20).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, b.id);
}

#[test]
fn triggers_refuse_cross_workspace_links_written_directly() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    let s = Store::open(&path).unwrap();
    s.create_workspace("w2", "Other").unwrap();
    let a = s
        .create_task(GENERAL_WORKSPACE, &NewTask::titled("a", "t"), T0)
        .unwrap();
    let b = s.create_task("w2", &NewTask::titled("b", "t"), T0).unwrap();
    let c = Connection::open(&path).unwrap();
    c.pragma_update(None, "foreign_keys", true).unwrap();
    for sql in [
        "INSERT INTO task_deps (workspace_id, task_id, depends_on_id) VALUES ('general', ?1, ?2)",
        "INSERT INTO journal_entries (id, workspace_id, seq, kind, text, evidence, task_id, created_ms)
         VALUES ('j', 'general', 99, 'note', 'x', 'user', ?2, 0)",
        "INSERT INTO time_entries (id, workspace_id, task_id, note, start_ms) VALUES ('t', 'general', ?2, '', 0)",
        "UPDATE tasks SET workspace_id = 'w2' WHERE id = ?1 AND ?2 IS NOT NULL",
    ] {
        let err = c.execute(sql, rusqlite::params![a.id, b.id]);
        assert!(err.is_err(), "{sql}");
    }
}

#[test]
fn search_index_follows_updates_and_deletes() {
    let s = Store::open_in_memory().unwrap();
    let g = GENERAL_WORKSPACE;
    let t = s
        .create_task(g, &NewTask::titled("renew certificate", "t"), T0)
        .unwrap();
    assert_eq!(s.search(g, "certif", 5).unwrap().len(), 1);
    s.update_task(
        g,
        &t.id,
        &TaskPatch {
            title: Some("rotate keys".into()),
            description: Some("on the build box".into()),
            ..TaskPatch::default()
        },
        T0,
    )
    .unwrap();
    assert!(s.search(g, "certificate", 5).unwrap().is_empty());
    assert_eq!(s.search(g, "rotate", 5).unwrap()[0].seq, Some(1));
    assert_eq!(s.search(g, "build box", 5).unwrap().len(), 1);
    // A status-only update leaves the index alone and still correct.
    s.update_task(
        g,
        &t.id,
        &TaskPatch {
            status: Some(TaskStatus::Done),
            ..TaskPatch::default()
        },
        T0,
    )
    .unwrap();
    assert_eq!(s.search(g, "rotate", 5).unwrap().len(), 1);
    s.delete_task(g, &t.id).unwrap();
    assert!(s.search(g, "rotate", 5).unwrap().is_empty());

    let m = s
        .add_memory(g, "prefers short answers", MemorySource::User, T0)
        .unwrap();
    s.update_memory_text(g, &m.id, "prefers bullet lists", T0)
        .unwrap();
    assert!(s.search(g, "short", 5).unwrap().is_empty());
    assert_eq!(
        s.search(g, "bullet", 5).unwrap()[0].kind,
        SearchKind::Memory
    );
    s.delete_memory(g, &m.id).unwrap();
    assert!(s.search(g, "bullet", 5).unwrap().is_empty());

    let j = s
        .add_journal(
            g,
            JournalKind::Finding,
            "Résumé parser drops accents",
            Evidence::Tool,
            None,
            T0,
        )
        .unwrap();
    assert_eq!(
        s.search(g, "resume", 5).unwrap().len(),
        1,
        "accent-insensitive"
    );
    s.delete_journal(g, &j.id).unwrap();
    assert!(s.search(g, "resume", 5).unwrap().is_empty());

    // Inbox: triaged items drop out of search; deleted ones leave the index.
    let i = s
        .capture_inbox_at(g, "call the vendor", "chat", T0)
        .unwrap();
    assert_eq!(s.search(g, "vendor", 5).unwrap().len(), 1);
    s.mark_inbox_triaged(g, &i.id, TriageTarget::Drop, None, T0)
        .unwrap();
    assert!(s.search(g, "vendor", 5).unwrap().is_empty());
    s.untriage_inbox(g, &i.id).unwrap();
    assert_eq!(s.search(g, "vendor", 5).unwrap().len(), 1);
    s.delete_inbox_item(g, &i.id).unwrap();
    assert!(s.search(g, "vendor", 5).unwrap().is_empty());

    // Messages: tool output is not indexed; conversation delete cascades.
    let c = s.create_conversation(g, "c", T0).unwrap();
    s.add_message(g, &c.id, MessageRole::User, "zebra crossing", None, T0)
        .unwrap();
    s.add_message(g, &c.id, MessageRole::Tool, "zebra tool output", None, T0)
        .unwrap();
    assert_eq!(s.search(g, "zebra", 5).unwrap().len(), 1);
    s.delete_conversation(g, &c.id).unwrap();
    assert!(s.search(g, "zebra", 5).unwrap().is_empty());

    // Rebuild leaves results unchanged.
    s.create_task(g, &NewTask::titled("after rebuild", "t"), T0)
        .unwrap();
    s.rebuild_search_index().unwrap();
    assert_eq!(s.search(g, "rebuild", 5).unwrap().len(), 1);
    // FTS syntax typed by the user is just text.
    assert!(s.search(g, "\"unbalanced OR NEAR(", 5).unwrap().is_empty());
}

#[test]
fn at_most_one_open_timer_per_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    let s = Store::open(&path).unwrap();
    s.create_workspace("w2", "Other").unwrap();
    let g = GENERAL_WORKSPACE;
    let (first, stopped) = s.start_timer(g, None, "first", T0).unwrap();
    assert!(stopped.is_none());
    let (second, stopped) = s.start_timer(g, None, "second", T0 + 60_000).unwrap();
    let stopped = stopped.unwrap();
    assert_eq!(stopped.id, first.id);
    assert_eq!(stopped.end_ms, Some(T0 + 60_000));
    assert_eq!(s.open_time_entry(g).unwrap().unwrap().id, second.id);
    // Another workspace has its own timer.
    s.start_timer("w2", None, "", T0).unwrap();
    assert!(s.open_time_entry("w2").unwrap().is_some());
    assert_eq!(s.open_time_entry(g).unwrap().unwrap().id, second.id);
    // The database itself refuses a second open entry.
    let c = Connection::open(&path).unwrap();
    assert!(c
        .execute(
            "INSERT INTO time_entries (id, workspace_id, note, start_ms) VALUES ('x', 'general', '', 0)",
            [],
        )
        .is_err());
    // Stop, then nothing is open; stopping again is a no-op.
    let done = s.stop_timer(g, T0 + 120_000).unwrap().unwrap();
    assert_eq!(done.end_ms, Some(T0 + 120_000));
    assert!(s.stop_timer(g, T0 + 130_000).unwrap().is_none());
    assert_eq!(
        s.list_time_entries_between(g, T0, T0 + 200_000)
            .unwrap()
            .len(),
        2
    );
    // Manual entries must be closed and positive.
    assert!(s.add_manual_time(g, None, "", T0, T0).is_err());
    assert!(
        s.add_manual_time(g, None, "review", T0, T0 + 1000)
            .unwrap()
            .manual
    );
}

#[test]
fn task_rules() {
    let s = Store::open_in_memory().unwrap();
    let g = GENERAL_WORKSPACE;
    assert!(matches!(
        s.create_task(g, &NewTask::titled("   ", "t"), T0),
        Err(StoreError::Invalid(_))
    ));
    let a = s.create_task(g, &NewTask::titled("a", "t"), T0).unwrap();
    let b = s.create_task(g, &NewTask::titled("b", "t"), T0).unwrap();
    let c = s.create_task(g, &NewTask::titled("c", "t"), T0).unwrap();
    assert!(s.add_task_dep(g, &a.id, &b.id, T0).unwrap());
    assert!(!s.add_task_dep(g, &a.id, &b.id, T0).unwrap());
    assert!(s.add_task_dep(g, &b.id, &c.id, T0).unwrap());
    assert!(matches!(
        s.add_task_dep(g, &c.id, &a.id, T0),
        Err(StoreError::Invalid(_))
    ));
    assert!(matches!(
        s.add_task_dep(g, &a.id, &a.id, T0),
        Err(StoreError::Invalid(_))
    ));
    // Done stamps completed_ms; reopening clears it.
    let done = |st| TaskPatch {
        status: Some(st),
        ..TaskPatch::default()
    };
    let t = s
        .update_task(g, &a.id, &done(TaskStatus::Done), T0 + 5)
        .unwrap();
    assert_eq!(t.completed_ms, Some(T0 + 5));
    let t = s
        .update_task(g, &a.id, &done(TaskStatus::Done), T0 + 9)
        .unwrap();
    assert_eq!(
        t.completed_ms,
        Some(T0 + 5),
        "re-marking done keeps the first time"
    );
    assert_eq!(
        s.tasks_completed_between(g, T0 + 5, T0 + 6).unwrap().len(),
        1
    );
    assert!(s.tasks_completed_between(g, T0, T0 + 5).unwrap().is_empty());
    let t = s
        .update_task(g, &a.id, &done(TaskStatus::Open), T0 + 10)
        .unwrap();
    assert_eq!(t.completed_ms, None);
    // Tag filter and status filter.
    s.update_task(
        g,
        &c.id,
        &TaskPatch {
            tags: Some(vec!["Ops".into()]),
            ..TaskPatch::default()
        },
        T0,
    )
    .unwrap();
    let f = TaskFilter {
        statuses: vec![],
        tag: Some("#ops".into()),
    };
    assert_eq!(s.list_tasks(g, &f).unwrap().len(), 1);
    s.update_task(g, &b.id, &done(TaskStatus::Cancelled), T0)
        .unwrap();
    assert_eq!(s.list_tasks(g, &TaskFilter::active()).unwrap().len(), 2);
    // Numbers are never reused after a delete.
    s.delete_task(g, &c.id).unwrap();
    assert_eq!(
        s.create_task(g, &NewTask::titled("d", "t"), T0)
            .unwrap()
            .seq,
        4
    );
}

#[test]
fn atomically_rolls_back_on_error() {
    let s = Store::open_in_memory().unwrap();
    let g = GENERAL_WORKSPACE;
    let r: Result<(), StoreError> = s.atomically(|s| {
        s.create_task(g, &NewTask::titled("kept?", "t"), T0)?;
        s.add_memory(g, "", MemorySource::User, T0)?; // fails: empty
        Ok(())
    });
    assert!(r.is_err());
    assert!(s.list_tasks(g, &TaskFilter::default()).unwrap().is_empty());
    // The counter rolled back too.
    assert_eq!(
        s.create_task(g, &NewTask::titled("x", "t"), T0)
            .unwrap()
            .seq,
        1
    );
}

#[test]
fn conversation_summary_and_paging() {
    let s = two_workspaces();
    let g = GENERAL_WORKSPACE;
    let c = s.create_conversation(g, "c", T0).unwrap();
    let ids: Vec<String> = (0..5)
        .map(|i| {
            s.add_message(g, &c.id, MessageRole::User, &format!("m{i}"), None, T0 + i)
                .unwrap()
                .id
        })
        .collect();
    let last2 = s.recent_messages(g, &c.id, 2).unwrap();
    assert_eq!(
        last2.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
        vec!["m3", "m4"]
    );
    s.set_conversation_summary(g, &c.id, "Sam asked about m0-m2.", &ids[2], T0 + 10)
        .unwrap();
    let conv = s.get_conversation(g, &c.id).unwrap().unwrap();
    assert_eq!(
        conv.summary_upto_message_id.as_deref(),
        Some(ids[2].as_str())
    );
    let rest = s
        .messages_after(g, &c.id, conv.summary_upto_message_id.as_deref())
        .unwrap();
    assert_eq!(rest.len(), 2);
    let c2 = s.create_conversation("w2", "c2", T0).unwrap();
    let foreign = s
        .add_message("w2", &c2.id, MessageRole::User, "x", None, T0)
        .unwrap();
    assert!(s
        .set_conversation_summary(g, &c.id, "x", &foreign.id, T0)
        .is_err());
    assert!(s
        .add_message(g, &c.id, MessageRole::User, "x", Some("not json"), T0)
        .is_err());
}
