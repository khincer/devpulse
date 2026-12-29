-- Project-relative, slash-separated paths. The empty path is the project root.
CREATE TABLE terraform_directories (
    project_id TEXT PRIMARY KEY NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    directory TEXT NOT NULL
);
-- NULL marks previews from before directories could be chosen; those always used the project root.
ALTER TABLE terraform_runs ADD COLUMN working_directory TEXT;
