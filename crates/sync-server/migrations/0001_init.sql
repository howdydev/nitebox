-- Times are Unix seconds.
CREATE TABLE users (
    id BIGSERIAL PRIMARY KEY,
    email TEXT NOT NULL UNIQUE,
    created_at BIGINT NOT NULL
);

CREATE TABLE devices (
    id BIGSERIAL PRIMARY KEY,
    user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    -- X25519 public key (base64) so another device can seal the account key to it.
    public_key TEXT,
    token_hash BYTEA NOT NULL UNIQUE,
    created_at BIGINT NOT NULL,
    last_seen BIGINT NOT NULL
);
CREATE INDEX devices_user ON devices(user_id);

-- End-to-end encrypted data; the server can't read it.
CREATE TABLE blobs (
    user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    version BIGINT NOT NULL,
    data BYTEA NOT NULL,
    updated_at BIGINT NOT NULL,
    PRIMARY KEY (user_id, kind)
);

CREATE TABLE login_codes (
    email TEXT PRIMARY KEY,
    code_hash BYTEA NOT NULL,
    expires_at BIGINT NOT NULL,
    attempts INT NOT NULL DEFAULT 0,
    last_sent BIGINT NOT NULL,
    window_start BIGINT NOT NULL,
    sent_in_window INT NOT NULL
);

CREATE TABLE device_codes (
    device_code_hash BYTEA PRIMARY KEY,
    user_code TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    public_key TEXT,
    expires_at BIGINT NOT NULL,
    approved_user BIGINT REFERENCES users(id) ON DELETE CASCADE,
    sealed_key TEXT
);
