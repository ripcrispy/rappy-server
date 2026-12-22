-- Rappy-managed accounts (the central identity; see docs/architecture/OVERVIEW.md).
-- Client identities (GC serial/access key etc.) and credentials arrive with the
-- Phase 2 login slice, once their storage model is settled.
CREATE TABLE accounts (
    id          INTEGER PRIMARY KEY,
    username    TEXT    NOT NULL UNIQUE COLLATE NOCASE,
    status      TEXT    NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'suspended', 'disabled')),
    created_at  INTEGER NOT NULL DEFAULT (unixepoch())
);
