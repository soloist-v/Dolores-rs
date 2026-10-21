CREATE TABLE store_meta (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    data_space TEXT NOT NULL,
    store_epoch TEXT NOT NULL,
    commit_seq INTEGER NOT NULL CHECK (commit_seq >= 0),
    schema_version INTEGER NOT NULL,
    codec_version INTEGER NOT NULL,
    outbox_floor INTEGER NOT NULL DEFAULT 0 CHECK (outbox_floor >= 0)
);
CREATE TABLE projects (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    workspace TEXT
);
CREATE TABLE sessions (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id),
    parent_id TEXT REFERENCES sessions(id),
    name TEXT NOT NULL,
    workspace TEXT NOT NULL,
    current_branch TEXT NOT NULL,
    revision INTEGER NOT NULL DEFAULT 0,
    deleted INTEGER NOT NULL DEFAULT 0 CHECK (deleted IN (0, 1)),
    created_at TEXT NOT NULL
);
CREATE INDEX sessions_project ON sessions(project_id, deleted, created_at);
CREATE TABLE context_branches (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id),
    parent_id TEXT REFERENCES context_branches(id),
    revision INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE conversation_changes (
    branch_id TEXT NOT NULL REFERENCES context_branches(id),
    revision INTEGER NOT NULL,
    record TEXT NOT NULL,
    PRIMARY KEY(branch_id, revision)
);
CREATE TABLE conversation_entries (
    branch_id TEXT NOT NULL REFERENCES context_branches(id),
    message_id TEXT NOT NULL,
    ordinal INTEGER NOT NULL,
    entry TEXT NOT NULL,
    PRIMARY KEY(branch_id, message_id),
    UNIQUE(branch_id, ordinal)
);
CREATE TABLE runs (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id),
    input TEXT NOT NULL,
    status TEXT NOT NULL,
    boot_id TEXT,
    queued_seq INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    CHECK (status IN ('queued', 'active', 'answered', 'stopped', 'failed', 'budget_exhausted', 'interrupted'))
);
CREATE UNIQUE INDEX runs_one_active ON runs(session_id) WHERE status = 'active';
CREATE INDEX runs_session ON runs(session_id, status, queued_seq);
CREATE TABLE steps (
    id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL REFERENCES runs(id),
    branch_id TEXT NOT NULL REFERENCES context_branches(id),
    context_revision INTEGER NOT NULL,
    request TEXT NOT NULL
);
CREATE TABLE invocations (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id),
    run_id TEXT NOT NULL REFERENCES runs(id),
    branch_id TEXT NOT NULL REFERENCES context_branches(id),
    context_revision INTEGER NOT NULL,
    spec TEXT NOT NULL,
    phase TEXT NOT NULL CHECK (phase IN ('planned', 'dispatching', 'running', 'settled')),
    outcome TEXT,
    terminal_receipt TEXT
);
CREATE INDEX invocations_session ON invocations(session_id, phase);
CREATE TABLE observations (
    invocation_id TEXT NOT NULL REFERENCES invocations(id),
    branch_id TEXT NOT NULL REFERENCES context_branches(id),
    revision INTEGER NOT NULL,
    PRIMARY KEY(invocation_id, branch_id)
);
CREATE TABLE command_receipts (
    principal TEXT NOT NULL,
    command_id TEXT NOT NULL,
    fingerprint BLOB NOT NULL,
    receipt TEXT NOT NULL,
    PRIMARY KEY(principal, command_id)
);
CREATE TABLE outbox (
    commit_seq INTEGER PRIMARY KEY,
    keys TEXT NOT NULL
);
CREATE TABLE artifacts (
    hash TEXT PRIMARY KEY,
    size INTEGER NOT NULL,
    media_type TEXT NOT NULL
);
CREATE TABLE artifact_refs (
    session_id TEXT NOT NULL REFERENCES sessions(id),
    hash TEXT NOT NULL REFERENCES artifacts(hash),
    PRIMARY KEY(session_id, hash)
);
PRAGMA user_version = 1;
