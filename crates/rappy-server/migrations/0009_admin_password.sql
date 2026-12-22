-- The web admin console's password (one row), as an Argon2id verifier. Set with `rappy-server admin set-password`.
CREATE TABLE admin_password (
    id      INTEGER PRIMARY KEY CHECK (id = 1),
    hash    TEXT    NOT NULL,
    set_at  INTEGER NOT NULL DEFAULT (unixepoch())
);
