-- Simple-mail auto-reply, as the player's client last reported it (0x61/0x98), so mail to an offline player can be
-- answered (newserv keeps the same per account). NULL auto_reply = none. Both are the client's raw bytes.
ALTER TABLE accounts ADD COLUMN last_character_name BLOB;
ALTER TABLE accounts ADD COLUMN auto_reply BLOB;
