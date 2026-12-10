-- Which chat platform a bot is for ('telegram' / 'discord', '' = not chosen).
-- A label only: shown as an icon, changes nothing on the server.
ALTER TABLE sites ADD COLUMN bot_platform TEXT NOT NULL DEFAULT '';
