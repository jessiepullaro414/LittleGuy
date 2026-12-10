-- Phase 5: MCP tool calls and approvals.
--
-- Same rules as 0002: STRICT tables, INTEGER unix-ms timestamps, TEXT ids
-- from new_id, workspace_id on every row, references stay inside one
-- workspace, workspace_id never changes.
--
-- Every MCP call the model makes gets a row in tool_calls (name = the
-- model-facing `server__tool`, args redacted) plus one row here in
-- mcp_calls with the structured decision. A call that needed the user gets
-- an approvals row first (status 'pending'), decided exactly once.

CREATE TABLE approvals (
    id               TEXT PRIMARY KEY,
    workspace_id     TEXT NOT NULL REFERENCES workspaces(id),
    conversation_id  TEXT REFERENCES conversations(id) ON DELETE SET NULL,
    server_id        TEXT NOT NULL,
    tool             TEXT NOT NULL,
    class            TEXT NOT NULL CHECK (class IN ('read', 'write', 'destructive', 'unknown')),
    -- SHA-256 (hex) of the exact canonical arguments the user was shown.
    args_hash        TEXT NOT NULL CHECK (length(args_hash) = 64),
    -- The arguments with secret-looking values replaced; never the raw ones.
    args_redacted    TEXT NOT NULL CHECK (json_valid(args_redacted)),
    preview          TEXT NOT NULL,
    consequence      TEXT NOT NULL,
    status           TEXT NOT NULL DEFAULT 'pending'
                     CHECK (status IN ('pending', 'approved', 'denied', 'expired', 'mismatch', 'cancelled')),
    requested_ms     INTEGER NOT NULL,
    expires_ms       INTEGER NOT NULL,
    decided_ms       INTEGER,
    CHECK (expires_ms >= requested_ms),
    CHECK ((status = 'pending') = (decided_ms IS NULL)),
    -- An approval recorded after its expiry is not an approval.
    CHECK (status <> 'approved' OR decided_ms <= expires_ms)
) STRICT;
CREATE INDEX idx_approvals_ws ON approvals (workspace_id, requested_ms);
CREATE INDEX idx_approvals_pending ON approvals (status) WHERE status = 'pending';

CREATE TABLE mcp_calls (
    tool_call_id   TEXT PRIMARY KEY REFERENCES tool_calls(id) ON DELETE CASCADE,
    workspace_id   TEXT NOT NULL REFERENCES workspaces(id),
    server_id      TEXT NOT NULL,
    tool           TEXT NOT NULL,
    class          TEXT CHECK (class IS NULL OR class IN ('read', 'write', 'destructive', 'unknown')),
    decision       TEXT NOT NULL CHECK (decision IN
                   ('allowed', 'approved', 'denied', 'expired', 'mismatch', 'cancelled',
                    'rejected', 'unknown_tool', 'policy_denied', 'unavailable')),
    approval_id    TEXT REFERENCES approvals(id) ON DELETE SET NULL,
    args_hash      TEXT CHECK (args_hash IS NULL OR length(args_hash) = 64),
    executed       INTEGER NOT NULL CHECK (executed IN (0, 1)),
    is_error       INTEGER NOT NULL CHECK (is_error IN (0, 1)),
    duration_ms    INTEGER CHECK (duration_ms IS NULL OR duration_ms >= 0),
    -- Only an allowed or approved call can have reached the server.
    CHECK (executed = 0 OR decision IN ('allowed', 'approved'))
) STRICT;
CREATE INDEX idx_mcp_calls_ws ON mcp_calls (workspace_id);
CREATE INDEX idx_mcp_calls_approval ON mcp_calls (approval_id);

-- ---- same-workspace references ----

CREATE TRIGGER approvals_conv_same_ws BEFORE INSERT ON approvals
WHEN NEW.conversation_id IS NOT NULL
 AND (SELECT workspace_id FROM conversations WHERE id = NEW.conversation_id) IS NOT NEW.workspace_id
BEGIN SELECT RAISE(ABORT, 'approval and conversation are in different workspaces'); END;

CREATE TRIGGER mcp_calls_same_ws BEFORE INSERT ON mcp_calls
WHEN (SELECT workspace_id FROM tool_calls WHERE id = NEW.tool_call_id) IS NOT NEW.workspace_id
  OR (NEW.approval_id IS NOT NULL
      AND (SELECT workspace_id FROM approvals WHERE id = NEW.approval_id) IS NOT NEW.workspace_id)
BEGIN SELECT RAISE(ABORT, 'mcp call, tool call and approval are in different workspaces'); END;

-- An approved call must point at an approval that says so.
CREATE TRIGGER mcp_calls_approved_matches BEFORE INSERT ON mcp_calls
WHEN NEW.decision = 'approved'
 AND (NEW.approval_id IS NULL
      OR (SELECT status FROM approvals WHERE id = NEW.approval_id) IS NOT 'approved'
      OR (SELECT args_hash FROM approvals WHERE id = NEW.approval_id) IS NOT NEW.args_hash)
BEGIN SELECT RAISE(ABORT, 'approved mcp call without a matching approval'); END;

-- ---- approvals are decided once; the request itself never changes ----

-- (conversation_id may still be cleared by ON DELETE SET NULL.)
CREATE TRIGGER approvals_decided_once BEFORE UPDATE OF status, decided_ms ON approvals
WHEN OLD.status <> 'pending'
BEGIN SELECT RAISE(ABORT, 'approval already decided'); END;

CREATE TRIGGER approvals_request_fixed BEFORE UPDATE OF
    id, workspace_id, server_id, tool, class, args_hash, args_redacted,
    preview, consequence, requested_ms, expires_ms ON approvals
BEGIN SELECT RAISE(ABORT, 'an approval request cannot change'); END;

-- (approval_id may still be cleared by ON DELETE SET NULL.)
CREATE TRIGGER mcp_calls_no_update BEFORE UPDATE OF
    tool_call_id, workspace_id, server_id, tool, class, decision, args_hash,
    executed, is_error, duration_ms ON mcp_calls
BEGIN SELECT RAISE(ABORT, 'mcp call audit rows are insert-only'); END;
