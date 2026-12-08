-- Resource limits per project (ResourceLimits as JSON). NULL = defaults for the type.
ALTER TABLE sites ADD COLUMN limits_json TEXT;
