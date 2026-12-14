use super::{Recovered, StoreError, StoreError::RecoveryRequired};
use rusqlite::{Connection, Row, params, types::ValueRef};
use rustriva_core::{
    WebAddress, WorkspaceLabel,
    identity::{GroupId, LayoutId, LayoutRef, ProfileId, Scope, TabId, WorkspaceId},
    reducer::{Graph, Group, Layout, Retired, Snapshot, Tab, Workspace},
};
use sha2::{Digest, Sha256};

type Id = [u8; 16];

fn read_id<T>(id: Id, new: fn(u128) -> Option<T>) -> Result<T, StoreError> {
    new(u128::from_be_bytes(id)).ok_or(RecoveryRequired)
}

fn optional_id<T>(id: Option<Id>, new: fn(u128) -> Option<T>) -> Result<Option<T>, StoreError> {
    id.map(|id| read_id(id, new)).transpose()
}

fn check_position(row: &Row<'_>, expected: usize) -> Result<(), StoreError> {
    if row.get::<_, usize>(0)? != expected {
        return Err(RecoveryRequired);
    }
    Ok(())
}

pub(super) fn address(raw: &str) -> Result<WebAddress, StoreError> {
    WebAddress::parse(raw)
        .filter(|url| url.as_str() == raw)
        .ok_or(RecoveryRequired)
}

fn read_retired(db: &Connection, profile: Id) -> Result<Retired, StoreError> {
    let mut retired = Retired::default();
    let mut stmt = db.prepare("SELECT kind, id FROM tombstones WHERE profile = ?1")?;
    let mut rows = stmt.query([profile])?;
    while let Some(row) = rows.next()? {
        let id = row.get(1)?;
        match row.get::<_, String>(0)?.as_str() {
            "workspace" => retired.workspaces.insert(read_id(id, WorkspaceId::new)?),
            "layout" => retired.layouts.insert(read_id(id, LayoutId::new)?),
            "group" => retired.groups.insert(read_id(id, GroupId::new)?),
            "tab" => retired.tabs.insert(read_id(id, TabId::new)?),
            _ => return Err(RecoveryRequired),
        };
    }
    Ok(retired)
}

