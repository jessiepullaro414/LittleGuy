-- Phase 4: local productivity. Conversations, tasks, journal, memories, time
-- tracking, the model tool-call audit, inbox triage and full-text search.
--
-- Rules kept throughout:
-- - Timestamps are INTEGER unix milliseconds; ids are TEXT from new_id.
-- - Every project record carries workspace_id REFERENCES workspaces(id).
-- - A record may only point at records of its own workspace (triggers
--   below), and workspace_id never changes after insert.
-- - Tasks, journal entries, memories and inbox items get a short
--   per-workspace number (seq) from the counters table; numbers are never
--   reused, even after a delete.

CREATE TABLE counters (
    workspace_id  TEXT NOT NULL REFERENCES workspaces(id),
    kind          TEXT NOT NULL CHECK (kind IN ('task', 'journal', 'memory', 'inbox')),
    last          INTEGER NOT NULL,
    PRIMARY KEY (workspace_id, kind)
) STRICT;

-- ---- inbox: numbers and triage ----

ALTER TABLE inbox ADD COLUMN seq INTEGER;
ALTER TABLE inbox ADD COLUMN triaged_as TEXT
    CHECK (triaged_as IN ('task', 'journal', 'note', 'drop'));
ALTER TABLE inbox ADD COLUMN triaged_ref TEXT;
ALTER TABLE inbox ADD COLUMN triaged_ms INTEGER;

-- Number existing items per workspace in capture order.
UPDATE inbox SET seq = (
    SELECT count(*) FROM inbox AS i2
    WHERE i2.workspace_id = inbox.workspace_id
      AND (i2.created_ms < inbox.created_ms
           OR (i2.created_ms = inbox.created_ms AND i2.rowid <= inbox.rowid))
);
INSERT INTO counters (workspace_id, kind, last)
    SELECT workspace_id, 'inbox', max(seq) FROM inbox GROUP BY workspace_id;
CREATE UNIQUE INDEX idx_inbox_ws_seq ON inbox (workspace_id, seq);

-- ---- conversations and messages ----

CREATE TABLE conversations (
    id                       TEXT PRIMARY KEY,
    workspace_id             TEXT NOT NULL REFERENCES workspaces(id),
    title                    TEXT NOT NULL,
    -- Attributed summary of turns that no longer fit the context.
    summary                  TEXT,
    summary_upto_message_id  TEXT,
    created_ms               INTEGER NOT NULL,
    updated_ms               INTEGER NOT NULL
) STRICT;
CREATE INDEX idx_conversations_ws ON conversations (workspace_id, updated_ms);

CREATE TABLE messages (
    id               TEXT PRIMARY KEY,
    conversation_id  TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    workspace_id     TEXT NOT NULL REFERENCES workspaces(id),
    role             TEXT NOT NULL CHECK (role IN ('user', 'assistant', 'tool', 'note')),
    text             TEXT NOT NULL,
    created_ms       INTEGER NOT NULL,
    meta             TEXT CHECK (meta IS NULL OR json_valid(meta))
) STRICT;
CREATE INDEX idx_messages_conv ON messages (conversation_id, created_ms);

-- ---- tasks ----

CREATE TABLE tasks (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspaces(id),
    seq           INTEGER NOT NULL,
    title         TEXT NOT NULL CHECK (length(trim(title)) > 0),
    description   TEXT NOT NULL DEFAULT '',
    requester     TEXT,
    source        TEXT NOT NULL,
    status        TEXT NOT NULL DEFAULT 'open'
                  CHECK (status IN ('open', 'in_progress', 'blocked', 'done', 'cancelled')),
    priority      TEXT NOT NULL DEFAULT 'normal'
                  CHECK (priority IN ('low', 'normal', 'high', 'urgent')),
    -- Whole-day due (due_is_date = 1): the civil date at 00:00 UTC, so it
    -- does not move with the machine's time zone. Timed due: the instant.
    due_ms        INTEGER,
    due_is_date   INTEGER NOT NULL DEFAULT 0 CHECK (due_is_date IN (0, 1)),
    tags          TEXT NOT NULL DEFAULT '[]'
                  CHECK (json_valid(tags) AND json_type(tags) = 'array'),
    external_id   TEXT,
    created_ms    INTEGER NOT NULL,
    updated_ms    INTEGER NOT NULL,
    completed_ms  INTEGER,
    CHECK (due_ms IS NOT NULL OR due_is_date = 0),
    UNIQUE (workspace_id, seq)
) STRICT;
CREATE INDEX idx_tasks_ws_status ON tasks (workspace_id, status);
CREATE INDEX idx_tasks_ws_completed ON tasks (workspace_id, completed_ms);

