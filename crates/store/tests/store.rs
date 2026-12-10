use littleguy_store::{Migration, Store, StoreError, GENERAL_WORKSPACE, MIGRATIONS};
use rusqlite::Connection;

fn latest() -> u32 {
    MIGRATIONS.last().unwrap().version
}

#[test]
fn fresh_migrate_and_general_seeded() {
    let s = Store::open_in_memory().unwrap();
    assert_eq!(s.schema_version().unwrap(), latest());
    let ws = s.list_workspaces().unwrap();
    assert_eq!(ws.len(), 1);
    assert_eq!(ws[0].id, GENERAL_WORKSPACE);
    assert_eq!(ws[0].name, "General");
    assert!(!ws[0].archived);
}

#[test]
fn creates_parent_dir_and_reopen_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested/deeper/lg.db");
    {
        let s = Store::open(&path).unwrap();
        s.set_setting("a", "b").unwrap();
    }
    let s = Store::open(&path).unwrap();
    assert_eq!(s.schema_version().unwrap(), latest());
    assert_eq!(s.list_workspaces().unwrap().len(), 1);
    assert_eq!(s.get_setting("a").unwrap().as_deref(), Some("b"));
}

#[test]
fn newer_schema_refused_and_file_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("future.db");
    {
        let c = Connection::open(&path).unwrap();
        c.execute_batch("CREATE TABLE t(x); PRAGMA user_version = 999;")
            .unwrap();
    }
    let before = std::fs::read(&path).unwrap();
    let err = Store::open(&path).unwrap_err();
    assert!(matches!(
        err,
        StoreError::SchemaTooNew {
            found: 999,
            supported
        } if supported == latest()
    ));
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert!(!dir.path().join("future.db-wal").exists());
}

#[test]
fn foreign_keys_enforced() {
    let s = Store::open_in_memory().unwrap();
    assert!(s.capture_inbox("nope", "x", "test").is_err());
    assert!(s.record_event("e1", Some("nope"), "k", "{}").is_err());
}

#[test]
fn wal_on_file_db() {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::open(&dir.path().join("w.db")).unwrap();
    assert_eq!(s.journal_mode().unwrap(), "wal");
}

#[test]
fn inbox_durable_across_reopen_without_close() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("i.db");
    let s = Store::open(&path).unwrap();
    let item = s
        .capture_inbox(GENERAL_WORKSPACE, "buy milk", "hotkey")
        .unwrap();
    // Second connection while the first is still open: sees committed row.
    let s2 = Store::open(&path).unwrap();
    let got = s2.list_untriaged_inbox(GENERAL_WORKSPACE).unwrap();
    assert_eq!(got, vec![item.clone()]);
    drop(s);
    drop(s2);
    let s3 = Store::open(&path).unwrap();
    assert_eq!(
        s3.list_untriaged_inbox(GENERAL_WORKSPACE).unwrap(),
        vec![item]
    );
}

#[test]
fn inbox_workspace_isolation() {
    let s = Store::open_in_memory().unwrap();
    let w = s.create_workspace("w1", "Work").unwrap();
    s.capture_inbox(GENERAL_WORKSPACE, "g", "t").unwrap();
    s.capture_inbox(&w.id, "w", "t").unwrap();
    let g = s.list_untriaged_inbox(GENERAL_WORKSPACE).unwrap();
    assert_eq!(g.len(), 1);
    assert_eq!(g[0].raw_text, "g");
    let w = s.list_untriaged_inbox("w1").unwrap();
    assert_eq!(w.len(), 1);
    assert_eq!(w[0].raw_text, "w");
    assert!(s.list_untriaged_inbox("missing").unwrap().is_empty());
}

#[test]
fn workspace_name_unique() {
    let s = Store::open_in_memory().unwrap();
    assert!(s.create_workspace("x", "General").is_err());
    s.create_workspace("x", "X").unwrap();
    assert!(s.create_workspace("y", "X").is_err());
    assert_eq!(s.list_workspaces().unwrap().len(), 2);
}

