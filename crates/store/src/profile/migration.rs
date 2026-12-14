use super::{
    ProfileStore, Recovered, Schema, Store, StoreError, StoreError::RecoveryRequired, finish, rows,
};
use crate::{lookup, recovery_error, verify};
use rusqlite::{Connection, MAIN_DB, OpenFlags, TransactionBehavior, backup::NO_PROGRESS, params};
use rustriva_core::{
    WorkspaceLabel,
    identity::{LayoutId, LayoutRef, ProfileId, Scope, TabId, WorkspaceId},
    reducer::{Graph, Layout, Snapshot, Tab, Workspace},
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{collections::HashSet, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved<T> {
    #[serde(rename = "version")]
    _version: u8,
    intent: u128,
    book: T,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct V1 {
    language: String,
    active: usize,
    layouts: Vec<V1Layout>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct V1Layout {
    name: String,
    selected: usize,
    tabs: Vec<Option<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct V2 {
    issued: u32,
    language: String,
    active: usize,
    layouts: Vec<V2Layout>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct V2Layout {
    id: u32,
    name: String,
    selected: usize,
    tabs: Vec<V2Tab>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct V2Tab {
    id: u32,
    address: Option<String>,
}

fn decode(bytes: &[u8]) -> Result<(u128, V2), StoreError> {
    #[derive(Deserialize)]
    struct Header {
        version: u8,
    }
    let header: Header = serde_json::from_slice(bytes).map_err(|_| RecoveryRequired)?;
    match header.version {
        1 => {
            let Saved { intent, book, .. } =
                serde_json::from_slice::<Saved<V1>>(bytes).map_err(|_| RecoveryRequired)?;
            // The one MiB bound limits this counter. Match the v1 desktop's
            // deterministic numbering, visiting each layout before its tabs.
            let mut issued = 0;
            let mut issue = || {
                issued += 1;
                issued
            };
            let layouts = book
                .layouts
                .into_iter()
                .map(|l| V2Layout {
                    id: issue(),
                    name: l.name,
                    selected: l.selected,
                    tabs: l
                        .tabs
                        .into_iter()
                        .map(|address| V2Tab {
                            id: issue(),
                            address,
                        })
                        .collect(),
                })
                .collect();
            Ok((
                intent,
                V2 {
                    issued,
                    language: book.language,
                    active: book.active,
                    layouts,
                },
            ))
        }
        2 => {
            let record: Saved<V2> = serde_json::from_slice(bytes).map_err(|_| RecoveryRequired)?;
            Ok((record.intent, record.book))
        }
        _ => Err(RecoveryRequired),
    }
}

fn empty(profile: ProfileId, revision: u64) -> Snapshot {
    Snapshot {
        profile,
        revision,
        recent: Vec::new(),
        layouts: Vec::new(),
        retired: Default::default(),
    }
}

fn desktop(db: &Connection, profile: ProfileId) -> Result<Recovered, StoreError> {
    let (revision, bytes): (u64, Vec<u8>) = db.query_row(
        "SELECT revision, payload FROM profile WHERE id = ?1 AND length(payload) <= 1048576",
        [profile.get().to_be_bytes()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let mut snapshot = empty(profile, revision);
    if revision == 0 && bytes.is_empty() {
        return Ok(Recovered {
            graph: Graph::restore(snapshot).map_err(|_| RecoveryRequired)?,
            language: "en".into(),
            active_layout: None,
            legacy_issued: 0,
        });
    }
    let (intent, book) = decode(&bytes)?;
    let base = revision.checked_sub(1).ok_or(RecoveryRequired)?;
    if lookup(db, profile.get(), intent, base, &Sha256::digest(&bytes))
        .map_err(|_| RecoveryRequired)?
        .is_none()
        || !matches!(book.language.as_str(), "en" | "it")
        || book.layouts.len() > 16
        || book.active >= book.layouts.len()
    {
        return Err(RecoveryRequired);
    }
    let mut seen = HashSet::new();
    let mut validate = |id| {
        if id == 0 || id > book.issued || !seen.insert(id) {
            return Err(RecoveryRequired);
        }
        Ok(u128::from(id))
    };
    let mut remaining = 48usize;
    for l in book.layouts {
        remaining = remaining
            .checked_sub(l.tabs.len())
            .ok_or(RecoveryRequired)?;
        if l.name.trim() != l.name
            || l.name.chars().any(char::is_control)
            || l.name.chars().count() > 40
            || l.selected >= l.tabs.len()
        {
            return Err(RecoveryRequired);
        }
        let id = validate(l.id)?;
        let workspace = WorkspaceId::new(id).ok_or(RecoveryRequired)?;
        snapshot.recent.push(Workspace {
            id: workspace,
            label: WorkspaceLabel {
                name: l.name,
                color: "grey".into(),
            },
        });
        let mut tabs = Vec::new();
        for t in l.tabs {
            if t.address.as_ref().is_some_and(|s| s.len() > 4096) {
                return Err(RecoveryRequired);
            }
            tabs.push(Tab {
                id: TabId::new(validate(t.id)?).ok_or(RecoveryRequired)?,
                title: String::new(),
                address: t.address.as_deref().map(rows::address).transpose()?,
                pinned: false,
                group: None,
            });
        }
        snapshot.layouts.push(Layout {
            target: LayoutRef {
                scope: Scope::Profile(profile),
                workspace: Some(workspace),
                layout: LayoutId::new(id).ok_or(RecoveryRequired)?,
            },
            selected: Some(tabs[l.selected].id),
            tabs,
            groups: Vec::new(),
        });
    }
    Ok(Recovered {
        active_layout: Some(snapshot.layouts[book.active].target.layout),
        graph: Graph::restore(snapshot).map_err(|_| RecoveryRequired)?,
        language: book.language,
        legacy_issued: book.issued,
    })
}

pub(crate) fn initialize(db: &Connection, profile: u128) -> Result<(), StoreError> {
    let initial = desktop(db, ProfileId::new(profile).ok_or(RecoveryRequired)?)?;
    install(db, &initial)
}

fn install(db: &Connection, initial: &Recovered) -> Result<(), StoreError> {
    let snapshot = initial.graph.snapshot();
    db.execute_batch(include_str!("schema.sql"))?;
    rows::one(db.execute(
        "INSERT INTO recovery VALUES (?1, ?2, NULL, ?3, zeroblob(32))",
        params![
            snapshot.profile.get().to_be_bytes(),
            initial.language,
            initial.legacy_issued
        ],
    )?)?;
    rows::save(db, snapshot, initial.active_layout, &Default::default())?;
    db.execute_batch("PRAGMA user_version = 2;")?;
    verify(db, snapshot.profile.get(), Schema::Profile)
}

fn backup(
    db: &Connection,
    directory: &Path,
    profile: ProfileId,
    revision: u64,
) -> Result<(), StoreError> {
    // The writer and SQLite locks cover both verification and publication.
    // Retry an interrupted upgrade only with an identical recovery copy.
    let path = directory.join(format!("profile-v1-r{revision}.sqlite"));
    const CONTENTS: &[&str] = &[
        "SELECT * FROM profile",
        "SELECT * FROM receipts ORDER BY revision",
    ];
    let original = rows::checksum(db, CONTENTS)?;
    let check = |file: &Path| -> Result<(), StoreError> {
        if !file.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err(RecoveryRequired);
        }
        let copy = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        copy.execute_batch("PRAGMA trusted_schema = OFF; PRAGMA foreign_keys = ON;")?;
        verify(&copy, profile.get(), Schema::Opaque)?;
        desktop(&copy, profile)?;
        if rows::checksum(&copy, CONTENTS)? != original {
            return Err(RecoveryRequired);
        }
        Ok(())
    };
    if !path.try_exists().map_err(|_| StoreError::Unavailable)? {
        let temp =
            tempfile::NamedTempFile::new_in(directory).map_err(|_| StoreError::Unavailable)?;
        db.backup(MAIN_DB, temp.path(), NO_PROGRESS)?;
        temp.as_file()
            .sync_all()
            .map_err(|_| StoreError::Unavailable)?;
        check(temp.path())?;
        temp.persist_noclobber(&path)
            .map_err(|_| StoreError::Unavailable)?;
    }
    check(&path)
}

impl ProfileStore {
    /// Explicit one-way conversion of a schema-1 desktop profile (Book v1/v2).
    /// Verify a local recovery copy before any DDL. Keep the old ledger and
    /// revision unchanged. Older writers refuse the resulting database.
    pub fn migrate(directory: impl AsRef<Path>, profile: ProfileId) -> Result<Self, StoreError> {
        let directory = directory.as_ref();
        if !directory.join("profile.sqlite").is_file() {
            return Err(RecoveryRequired);
        }
        let store = Store::open(directory, profile.get())?;
        Self::upgrade(store, directory, profile)
    }

    pub(super) fn upgrade(
        mut store: Store,
        directory: &Path,
        profile: ProfileId,
    ) -> Result<Self, StoreError> {
        let initial = desktop(&store.db, profile).map_err(recovery_error)?;
        backup(
            &store.db,
            directory,
            profile,
            initial.graph.snapshot().revision,
        )?;
        #[cfg(test)]
        if store.interrupt == Some(crate::tests::Cut::AfterBackup) {
            std::process::exit(crate::tests::Cut::AfterBackup as i32);
        }
        let tx = store
            .db
            .transaction_with_behavior(TransactionBehavior::Exclusive)?;
        install(&tx, &initial)?;
        finish(
            tx,
            &mut store.uncertain,
            #[cfg(test)]
            store.interrupt,
        )?;
        Ok(Self(store))
    }
}
