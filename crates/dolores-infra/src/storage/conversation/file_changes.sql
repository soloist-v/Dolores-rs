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
