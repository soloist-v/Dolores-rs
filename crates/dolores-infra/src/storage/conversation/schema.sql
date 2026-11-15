CREATE TABLE session_meta (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    session_id TEXT NOT NULL,
    store_generation TEXT NOT NULL,
    schema_version INTEGER NOT NULL,
    current_epoch INTEGER NOT NULL REFERENCES context_epochs(epoch),
    context_revision INTEGER NOT NULL DEFAULT 0,
    last_message_seq INTEGER NOT NULL DEFAULT 0,
    last_commit_seq INTEGER NOT NULL DEFAULT 0,
    history_revision INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE commits (
    commit_seq INTEGER PRIMARY KEY CHECK(commit_seq>0),
    command_key TEXT NOT NULL UNIQUE,
    fingerprint TEXT NOT NULL,
    facts_version INTEGER NOT NULL CHECK(facts_version=1),
    facts_json TEXT NOT NULL CHECK(json_valid(facts_json)),
    recorded_at TEXT NOT NULL
);
CREATE TABLE context_epochs (
    epoch INTEGER PRIMARY KEY CHECK(epoch>=0),
    source_epoch INTEGER REFERENCES context_epochs(epoch),
    source_revision INTEGER,
    reason TEXT NOT NULL,
    seed_json TEXT NOT NULL CHECK(json_valid(seed_json)),
    opened_commit_seq INTEGER REFERENCES commits(commit_seq),
    recorded_at TEXT NOT NULL,
    CHECK(source_epoch IS NULL OR source_epoch<epoch)
);
CREATE TRIGGER epochs_no_change BEFORE UPDATE ON context_epochs
WHEN old.reason NOT IN ('import','prepared_handoff') AND old.opened_commit_seq IS NOT NULL BEGIN
    SELECT RAISE(ABORT,'opened context epochs are immutable');
END;
CREATE TRIGGER epochs_no_delete BEFORE DELETE ON context_epochs BEGIN SELECT RAISE(ABORT,'context epochs are retained'); END;
CREATE TABLE files (
    file_id TEXT PRIMARY KEY CHECK(length(file_id)=64),
    media_type TEXT NOT NULL,
    byte_length INTEGER NOT NULL CHECK(byte_length>=0),
    relative_path TEXT NOT NULL UNIQUE,
    created_at TEXT NOT NULL
);
CREATE TABLE file_links (
    owner_file_id TEXT NOT NULL REFERENCES files(file_id),
    dependency_file_id TEXT NOT NULL REFERENCES files(file_id),
    PRIMARY KEY(owner_file_id,dependency_file_id)
);
CREATE TABLE messages (
    seq INTEGER PRIMARY KEY CHECK(seq>0),
    message_id TEXT NOT NULL UNIQUE CHECK(length(message_id)>0),
    epoch INTEGER NOT NULL REFERENCES context_epochs(epoch),
    run_id TEXT,
    role TEXT NOT NULL CHECK(role IN ('system','user','assistant')),
    source_kind TEXT NOT NULL CHECK(source_kind IN ('user_input','model','tool','runtime','import')),
    source_id TEXT NOT NULL CHECK(length(source_id)>0),
    injected_by TEXT,
    integrity TEXT NOT NULL CHECK(integrity IN ('complete','partial','rejected')),
    content_codec TEXT NOT NULL CHECK(content_codec='rig.message'),
    format_version INTEGER NOT NULL CHECK(format_version IN (1,2)),
    content_json TEXT NOT NULL CHECK(json_valid(content_json)),
    recorded_at TEXT NOT NULL,
    commit_seq INTEGER NOT NULL REFERENCES commits(commit_seq)
);
CREATE INDEX messages_epoch_seq ON messages(epoch,seq);
CREATE INDEX messages_run_seq ON messages(run_id,seq);
CREATE INDEX messages_source ON messages(source_kind,source_id);
CREATE TRIGGER messages_no_update BEFORE UPDATE ON messages BEGIN
    SELECT RAISE(ABORT,'committed messages are immutable');
END;
CREATE TRIGGER messages_no_delete BEFORE DELETE ON messages BEGIN
    SELECT RAISE(ABORT,'conversation history is append-only');
END;
CREATE TABLE message_file_refs (
    message_id TEXT NOT NULL REFERENCES messages(message_id),
    slot TEXT NOT NULL,
    file_id TEXT NOT NULL REFERENCES files(file_id),
    PRIMARY KEY(message_id,slot)
);
CREATE TABLE model_message_data (
    message_id TEXT PRIMARY KEY REFERENCES messages(message_id),
    endpoint TEXT,
    api TEXT,
    model TEXT,
    request_id TEXT,
    usage_json TEXT,
    protocol_hash TEXT REFERENCES files(file_id),
    complete INTEGER NOT NULL DEFAULT 0,
    invalid INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE protocol_records (
    message_id TEXT NOT NULL REFERENCES messages(message_id),
    kind TEXT NOT NULL,
    format_version INTEGER NOT NULL DEFAULT 1,
    payload_hash TEXT NOT NULL REFERENCES files(file_id),
    essential INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(message_id,kind)
);
CREATE TABLE tool_feedback_data (
    message_id TEXT PRIMARY KEY REFERENCES messages(message_id),
    work_id TEXT,
    request_id TEXT,
    ok INTEGER NOT NULL,
    runtime_json TEXT,
    runtime_error_json TEXT,
    process_lost INTEGER NOT NULL DEFAULT 0,
    call_message_id TEXT,
    call_content_index INTEGER
);
CREATE TABLE tool_snapshots (
    hash TEXT PRIMARY KEY,
    tool_key TEXT NOT NULL,
    definition_hash TEXT NOT NULL REFERENCES files(file_id),
    display_name TEXT NOT NULL,
    emoji TEXT NOT NULL,
    provenance TEXT NOT NULL
);
CREATE TRIGGER snapshots_no_update BEFORE UPDATE ON tool_snapshots BEGIN
    SELECT RAISE(ABORT,'tool snapshots are immutable');
END;
CREATE TRIGGER snapshots_no_delete BEFORE DELETE ON tool_snapshots BEGIN
    SELECT RAISE(ABORT,'historical tool snapshots are retained');
END;
CREATE TABLE tool_icons (
    snapshot_hash TEXT NOT NULL REFERENCES tool_snapshots(hash),
    position INTEGER NOT NULL,
    blob_hash TEXT NOT NULL REFERENCES files(file_id),
    mime_type TEXT NOT NULL,
    theme TEXT,
    sizes_json TEXT,
    PRIMARY KEY(snapshot_hash,position)
);
CREATE TABLE request_tools (
    request_id TEXT NOT NULL,
    wire_name TEXT NOT NULL,
    snapshot_hash TEXT NOT NULL REFERENCES tool_snapshots(hash),
    execution_site TEXT NOT NULL,
    PRIMARY KEY(request_id,wire_name)
);
CREATE TRIGGER bindings_no_update BEFORE UPDATE ON request_tools BEGIN
    SELECT RAISE(ABORT,'request tool bindings are immutable');
END;
CREATE TRIGGER bindings_no_delete BEFORE DELETE ON request_tools BEGIN
    SELECT RAISE(ABORT,'request tool bindings are retained');
END;
CREATE TABLE icon_capture_failures (source_key TEXT PRIMARY KEY,retry_after INTEGER NOT NULL);
CREATE TABLE icon_capture_cache (
    source_key TEXT PRIMARY KEY,
    blob_hash TEXT NOT NULL REFERENCES files(file_id),
    mime_type TEXT NOT NULL,
    expires_at INTEGER NOT NULL
);
CREATE TABLE call_index (
    message_id TEXT NOT NULL REFERENCES messages(message_id),
    content_index INTEGER NOT NULL,
    wire_call_id TEXT NOT NULL,
    wire_name TEXT NOT NULL,
    request_id TEXT,
    PRIMARY KEY(message_id,content_index)
);
CREATE INDEX calls_request_wire ON call_index(request_id,wire_call_id);
CREATE TABLE tool_result_index (
    call_message_id TEXT NOT NULL,
    call_content_index INTEGER NOT NULL,
    result_message_id TEXT NOT NULL REFERENCES messages(message_id),
    result_content_index INTEGER NOT NULL,
    PRIMARY KEY(call_message_id,call_content_index),
    UNIQUE(result_message_id,result_content_index),
    FOREIGN KEY(call_message_id,call_content_index) REFERENCES call_index(message_id,content_index)
);
CREATE TABLE inputs (
    input_id TEXT PRIMARY KEY,
    command_key TEXT NOT NULL UNIQUE,
    run_id TEXT NOT NULL,
    accepted_commit_seq INTEGER NOT NULL REFERENCES commits(commit_seq),
    message_id TEXT REFERENCES messages(message_id),
    accepted_epoch INTEGER NOT NULL REFERENCES context_epochs(epoch),
    status TEXT NOT NULL,
    reason TEXT,
    applied_epoch INTEGER REFERENCES context_epochs(epoch),
    applied_revision INTEGER
);
CREATE TABLE work_records (
    work_id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL,
    epoch INTEGER NOT NULL REFERENCES context_epochs(epoch),
    step INTEGER NOT NULL,
    kind TEXT NOT NULL,
    input_hash TEXT NOT NULL REFERENCES files(file_id),
    planned_commit_seq INTEGER NOT NULL REFERENCES commits(commit_seq),
    settled_commit_seq INTEGER REFERENCES commits(commit_seq)
);
CREATE TABLE tool_invocations (
    invocation_id TEXT PRIMARY KEY NOT NULL,
    request_id TEXT NOT NULL,
    tool_call_id TEXT NOT NULL,
    payload_hash TEXT NOT NULL REFERENCES files(file_id),
    commit_seq INTEGER NOT NULL REFERENCES commits(commit_seq)
);
CREATE INDEX idx_tool_invocations_request_call ON tool_invocations(request_id,tool_call_id);
CREATE TRIGGER invocations_no_update BEFORE UPDATE ON tool_invocations BEGIN SELECT RAISE(ABORT,'actual execution evidence is immutable'); END;
CREATE TRIGGER invocations_no_delete BEFORE DELETE ON tool_invocations BEGIN SELECT RAISE(ABORT,'actual execution evidence is retained'); END;
CREATE TABLE work_call_index (
    work_id TEXT PRIMARY KEY REFERENCES work_records(work_id),
    call_message_id TEXT NOT NULL,
    call_content_index INTEGER NOT NULL,
    FOREIGN KEY(call_message_id,call_content_index) REFERENCES call_index(message_id,content_index)
);
CREATE TABLE request_manifests (
    run_id TEXT NOT NULL,
    step INTEGER NOT NULL,
    epoch INTEGER NOT NULL REFERENCES context_epochs(epoch),
    context_revision INTEGER NOT NULL,
    specification_hash TEXT NOT NULL REFERENCES files(file_id),
    PRIMARY KEY(run_id,step)
);
CREATE TABLE work_observations (
    work_id TEXT PRIMARY KEY REFERENCES work_records(work_id),
    payload_hash TEXT NOT NULL REFERENCES files(file_id),
    error TEXT,
    commit_seq INTEGER NOT NULL REFERENCES commits(commit_seq)
);
CREATE TABLE context_checkpoint (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    commit_seq INTEGER NOT NULL REFERENCES commits(commit_seq),
    revision INTEGER NOT NULL,
    epoch INTEGER NOT NULL REFERENCES context_epochs(epoch),
    message_refs_json TEXT NOT NULL CHECK(json_valid(message_refs_json))
);
CREATE TABLE message_answers (
    run_id TEXT NOT NULL,
    message_id TEXT NOT NULL REFERENCES messages(message_id),
    PRIMARY KEY(run_id,message_id)
);
CREATE TABLE runs (
    run_id TEXT PRIMARY KEY,
    queued_commit_seq INTEGER NOT NULL REFERENCES commits(commit_seq),
    finished_commit_seq INTEGER REFERENCES commits(commit_seq),
    outcome_hash TEXT REFERENCES files(file_id)
);
CREATE TABLE history_actions (
    revision INTEGER PRIMARY KEY,
    from_seq INTEGER NOT NULL,
    through_seq INTEGER NOT NULL,
    source_epoch INTEGER NOT NULL,
    commit_seq INTEGER NOT NULL REFERENCES commits(commit_seq),
    CHECK(from_seq<=through_seq)
);
CREATE TABLE outbox (
    commit_seq INTEGER PRIMARY KEY REFERENCES commits(commit_seq),
    delivered INTEGER NOT NULL DEFAULT 0,
    keys_json TEXT NOT NULL DEFAULT '[]'
);
CREATE TABLE preview_chunks (
    cursor INTEGER PRIMARY KEY AUTOINCREMENT,
    work_id TEXT NOT NULL REFERENCES work_records(work_id),
    chunk_json TEXT NOT NULL CHECK(json_valid(chunk_json))
);
CREATE INDEX preview_work_cursor ON preview_chunks(work_id,cursor);
CREATE TABLE legacy_archive (
    kind TEXT NOT NULL,
    identity TEXT NOT NULL,
    payload_hash TEXT NOT NULL REFERENCES files(file_id),
    PRIMARY KEY(kind,identity)
);
CREATE TABLE message_search (
    message_id TEXT PRIMARY KEY REFERENCES messages(message_id),
    text_content TEXT NOT NULL
);
CREATE TRIGGER commits_no_change AFTER UPDATE ON commits WHEN EXISTS(SELECT 1 FROM outbox WHERE commit_seq=old.commit_seq) BEGIN
    SELECT RAISE(ABORT,'published commits are immutable');
END;
CREATE TRIGGER commits_no_delete BEFORE DELETE ON commits BEGIN
    SELECT RAISE(ABORT,'commits are retained');
END;
CREATE TRIGGER resources_no_update BEFORE UPDATE ON files BEGIN
    SELECT RAISE(ABORT,'content-addressed resources are immutable');
END;
CREATE TRIGGER tool_icons_no_update BEFORE UPDATE ON tool_icons BEGIN SELECT RAISE(ABORT,'committed tool_icons are immutable'); END;
CREATE TRIGGER tool_icons_no_delete BEFORE DELETE ON tool_icons BEGIN SELECT RAISE(ABORT,'committed tool_icons are immutable'); END;
CREATE TRIGGER model_message_data_no_update BEFORE UPDATE ON model_message_data BEGIN SELECT RAISE(ABORT,'committed model_message_data are immutable'); END;
CREATE TRIGGER model_message_data_no_delete BEFORE DELETE ON model_message_data BEGIN SELECT RAISE(ABORT,'committed model_message_data are immutable'); END;
CREATE TRIGGER tool_feedback_data_no_update BEFORE UPDATE ON tool_feedback_data BEGIN SELECT RAISE(ABORT,'committed tool_feedback_data are immutable'); END;
CREATE TRIGGER tool_feedback_data_no_delete BEFORE DELETE ON tool_feedback_data BEGIN SELECT RAISE(ABORT,'committed tool_feedback_data are immutable'); END;
CREATE TRIGGER call_index_no_update BEFORE UPDATE ON call_index BEGIN SELECT RAISE(ABORT,'committed call_index are immutable'); END;
CREATE TRIGGER call_index_no_delete BEFORE DELETE ON call_index BEGIN SELECT RAISE(ABORT,'committed call_index are immutable'); END;
CREATE TRIGGER tool_result_index_no_update BEFORE UPDATE ON tool_result_index BEGIN SELECT RAISE(ABORT,'committed tool_result_index are immutable'); END;
CREATE TRIGGER tool_result_index_no_delete BEFORE DELETE ON tool_result_index BEGIN SELECT RAISE(ABORT,'committed tool_result_index are immutable'); END;
CREATE TRIGGER message_file_refs_no_update BEFORE UPDATE ON message_file_refs BEGIN SELECT RAISE(ABORT,'committed message_file_refs are immutable'); END;
CREATE TRIGGER message_file_refs_no_delete BEFORE DELETE ON message_file_refs BEGIN SELECT RAISE(ABORT,'committed message_file_refs are immutable'); END;
CREATE TABLE input_sources (
    input_id TEXT PRIMARY KEY REFERENCES inputs(input_id),
    origin_json TEXT NOT NULL CHECK(json_valid(origin_json)),
    effect TEXT NOT NULL CHECK(effect IN ('steer','cooperate')),
    document_file_id TEXT REFERENCES files(file_id),
    request_digest TEXT,
    compiler_version INTEGER,
    content_digest TEXT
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

CREATE TABLE file_mutations (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    mutation_id TEXT UNIQUE NOT NULL,
    scope_id TEXT NOT NULL,
    run_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    invocation_id TEXT NOT NULL,
    tool_name TEXT NOT NULL,
    path TEXT NOT NULL,
    before_file_id TEXT REFERENCES files(file_id),
    after_file_id TEXT NOT NULL REFERENCES files(file_id),
    state TEXT NOT NULL CHECK(state IN ('prepared','applied','failed')),
    recorded_at TEXT NOT NULL
);
CREATE INDEX file_mutations_scope_path ON file_mutations(scope_id,path,seq);
CREATE TRIGGER file_mutations_settle BEFORE UPDATE ON file_mutations
WHEN old.state!='prepared' OR new.state NOT IN ('applied','failed')
 OR old.seq!=new.seq OR old.mutation_id!=new.mutation_id
 OR old.scope_id!=new.scope_id OR old.run_id!=new.run_id OR old.agent_id!=new.agent_id
 OR old.invocation_id!=new.invocation_id OR old.tool_name!=new.tool_name
 OR old.path!=new.path OR old.before_file_id IS NOT new.before_file_id
 OR old.after_file_id!=new.after_file_id OR old.recorded_at!=new.recorded_at
BEGIN SELECT RAISE(ABORT,'file mutation evidence is immutable after settlement'); END;
CREATE TRIGGER file_mutations_no_delete BEFORE DELETE ON file_mutations
BEGIN SELECT RAISE(ABORT,'file mutation evidence is retained'); END;

CREATE TABLE agent_configuration (
 singleton INTEGER PRIMARY KEY CHECK(singleton=1),
 binding_json TEXT NOT NULL CHECK(json_valid(binding_json)),
 execution_json TEXT NOT NULL CHECK(json_valid(execution_json)),
 revision INTEGER NOT NULL CHECK(revision>0),
 created_at TEXT NOT NULL
);
CREATE TRIGGER configuration_binding_fixed BEFORE UPDATE OF binding_json ON agent_configuration
WHEN new.binding_json<>old.binding_json BEGIN SELECT RAISE(ABORT,'session binding is immutable'); END;

PRAGMA user_version=6;

CREATE TABLE configuration_outbox(revision INTEGER PRIMARY KEY,delivered INTEGER NOT NULL DEFAULT 0);

CREATE TABLE message_input_sources(message_id TEXT PRIMARY KEY REFERENCES messages(message_id),source_hash TEXT NOT NULL REFERENCES files(file_id));
