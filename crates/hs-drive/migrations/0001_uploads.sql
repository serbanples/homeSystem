-- Resumable (tus) uploads in progress. Ids are UUIDv7 BLOBs; times are unix seconds.
-- The bytes live in <storage root>/uploads/<id>; `committed` is how many of them
-- are durably written (fsynced) and is the offset clients resume from.

CREATE TABLE uploads (
    id          BLOB PRIMARY KEY NOT NULL,
    user_id     BLOB NOT NULL,
    space       TEXT NOT NULL CHECK (space IN ('home', 'shared')),
    path        TEXT NOT NULL,
    overwrite   INTEGER NOT NULL,
    length      INTEGER NOT NULL CHECK (length >= 0),
    committed   INTEGER NOT NULL DEFAULT 0 CHECK (committed >= 0 AND committed <= length),
    created_at  INTEGER NOT NULL,
    expires_at  INTEGER NOT NULL
) STRICT;

CREATE INDEX uploads_expires ON uploads(expires_at);
