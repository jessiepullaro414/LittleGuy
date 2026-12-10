//! Daily database backups and restore.
//!
//! At start, if the newest backup in `<data>\backups` is more than a day old,
//! a background thread opens its own connection and writes
//! `littleguy-<YYYY-MM-DD>.db` with SQLite's online backup API; the newest
//! [`KEEP`] dated backups are kept. `little-guy --restore <file>` (with the
//! app closed) checks the file is a Little Guy database this build can open,
//! saves the current one as `pre-restore-<stamp>.db`, and puts the file in
//! its place.

use littleguy_core::AppPaths;
use littleguy_store::Store;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Dated backups kept (pre-restore copies are kept until deleted by hand).
pub const KEEP: usize = 7;
const PREFIX: &str = "littleguy-";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

pub fn dir(paths: &AppPaths) -> PathBuf {
    paths.root.join("backups")
}

/// Dated backups, newest first.
fn dated(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(PREFIX) && n.ends_with(".db"))
        })
        .collect();
    // The names carry the date, so name order is age order.
    v.sort();
    v.reverse();
    v
}

/// True when the newest dated backup is missing or older than a day.
pub fn due(dir: &Path, now: SystemTime) -> bool {
    let newest = dated(dir).into_iter().next();
    match newest.and_then(|p| std::fs::metadata(p).ok()?.modified().ok()) {
        Some(t) => now.duration_since(t).is_ok_and(|age| age >= DAY),
        None => true,
    }
}

/// Write today's backup of `db` into `dir` and prune old ones.
pub fn run(db: &Path, dir: &Path, date: &str) -> Result<PathBuf, String> {
    let store = Store::open(db).map_err(|e| e.to_string())?;
    let dest = dir.join(format!("{PREFIX}{date}.db"));
    store.backup_to(&dest).map_err(|e| e.to_string())?;
    for old in dated(dir).into_iter().skip(KEEP) {
        let _ = std::fs::remove_file(old);
    }
    Ok(dest)
}

/// Back up in the background if one is due. Costs nothing when none is.
pub fn spawn_if_due(paths: &AppPaths) {
    let dir = dir(paths);
    if !due(&dir, SystemTime::now()) {
        return;
    }
    let db = paths.database();
    let date = local_now().date().to_string();
    let _ = std::thread::Builder::new()
        .name("backup".into())
        .spawn(move || match run(&db, &dir, &date) {
            Ok(p) => tracing::info!(file = %p.display(), "daily backup written"),
            Err(e) => tracing::warn!(error = %e, "daily backup failed"),
        });
}

/// The local wall-clock time now.
pub fn local_now() -> littleguy_work::jiff::civil::DateTime {
    use littleguy_work::jiff::{tz::TimeZone, Timestamp};
    TimeZone::try_system()
        .unwrap_or(TimeZone::UTC)
        .to_datetime(Timestamp::now())
}

/// `--restore <file>`: replace the database with a backup. The app must be closed.
pub fn restore(paths: &AppPaths, from: &Path, stamp: &str) -> Result<String, String> {
    if !from.is_file() {
        return Err(format!("{} is not a file", from.display()));
    }
    // Opening a copy proves it is a SQLite database with a schema this build
    // knows (a newer one is refused untouched); migrations run on the copy only.
    let scratch = std::env::temp_dir().join(format!("littleguy-restore-check-{stamp}.db"));
    std::fs::copy(from, &scratch).map_err(|e| e.to_string())?;
    let check = Store::open(&scratch).map(|s| {
        s.get_workspace(littleguy_core::GENERAL_WORKSPACE)
            .ok()
            .flatten()
            .is_some()
    });
    let _ = std::fs::remove_file(&scratch);
    for ext in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{ext}", scratch.display()));
    }
    match check {
        Ok(true) => {}
        Ok(false) => return Err("that file is not a Little Guy database".into()),
        Err(e) => return Err(format!("that file can't be used: {e}")),
    }
    let db = paths.database();
    let backups = dir(paths);
    let mut saved = String::new();
    if db.is_file() {
        let keep = backups.join(format!("pre-restore-{stamp}.db"));
        let current = Store::open(&db).map_err(|e| e.to_string())?;
        current.backup_to(&keep).map_err(|e| e.to_string())?;
        drop(current);
        saved = format!(" Your previous data was saved as {}.", keep.display());
    }
    let tmp = db.with_extension("db.restoring");
    std::fs::copy(from, &tmp).map_err(|e| e.to_string())?;
    for ext in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{ext}", db.display()));
    }
    std::fs::rename(&tmp, &db).map_err(|e| e.to_string())?;
    Ok(format!("Restored {}.{saved}", from.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lg-backup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn writes_dated_backups_and_keeps_the_newest() {
        let root = temp("keep");
        let paths = AppPaths::at(&root);
        Store::open(&paths.database())
            .unwrap()
            .set_setting("character", "walrus")
            .unwrap();
        let dir = dir(&paths);
        assert!(due(&dir, SystemTime::now()));
        for day in 1..=9 {
            run(&paths.database(), &dir, &format!("2026-12-{day:02}")).unwrap();
        }
        let left = dated(&dir);
        assert_eq!(left.len(), KEEP);
        assert!(left[0].ends_with("littleguy-2026-12-09.db"));
        assert!(!due(&dir, SystemTime::now()));
        assert!(due(&dir, SystemTime::now() + DAY + Duration::from_secs(1)));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn restore_checks_the_file_and_keeps_the_old_data() {
        let root = temp("restore");
        let paths = AppPaths::at(&root);
        let s = Store::open(&paths.database()).unwrap();
        s.set_setting("character", "penguin").unwrap();
        let snap = root.join("snap.db");
        s.backup_to(&snap).unwrap();
        s.set_setting("character", "walrus").unwrap();
        drop(s);

        let junk = root.join("junk.db");
        std::fs::write(&junk, b"not a database").unwrap();
        assert!(restore(&paths, &junk, "t1").is_err());
        assert!(restore(&paths, &root.join("missing.db"), "t1").is_err());

        let msg = restore(&paths, &snap, "t2").unwrap();
        assert!(msg.contains("pre-restore-t2.db"));
        let s = Store::open(&paths.database()).unwrap();
        assert_eq!(
            s.get_setting("character").unwrap().as_deref(),
            Some("penguin")
        );
        let kept = Store::open(&dir(&paths).join("pre-restore-t2.db")).unwrap();
        assert_eq!(
            kept.get_setting("character").unwrap().as_deref(),
            Some("walrus")
        );
        drop((s, kept));
        let _ = std::fs::remove_dir_all(&root);
    }
}
