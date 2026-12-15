CREATE TABLE agent_project_sharing (
    project_id TEXT PRIMARY KEY NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    generation TEXT NOT NULL UNIQUE
);

-- Existing history remains available locally, but it predates agent consent.
ALTER TABLE project_snapshots ADD COLUMN agent_sharing_generation TEXT;
ALTER TABLE project_monitor_history ADD COLUMN agent_sharing_generation TEXT;

CREATE TRIGGER clear_agent_sharing_on_project_change
    AFTER UPDATE OF root_path, trusted ON projects
    WHEN OLD.root_path <> NEW.root_path OR (OLD.trusted = 1 AND NEW.trusted = 0)
BEGIN
    DELETE FROM agent_project_sharing WHERE project_id = OLD.id;
END;

CREATE TRIGGER stamp_agent_snapshot_generation
    AFTER INSERT ON project_snapshots
BEGIN
    UPDATE project_snapshots SET agent_sharing_generation = sharing.generation
    FROM agent_project_sharing AS sharing
    JOIN projects ON projects.id = sharing.project_id
    WHERE project_snapshots.id = NEW.id AND sharing.project_id = NEW.project_id
        AND projects.trusted = 1;
END;

CREATE TRIGGER stamp_agent_monitor_generation
    AFTER INSERT ON project_monitor_history
BEGIN
    UPDATE project_monitor_history SET agent_sharing_generation = sharing.generation
    FROM agent_project_sharing AS sharing
    JOIN projects ON projects.id = sharing.project_id
    WHERE project_monitor_history.id = NEW.id AND sharing.project_id = NEW.project_id
        AND projects.trusted = 1;
END;
