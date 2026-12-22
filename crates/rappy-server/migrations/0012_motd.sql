-- Messages of the day written in the admin console. At most one is active: players see it after login.
CREATE TABLE motd (
    id     INTEGER PRIMARY KEY,
    kind   TEXT    NOT NULL,
    text   TEXT    NOT NULL UNIQUE,
    at     INTEGER NOT NULL DEFAULT (unixepoch()), -- last put up
    active INTEGER NOT NULL DEFAULT 0
);
