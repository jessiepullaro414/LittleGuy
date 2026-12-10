-- Phase 7: XP, achievements and wardrobe.
--
-- These tables carry no workspace_id on purpose. The plan shares "character,
-- wardrobe and non-sensitive preferences only" across workspaces, and
-- progress must survive workspace and character switches, so XP, achievements
-- and the wardrobe are global, like `settings`. Nothing project-specific is
-- stored here: rows hold derived keys (a task or journal entry id, which is
-- a random hex id, or a date), fixed achievement and item ids, and the ids of
-- character packs. No titles, text or workspace names.
--
-- Timestamps are INTEGER unix milliseconds. `day` columns are the user's
-- local civil date, `YYYY-MM-DD`, computed by the caller in its time zone.

-- One row per XP grant. The key deduplicates: `task:<id>` (so reopening and
-- completing a task again earns nothing), `journal:<id>`, `report:<day>`,
-- `streak:<day>`. Append-only.
CREATE TABLE xp_events (
    key         TEXT PRIMARY KEY,
    kind        TEXT NOT NULL CHECK (kind IN ('task', 'journal', 'report', 'streak')),
    xp          INTEGER NOT NULL CHECK (xp >= 0),
    day         TEXT NOT NULL CHECK (length(day) = 10),
    created_ms  INTEGER NOT NULL
) STRICT;
CREATE INDEX idx_xp_events_day ON xp_events (day, kind);
CREATE INDEX idx_xp_events_kind ON xp_events (kind);

CREATE TRIGGER xp_events_no_update BEFORE UPDATE ON xp_events
BEGIN
    SELECT RAISE(ABORT, 'xp_events are append-only');
END;

-- Unlocked achievements (ids are fixed in the rewards crate).
CREATE TABLE achievements (
    id           TEXT PRIMARY KEY,
    unlocked_ms  INTEGER NOT NULL
) STRICT;

-- Wardrobe items the user owns (global, shared by every character).
-- `source` is how it was unlocked ('level', 'achievement', 'season').
-- Seasonal items are wearable only in season until `kept_ms` is set, which
-- happens the first time one is worn in season; then they stay for good.
CREATE TABLE character_inventory (
    item_id      TEXT PRIMARY KEY,
    unlocked_ms  INTEGER NOT NULL,
    source       TEXT NOT NULL CHECK (source IN ('level', 'achievement', 'season')),
    kept_ms      INTEGER
) STRICT;

-- What each character wears, one item per slot. Per character because the
-- fit differs (a hat chosen for the walrus may not suit the dog).
CREATE TABLE equipped (
    character_id  TEXT NOT NULL,
    slot          TEXT NOT NULL CHECK (slot IN ('head', 'face', 'waist', 'feet')),
    item_id       TEXT NOT NULL REFERENCES character_inventory(item_id) ON DELETE CASCADE,
    equipped_ms   INTEGER NOT NULL,
    PRIMARY KEY (character_id, slot)
) STRICT;
