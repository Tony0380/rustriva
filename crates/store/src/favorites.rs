//! A regular profile's local favorites. Reads never navigate or change the desktop.

mod directory;
#[cfg(test)]
mod tests;

use super::{
    StoreError::{self, *},
    WriterLock, finish, recovery_error,
};
pub(super) use directory::reserved;
use rusqlite::{Connection, TransactionBehavior, params};
use rustriva_core::WebAddress;
use sha2::{Digest, Sha256};
use std::path::Path;

type Result<T> = std::result::Result<T, StoreError>;
pub const MAX_ENTRIES: usize = 256;
const MAX_REVISION: u64 = (1 << 52) - 1;

#[derive(Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: u64,
    pub title: String,
    pub url: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub revision: u64,
    pub entries: Vec<Entry>,
}

/// Keep the writer lock until the SQLite connection has closed.
pub struct Favorites {
    db: Connection,
    _lock: WriterLock,
    owner: Owner,
    uncertain: bool,
    #[cfg(test)]
    interrupt: Option<super::tests::Cut>,
}

#[derive(Clone, Copy)]
struct Owner {
    profile: u128,
    identity: u128,
}

impl Owner {
    // The creation revision never repeats. A random destination offset keeps
    // IDs distinct across collections in practice and within JS integer range.
    fn id(self, revision: u64) -> u64 {
        (self.identity as u64 & MAX_REVISION) + revision
    }

    fn digest(self, state: &Snapshot) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(b"Rustriva favorites v1");
        hash.update(self.profile.to_be_bytes());
        hash.update(self.identity.to_be_bytes());
        hash.update(state.revision.to_be_bytes());
        for entry in &state.entries {
            hash.update(entry.id.to_be_bytes());
            for value in [&entry.title, &entry.url] {
                hash.update((value.len() as u64).to_be_bytes());
                hash.update(value.as_bytes());
            }
        }
        hash.finalize().into()
    }
}

impl Favorites {
    /// Accept an existing empty directory or this profile's complete collection.
    pub fn open(dir: &Path, profile: u128) -> Result<Self> {
        directory::open(dir, profile, None)
    }

    /// Recover only the original collection. Never initialize a replacement
    /// when a caller is resolving an uncertain edit.
    pub fn reopen(dir: &Path, profile: u128, identity: u128) -> Result<Self> {
        directory::open(dir, profile, Some(identity))
    }

    pub fn identity(&self) -> u128 {
        self.owner.identity
    }

    pub fn snapshot(&self) -> Result<Snapshot> {
        if self.uncertain || !self.db.is_autocommit() {
            return Err(OutcomeUnknown);
        }
        read(&self.db, self.owner).map_err(recovery_error)
    }

    pub fn add(&mut self, revision: u64, title: &str, url: &str) -> Result<Snapshot> {
        let owner = self.owner;
        self.edit(revision, |db, next| {
            if next.entries.len() >= MAX_ENTRIES || !valid_title(title) || url.len() > 4096 {
                return Err(InvalidChange);
            }
            let address = WebAddress::parse(url).ok_or(InvalidChange)?;
            let url = address.as_str();
            if url.len() > 4096 {
                return Err(InvalidChange);
            }
            let id = owner.id(next.revision);
            next.entries.push(Entry {
                id,
                title: title.into(),
                url: url.into(),
            });
            Ok(db.execute(
                "INSERT INTO favorites VALUES (?1,?2,?3)",
                params![id, title, url],
            )?)
        })
    }

    pub fn remove(&mut self, revision: u64, id: u64) -> Result<Snapshot> {
        self.edit(revision, |db, next| {
            let index = next
                .entries
                .iter()
                .position(|e| e.id == id)
                .ok_or(InvalidId)?;
            next.entries.remove(index);
            Ok(db.execute("DELETE FROM favorites WHERE id=?1", [id])?)
        })
    }

    pub fn rename(&mut self, revision: u64, id: u64, title: &str) -> Result<Snapshot> {
        self.edit(revision, |db, next| {
            if !valid_title(title) {
                return Err(InvalidChange);
            }
            let entry = next
                .entries
                .iter_mut()
                .find(|e| e.id == id)
                .ok_or(InvalidId)?;
            entry.title = title.into();
            Ok(db.execute(
                "UPDATE favorites SET title=?1 WHERE id=?2",
                params![title, id],
            )?)
        })
    }

    fn edit(
        &mut self,
        revision: u64,
        apply: impl FnOnce(&Connection, &mut Snapshot) -> Result<usize>,
    ) -> Result<Snapshot> {
        if self.uncertain || !self.db.is_autocommit() {
            return Err(OutcomeUnknown);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut next = read(&tx, self.owner).map_err(recovery_error)?;
        if next.revision != revision {
            return Err(Conflict(next.revision));
        }
        if revision == MAX_REVISION {
            return Err(RevisionExhausted);
        }
        next.revision += 1;
        if apply(&tx, &mut next)? != 1
            || tx.execute(
                "UPDATE collection SET revision=?1, digest=?2 WHERE singleton=1 AND revision=?3",
                params![next.revision, self.owner.digest(&next), revision],
            )? != 1
            || read(&tx, self.owner)? != next
        {
            return Err(RecoveryRequired);
        }
        finish(
            tx,
            &mut self.uncertain,
            #[cfg(test)]
            self.interrupt,
        )?;
        // A failed post-commit read is ambiguous. Do not retry an add or
        // publish the candidate until the durable state has been recovered.
        match self.snapshot() {
            Ok(saved) if saved == next => Ok(saved),
            _ => {
                self.uncertain = true;
                Err(OutcomeUnknown)
            }
        }
    }
}

pub fn valid_title(title: &str) -> bool {
    !title.is_empty()
        && title.len() <= 1024
        && title.trim() == title
        && title.chars().count() <= 256
        && !title.chars().any(char::is_control)
}

fn read(db: &Connection, owner: Owner) -> Result<Snapshot> {
    let (profile, identity, revision, digest): ([u8; 16], [u8; 16], u64, [u8; 32]) = db.query_row(
        "SELECT profile,identity,revision,digest FROM collection WHERE singleton=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    if profile != owner.profile.to_be_bytes() || identity != owner.identity.to_be_bytes() {
        return Err(ProfileMismatch);
    }
    if revision > MAX_REVISION {
        return Err(RecoveryRequired);
    }
    let mut entries = Vec::new();
    let mut stmt = db.prepare("SELECT id,title,url FROM favorites ORDER BY id")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let id = row.get(0)?;
        if entries.len() == MAX_ENTRIES || id <= owner.id(0) || id > owner.id(revision) {
            return Err(RecoveryRequired);
        }
        let title: String = row.get(1)?;
        let url: String = row.get(2)?;
        if !valid_title(&title)
            || url.len() > 4096
            || WebAddress::parse(&url).is_none_or(|address| address.as_str() != url)
        {
            return Err(RecoveryRequired);
        }
        entries.push(Entry { id, title, url });
    }
    let snapshot = Snapshot { revision, entries };
    if digest != owner.digest(&snapshot) {
        return Err(RecoveryRequired);
    }
    Ok(snapshot)
}
