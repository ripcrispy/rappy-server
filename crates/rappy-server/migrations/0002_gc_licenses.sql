-- GameCube licences linked to Rappy accounts.
-- serial: the 8-hex-digit serial the client sends in 0xDB/0x9E, as an integer (newserv convention).
-- access_key_hash: Argon2id PHC string; the key itself is never stored (it arrives in the 0xDB body,
-- so a verifier is enough — docs/research/OPEN_QUESTIONS_AND_RISKS.md Q4).
CREATE TABLE gc_licenses (
    serial           INTEGER PRIMARY KEY CHECK (serial > 0 AND serial <= 4294967295),
    account_id       INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    access_key_hash  TEXT    NOT NULL,
    created_at       INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX gc_licenses_account ON gc_licenses(account_id);
