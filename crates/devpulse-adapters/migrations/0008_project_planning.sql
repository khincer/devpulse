CREATE TABLE project_milestones(id TEXT PRIMARY KEY,project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,revision INTEGER NOT NULL CHECK(revision > 0),payload TEXT NOT NULL, UNIQUE(project_id,id));
CREATE TABLE project_tasks(id TEXT PRIMARY KEY,project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE, milestone_id TEXT, revision INTEGER NOT NULL CHECK(revision > 0),payload TEXT NOT NULL, FOREIGN KEY(project_id,milestone_id) REFERENCES project_milestones(project_id,id));
CREATE TABLE task_reminders(task_id TEXT PRIMARY KEY REFERENCES project_tasks(id) ON DELETE CASCADE,revision INTEGER NOT NULL CHECK(revision > 0),at TEXT);
CREATE INDEX reminder_due ON task_reminders(at);
CREATE TABLE reminder_occurrences(id TEXT PRIMARY KEY,task_id TEXT NOT NULL REFERENCES project_tasks(id) ON DELETE CASCADE,revision INTEGER NOT NULL CHECK(revision > 0),payload TEXT NOT NULL,acknowledged INTEGER NOT NULL DEFAULT 0 CHECK(acknowledged IN(0,1)),UNIQUE(task_id,revision));

CREATE INDEX tasks_by_project ON project_tasks(project_id);
CREATE INDEX milestones_by_project ON project_milestones(project_id);