CREATE TABLE task_deps (
    workspace_id   TEXT NOT NULL REFERENCES workspaces(id),
    task_id        TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    depends_on_id  TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    PRIMARY KEY (task_id, depends_on_id),
    CHECK (task_id <> depends_on_id)
) STRICT;
CREATE INDEX idx_task_deps_on ON task_deps (depends_on_id);
CREATE INDEX idx_task_deps_ws ON task_deps (workspace_id);

-- ---- journal ----

CREATE TABLE journal_entries (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspaces(id),
    seq           INTEGER NOT NULL,
    kind          TEXT NOT NULL CHECK (kind IN
                  ('finding', 'done', 'troubleshooting', 'decision', 'blocker', 'reference', 'note')),
    text          TEXT NOT NULL CHECK (length(trim(text)) > 0),
    evidence      TEXT NOT NULL CHECK (evidence IN ('user', 'tool', 'inference')),
    task_id       TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    created_ms    INTEGER NOT NULL,
    UNIQUE (workspace_id, seq)
) STRICT;
CREATE INDEX idx_journal_ws_created ON journal_entries (workspace_id, created_ms);

-- ---- memories ----

CREATE TABLE memories (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspaces(id),
    seq           INTEGER NOT NULL,
    text          TEXT NOT NULL CHECK (length(trim(text)) > 0),
    pinned        INTEGER NOT NULL DEFAULT 0 CHECK (pinned IN (0, 1)),
    source        TEXT NOT NULL CHECK (source IN ('user', 'model')),
    created_ms    INTEGER NOT NULL,
    updated_ms    INTEGER NOT NULL,
    UNIQUE (workspace_id, seq)
) STRICT;

-- ---- time tracking (explicit start/stop or manual only) ----

CREATE TABLE time_entries (
    id            TEXT PRIMARY KEY,
    workspace_id  TEXT NOT NULL REFERENCES workspaces(id),
    task_id       TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    note          TEXT NOT NULL DEFAULT '',
    start_ms      INTEGER NOT NULL,
    end_ms        INTEGER,
    manual        INTEGER NOT NULL DEFAULT 0 CHECK (manual IN (0, 1)),
    CHECK (end_ms IS NULL OR end_ms >= start_ms),
    CHECK (manual = 0 OR end_ms IS NOT NULL)
) STRICT;
-- At most one running entry per workspace.
CREATE UNIQUE INDEX idx_time_one_open ON time_entries (workspace_id) WHERE end_ms IS NULL;
CREATE INDEX idx_time_ws_start ON time_entries (workspace_id, start_ms);

-- ---- model tool-call audit ----

CREATE TABLE tool_calls (
    id               TEXT PRIMARY KEY,
    workspace_id     TEXT NOT NULL REFERENCES workspaces(id),
    conversation_id  TEXT REFERENCES conversations(id) ON DELETE SET NULL,
    name             TEXT NOT NULL,
    args             TEXT NOT NULL CHECK (json_valid(args)),
    result_summary   TEXT NOT NULL,
    created_ms       INTEGER NOT NULL,
    -- What is needed to reverse the call; NULL for reads and failures.
    undo             TEXT CHECK (undo IS NULL OR json_valid(undo)),
    undone           INTEGER NOT NULL DEFAULT 0 CHECK (undone IN (0, 1))
) STRICT;
CREATE INDEX idx_tool_calls_ws ON tool_calls (workspace_id, created_ms);

-- ---- same-workspace references ----

CREATE TRIGGER messages_same_ws BEFORE INSERT ON messages
WHEN (SELECT workspace_id FROM conversations WHERE id = NEW.conversation_id) IS NOT NEW.workspace_id
BEGIN SELECT RAISE(ABORT, 'message and conversation are in different workspaces'); END;

CREATE TRIGGER task_deps_same_ws BEFORE INSERT ON task_deps
WHEN (SELECT workspace_id FROM tasks WHERE id = NEW.task_id) IS NOT NEW.workspace_id
  OR (SELECT workspace_id FROM tasks WHERE id = NEW.depends_on_id) IS NOT NEW.workspace_id
BEGIN SELECT RAISE(ABORT, 'task dependency crosses workspaces'); END;

CREATE TRIGGER task_deps_no_update BEFORE UPDATE ON task_deps
BEGIN SELECT RAISE(ABORT, 'task dependencies are insert/delete only'); END;

