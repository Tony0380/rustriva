use super::{Book, Desktop, Group, Hash, Layout, RecoveryRequired, Result, SavedTab, one};
use rusqlite::{Connection, Params, Row, params};

fn ordered<T>(
    db: &Connection,
    sql: &str,
    keys: impl Params,
    mut read: impl FnMut(&Row<'_>) -> Result<T>,
) -> Result<Vec<T>> {
    let mut statement = db.prepare_cached(sql)?;
    let mut rows = statement.query(keys)?;
    let mut items = Vec::new();
    while let Some(row) = rows.next()? {
        if row.get::<_, usize>(0)? != items.len() {
            return Err(RecoveryRequired);
        }
        items.push(read(row)?);
    }
    Ok(items)
}

fn workspaces(db: &Connection, profile: [u8; 16], window: u32) -> Result<Vec<Layout>> {
    ordered(
        db,
        "SELECT position,id,name,selected FROM workspaces
         WHERE profile=?1 AND window_id=?2 ORDER BY position",
        params![profile, window],
        |row| {
            let id: u32 = row.get(1)?;
            let selected: u32 = row.get(3)?;
            let tabs = ordered(
                db,
                "SELECT position,id,address,pinned,group_id FROM tabs
                 WHERE profile=?1 AND window_id=?2 AND workspace=?3 ORDER BY position",
                params![profile, window, id],
                |t| {
                    Ok(SavedTab {
                        id: t.get(1)?,
                        address: t.get(2)?,
                        pinned: t.get(3)?,
                        group: t.get(4)?,
                    })
                },
            )?;
            let groups = ordered(
                db,
                "SELECT position,id,name,color,collapsed FROM tab_groups
                 WHERE profile=?1 AND window_id=?2 AND workspace=?3 ORDER BY position",
                params![profile, window, id],
                |g| {
                    Ok(Group {
                        id: g.get(1)?,
                        name: g.get(2)?,
                        color: g.get(3)?,
                        collapsed: g.get(4)?,
                    })
                },
            )?;
            Ok(Layout {
                id,
                name: row.get(2)?,
                selected: tabs
                    .iter()
                    .position(|t| t.id == selected)
                    .ok_or(RecoveryRequired)?,
                tabs,
                groups,
            })
        },
    )
}

pub(super) fn recover(db: &Connection, profile: u128) -> Result<Option<Desktop>> {
    let owner = profile.to_be_bytes();
    let (revision, high_water, active): (u64, u32, Option<u32>) = db.query_row(
        "SELECT revision, high_water, active FROM profile WHERE id=?1",
        [owner],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    let windows = ordered(
        db,
        "SELECT position,id,issued,language,compact,active FROM windows
         WHERE profile=?1 ORDER BY position",
        [owner],
        |row| {
            let id = row.get(1)?;
            let active: u32 = row.get(5)?;
            let layouts = workspaces(db, owner, id)?;
            let book = Book {
                issued: row.get(2)?,
                language: row.get(3)?,
                compact: row.get(4)?,
                active: layouts
                    .iter()
                    .position(|l| l.id == active)
                    .ok_or(RecoveryRequired)?,
                layouts,
            };
            Ok((id, book))
        },
    )?;
    if revision == 0 {
        if !windows.is_empty() || active.is_some() || high_water != 0 {
            return Err(RecoveryRequired);
        }
        return Ok(None);
    }
    let desktop = Desktop {
        revision,
        high_water,
        active: active.ok_or(RecoveryRequired)?,
        windows,
    };
    let request: Hash = db.query_row(
        "SELECT request FROM receipts WHERE revision=?1 AND profile=?2",
        params![revision, owner],
        |row| row.get(0),
    )?;
    if desktop
        .fingerprint(profile, revision - 1)
        .map_err(|_| RecoveryRequired)?
        != request
    {
        return Err(RecoveryRequired);
    }
    Ok(Some(desktop))
}

pub(super) fn replace(db: &Connection, profile: u128, desktop: &Desktop) -> Result<()> {
    let owner = profile.to_be_bytes();
    for sql in [
        "DELETE FROM tabs WHERE profile=?1",
        "DELETE FROM tab_groups WHERE profile=?1",
        "DELETE FROM workspaces WHERE profile=?1",
        "DELETE FROM windows WHERE profile=?1",
    ] {
        db.execute(sql, [owner])?;
    }
    let mut window = db.prepare("INSERT INTO windows VALUES (?1,?2,?3,?4,?5,?6,?7)")?;
    let mut workspace = db.prepare("INSERT INTO workspaces VALUES (?1,?2,?3,?4,?5,?6)")?;
    let mut group = db.prepare("INSERT INTO tab_groups VALUES (?1,?2,?3,?4,?5,?6,?7,?8)")?;
    let mut tab = db.prepare("INSERT INTO tabs VALUES (?1,?2,?3,?4,?5,?6,?7,?8)")?;
    for (index, (id, book)) in desktop.windows.iter().enumerate() {
        one(window.execute(params![
            owner,
            id,
            index,
            book.issued,
            book.language,
            book.compact,
            book.layouts[book.active].id
        ])?)?;
        for (index, layout) in book.layouts.iter().enumerate() {
            one(workspace.execute(params![
                owner,
                id,
                layout.id,
                index,
                layout.name,
                layout.tabs[layout.selected].id
            ])?)?;
            for (index, g) in layout.groups.iter().enumerate() {
                one(group.execute(params![
                    owner,
                    id,
                    layout.id,
                    g.id,
                    index,
                    g.name,
                    g.color,
                    g.collapsed
                ])?)?;
            }
            for (index, t) in layout.tabs.iter().enumerate() {
                one(tab.execute(params![
                    owner, id, layout.id, t.id, index, t.address, t.pinned, t.group
                ])?)?;
            }
        }
    }
    Ok(())
}
