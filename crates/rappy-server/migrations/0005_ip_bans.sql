-- IP/network bans. `network` is canonical "address/prefix" (host bits zero), e.g. "203.0.113.0/24" or "2001:db8::/48".
-- `until` is unix seconds; a permanent ban uses year 9999 (253402300799), as for account bans.
CREATE TABLE ip_bans (
    network    TEXT    PRIMARY KEY,
    until      INTEGER NOT NULL,
    reason     TEXT    NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL DEFAULT (unixepoch())
);
