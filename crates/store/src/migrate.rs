use crate::error::{Result, StoreError};
use rusqlite::Connection;

/// One ordered schema migration.
#[derive(Debug, Clone, Copy)]
pub struct Migration {
    /// 1-based, contiguous version; stored in `PRAGMA user_version`.
    pub version: u32,
    /// Short name, for diagnostics.
    pub name: &'static str,
    /// SQL batch, run inside one transaction.
    pub sql: &'static str,
}

/// All migrations this build knows, in order.
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "init",
        sql: include_str!("../migrations/0001_init.sql"),
    },
    Migration {
        version: 2,
        name: "productivity",
        sql: include_str!("../migrations/0002_productivity.sql"),
    },
    Migration {
        version: 3,
        name: "mcp",
        sql: include_str!("../migrations/0003_mcp.sql"),
    },
    Migration {
        version: 4,
        name: "jobs",
        sql: include_str!("../migrations/0004_jobs.sql"),
    },
    Migration {
        version: 5,
        name: "rewards",
        sql: include_str!("../migrations/0005_rewards.sql"),
    },
    Migration {
        version: 6,
        name: "more_slots",
        sql: include_str!("../migrations/0006_more_slots.sql"),
    },
    Migration {
        version: 7,
        name: "more_xp",
        sql: include_str!("../migrations/0007_more_xp.sql"),
    },
    Migration {
        version: 8,
        name: "cheats",
        sql: include_str!("../migrations/0008_cheats.sql"),
    },
];

fn validate(list: &[Migration]) -> Result<()> {
    for (i, m) in list.iter().enumerate() {
        let expected = u32::try_from(i + 1).unwrap_or(u32::MAX);
        if m.version != expected {
            return Err(StoreError::InvalidMigrations(format!(
                "expected version {expected} at position {i}, found {}",
                m.version
            )));
        }
    }
    Ok(())
}

pub(crate) fn user_version(conn: &Connection) -> Result<u32> {
    Ok(conn.query_row("PRAGMA user_version", [], |r| r.get(0))?)
}

/// Refuse a database newer than `list` knows. Read-only.
pub(crate) fn check_not_newer(conn: &Connection, list: &[Migration]) -> Result<()> {
    validate(list)?;
    let found = user_version(conn)?;
    let supported = list.last().map_or(0, |m| m.version);
    if found > supported {
        return Err(StoreError::SchemaTooNew { found, supported });
    }
    Ok(())
}

/// Apply pending migrations, each in its own transaction.
pub(crate) fn run(conn: &mut Connection, list: &[Migration]) -> Result<()> {
    check_not_newer(conn, list)?;
    let current = user_version(conn)?;
    for m in list.iter().filter(|m| m.version > current) {
        let wrap = |source| StoreError::Migration {
            version: m.version,
            name: m.name,
            source,
        };
        let tx = conn.transaction().map_err(wrap)?;
        tx.execute_batch(m.sql).map_err(wrap)?;
        // user_version lives in the DB header and is transactional.
        tx.pragma_update(None, "user_version", m.version)
            .map_err(wrap)?;
        tx.commit().map_err(wrap)?;
        tracing::info!(version = m.version, name = m.name, "applied migration");
    }
    Ok(())
}
