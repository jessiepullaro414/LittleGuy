-- Phase 6: scheduled jobs, their runs, the script library and script runs.
--
-- Same rules as 0002:
-- - Timestamps are INTEGER unix milliseconds; ids are TEXT from new_id.
-- - Every record carries workspace_id REFERENCES workspaces(id); references
--   stay inside one workspace (triggers below) and workspace_id never changes.
-- - Jobs and scripts get a short per-workspace number (seq) from counters.
--
-- Safety rules the schema itself enforces:
-- - A job can only be enabled once approved (approved_ms is set).
-- - A script's approval names the exact body it approved: approved_sha256
--   must equal the current sha256, so changing the body without clearing the
--   approval is refused by the CHECK.
-- - job_runs is unique on (job_id, scheduled_for): a slot runs at most once.

-- ---- counters: add the 'job' and 'script' kinds ----
-- SQLite cannot alter a CHECK, so the table is rebuilt. Nothing references
-- counters. A later migration that rebuilds it again must keep these kinds.

CREATE TABLE counters_new (
    workspace_id  TEXT NOT NULL REFERENCES workspaces(id),
    kind          TEXT NOT NULL CHECK (kind IN ('task', 'journal', 'memory', 'inbox', 'job', 'script')),
    last          INTEGER NOT NULL,
    PRIMARY KEY (workspace_id, kind)
) STRICT;
INSERT INTO counters_new (workspace_id, kind, last) SELECT workspace_id, kind, last FROM counters;
DROP TABLE counters;
ALTER TABLE counters_new RENAME TO counters;

-- ---- script library ----

CREATE TABLE scripts (
    id               TEXT PRIMARY KEY,
    workspace_id     TEXT NOT NULL REFERENCES workspaces(id),
    seq              INTEGER NOT NULL,
    name             TEXT NOT NULL CHECK (length(trim(name)) > 0),
    description      TEXT NOT NULL DEFAULT '',
    language         TEXT NOT NULL CHECK (language IN ('powershell', 'python')),
    body             TEXT NOT NULL CHECK (length(trim(body)) > 0),
    -- Lowercase hex SHA-256 of body's UTF-8 bytes (computed by the caller;
    -- the runner re-hashes the body before every run).
    sha256           TEXT NOT NULL CHECK (length(sha256) = 64),
    -- Provenance: who wrote this version of the body.
    source           TEXT NOT NULL CHECK (source IN ('user', 'model')),
    conversation_id  TEXT REFERENCES conversations(id) ON DELETE SET NULL,
    -- The body the user approved; NULL = not approved.
    approved_sha256  TEXT CHECK (approved_sha256 IS NULL OR approved_sha256 = sha256),
    approved_ms      INTEGER,
    created_ms       INTEGER NOT NULL,
    updated_ms       INTEGER NOT NULL,
    CHECK ((approved_sha256 IS NULL) = (approved_ms IS NULL)),
    UNIQUE (workspace_id, seq)
) STRICT;

-- ---- jobs ----

CREATE TABLE jobs (
    id               TEXT PRIMARY KEY,
    workspace_id     TEXT NOT NULL REFERENCES workspaces(id),
    seq              INTEGER NOT NULL,
    name             TEXT NOT NULL CHECK (length(trim(name)) > 0),
    -- Structured schedule (littleguy_jobs::Schedule as JSON), the words it
    -- was made from, and the IANA zone its local times are in.
    schedule         TEXT NOT NULL CHECK (json_valid(schedule)),
    schedule_text    TEXT NOT NULL,
    tz               TEXT NOT NULL CHECK (length(tz) > 0),
    action_kind      TEXT NOT NULL CHECK (action_kind IN ('prompt', 'builtin', 'script')),
    action           TEXT NOT NULL CHECK (json_valid(action)),
    -- Set for script actions; a script used by a job cannot be deleted.
    script_id        TEXT REFERENCES scripts(id),
    tool_scope       TEXT NOT NULL CHECK (json_valid(tool_scope)),
    notify           TEXT NOT NULL DEFAULT 'always'
                     CHECK (notify IN ('always', 'failures', 'never', 'critical')),
    enabled          INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1)),
    -- NULL = not approved. Jobs the model proposes start NULL.
    approved_ms      INTEGER,
    source           TEXT NOT NULL CHECK (source IN ('user', 'model')),
    conversation_id  TEXT REFERENCES conversations(id) ON DELETE SET NULL,
    missed_policy    TEXT NOT NULL DEFAULT 'coalesce'
                     CHECK (missed_policy IN ('coalesce', 'skip', 'replay')),
    replay_cap       INTEGER NOT NULL DEFAULT 3 CHECK (replay_cap BETWEEN 1 AND 24),
    -- Next slot to run; NULL = nothing scheduled (a one-off that ran).
    next_run_ms      INTEGER,
    last_run_ms      INTEGER,
    -- Consecutive failed scheduled runs; drives the backoff.
    failure_count    INTEGER NOT NULL DEFAULT 0 CHECK (failure_count >= 0),
    created_ms       INTEGER NOT NULL,
    updated_ms       INTEGER NOT NULL,
    CHECK (enabled = 0 OR approved_ms IS NOT NULL),
    CHECK ((action_kind = 'script') = (script_id IS NOT NULL)),
    UNIQUE (workspace_id, seq)
) STRICT;
CREATE INDEX idx_jobs_ws_next ON jobs (workspace_id, enabled, next_run_ms);
CREATE INDEX idx_jobs_script ON jobs (script_id) WHERE script_id IS NOT NULL;

