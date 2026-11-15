CREATE TABLE input_sources (
    input_id TEXT PRIMARY KEY REFERENCES inputs(input_id),
    origin_json TEXT NOT NULL CHECK(json_valid(origin_json)),
    effect TEXT NOT NULL CHECK(effect IN ('steer','cooperate'))
);
CREATE TABLE agent_control_records (
    scope_id TEXT NOT NULL,
    event_kind TEXT NOT NULL,
    agent_id TEXT,
    message_id TEXT,
    payload_hash TEXT NOT NULL REFERENCES files(file_id),
    commit_seq INTEGER NOT NULL REFERENCES commits(commit_seq),
    PRIMARY KEY(scope_id,payload_hash)
);
CREATE INDEX agent_control_scope ON agent_control_records(scope_id,commit_seq);
CREATE INDEX agent_control_message ON agent_control_records(message_id);
