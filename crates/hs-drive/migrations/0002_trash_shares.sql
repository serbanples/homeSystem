-- Trash and share links. `owner` is the user whose home space an item is in,
-- NULL for the shared space.

CREATE TABLE trash (
    id            BLOB PRIMARY KEY NOT NULL,   -- also the name under <storage>/trash/
    space         TEXT NOT NULL CHECK (space IN ('home', 'shared')),
    owner         BLOB,
    original_path TEXT NOT NULL,
    kind          TEXT NOT NULL CHECK (kind IN ('file', 'folder')),
    size          INTEGER NOT NULL,
    deleted_by    BLOB NOT NULL,
    deleted_at    INTEGER NOT NULL
) STRICT;

CREATE INDEX trash_space ON trash(space, owner, id);
CREATE INDEX trash_deleted_at ON trash(deleted_at);

CREATE TABLE shares (
    id          BLOB PRIMARY KEY NOT NULL,
    -- 128-bit random, base64url. Kept in clear so owners can copy the link again.
    token       TEXT NOT NULL UNIQUE,
    created_by  BLOB NOT NULL,
    space       TEXT NOT NULL CHECK (space IN ('home', 'shared')),
    owner       BLOB,
    path        TEXT NOT NULL,
    kind        TEXT NOT NULL CHECK (kind IN ('file', 'folder')),
    created_at  INTEGER NOT NULL,
    expires_at  INTEGER
) STRICT;

CREATE INDEX shares_created_by ON shares(created_by, id);
CREATE INDEX shares_location ON shares(space, owner, path);
