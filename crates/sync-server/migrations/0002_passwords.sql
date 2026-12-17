-- Email + password accounts. The app stretches the password (Argon2id) and
-- sends only the derived auth key; the server stores a salted hash of it.
-- The part of the stretched password that unlocks the encryption key never
-- leaves the device.
ALTER TABLE users ADD COLUMN auth_salt BYTEA;
ALTER TABLE users ADD COLUMN auth_hash BYTEA;
ALTER TABLE users ADD COLUMN failed_logins INT NOT NULL DEFAULT 0;
ALTER TABLE users ADD COLUMN locked_until BIGINT NOT NULL DEFAULT 0;
