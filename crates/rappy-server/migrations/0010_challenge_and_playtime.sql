-- Challenge stages finished on this server, with everyone who was in the team at that moment.
CREATE TABLE challenge_runs (
    id             INTEGER PRIMARY KEY,
    -- Ep I 51-59 (1c1-1c9), Ep II 61-65 (2c1-2c5), as in the quest index.
    stage          INTEGER NOT NULL,
    -- The time the game reported, and how long the stage ran on the server's clock.
    seconds        INTEGER NOT NULL,
    server_seconds INTEGER NOT NULL,
    at             INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX challenge_runs_stage ON challenge_runs(stage, seconds);
CREATE TABLE challenge_run_players (
    run_id     INTEGER NOT NULL REFERENCES challenge_runs(id) ON DELETE CASCADE,
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    -- Character name for display at the time.
    name       TEXT    NOT NULL,
    PRIMARY KEY (run_id, account_id)
);
-- Time a character has been online here, in seconds.
ALTER TABLE gc_characters ADD COLUMN play_seconds INTEGER NOT NULL DEFAULT 0;
