//! XP, achievements and wardrobe (phase 7). Global, not per workspace: see
//! `migrations/0005_rewards.sql`. The rules (how much XP, which item when)
//! live in `littleguy-rewards`; this module only stores and counts.

use crate::error::Result;
use crate::model::invalid;
use crate::Store;
use rusqlite::{params, OptionalExtension};

/// The kind of an XP grant (`xp_events.kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum XpKind {
    /// A completed task.
    Task,
    /// A journal entry.
    Journal,
    /// A drafted report.
    Report,
    /// A daily streak bonus.
    Streak,
}

impl XpKind {
    /// Stored name.
    pub fn as_str(self) -> &'static str {
        match self {
            XpKind::Task => "task",
            XpKind::Journal => "journal",
            XpKind::Report => "report",
            XpKind::Streak => "streak",
        }
    }
}

/// An owned wardrobe item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InventoryEntry {
    /// Item id.
    pub item_id: String,
    /// When it was unlocked, unix ms.
    pub unlocked_ms: i64,
    /// `level`, `achievement` or `season`.
    pub source: String,
    /// When a seasonal item was first worn in season (then it is kept for
    /// good); `None` otherwise.
    pub kept_ms: Option<i64>,
}

/// One worn item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EquippedEntry {
    /// Character pack id.
    pub character_id: String,
    /// `head`, `face`, `waist` or `feet`.
    pub slot: String,
    /// Item id.
    pub item_id: String,
    /// When it was put on, unix ms.
    pub equipped_ms: i64,
}

fn check_id(what: &str, id: &str) -> Result<()> {
    if id.is_empty() || id.len() > 64 || id.chars().any(char::is_control) {
        return Err(invalid(format!("invalid {what} id")));
    }
    Ok(())
}

impl Store {
    // ---- XP ----

    /// Record an XP grant. Returns `false` (and changes nothing) when `key`
    /// was already recorded. `day` is the local date, `YYYY-MM-DD`.
    pub fn record_xp(
        &self,
        key: &str,
        kind: XpKind,
        xp: u32,
        day: &str,
        now_ms: i64,
    ) -> Result<bool> {
        check_id("XP event", key)?;
        if day.len() != 10 {
            return Err(invalid("the XP day must be YYYY-MM-DD"));
        }
        let n = self.conn().execute(
            "INSERT INTO xp_events (key, kind, xp, day, created_ms)
             VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(key) DO NOTHING",
            params![key, kind.as_str(), xp, day, now_ms],
        )?;
        Ok(n == 1)
    }

    /// Whether an XP key has been recorded.
    pub fn has_xp_event(&self, key: &str) -> Result<bool> {
        Ok(self
            .conn()
            .query_row("SELECT 1 FROM xp_events WHERE key = ?1", [key], |_| Ok(()))
            .optional()?
            .is_some())
    }

    /// Sum of all XP.
    pub fn total_xp(&self) -> Result<u64> {
        let v: i64 =
            self.conn()
                .query_row("SELECT coalesce(sum(xp), 0) FROM xp_events", [], |r| {
                    r.get(0)
                })?;
        Ok(u64::try_from(v).unwrap_or(0))
    }

    /// Number of XP grants of a kind (including zero-XP ones over a cap).
    pub fn count_xp_events(&self, kind: XpKind) -> Result<u64> {
        Ok(self.conn().query_row(
            "SELECT count(*) FROM xp_events WHERE kind = ?1",
            [kind.as_str()],
            |r| r.get(0),
        )?)
    }

    /// Number of XP grants of a kind on one local day.
    pub fn count_xp_events_on(&self, kind: XpKind, day: &str) -> Result<u64> {
        Ok(self.conn().query_row(
            "SELECT count(*) FROM xp_events WHERE kind = ?1 AND day = ?2",
            params![kind.as_str(), day],
            |r| r.get(0),
        )?)
    }

