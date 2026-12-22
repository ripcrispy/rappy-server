-- GameCube characters as last reported by the client (0x61 player data / 0x98 leave game).
-- Version-tagged and byte-exact: `data` is the first 0x538 bytes of the client's payload (inventory, display data,
-- challenge/battle records) exactly as sent, before any sanitising. The info board, blocked-sender list and auto-reply
-- text that follow in the packet are deliberately not stored. No conversion between client versions happens here.
CREATE TABLE gc_characters (
    id          INTEGER PRIMARY KEY,
    serial      INTEGER NOT NULL REFERENCES gc_licenses(serial) ON DELETE CASCADE,
    -- Character name bytes as sent (up to the first NUL of the 16-byte field). A licence can hold several characters;
    -- two with the same name share one row (documented limit).
    name        BLOB    NOT NULL,
    profile     TEXT    NOT NULL,
    sub_version INTEGER NOT NULL,
    format      INTEGER NOT NULL,
    data        BLOB    NOT NULL,
    first_seen  INTEGER NOT NULL DEFAULT (unixepoch()),
    updated_at  INTEGER NOT NULL DEFAULT (unixepoch()),
    UNIQUE (serial, name)
);
