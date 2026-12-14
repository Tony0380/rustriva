-- Independent import destination. A database holds exactly one regular profile.
PRAGMA application_id = 0x5256494d;
PRAGMA user_version = 1;

CREATE TABLE destination (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    profile BLOB NOT NULL CHECK (length(profile) = 16 AND profile <> zeroblob(16)),
    identity BLOB NOT NULL CHECK (length(identity) = 16 AND identity <> zeroblob(16)),
    revision INTEGER NOT NULL CHECK (revision >= 0)
) STRICT;

-- Each batch has a single source. The immutable request and receipt outlive
-- removal of all its imported content, so retries cannot recreate an undo.
CREATE TABLE batches (
    batch BLOB PRIMARY KEY CHECK (length(batch) = 16 AND batch <> zeroblob(16)),
    source BLOB NOT NULL CHECK (length(source) = 16 AND source <> zeroblob(16)),
    input BLOB NOT NULL CHECK (length(input) = 32),
    fingerprint BLOB NOT NULL CHECK (length(fingerprint) = 32),
    allow_copy INTEGER NOT NULL CHECK (allow_copy IN (0, 1)),
    revision INTEGER NOT NULL UNIQUE CHECK (revision > 0),
    undone INTEGER UNIQUE CHECK (undone > revision),
    counts BLOB NOT NULL,
    original BLOB NOT NULL CHECK (length(original) = 32),
    seal BLOB NOT NULL CHECK (length(seal) = 32)
) STRICT;

CREATE INDEX active_copies ON batches(source, input) WHERE undone IS NULL;

-- Only the content rows carry source values. Source paths and display order
-- have separate keys. Excluded slots occupy the same namespace as favorites.
CREATE TABLE objects (
    batch BLOB NOT NULL REFERENCES batches(batch),
    kind INTEGER NOT NULL CHECK (kind BETWEEN 0 AND 4),
    position INTEGER NOT NULL CHECK (position >= 0),
    path BLOB NOT NULL,
    id BLOB UNIQUE,
    owner BLOB,
    group_id BLOB,
    payload BLOB NOT NULL,
    PRIMARY KEY (batch, kind, position),
    UNIQUE (batch, id),
    CHECK ((kind = 4 AND id IS NULL) OR
           (kind <> 4 AND id IS NOT NULL AND length(id) = 16)),
    FOREIGN KEY (batch, owner) REFERENCES objects(batch, id) DEFERRABLE INITIALLY DEFERRED,
    FOREIGN KEY (batch, group_id) REFERENCES objects(batch, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;
CREATE UNIQUE INDEX occurrences ON objects(batch, CASE WHEN kind = 4 THEN 0 ELSE kind END, path);
CREATE INDEX object_owners ON objects(batch, owner);
CREATE INDEX object_groups ON objects(batch, group_id);

-- Append-only history. Every edit marks its object as touched, even when a
-- later edit recreates its original title. External dependents block undo.
CREATE TABLE changes (
    revision INTEGER PRIMARY KEY CHECK (revision > 0),
    batch BLOB NOT NULL REFERENCES batches(batch),
    kind TEXT NOT NULL CHECK (kind IN ('apply', 'edit', 'depend', 'undo')),
    target BLOB,
    digest BLOB NOT NULL CHECK (length(digest) = 32),
    CHECK ((kind IN ('edit', 'depend') AND target IS NOT NULL) OR
           (kind IN ('apply', 'undo') AND target IS NULL)),
    FOREIGN KEY (batch, target) REFERENCES objects(batch, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;
CREATE INDEX batch_changes ON changes(batch, revision);
CREATE INDEX dependents ON changes(batch, target);