    /// Distinct days with any XP grant, newest first, at most `limit`.
    pub fn xp_days(&self, limit: u32) -> Result<Vec<String>> {
        let mut stmt = self
            .conn()
            .prepare("SELECT DISTINCT day FROM xp_events ORDER BY day DESC LIMIT ?1")?;
        let days = stmt
            .query_map([limit], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(days)
    }

    // ---- achievements ----

    /// Unlock an achievement. Returns `false` if it was already unlocked.
    pub fn unlock_achievement(&self, id: &str, now_ms: i64) -> Result<bool> {
        check_id("achievement", id)?;
        Ok(self.conn().execute(
            "INSERT INTO achievements (id, unlocked_ms) VALUES (?1, ?2)
             ON CONFLICT(id) DO NOTHING",
            params![id, now_ms],
        )? == 1)
    }

    /// Unlocked achievements as `(id, unlocked_ms)`, oldest first.
    pub fn achievements(&self) -> Result<Vec<(String, i64)>> {
        let mut stmt = self
            .conn()
            .prepare("SELECT id, unlocked_ms FROM achievements ORDER BY unlocked_ms, id")?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    // ---- inventory ----

    /// Add an item to the inventory. Returns `false` if it was already there
    /// (the first unlock's time and source are kept). `source` is `level`,
    /// `achievement` or `season`.
    pub fn unlock_item(&self, item_id: &str, source: &str, now_ms: i64) -> Result<bool> {
        check_id("item", item_id)?;
        if !matches!(source, "level" | "achievement" | "season") {
            return Err(invalid("unknown unlock source"));
        }
        Ok(self.conn().execute(
            "INSERT INTO character_inventory (item_id, unlocked_ms, source) VALUES (?1, ?2, ?3)
             ON CONFLICT(item_id) DO NOTHING",
            params![item_id, now_ms, source],
        )? == 1)
    }

    /// Mark an owned item as kept for good (a seasonal item worn in season).
    /// Returns `false` if it is not owned or already kept.
    pub fn keep_item(&self, item_id: &str, now_ms: i64) -> Result<bool> {
        Ok(self.conn().execute(
            "UPDATE character_inventory SET kept_ms = ?2 WHERE item_id = ?1 AND kept_ms IS NULL",
            params![item_id, now_ms],
        )? == 1)
    }

    /// One owned item.
    pub fn inventory_item(&self, item_id: &str) -> Result<Option<InventoryEntry>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT item_id, unlocked_ms, source, kept_ms FROM character_inventory
                 WHERE item_id = ?1",
                [item_id],
                |r| {
                    Ok(InventoryEntry {
                        item_id: r.get(0)?,
                        unlocked_ms: r.get(1)?,
                        source: r.get(2)?,
                        kept_ms: r.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    /// Every owned item, oldest unlock first.
    pub fn inventory_items(&self) -> Result<Vec<InventoryEntry>> {
        let mut stmt = self.conn().prepare(
            "SELECT item_id, unlocked_ms, source, kept_ms FROM character_inventory
             ORDER BY unlocked_ms, item_id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(InventoryEntry {
                    item_id: r.get(0)?,
                    unlocked_ms: r.get(1)?,
                    source: r.get(2)?,
                    kept_ms: r.get(3)?,
                })
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    // ---- equipped ----

    /// Put an owned item on a character's slot (replacing what was there).
    /// Fails with `Invalid` if the item is not in the inventory.
    pub fn equip_item(
        &self,
        character_id: &str,
        slot: &str,
        item_id: &str,
        now_ms: i64,
    ) -> Result<()> {
        check_id("character", character_id)?;
        if self.inventory_item(item_id)?.is_none() {
            return Err(invalid("that item isn't in the wardrobe yet"));
        }
        self.conn().execute(
            "INSERT INTO equipped (character_id, slot, item_id, equipped_ms)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(character_id, slot) DO UPDATE SET item_id = excluded.item_id,
                 equipped_ms = excluded.equipped_ms",
            params![character_id, slot, item_id, now_ms],
        )?;
        Ok(())
    }

    /// Take off whatever a character wears in a slot. Returns the item id
    /// that was removed, if any.
    pub fn unequip_slot(&self, character_id: &str, slot: &str) -> Result<Option<String>> {
        Ok(self
            .conn()
            .query_row(
                "DELETE FROM equipped WHERE character_id = ?1 AND slot = ?2 RETURNING item_id",
                params![character_id, slot],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// What a character wears, by slot name.
    pub fn equipped_items(&self, character_id: &str) -> Result<Vec<EquippedEntry>> {
        let mut stmt = self.conn().prepare(
            "SELECT character_id, slot, item_id, equipped_ms FROM equipped
             WHERE character_id = ?1 ORDER BY slot",
        )?;
        let rows = stmt
            .query_map([character_id], |r| {
                Ok(EquippedEntry {
                    character_id: r.get(0)?,
                    slot: r.get(1)?,
                    item_id: r.get(2)?,
                    equipped_ms: r.get(3)?,
                })
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use crate::{Store, StoreError, XpKind};

    #[test]
    fn xp_dedups_by_key_and_counts() {
        let s = Store::open_in_memory().unwrap();
        assert!(s
            .record_xp("task:a", XpKind::Task, 10, "2026-12-09", 1)
            .unwrap());
        assert!(!s
            .record_xp("task:a", XpKind::Task, 10, "2026-12-10", 2)
            .unwrap());
        s.record_xp("journal:j", XpKind::Journal, 0, "2026-12-09", 3)
            .unwrap();
        s.record_xp("report:2026-12-10", XpKind::Report, 5, "2026-12-10", 4)
            .unwrap();
        assert_eq!(s.total_xp().unwrap(), 15);
        assert!(s.has_xp_event("task:a").unwrap());
        assert!(!s.has_xp_event("task:b").unwrap());
        assert_eq!(s.count_xp_events(XpKind::Task).unwrap(), 1);
        assert_eq!(s.count_xp_events(XpKind::Journal).unwrap(), 1);
        assert_eq!(
            s.count_xp_events_on(XpKind::Journal, "2026-12-09").unwrap(),
            1
        );
        assert_eq!(s.xp_days(10).unwrap(), vec!["2026-12-10", "2026-12-09"]);
        assert_eq!(s.xp_days(1).unwrap(), vec!["2026-12-10"]);
        assert!(matches!(
            s.record_xp("", XpKind::Task, 1, "2026-12-09", 1),
            Err(StoreError::Invalid(_))
        ));
        let e = s
            .conn()
            .execute("UPDATE xp_events SET xp = 99 WHERE key = 'task:a'", []);
        assert!(e.is_err(), "xp_events are append-only");
    }

    #[test]
    fn achievements_once() {
        let s = Store::open_in_memory().unwrap();
        assert!(s.unlock_achievement("first_task", 5).unwrap());
        assert!(!s.unlock_achievement("first_task", 6).unwrap());
        assert_eq!(s.achievements().unwrap(), vec![("first_task".into(), 5)]);
    }

    #[test]
    fn inventory_keep_and_equip_per_character() {
        let s = Store::open_in_memory().unwrap();
        assert!(s.unlock_item("beanie", "level", 1).unwrap());
        assert!(!s.unlock_item("beanie", "season", 2).unwrap());
        assert_eq!(s.inventory_item("beanie").unwrap().unwrap().source, "level");
        assert!(s.unlock_item("x", "magic", 1).is_err());
        assert!(s.keep_item("beanie", 3).unwrap());
        assert!(!s.keep_item("beanie", 4).unwrap());
        assert_eq!(
            s.inventory_item("beanie").unwrap().unwrap().kept_ms,
            Some(3)
        );
        assert!(s.equip_item("walrus", "head", "nope", 1).is_err());
        s.equip_item("walrus", "head", "beanie", 5).unwrap();
        s.unlock_item("party_hat", "achievement", 6).unwrap();
        s.equip_item("kerrigan", "head", "party_hat", 7).unwrap();
        s.equip_item("walrus", "head", "party_hat", 8).unwrap();
        let w = s.equipped_items("walrus").unwrap();
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].item_id, "party_hat");
        assert_eq!(s.equipped_items("kerrigan").unwrap().len(), 1);
        assert!(s.equipped_items("penguin").unwrap().is_empty());
        assert!(s.equip_item("walrus", "tail", "beanie", 9).is_err());
        assert_eq!(
            s.unequip_slot("walrus", "head").unwrap().as_deref(),
            Some("party_hat")
        );
        assert_eq!(s.unequip_slot("walrus", "head").unwrap(), None);
        assert_eq!(s.inventory_items().unwrap().len(), 2);
    }

    #[test]
    fn what_is_worn_survives_the_new_slots() {
        let dir = std::env::temp_dir().join(format!("lg-slots-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("t.db");
        {
            let s = Store::open_with_migrations(&path, &crate::MIGRATIONS[..5]).unwrap();
            s.unlock_item("beanie", "level", 1).unwrap();
            s.equip_item("walrus", "head", "beanie", 7).unwrap();
            assert!(s.equip_item("walrus", "body", "beanie", 1).is_err());
        }
        let s = Store::open(&path).unwrap();
        let w = s.equipped_items("walrus").unwrap();
        assert_eq!((w.len(), w[0].equipped_ms), (1, 7));
        s.equip_item("walrus", "body", "beanie", 8).unwrap();
        s.equip_item("walrus", "back", "beanie", 8).unwrap();
        // Still tied to the inventory.
        assert!(s.equip_item("walrus", "face", "nope", 8).is_err());
        assert_eq!(s.equipped_items("walrus").unwrap().len(), 3);
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn progress_survives_reopen() {
        let dir = std::env::temp_dir().join(format!("lg-rewards-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("t.db");
        {
            let s = Store::open(&path).unwrap();
            s.record_xp("task:a", XpKind::Task, 10, "2026-12-09", 1)
                .unwrap();
            s.unlock_item("beanie", "level", 1).unwrap();
            s.equip_item("walrus", "head", "beanie", 1).unwrap();
        }
        let s = Store::open(&path).unwrap();
        assert_eq!(s.total_xp().unwrap(), 10);
        assert_eq!(s.equipped_items("walrus").unwrap()[0].item_id, "beanie");
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
