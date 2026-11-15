CREATE TABLE IF NOT EXISTS installer_packages (
    digest TEXT PRIMARY KEY,
    installer_id TEXT NOT NULL,
    version TEXT NOT NULL,
    body TEXT NOT NULL,
    UNIQUE(installer_id, version)
);
CREATE TABLE IF NOT EXISTS installer_versions (
    installer_id TEXT NOT NULL,
    version TEXT NOT NULL,
    digest TEXT NOT NULL,
    PRIMARY KEY (installer_id, version)
);
CREATE TABLE IF NOT EXISTS installation_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS install_plans (
    id TEXT PRIMARY KEY,
    body TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS install_jobs (
    id TEXT PRIMARY KEY,
    plan_id TEXT NOT NULL UNIQUE REFERENCES install_plans(id),
    state TEXT NOT NULL,
    body TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS installed_resources (
    id TEXT PRIMARY KEY,
    resource_key TEXT NOT NULL UNIQUE,
    runtime TEXT,
    identity TEXT NOT NULL UNIQUE,
    body TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS resource_claims (
    resource_key TEXT PRIMARY KEY,
    identity TEXT NOT NULL UNIQUE,
    job_id TEXT REFERENCES install_jobs(id),
    resource_id TEXT REFERENCES installed_resources(id),
    lifetime TEXT NOT NULL CHECK(lifetime IN ('registered','forever'))
);
CREATE TABLE IF NOT EXISTS environment_defaults (
    runtime TEXT PRIMARY KEY,
    resource_id TEXT NOT NULL REFERENCES installed_resources(id) ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS installation_outbox (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    entity_id TEXT
);
