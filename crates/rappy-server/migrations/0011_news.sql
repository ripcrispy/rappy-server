-- News posts written in the admin console, shown on the public site.
CREATE TABLE news (
    id   INTEGER PRIMARY KEY,
    at   INTEGER NOT NULL DEFAULT (unixepoch()),
    text TEXT    NOT NULL
);