CREATE TRIGGER journal_task_same_ws_i BEFORE INSERT ON journal_entries
WHEN NEW.task_id IS NOT NULL
 AND (SELECT workspace_id FROM tasks WHERE id = NEW.task_id) IS NOT NEW.workspace_id
BEGIN SELECT RAISE(ABORT, 'journal entry and task are in different workspaces'); END;

CREATE TRIGGER journal_task_same_ws_u BEFORE UPDATE OF task_id ON journal_entries
WHEN NEW.task_id IS NOT NULL
 AND (SELECT workspace_id FROM tasks WHERE id = NEW.task_id) IS NOT NEW.workspace_id
BEGIN SELECT RAISE(ABORT, 'journal entry and task are in different workspaces'); END;

CREATE TRIGGER time_task_same_ws_i BEFORE INSERT ON time_entries
WHEN NEW.task_id IS NOT NULL
 AND (SELECT workspace_id FROM tasks WHERE id = NEW.task_id) IS NOT NEW.workspace_id
BEGIN SELECT RAISE(ABORT, 'time entry and task are in different workspaces'); END;

CREATE TRIGGER time_task_same_ws_u BEFORE UPDATE OF task_id ON time_entries
WHEN NEW.task_id IS NOT NULL
 AND (SELECT workspace_id FROM tasks WHERE id = NEW.task_id) IS NOT NEW.workspace_id
BEGIN SELECT RAISE(ABORT, 'time entry and task are in different workspaces'); END;

CREATE TRIGGER tool_calls_same_ws BEFORE INSERT ON tool_calls
WHEN NEW.conversation_id IS NOT NULL
 AND (SELECT workspace_id FROM conversations WHERE id = NEW.conversation_id) IS NOT NEW.workspace_id
BEGIN SELECT RAISE(ABORT, 'tool call and conversation are in different workspaces'); END;

-- workspace_id is fixed once written.
CREATE TRIGGER inbox_ws_fixed BEFORE UPDATE OF workspace_id ON inbox
BEGIN SELECT RAISE(ABORT, 'workspace_id cannot change'); END;
CREATE TRIGGER conversations_ws_fixed BEFORE UPDATE OF workspace_id ON conversations
BEGIN SELECT RAISE(ABORT, 'workspace_id cannot change'); END;
CREATE TRIGGER messages_ws_fixed BEFORE UPDATE OF workspace_id, conversation_id ON messages
BEGIN SELECT RAISE(ABORT, 'workspace_id cannot change'); END;
CREATE TRIGGER tasks_ws_fixed BEFORE UPDATE OF workspace_id ON tasks
BEGIN SELECT RAISE(ABORT, 'workspace_id cannot change'); END;
CREATE TRIGGER journal_ws_fixed BEFORE UPDATE OF workspace_id ON journal_entries
BEGIN SELECT RAISE(ABORT, 'workspace_id cannot change'); END;
CREATE TRIGGER memories_ws_fixed BEFORE UPDATE OF workspace_id ON memories
BEGIN SELECT RAISE(ABORT, 'workspace_id cannot change'); END;
CREATE TRIGGER time_ws_fixed BEFORE UPDATE OF workspace_id ON time_entries
BEGIN SELECT RAISE(ABORT, 'workspace_id cannot change'); END;
CREATE TRIGGER tool_calls_ws_fixed BEFORE UPDATE OF workspace_id ON tool_calls
BEGIN SELECT RAISE(ABORT, 'workspace_id cannot change'); END;

-- ---- full-text search (FTS5, external content keyed on rowid) ----
-- Queried only through Store::search, which always joins back to the source
-- table and filters on workspace_id. The rowid of a table without an INTEGER
-- PRIMARY KEY can change under VACUUM: run Store::rebuild_search_index after
-- any VACUUM.

CREATE VIRTUAL TABLE tasks_fts USING fts5(
    title, description, content = 'tasks', tokenize = 'unicode61 remove_diacritics 2');
CREATE TRIGGER tasks_fts_ai AFTER INSERT ON tasks BEGIN
    INSERT INTO tasks_fts (rowid, title, description) VALUES (NEW.rowid, NEW.title, NEW.description);
END;
CREATE TRIGGER tasks_fts_ad AFTER DELETE ON tasks BEGIN
    INSERT INTO tasks_fts (tasks_fts, rowid, title, description)
    VALUES ('delete', OLD.rowid, OLD.title, OLD.description);
