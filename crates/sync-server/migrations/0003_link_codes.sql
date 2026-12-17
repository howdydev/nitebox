-- "Sign in a TV": a signed-in device makes a short one-time code; the TV
-- types it, sends a fresh public key, and the signed-in device seals the
-- account key to that key. Replaces the unused TV-shows-a-code flow.
DROP TABLE device_codes;

CREATE TABLE link_codes (
    code_hash BYTEA PRIMARY KEY,
    user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    expires_at BIGINT NOT NULL,
    claim_hash BYTEA,
    device_name TEXT,
    public_key TEXT,
    sealed_key TEXT
);
CREATE INDEX link_codes_user ON link_codes(user_id);

-- Wrong codes per client address, to stop guessing.
CREATE TABLE claim_fails (
    ip TEXT PRIMARY KEY,
    window_start BIGINT NOT NULL,
    fails INT NOT NULL
);