#[test]
fn event_dedup_and_append_only() {
    let s = Store::open_in_memory().unwrap();
    assert!(s.record_event("e1", None, "xp", r#"{"n":1}"#).unwrap());
    assert!(!s.record_event("e1", None, "xp", r#"{"n":2}"#).unwrap());
    assert_eq!(s.count_events("xp").unwrap(), 1);
    assert!(s.record_event("e2", Some("general"), "xp", "{}").unwrap());
    assert!(s.record_event("e3", None, "xp", "not json").is_err());
}

#[test]
fn settings_round_trip() {
    let s = Store::open_in_memory().unwrap();
    assert_eq!(s.get_setting("k").unwrap(), None);
    s.set_setting("k", "v1").unwrap();
    s.set_setting("k", "v2").unwrap();
    assert_eq!(s.get_setting("k").unwrap().as_deref(), Some("v2"));
    assert!(s.delete_setting("k").unwrap());
    assert!(!s.delete_setting("k").unwrap());
    assert_eq!(s.get_setting("k").unwrap(), None);
}

#[test]
fn window_state_round_trip() {
    let s = Store::open_in_memory().unwrap();
    assert!(s.load_window_state("m1").unwrap().is_none());
    s.save_window_state("m1", -1920, 40, Some("bottom-right"))
        .unwrap();
    let w = s.load_window_state("m1").unwrap().unwrap();
    assert_eq!((w.x, w.y), (-1920, 40));
    assert_eq!(w.corner.as_deref(), Some("bottom-right"));
    s.save_window_state("m1", 5, 6, None).unwrap();
    let w = s.load_window_state("m1").unwrap().unwrap();
    assert_eq!((w.x, w.y, w.corner), (5, 6, None));
    assert!(w.updated_ms > 0);
}

#[test]
fn backup_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::open(&dir.path().join("src.db")).unwrap();
    s.set_setting("theme", "dark").unwrap();
    s.capture_inbox(GENERAL_WORKSPACE, "keep me", "t").unwrap();
    let dest = dir.path().join("bk/copy.db");
    s.backup_to(&dest).unwrap();
    assert!(!dir.path().join("bk/copy.db.partial").exists());
    let c = Store::open(&dest).unwrap();
    assert_eq!(c.schema_version().unwrap(), latest());
    assert_eq!(c.get_setting("theme").unwrap().as_deref(), Some("dark"));
    assert_eq!(
        c.list_untriaged_inbox(GENERAL_WORKSPACE).unwrap()[0].raw_text,
        "keep me"
    );
}

#[test]
fn failed_migration_rolls_back() {
    let list = [
        Migration {
            version: 1,
            name: "ok",
            sql: "CREATE TABLE a(x INTEGER);",
        },
        Migration {
            version: 2,
            name: "bad",
            sql: "CREATE TABLE b(x INTEGER); INSERT INTO a VALUES (1); SELECT * FROM nonexistent;",
        },
    ];
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("m.db");
    let err = Store::open_with_migrations(&path, &list).unwrap_err();
    assert!(matches!(err, StoreError::Migration { version: 2, .. }));
    let c = Connection::open(&path).unwrap();
    let v: u32 = c
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(v, 1, "migration 1 stays applied, 2 rolled back");
    let tables: Vec<String> = c
        .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(tables, vec!["a"]);
    let n: i64 = c
        .query_row("SELECT count(*) FROM a", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 0);
}

#[test]
fn malformed_migration_list_rejected() {
    let list = [Migration {
        version: 2,
        name: "gap",
        sql: "",
    }];
    assert!(matches!(
        Store::open_in_memory_with_migrations(&list).unwrap_err(),
        StoreError::InvalidMigrations(_)
    ));
}

#[test]
fn ids_are_random_hex() {
    let s = Store::open_in_memory().unwrap();
    let a = s.new_id().unwrap();
    let b = s.new_id().unwrap();
    assert_eq!(a.len(), 32);
    assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
    assert_ne!(a, b);
}
