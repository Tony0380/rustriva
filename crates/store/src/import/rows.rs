//! One typed payload per inert occurrence. Its relational keys are checked
//! against the decoded value as well as against SQLite's foreign keys.
use super::{Error, ImportGraph, Result};
use rusqlite::{Connection, params};
use serde::Serialize;

const FAVORITE: usize = 0;
const LAYOUT: usize = 1;
const GROUP: usize = 2;
const TAB: usize = 3;
const SKIPPED: usize = 4;
type Id = [u8; 16];

struct Keys {
    id: Option<Id>,
    owner: Option<Id>,
    group: Option<Id>,
    path: Vec<u8>,
}

fn keys(id: Option<u128>, owner: Option<u128>, group: Option<u128>, path: &[usize]) -> Keys {
    Keys {
        id: id.map(u128::to_be_bytes),
        owner: owner.map(u128::to_be_bytes),
        group: group.map(u128::to_be_bytes),
        path: path
            .iter()
            .flat_map(|&p| (p as u64).to_be_bytes())
            .collect(),
    }
}

fn index(graph: &ImportGraph, kind: usize, n: usize) -> Result<Keys> {
    Ok(match kind {
        FAVORITE => {
            let item = &graph.favorites[n];
            keys(Some(item.id), item.parent, None, &item.path)
        }
        LAYOUT => {
            let item = &graph.layouts[n];
            keys(Some(item.id), None, None, &[item.window])
        }
        GROUP => {
            let item = &graph.groups[n];
            keys(
                Some(item.id),
                Some(item.layout),
                None,
                &[item.window, item.source_id as usize],
            )
        }
        TAB => {
            let item = &graph.tabs[n];
            keys(
                Some(item.id),
                Some(item.layout),
                item.group,
                &[item.window, item.tab],
            )
        }
        SKIPPED => keys(None, None, None, &graph.skipped[n]),
        _ => return Err(Error::RecoveryRequired),
    })
}

pub(super) fn insert(db: &Connection, graph: &ImportGraph) -> Result<()> {
    let mut statement = db.prepare(
        "INSERT INTO objects(batch, kind, position, path, id, owner, group_id, payload)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
    macro_rules! store {
        ($items:expr, $kind:expr) => {
            for (n, item) in $items.iter().enumerate() {
                let key = index(graph, $kind, n)?;
                let payload = encode(item)?;
                statement.execute(params![
                    graph.batch.to_be_bytes(),
                    $kind,
                    n,
                    key.path,
                    key.id,
                    key.owner,
                    key.group,
                    payload
                ])?;
            }
        };
    }
    store!(graph.favorites, FAVORITE);
    store!(graph.layouts, LAYOUT);
    store!(graph.groups, GROUP);
    store!(graph.tabs, TAB);
    store!(graph.skipped, SKIPPED);
    Ok(())
}

pub(super) fn encode(value: &impl Serialize) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|_| Error::Invalid)
}

pub(super) fn load(db: &Connection, batch: u128) -> Result<ImportGraph> {
    let mut graph = ImportGraph {
        batch,
        favorites: Vec::new(),
        layouts: Vec::new(),
        groups: Vec::new(),
        tabs: Vec::new(),
        skipped: Vec::new(),
    };
    let mut statement = db.prepare(
        "SELECT kind, position, path, id, owner, group_id, payload FROM objects
         WHERE batch = ?1 ORDER BY kind, position",
    )?;
    let mut rows = statement.query([batch.to_be_bytes()])?;
    let mut records = 0;
    let mut bytes = 0;
    while let Some(row) = rows.next()? {
        let kind = row.get(0)?;
        let position: usize = row.get(1)?;
        let payload = row
            .get_ref(6)?
            .as_blob()
            .map_err(|_| Error::RecoveryRequired)?;
        records += 1;
        bytes += payload.len();
        // Bound decoding of a malformed database before graph validation.
        if records > 100_000 || bytes > 128 * 1024 * 1024 || payload.len() > 256 * 1024 {
            return Err(Error::RecoveryRequired);
        }
        macro_rules! read {
            ($items:expr) => {{
                if position != $items.len() {
                    return Err(Error::RecoveryRequired);
                }
                $items.push(serde_json::from_slice(payload).map_err(|_| Error::RecoveryRequired)?);
            }};
        }
        match kind {
            FAVORITE => read!(graph.favorites),
            LAYOUT => read!(graph.layouts),
            GROUP => read!(graph.groups),
            TAB => read!(graph.tabs),
            SKIPPED => read!(graph.skipped),
            _ => return Err(Error::RecoveryRequired),
        }
        let expected = index(&graph, kind, position)?;
        if row
            .get_ref(2)?
            .as_blob()
            .map_err(|_| Error::RecoveryRequired)?
            != expected.path
            || row.get::<_, Option<Id>>(3)? != expected.id
            || row.get::<_, Option<Id>>(4)? != expected.owner
            || row.get::<_, Option<Id>>(5)? != expected.group
        {
            return Err(Error::RecoveryRequired);
        }
    }
    graph.validate().map_err(|_| Error::RecoveryRequired)?;
    Ok(graph)
}

/// Workspace labels are embedded in their containing layout row.
pub(super) fn row_id(graph: &ImportGraph, object: u128) -> Id {
    graph
        .layouts
        .iter()
        .find(|row| row.workspace.as_ref().is_some_and(|w| w.id == object))
        .map_or(object, |row| row.id)
        .to_be_bytes()
}

pub(super) fn update(db: &Connection, graph: &ImportGraph, id: Id) -> Result<()> {
    let (kind, n): (usize, usize) = db.query_row(
        "SELECT kind, position FROM objects WHERE batch = ?1 AND id = ?2",
        params![graph.batch.to_be_bytes(), id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let payload = match kind {
        FAVORITE => encode(&graph.favorites[n]),
        LAYOUT => encode(&graph.layouts[n]),
        GROUP => encode(&graph.groups[n]),
        TAB => encode(&graph.tabs[n]),
        _ => Err(Error::RecoveryRequired),
    }?;
    if db.execute(
        "UPDATE objects SET payload = ?1 WHERE batch = ?2 AND id = ?3",
        params![payload, graph.batch.to_be_bytes(), id],
    )? != 1
    {
        return Err(Error::RecoveryRequired);
    }
    Ok(())
}