pub(crate) fn recover(db: &Connection, profile: u128) -> Result<Recovered, StoreError> {
    let id = profile.to_be_bytes();
    let profile = ProfileId::new(profile).ok_or(RecoveryRequired)?;
    let (revision, language, active, legacy_issued, checksum): (_, _, Option<Id>, _, [u8; 32]) = db
        .query_row(
            "SELECT p.revision, r.language, r.active_layout, r.legacy_issued, r.checksum
             FROM profile p JOIN recovery r ON p.id = r.profile WHERE p.id = ?1",
            [id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )?;
    if checksum != state_checksum(db)? {
        return Err(RecoveryRequired);
    }

    let mut recent = Vec::new();
    let mut workspaces = db.prepare(
        "SELECT position, id, name, color FROM workspaces WHERE profile = ?1 ORDER BY position",
    )?;
    let mut rows = workspaces.query([id])?;
    while let Some(row) = rows.next()? {
        check_position(row, recent.len())?;
        recent.push(Workspace {
            id: read_id(row.get(1)?, WorkspaceId::new)?,
            label: WorkspaceLabel {
                name: row.get(2)?,
                color: row.get(3)?,
            },
        });
    }

    let mut windows = db.prepare(
        "SELECT position, id, workspace, selected FROM layouts WHERE profile = ?1 ORDER BY position",
    )?;
    let mut group_query = db.prepare(
        "SELECT position, id, title, color, collapsed FROM tab_groups
         WHERE profile = ?1 AND layout = ?2 ORDER BY position",
    )?;
    let mut tab_query = db.prepare(
        "SELECT position, id, title, address, pinned, group_id FROM tabs
         WHERE profile = ?1 AND layout = ?2 ORDER BY position",
    )?;
    let mut layouts = Vec::new();
    let mut rows = windows.query([id])?;
    while let Some(row) = rows.next()? {
        check_position(row, layouts.len())?;
        let window: Id = row.get(1)?;
        let mut groups = Vec::new();
        let mut children = group_query.query([id, window])?;
        while let Some(child) = children.next()? {
            check_position(child, groups.len())?;
            groups.push(Group {
                id: read_id(child.get(1)?, GroupId::new)?,
                title: child.get(2)?,
                color: child.get(3)?,
                collapsed: child.get(4)?,
            });
        }
        let mut tabs = Vec::new();
        let mut children = tab_query.query([id, window])?;
        while let Some(child) = children.next()? {
            check_position(child, tabs.len())?;
            let raw: Option<String> = child.get(3)?;
            tabs.push(Tab {
                id: read_id(child.get(1)?, TabId::new)?,
                title: child.get(2)?,
                address: raw.as_deref().map(address).transpose()?,
                pinned: child.get(4)?,
                group: optional_id(child.get(5)?, GroupId::new)?,
            });
        }
        layouts.push(Layout {
            target: LayoutRef {
                scope: Scope::Profile(profile),
                workspace: optional_id(row.get(2)?, WorkspaceId::new)?,
                layout: read_id(window, LayoutId::new)?,
            },
            selected: optional_id(row.get(3)?, TabId::new)?,
            groups,
            tabs,
        });
    }
    let data = Snapshot {
        profile,
        revision,
        recent,
        layouts,
        retired: read_retired(db, id)?,
    };
    Ok(Recovered {
        graph: Graph::restore(data).map_err(|_| RecoveryRequired)?,
        active_layout: optional_id(active, LayoutId::new)?,
        language,
        legacy_issued,
    })
}

pub(super) fn one(count: usize) -> Result<(), StoreError> {
    if count == 1 {
        Ok(())
    } else {
        Err(RecoveryRequired)
    }
}

// Replace only the live projection. The reducer carries retired IDs forward.
// Append new tombstones without changing the original deletion revision.
pub(super) fn save(
    db: &Connection,
    data: &Snapshot,
    active: Option<LayoutId>,
    previous: &Retired,
) -> Result<(), StoreError> {
    let profile = data.profile.get().to_be_bytes();
    for sql in [
        "DELETE FROM tabs WHERE profile = ?1",
        "DELETE FROM tab_groups WHERE profile = ?1",
        "DELETE FROM layouts WHERE profile = ?1",
        "DELETE FROM workspaces WHERE profile = ?1",
    ] {
        db.execute(sql, [profile])?;
    }
    let mut workspace = db.prepare("INSERT INTO workspaces VALUES (?1, ?2, ?3, ?4, ?5)")?;
    for (index, item) in data.recent.iter().enumerate() {
        one(workspace.execute(params![
            profile,
            item.id.get().to_be_bytes(),
            index,
            item.label.name,
            item.label.color
        ])?)?;
    }
    let mut layout = db.prepare("INSERT INTO layouts VALUES (?1, ?2, ?3, ?4, ?5)")?;
    let mut group = db.prepare("INSERT INTO tab_groups VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)")?;
    let mut tab = db.prepare("INSERT INTO tabs VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)")?;
    for (index, item) in data.layouts.iter().enumerate() {
        let window = item.target.layout.get().to_be_bytes();
        one(layout.execute(params![
            profile,
            window,
            index,
            item.target.workspace.map(|w| w.get().to_be_bytes()),
            item.selected.map(|t| t.get().to_be_bytes())
        ])?)?;
        for (index, g) in item.groups.iter().enumerate() {
            one(group.execute(params![
                profile,
                g.id.get().to_be_bytes(),
                window,
                index,
                g.title,
                g.color,
                g.collapsed
            ])?)?;
        }
        for (index, t) in item.tabs.iter().enumerate() {
            one(tab.execute(params![
                profile,
                t.id.get().to_be_bytes(),
                window,
                index,
                t.title,
                t.address.as_ref().map(WebAddress::as_str),
                t.pinned,
                t.group.map(|g| g.get().to_be_bytes())
            ])?)?;
        }
    }

    let mut retired = db.prepare("INSERT INTO tombstones VALUES (?1, ?2, ?3, ?4)")?;
    let mut retire = |kind: &str, id: u128| {
        one(retired.execute(params![profile, kind, id.to_be_bytes(), data.revision])?)
    };
    for id in data.retired.workspaces.difference(&previous.workspaces) {
        retire("workspace", id.get())?;
    }
    for id in data.retired.layouts.difference(&previous.layouts) {
        retire("layout", id.get())?;
    }
    for id in data.retired.groups.difference(&previous.groups) {
        retire("group", id.get())?;
    }
    for id in data.retired.tabs.difference(&previous.tabs) {
        retire("tab", id.get())?;
    }
    one(db.execute(
        "UPDATE recovery SET active_layout = ?1 WHERE profile = ?2",
        params![active.map(|id| id.get().to_be_bytes()), profile],
    )?)?;
    one(db.execute(
        "UPDATE recovery SET checksum = ?1 WHERE profile = ?2",
        params![state_checksum(db)?, profile],
    )?)?;
    let stored = recover(db, data.profile.get())?;
    if stored.graph.snapshot() != data || stored.active_layout != active {
        return Err(RecoveryRequired);
    }
    Ok(())
}

// The relational graph remains authoritative. Cover even structurally valid
// damage (e.g. losing the last tombstone) and verify recovery copies by value.
pub(super) fn checksum(db: &Connection, queries: &[&str]) -> Result<[u8; 32], StoreError> {
    let mut hash = Sha256::new();
    for sql in queries {
        hash.update([0]);
        let mut stmt = db.prepare(sql)?;
        let count = stmt.column_count();
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            hash.update([1]);
            for i in 0..count {
                match row.get_ref(i)? {
                    ValueRef::Null => hash.update([2]),
                    ValueRef::Integer(n) => {
                        hash.update([3]);
                        hash.update(n.to_be_bytes());
                    }
                    ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
                        hash.update([4]);
                        hash.update((bytes.len() as u64).to_be_bytes());
                        hash.update(bytes);
                    }
                    ValueRef::Real(_) => return Err(RecoveryRequired),
                }
            }
        }
    }
    Ok(hash.finalize().into())
}

fn state_checksum(db: &Connection) -> Result<[u8; 32], StoreError> {
    checksum(
        db,
        &[
            "SELECT type, name, sql FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%' ORDER BY name",
            "SELECT id, revision FROM profile",
            "SELECT language, active_layout, legacy_issued FROM recovery",
            "SELECT * FROM workspaces ORDER BY position",
            "SELECT * FROM layouts ORDER BY position",
            "SELECT * FROM tab_groups ORDER BY layout, position",
            "SELECT * FROM tabs ORDER BY layout, position",
            "SELECT * FROM tombstones ORDER BY kind, id",
            "SELECT * FROM receipts ORDER BY revision",
        ],
    )
}
