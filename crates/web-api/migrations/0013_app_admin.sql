-- Password reset command for a Node.js / Python app's own admin users.
ALTER TABLE sites ADD COLUMN admin_reset_cmd TEXT NOT NULL DEFAULT '';
