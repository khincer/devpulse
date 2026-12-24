-- Consent now names its provider. Everything granted before was for the simulation ('fake').
DROP TRIGGER revoke_session_grant;
ALTER TABLE session_grants RENAME TO session_grants_v9;
CREATE TABLE session_grants(project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,provider TEXT NOT NULL,generation TEXT NOT NULL,root TEXT NOT NULL,PRIMARY KEY(project_id,provider));
INSERT INTO session_grants SELECT project_id,'fake',generation,root FROM session_grants_v9;
DROP TABLE session_grants_v9;
CREATE TRIGGER revoke_session_grant AFTER UPDATE OF root_path,trusted ON projects WHEN OLD.root_path<>NEW.root_path OR NEW.trusted=0 BEGIN DELETE FROM session_grants WHERE project_id=OLD.id; UPDATE session_approvals SET payload=json_set(payload,'$.state','unavailable') WHERE session_id IN (SELECT id FROM coding_sessions WHERE project_id=OLD.id) AND json_extract(payload,'$.state')='pending'; END;
