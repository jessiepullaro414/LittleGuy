-- More ways to earn XP. The closed list of kinds is gone: the Rust enum
-- `XpKind` is the list, so a new kind needs no migration (a list kept here
-- too is what once kept the sweater off). SQLite can't change a
-- constraint, so the table is copied; its trigger and indexes go with it.
CREATE TABLE xp_events_new (
    key         TEXT PRIMARY KEY,
    kind        TEXT NOT NULL CHECK (length(kind) BETWEEN 1 AND 32),
    xp          INTEGER NOT NULL CHECK (xp >= 0),
    day         TEXT NOT NULL CHECK (length(day) = 10),
    created_ms  INTEGER NOT NULL
) STRICT;
INSERT INTO xp_events_new (key, kind, xp, day, created_ms)
    SELECT key, kind, xp, day, created_ms FROM xp_events;
DROP TABLE xp_events;
ALTER TABLE xp_events_new RENAME TO xp_events;
CREATE INDEX idx_xp_events_day ON xp_events (day, kind);
CREATE INDEX idx_xp_events_kind ON xp_events (kind, day);

CREATE TRIGGER xp_events_no_update BEFORE UPDATE ON xp_events
BEGIN
    SELECT RAISE(ABORT, 'xp_events are append-only');
END;

-- Running totals by kind: every message reads them, and adding up years of
-- events each time is slow. Rows are never changed or taken away, so adding
-- each new one keeps them right.
CREATE TABLE xp_totals (
    kind   TEXT PRIMARY KEY,
    count  INTEGER NOT NULL,
    xp     INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
INSERT INTO xp_totals (kind, count, xp)
    SELECT kind, count(*), sum(xp) FROM xp_events GROUP BY kind;

CREATE TRIGGER xp_events_total AFTER INSERT ON xp_events
BEGIN
    INSERT OR IGNORE INTO xp_totals (kind, count, xp) VALUES (NEW.kind, 0, 0);
    UPDATE xp_totals SET count = count + 1, xp = xp + NEW.xp WHERE kind = NEW.kind;
END;
CREATE TRIGGER xp_events_no_delete BEFORE DELETE ON xp_events
BEGIN
    SELECT RAISE(ABORT, 'xp_events are append-only');
END;
