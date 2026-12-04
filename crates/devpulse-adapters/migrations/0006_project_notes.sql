CREATE TABLE project_notes (
    project_id TEXT PRIMARY KEY NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    note TEXT NOT NULL
);