END;
CREATE TRIGGER tasks_fts_au AFTER UPDATE OF title, description ON tasks BEGIN
    INSERT INTO tasks_fts (tasks_fts, rowid, title, description)
    VALUES ('delete', OLD.rowid, OLD.title, OLD.description);
    INSERT INTO tasks_fts (rowid, title, description) VALUES (NEW.rowid, NEW.title, NEW.description);
END;

CREATE VIRTUAL TABLE journal_fts USING fts5(
    text, content = 'journal_entries', tokenize = 'unicode61 remove_diacritics 2');
CREATE TRIGGER journal_fts_ai AFTER INSERT ON journal_entries BEGIN
    INSERT INTO journal_fts (rowid, text) VALUES (NEW.rowid, NEW.text);
END;
CREATE TRIGGER journal_fts_ad AFTER DELETE ON journal_entries BEGIN
    INSERT INTO journal_fts (journal_fts, rowid, text) VALUES ('delete', OLD.rowid, OLD.text);
END;
CREATE TRIGGER journal_fts_au AFTER UPDATE OF text ON journal_entries BEGIN
    INSERT INTO journal_fts (journal_fts, rowid, text) VALUES ('delete', OLD.rowid, OLD.text);
    INSERT INTO journal_fts (rowid, text) VALUES (NEW.rowid, NEW.text);
END;

CREATE VIRTUAL TABLE memories_fts USING fts5(
    text, content = 'memories', tokenize = 'unicode61 remove_diacritics 2');
CREATE TRIGGER memories_fts_ai AFTER INSERT ON memories BEGIN
    INSERT INTO memories_fts (rowid, text) VALUES (NEW.rowid, NEW.text);
END;
CREATE TRIGGER memories_fts_ad AFTER DELETE ON memories BEGIN
    INSERT INTO memories_fts (memories_fts, rowid, text) VALUES ('delete', OLD.rowid, OLD.text);
END;
CREATE TRIGGER memories_fts_au AFTER UPDATE OF text ON memories BEGIN
    INSERT INTO memories_fts (memories_fts, rowid, text) VALUES ('delete', OLD.rowid, OLD.text);
    INSERT INTO memories_fts (rowid, text) VALUES (NEW.rowid, NEW.text);
END;

-- Tool output is not indexed: it is bulky and not the user's words.
CREATE VIRTUAL TABLE messages_fts USING fts5(
    text, content = 'messages', tokenize = 'unicode61 remove_diacritics 2');
CREATE TRIGGER messages_fts_ai AFTER INSERT ON messages WHEN NEW.role <> 'tool' BEGIN
    INSERT INTO messages_fts (rowid, text) VALUES (NEW.rowid, NEW.text);
END;
CREATE TRIGGER messages_fts_ad AFTER DELETE ON messages WHEN OLD.role <> 'tool' BEGIN
    INSERT INTO messages_fts (messages_fts, rowid, text) VALUES ('delete', OLD.rowid, OLD.text);
END;
CREATE TRIGGER messages_fts_au AFTER UPDATE OF text, role ON messages BEGIN
    INSERT INTO messages_fts (messages_fts, rowid, text)
        SELECT 'delete', OLD.rowid, OLD.text WHERE OLD.role <> 'tool';
    INSERT INTO messages_fts (rowid, text)
        SELECT NEW.rowid, NEW.text WHERE NEW.role <> 'tool';
END;

CREATE VIRTUAL TABLE inbox_fts USING fts5(
    raw_text, content = 'inbox', tokenize = 'unicode61 remove_diacritics 2');
CREATE TRIGGER inbox_fts_ai AFTER INSERT ON inbox BEGIN
    INSERT INTO inbox_fts (rowid, raw_text) VALUES (NEW.rowid, NEW.raw_text);
END;
CREATE TRIGGER inbox_fts_ad AFTER DELETE ON inbox BEGIN
    INSERT INTO inbox_fts (inbox_fts, rowid, raw_text) VALUES ('delete', OLD.rowid, OLD.raw_text);
END;
CREATE TRIGGER inbox_fts_au AFTER UPDATE OF raw_text ON inbox BEGIN
    INSERT INTO inbox_fts (inbox_fts, rowid, raw_text) VALUES ('delete', OLD.rowid, OLD.raw_text);
    INSERT INTO inbox_fts (rowid, raw_text) VALUES (NEW.rowid, NEW.raw_text);
END;
-- Index what was captured before this migration.
INSERT INTO inbox_fts (inbox_fts) VALUES ('rebuild');
