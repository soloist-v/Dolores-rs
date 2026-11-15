ALTER TABLE input_sources ADD COLUMN document_file_id TEXT REFERENCES files(file_id);
ALTER TABLE input_sources ADD COLUMN request_digest TEXT;
ALTER TABLE input_sources ADD COLUMN compiler_version INTEGER;
ALTER TABLE input_sources ADD COLUMN content_digest TEXT;
CREATE TABLE agent_configuration (
 singleton INTEGER PRIMARY KEY CHECK(singleton=1),
 binding_json TEXT NOT NULL CHECK(json_valid(binding_json)),
 execution_json TEXT NOT NULL CHECK(json_valid(execution_json)),
 revision INTEGER NOT NULL CHECK(revision>0),
 created_at TEXT NOT NULL
);
CREATE TRIGGER configuration_binding_fixed BEFORE UPDATE OF binding_json ON agent_configuration
WHEN new.binding_json<>old.binding_json BEGIN SELECT RAISE(ABORT,'session binding is immutable'); END;

CREATE TABLE configuration_outbox(revision INTEGER PRIMARY KEY,delivered INTEGER NOT NULL DEFAULT 0);

CREATE TABLE message_input_sources(message_id TEXT PRIMARY KEY REFERENCES messages(message_id),source_hash TEXT NOT NULL REFERENCES files(file_id));
