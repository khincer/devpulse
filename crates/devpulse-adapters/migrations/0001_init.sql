CREATE TABLE projects (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    root_path TEXT NOT NULL UNIQUE,
    trusted INTEGER NOT NULL DEFAULT 0 CHECK (trusted IN (0, 1))
);

CREATE TABLE project_snapshots (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    captured_at TEXT NOT NULL,
    git_json TEXT NOT NULL
);

CREATE INDEX project_snapshots_by_project_and_time
    ON project_snapshots (project_id, captured_at DESC);

