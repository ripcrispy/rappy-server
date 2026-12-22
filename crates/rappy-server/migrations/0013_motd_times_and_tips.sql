-- When a message of the day shows by itself (NULL = no limit), and the tips shown when there is no message.
ALTER TABLE motd ADD COLUMN starts INTEGER;
ALTER TABLE motd ADD COLUMN ends INTEGER;
CREATE TABLE motd_tips (
    id      INTEGER PRIMARY KEY CHECK (id = 1),
    enabled INTEGER NOT NULL,
    text    TEXT    NOT NULL -- one tip per line
);
