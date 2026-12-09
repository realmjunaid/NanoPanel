-- The name the owner typed ("My Telegram Bot"). `name` stays the short,
-- strict identifier used for the Linux user, folder and services.
ALTER TABLE sites ADD COLUMN display_name TEXT NOT NULL DEFAULT '';
