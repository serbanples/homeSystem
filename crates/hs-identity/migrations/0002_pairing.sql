-- Device pairing (QR / code sign-in), plus how each session was signed in.

CREATE TABLE pairings (
    id           BLOB PRIMARY KEY NOT NULL,
    -- SHA-256 of the device's secret (the secret half of `pairingId`).
    secret_hash  BLOB NOT NULL,
    -- Normalised user code: 8 characters, no dash.
    code         TEXT NOT NULL UNIQUE,
    device_name  TEXT NOT NULL,
    status       TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'approved', 'denied')),
    -- Set on approval: the device signs in as this user.
    user_id      BLOB REFERENCES users(id) ON DELETE CASCADE,
    created_at   INTEGER NOT NULL,
    expires_at   INTEGER NOT NULL
) STRICT;

CREATE INDEX pairings_expires ON pairings(expires_at);

ALTER TABLE sessions ADD COLUMN sign_in_method TEXT NOT NULL DEFAULT 'password'
    CHECK (sign_in_method IN ('password', 'pairing'));
