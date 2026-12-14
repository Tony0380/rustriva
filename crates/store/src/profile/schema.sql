-- Both initial installation and v1 migration run inside an exclusive transaction.
-- Publish user_version only after reconstructing the new rows through CORE.
ALTER TABLE profile DROP COLUMN payload;
ALTER TABLE receipts ADD COLUMN command TEXT NOT NULL DEFAULT 'legacy'
    CHECK (command IN ('legacy','create','rename','open','show','new_tab','select','pin',
                       'move','close_tab','close_window','close_workspace','delete')
           AND (command = 'legacy' OR length(request) = 32));
CREATE UNIQUE INDEX receipt_revision ON receipts(profile, revision);

CREATE TABLE workspaces (
    profile BLOB NOT NULL REFERENCES profile(id),
    id BLOB NOT NULL CHECK (length(id) = 16 AND id != zeroblob(16)),
    position INTEGER NOT NULL CHECK (position >= 0),
    name TEXT NOT NULL,
    color TEXT NOT NULL,
    PRIMARY KEY (profile, id),
    UNIQUE (profile, position)
) STRICT;

-- A layout is a saved window. A live slot is never stored. Selection references
-- one tab of this very window, even while the selected group is collapsed.
CREATE TABLE layouts (
    profile BLOB NOT NULL REFERENCES profile(id),
    id BLOB NOT NULL CHECK (length(id) = 16 AND id != zeroblob(16)),
    position INTEGER NOT NULL CHECK (position >= 0),
    workspace BLOB,
    selected BLOB,
    PRIMARY KEY (profile, id),
    UNIQUE (profile, position),
    FOREIGN KEY (profile, workspace) REFERENCES workspaces(profile, id),
    FOREIGN KEY (profile, id, selected) REFERENCES tabs(profile, layout, id)
        DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE tab_groups (
    profile BLOB NOT NULL,
    id BLOB NOT NULL CHECK (length(id) = 16 AND id != zeroblob(16)),
    layout BLOB NOT NULL,
    position INTEGER NOT NULL CHECK (position >= 0),
    title TEXT NOT NULL,
    color TEXT NOT NULL,
    collapsed INTEGER NOT NULL CHECK (collapsed IN (0, 1)),
    PRIMARY KEY (profile, id),
    UNIQUE (profile, layout, id),
    UNIQUE (profile, layout, position),
    FOREIGN KEY (profile, layout) REFERENCES layouts(profile, id)
) STRICT;

CREATE TABLE tabs (
    profile BLOB NOT NULL,
    id BLOB NOT NULL CHECK (length(id) = 16 AND id != zeroblob(16)),
    layout BLOB NOT NULL,
    position INTEGER NOT NULL CHECK (position >= 0),
    title TEXT NOT NULL,
    address TEXT,
    pinned INTEGER NOT NULL CHECK (pinned IN (0, 1) AND (pinned = 0 OR group_id IS NULL)),
    group_id BLOB,
    PRIMARY KEY (profile, id),
    UNIQUE (profile, layout, id),
    UNIQUE (profile, layout, position),
    FOREIGN KEY (profile, layout) REFERENCES layouts(profile, id),
    FOREIGN KEY (profile, layout, group_id) REFERENCES tab_groups(profile, layout, id)
) STRICT;

CREATE TABLE tombstones (
    profile BLOB NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('workspace', 'layout', 'group', 'tab')),
    id BLOB NOT NULL CHECK (length(id) = 16 AND id != zeroblob(16)),
    revision INTEGER NOT NULL,
    PRIMARY KEY (profile, kind, id),
    FOREIGN KEY (profile, revision) REFERENCES receipts(profile, revision)
) STRICT;

CREATE TABLE recovery (
    profile BLOB PRIMARY KEY REFERENCES profile(id),
    language TEXT NOT NULL CHECK (language IN ('en', 'it')),
    active_layout BLOB,
    legacy_issued INTEGER NOT NULL CHECK (legacy_issued BETWEEN 0 AND 4294967295),
    checksum BLOB NOT NULL CHECK (length(checksum) = 32),
    FOREIGN KEY (profile, active_layout) REFERENCES layouts(profile, id)
        DEFERRABLE INITIALLY DEFERRED
) STRICT;
