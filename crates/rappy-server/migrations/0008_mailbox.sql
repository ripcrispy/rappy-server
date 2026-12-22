-- Simple mail sent to an offline player, delivered when they next enter a lobby. Text and name are the client's raw
-- bytes, word filter applied. newserv leaves this as a TODO; the design is ours.
CREATE TABLE mailbox (
    id          INTEGER PRIMARY KEY,
    recipient   INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    sender      INTEGER NOT NULL,
    sender_name BLOB    NOT NULL,
    text        BLOB    NOT NULL,
    sent_at     INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX mailbox_recipient ON mailbox (recipient, id);
