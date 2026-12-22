-- Moderation: timed or permanent bans, mutes, pending kicks, and an audit trail of every admin action.
-- Times are unix seconds; a permanent ban uses year 9999 (253402300799).
ALTER TABLE accounts ADD COLUMN banned_until INTEGER;
ALTER TABLE accounts ADD COLUMN ban_reason TEXT;
ALTER TABLE accounts ADD COLUMN muted_until INTEGER;
-- Set by `moderation kick`; the running server disconnects the account's session and clears it.
ALTER TABLE accounts ADD COLUMN kick_requested INTEGER NOT NULL DEFAULT 0;

CREATE TABLE audit_events (
    id      INTEGER PRIMARY KEY,
    at      INTEGER NOT NULL DEFAULT (unixepoch()),
    actor   TEXT    NOT NULL,
    action  TEXT    NOT NULL,
    target  TEXT    NOT NULL,
    detail  TEXT    NOT NULL DEFAULT ''
);