CREATE TABLE job_runs (
    id             TEXT PRIMARY KEY,
    workspace_id   TEXT NOT NULL REFERENCES workspaces(id),
    job_id         TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
    -- The slot this run stands for (now, for a manual run).
    scheduled_for  INTEGER NOT NULL,
    manual         INTEGER NOT NULL DEFAULT 0 CHECK (manual IN (0, 1)),
    -- Earlier slots folded into (coalesce) or dropped before (skip, replay
    -- cap) this run. A lower bound after very long downtime.
    missed         INTEGER NOT NULL DEFAULT 0 CHECK (missed >= 0),
    status         TEXT NOT NULL CHECK (status IN
                   ('queued', 'running', 'succeeded', 'failed', 'blocked',
                    'cancelled', 'skipped', 'interrupted')),
    created_ms     INTEGER NOT NULL,
    started_ms     INTEGER,
    finished_ms    INTEGER,
    summary        TEXT NOT NULL DEFAULT '' CHECK (length(summary) <= 2000),
    UNIQUE (job_id, scheduled_for)
) STRICT;
CREATE INDEX idx_job_runs_ws_status ON job_runs (workspace_id, status);
CREATE INDEX idx_job_runs_job ON job_runs (job_id, scheduled_for);

CREATE TABLE script_runs (
    id             TEXT PRIMARY KEY,
    workspace_id   TEXT NOT NULL REFERENCES workspaces(id),
    script_id      TEXT NOT NULL REFERENCES scripts(id) ON DELETE CASCADE,
    job_run_id     TEXT REFERENCES job_runs(id) ON DELETE SET NULL,
    -- The body that ran.
    sha256         TEXT NOT NULL CHECK (length(sha256) = 64),
    status         TEXT NOT NULL CHECK (status IN
                   ('running', 'succeeded', 'failed', 'timed_out', 'cancelled', 'refused')),
    exit_code      INTEGER,
    started_ms     INTEGER NOT NULL,
    finished_ms    INTEGER,
    -- Capped copies of the output (the runner caps what it reads too).
    stdout         TEXT NOT NULL DEFAULT '' CHECK (length(stdout) <= 8192),
    stderr         TEXT NOT NULL DEFAULT '' CHECK (length(stderr) <= 8192)
) STRICT;
CREATE INDEX idx_script_runs_script ON script_runs (script_id, started_ms);

-- ---- same-workspace references ----

CREATE TRIGGER scripts_conv_same_ws BEFORE INSERT ON scripts
WHEN NEW.conversation_id IS NOT NULL
 AND (SELECT workspace_id FROM conversations WHERE id = NEW.conversation_id) IS NOT NEW.workspace_id
BEGIN SELECT RAISE(ABORT, 'script and conversation are in different workspaces'); END;

CREATE TRIGGER scripts_conv_same_ws_u BEFORE UPDATE OF conversation_id ON scripts
WHEN NEW.conversation_id IS NOT NULL
 AND (SELECT workspace_id FROM conversations WHERE id = NEW.conversation_id) IS NOT NEW.workspace_id
BEGIN SELECT RAISE(ABORT, 'script and conversation are in different workspaces'); END;

CREATE TRIGGER jobs_refs_same_ws_i BEFORE INSERT ON jobs
WHEN (NEW.script_id IS NOT NULL
      AND (SELECT workspace_id FROM scripts WHERE id = NEW.script_id) IS NOT NEW.workspace_id)
  OR (NEW.conversation_id IS NOT NULL
      AND (SELECT workspace_id FROM conversations WHERE id = NEW.conversation_id) IS NOT NEW.workspace_id)
BEGIN SELECT RAISE(ABORT, 'job and its script or conversation are in different workspaces'); END;

CREATE TRIGGER jobs_refs_same_ws_u BEFORE UPDATE OF script_id, conversation_id ON jobs
WHEN (NEW.script_id IS NOT NULL
      AND (SELECT workspace_id FROM scripts WHERE id = NEW.script_id) IS NOT NEW.workspace_id)
  OR (NEW.conversation_id IS NOT NULL
      AND (SELECT workspace_id FROM conversations WHERE id = NEW.conversation_id) IS NOT NEW.workspace_id)
BEGIN SELECT RAISE(ABORT, 'job and its script or conversation are in different workspaces'); END;

CREATE TRIGGER job_runs_same_ws BEFORE INSERT ON job_runs
WHEN (SELECT workspace_id FROM jobs WHERE id = NEW.job_id) IS NOT NEW.workspace_id
BEGIN SELECT RAISE(ABORT, 'job run and job are in different workspaces'); END;

CREATE TRIGGER script_runs_same_ws BEFORE INSERT ON script_runs
WHEN (SELECT workspace_id FROM scripts WHERE id = NEW.script_id) IS NOT NEW.workspace_id
  OR (NEW.job_run_id IS NOT NULL
      AND (SELECT workspace_id FROM job_runs WHERE id = NEW.job_run_id) IS NOT NEW.workspace_id)
BEGIN SELECT RAISE(ABORT, 'script run and its script or job run are in different workspaces'); END;

-- workspace_id (and the parent of a run) is fixed once written.
CREATE TRIGGER scripts_ws_fixed BEFORE UPDATE OF workspace_id ON scripts
BEGIN SELECT RAISE(ABORT, 'workspace_id cannot change'); END;
CREATE TRIGGER jobs_ws_fixed BEFORE UPDATE OF workspace_id ON jobs
BEGIN SELECT RAISE(ABORT, 'workspace_id cannot change'); END;
CREATE TRIGGER job_runs_ws_fixed BEFORE UPDATE OF workspace_id, job_id ON job_runs
BEGIN SELECT RAISE(ABORT, 'workspace_id cannot change'); END;
CREATE TRIGGER script_runs_ws_fixed BEFORE UPDATE OF workspace_id, script_id ON script_runs
BEGIN SELECT RAISE(ABORT, 'workspace_id cannot change'); END;
