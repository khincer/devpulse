ALTER TABLE session_grants ADD COLUMN disclosure_version INTEGER NOT NULL DEFAULT 0;
CREATE TABLE session_approval_details(
  approval_id TEXT PRIMARY KEY REFERENCES session_approvals(id) ON DELETE CASCADE,
  payload TEXT NOT NULL
);
CREATE TRIGGER drop_answered_approval_detail AFTER UPDATE OF payload ON session_approvals
WHEN json_extract(NEW.payload,'$.state')<>'pending'
BEGIN DELETE FROM session_approval_details WHERE approval_id=NEW.id; END;
