ALTER TABLE terraform_runs ADD COLUMN preview_metadata INTEGER CHECK (preview_metadata = 1);
ALTER TABLE terraform_runs ADD COLUMN add_count INTEGER CHECK (add_count BETWEEN 0 AND 4294967295);
ALTER TABLE terraform_runs ADD COLUMN change_count INTEGER CHECK (change_count BETWEEN 0 AND 4294967295);
ALTER TABLE terraform_runs ADD COLUMN remove_count INTEGER CHECK (remove_count BETWEEN 0 AND 4294967295);
ALTER TABLE terraform_runs ADD COLUMN import_count INTEGER CHECK (import_count BETWEEN 0 AND 4294967295);
