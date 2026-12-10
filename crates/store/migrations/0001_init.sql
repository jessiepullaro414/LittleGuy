-- Phase 1 foundation schema. Timestamps are INTEGER unix milliseconds.

CREATE TABLE workspaces (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL UNIQUE,
    created_ms  INTEGER NOT NULL,
    archived    INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0, 1))
) STRICT;

-- Built-in workspace; always present.
INSERT INTO workspaces (id, name, created_ms, archived)
VALUES ('general', 'General', CAST(strftime('%s', 'now') AS INTEGER) * 1000, 0);

-- Non-sensitive preferences only. Never store credentials here.
CREATE TABLE settings (
    key         TEXT PRIMARY KEY,
    value       TEXT NOT NULL,
    updated_ms  INTEGER NOT NULL
) STRICT;

-- Sprite position per monitor, restored by the desktop on restart.
CREATE TABLE window_state (
    monitor_id  TEXT PRIMARY KEY,
    x           INTEGER NOT NULL,
    y           INTEGER NOT NULL,
    corner      TEXT,
    updated_ms  INTEGER NOT NULL
) STRICT;

-- Offline quick capture.
CREATE TABLE inbox (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspaces(id),
    raw_text      TEXT NOT NULL,
    source        TEXT NOT NULL,
    created_ms    INTEGER NOT NULL,
    triaged       INTEGER NOT NULL DEFAULT 0 CHECK (triaged IN (0, 1))
) STRICT;

CREATE INDEX idx_inbox_workspace_triaged
    ON inbox (workspace_id, triaged, created_ms);

-- Append-only domain event log; the unique id doubles as the dedup key.
CREATE TABLE events (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT REFERENCES workspaces(id),
    kind          TEXT NOT NULL,
    payload       TEXT NOT NULL CHECK (json_valid(payload)),
    created_ms    INTEGER NOT NULL
) STRICT;

CREATE INDEX idx_events_workspace_created ON events (workspace_id, created_ms);
CREATE INDEX idx_events_kind_created ON events (kind, created_ms);

CREATE TRIGGER events_no_update BEFORE UPDATE ON events
BEGIN
    SELECT RAISE(ABORT, 'events are append-only');
END;
