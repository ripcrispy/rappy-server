-- What happened to players' items in teams (`item_moves`), for the admin console. Old rows are deleted.
CREATE TABLE item_moves (
    id         INTEGER PRIMARY KEY,
    at         INTEGER NOT NULL,
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    -- Character, team and floor names for display at the time.
    name       TEXT    NOT NULL,
    team       TEXT    NOT NULL,
    place      TEXT    NOT NULL,
    -- "Picked up", "Dropped" ... as shown.
    what       TEXT    NOT NULL,
    -- The 20 bytes of the item; NULL when the row is not about one item.
    item       BLOB,
    note       TEXT    NOT NULL
);
CREATE INDEX item_moves_account ON item_moves(account_id);
CREATE INDEX item_moves_at ON item_moves(at);
