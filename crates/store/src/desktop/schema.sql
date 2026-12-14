-- Dedicated regular desktop. No engine identifiers, sessions or navigation log.
PRAGMA application_id = 0x52564453;
PRAGMA user_version = 3;

CREATE TABLE profile (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    id BLOB UNIQUE NOT NULL CHECK (length(id) = 16 AND id <> zeroblob(16)),
    identity BLOB NOT NULL CHECK (length(identity) = 16 AND identity <> zeroblob(16)),
    revision INTEGER NOT NULL CHECK (revision >= 0),
    high_water INTEGER NOT NULL CHECK (high_water BETWEEN 0 AND 4294967295),
    active INTEGER,
    history BLOB NOT NULL CHECK (length(history) = 32),
    CHECK ((revision = 0 AND active IS NULL AND high_water = 0) OR
           (revision > 0 AND active IS NOT NULL AND active BETWEEN 1 AND high_water)),
    FOREIGN KEY (id, active) REFERENCES windows(profile, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE receipts (
    profile BLOB NOT NULL REFERENCES profile(id),
    intent BLOB NOT NULL CHECK (length(intent) = 16 AND intent <> zeroblob(16)),
    revision INTEGER UNIQUE NOT NULL CHECK (revision > 0),
    request BLOB NOT NULL CHECK (length(request) = 32),
    PRIMARY KEY (profile, intent)
) STRICT;

-- Each selection refers to a member by ID, even when two addresses match.
CREATE TABLE windows (
    profile BLOB NOT NULL REFERENCES profile(id),
    id INTEGER NOT NULL CHECK (id BETWEEN 1 AND 4294967295),
    position INTEGER NOT NULL CHECK (position BETWEEN 0 AND 7),
    issued INTEGER NOT NULL CHECK (issued BETWEEN 2 AND 4294967295),
    language TEXT NOT NULL CHECK (language IN ('en', 'it')),
    compact INTEGER NOT NULL CHECK (compact IN (0, 1)),
    active INTEGER NOT NULL,
    PRIMARY KEY (profile, id),
    UNIQUE (profile, position),
    FOREIGN KEY (profile, id, active) REFERENCES workspaces(profile, window_id, id)
        DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE workspaces (
    profile BLOB NOT NULL,
    window_id INTEGER NOT NULL,
    id INTEGER NOT NULL CHECK (id BETWEEN 1 AND 4294967295),
    position INTEGER NOT NULL CHECK (position BETWEEN 0 AND 15),
    name TEXT NOT NULL CHECK (length(CAST(name AS BLOB)) BETWEEN 1 AND 160),
    selected INTEGER NOT NULL,
    PRIMARY KEY (profile, window_id, id),
    UNIQUE (profile, window_id, position),
    FOREIGN KEY (profile, window_id) REFERENCES windows(profile, id),
    FOREIGN KEY (profile, window_id, id, selected) REFERENCES tabs(profile, window_id, workspace, id)
        DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE tab_groups (
    profile BLOB NOT NULL,
    window_id INTEGER NOT NULL,
    workspace INTEGER NOT NULL,
    id INTEGER NOT NULL CHECK (id BETWEEN 1 AND 4294967295),
    position INTEGER NOT NULL CHECK (position BETWEEN 0 AND 127),
    name TEXT NOT NULL CHECK (length(CAST(name AS BLOB)) BETWEEN 1 AND 160),
    color TEXT NOT NULL CHECK (color IN ('blue','red','green','yellow','purple','orange','grey')),
    collapsed INTEGER NOT NULL CHECK (collapsed IN (0, 1)),
    PRIMARY KEY (profile, window_id, id),
    UNIQUE (profile, window_id, workspace, id),
    UNIQUE (profile, window_id, workspace, position),
    FOREIGN KEY (profile, window_id, workspace) REFERENCES workspaces(profile, window_id, id)
) STRICT;

CREATE TABLE tabs (
    profile BLOB NOT NULL,
    window_id INTEGER NOT NULL,
    workspace INTEGER NOT NULL,
    id INTEGER NOT NULL CHECK (id BETWEEN 1 AND 4294967295),
    position INTEGER NOT NULL CHECK (position BETWEEN 0 AND 127),
    address TEXT CHECK (length(CAST(address AS BLOB)) BETWEEN 1 AND 4096),
    pinned INTEGER NOT NULL CHECK (pinned IN (0, 1) AND (pinned = 0 OR group_id IS NULL)),
    group_id INTEGER,
    PRIMARY KEY (profile, window_id, id),
    UNIQUE (profile, window_id, workspace, id),
    UNIQUE (profile, window_id, workspace, position),
    FOREIGN KEY (profile, window_id, workspace) REFERENCES workspaces(profile, window_id, id),
    FOREIGN KEY (profile, window_id, workspace, group_id)
        REFERENCES tab_groups(profile, window_id, workspace, id)
) STRICT;
