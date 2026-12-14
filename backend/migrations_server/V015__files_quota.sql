-- Files (issue #79): an administrator's quota for one user, in MB, in place
-- of FILES_QUOTA_MB. NULL: the server's default.
ALTER TABLE users ADD COLUMN files_quota_mb INTEGER;
