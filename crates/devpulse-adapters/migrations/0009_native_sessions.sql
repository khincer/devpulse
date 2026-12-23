CREATE TABLE session_grants(project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,generation TEXT NOT NULL,root TEXT NOT NULL);
CREATE TABLE coding_sessions(id TEXT PRIMARY KEY,project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,payload TEXT NOT NULL,UNIQUE(project_id,id));
CREATE UNIQUE INDEX tasks_project_identity ON project_tasks(project_id,id);
CREATE TABLE task_session_links(task_id TEXT NOT NULL,session_id TEXT NOT NULL,project_id TEXT NOT NULL,PRIMARY KEY(task_id,session_id),FOREIGN KEY(project_id,task_id) REFERENCES project_tasks(project_id,id) ON DELETE CASCADE,FOREIGN KEY(project_id,session_id) REFERENCES coding_sessions(project_id,id) ON DELETE CASCADE);
CREATE TABLE session_commands(id TEXT PRIMARY KEY,session_id TEXT NOT NULL REFERENCES coding_sessions(id) ON DELETE CASCADE,key TEXT NOT NULL UNIQUE,fingerprint TEXT NOT NULL,payload TEXT NOT NULL);
CREATE TABLE session_events(seq INTEGER PRIMARY KEY AUTOINCREMENT,id TEXT NOT NULL UNIQUE,session_id TEXT NOT NULL REFERENCES coding_sessions(id) ON DELETE CASCADE,payload TEXT NOT NULL);
CREATE INDEX session_commands_by_session ON session_commands(session_id);
CREATE INDEX session_events_by_session ON session_events(session_id,seq);
CREATE TABLE session_approvals(id TEXT PRIMARY KEY,session_id TEXT NOT NULL REFERENCES coding_sessions(id) ON DELETE CASCADE,payload TEXT NOT NULL);
CREATE TABLE session_log_identity(id TEXT PRIMARY KEY);
INSERT INTO session_log_identity VALUES(lower(hex(randomblob(16))));
CREATE TRIGGER revoke_session_grant AFTER UPDATE OF root_path,trusted ON projects WHEN OLD.root_path<>NEW.root_path OR NEW.trusted=0 BEGIN DELETE FROM session_grants WHERE project_id=OLD.id; UPDATE session_approvals SET payload=json_set(payload,'$.state','unavailable') WHERE session_id IN (SELECT id FROM coding_sessions WHERE project_id=OLD.id) AND json_extract(payload,'$.state')='pending'; END;

CREATE UNIQUE INDEX session_permission_identity ON session_approvals(session_id,json_extract(payload,'$.run_id'),json_extract(payload,'$.provider_request_id'));
