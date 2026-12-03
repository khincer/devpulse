ALTER TABLE deployments ADD COLUMN title TEXT NOT NULL DEFAULT '';
ALTER TABLE deployments ADD COLUMN environment TEXT;
ALTER TABLE deployments ADD COLUMN revision TEXT;
ALTER TABLE deployments ADD COLUMN url TEXT;
