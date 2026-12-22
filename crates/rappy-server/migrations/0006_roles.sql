-- Account roles: moderators may use the in-game moderation chat commands ($kick, $mute, $ban, $ann, ...).
-- Operators keep full control through the CLI; there is no in-game admin role.
ALTER TABLE accounts ADD COLUMN role TEXT NOT NULL DEFAULT 'player' CHECK (role IN ('player', 'moderator'));
