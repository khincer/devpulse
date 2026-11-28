CREATE TABLE deployments (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    provider TEXT NOT NULL,
    external_id TEXT NOT NULL,
    state TEXT NOT NULL,
    occurred_at TEXT NOT NULL,
    UNIQUE (project_id, provider, external_id)
);

CREATE INDEX deployments_by_project_and_time ON deployments (project_id, occurred_at DESC);

CREATE TABLE terraform_runs (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    workspace TEXT NOT NULL,
    action TEXT NOT NULL,
    state TEXT NOT NULL,
    started_at TEXT NOT NULL,
    finished_at TEXT
);

CREATE INDEX terraform_runs_by_project_and_time ON terraform_runs (project_id, started_at DESC);

CREATE TABLE monitor_targets (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    locator TEXT NOT NULL,
    interval_secs INTEGER NOT NULL CHECK (interval_secs > 0),
    UNIQUE (project_id, kind, locator)
);

CREATE TABLE monitor_samples (
    id TEXT PRIMARY KEY NOT NULL,
    target_id TEXT NOT NULL REFERENCES monitor_targets(id) ON DELETE CASCADE,
    sampled_at TEXT NOT NULL,
    healthy INTEGER NOT NULL CHECK (healthy IN (0, 1)),
    status_code INTEGER,
    latency_ms INTEGER CHECK (latency_ms >= 0)
);

CREATE INDEX monitor_samples_by_target_and_time ON monitor_samples (target_id, sampled_at DESC);
CREATE INDEX monitor_samples_by_time ON monitor_samples (sampled_at);

CREATE TABLE secret_keys (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    key_name TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (project_id, key_name)
);
