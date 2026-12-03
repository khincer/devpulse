CREATE TABLE project_monitor_history (
    id INTEGER PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    checked_at TEXT NOT NULL,
    record_json TEXT NOT NULL
);

CREATE INDEX project_monitor_history_by_project_and_time
    ON project_monitor_history (project_id, checked_at DESC, id DESC);
