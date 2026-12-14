//! Visit history owned by one trusted regular profile. Reads never navigate.

mod address;
mod directory;
#[cfg(test)]
mod tests;

use super::{
    StoreError::{self, *},
    WriterLock, finish, recovery_error,
};
pub(super) use directory::reserved;
use rusqlite::{Connection, TransactionBehavior, params};
use rustriva_core::identity::ProfileId;
use sha2::{Digest, Sha256};
use std::path::Path;

type Result<T> = std::result::Result<T, StoreError>;
pub const MAX_ENTRIES: usize = 256;
const MAX_REVISION: u64 = (1 << 52) - 1;

#[derive(Clone, PartialEq, Eq)]
pub struct Visit {
    pub id: u64,
    pub url: String,
}

/// Binds destructive edits to the collection and revision the user reviewed.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Confirmation {
    owner: Owner,
    revision: u64,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub revision: u64,
    /// Oldest first. Equal addresses still have distinct visit IDs.
    pub entries: Vec<Visit>,
    confirmation: Confirmation,
}

impl Snapshot {
    pub fn confirmation(&self) -> Confirmation {
        self.confirmation
    }
}

/// Keep the writer lock until the SQLite connection has closed.
pub struct History {
    db: Connection,
    _lock: WriterLock,
    owner: Owner,
    uncertain: bool,
    #[cfg(test)]
    interrupt: Option<super::tests::Cut>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Owner {
    profile: ProfileId,
    identity: u128,
}

impl Owner {
    // The creation revision never repeats. The collection offset also keeps
    // IDs distinct across collections in practice and within JS integer range.
    fn id(self, revision: u64) -> u64 {
        (self.identity as u64 & MAX_REVISION) + revision
    }

    fn confirmation(self, revision: u64) -> Confirmation {
        Confirmation {
            owner: self,
            revision,
        }
    }

    fn digest(self, state: &Snapshot) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(b"Rustriva history v1");
        hash.update(self.profile.get().to_be_bytes());
        hash.update(self.identity.to_be_bytes());
        hash.update(state.revision.to_be_bytes());
        for visit in &state.entries {
            hash.update(visit.id.to_be_bytes());
            hash.update((visit.url.len() as u64).to_be_bytes());
            hash.update(visit.url.as_bytes());
        }
        hash.finalize().into()
    }
}

impl History {
    /// Open an existing, empty or initialized directory for a regular profile.
    /// The caller owns authorization and keeps private and temporary contexts out.
    pub fn open(dir: &Path, profile: ProfileId) -> Result<Self> {
        directory::open(dir, profile, None)
    }

    /// Recover the original collection without creating a replacement.
    pub fn reopen(dir: &Path, profile: ProfileId, identity: u128) -> Result<Self> {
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

    /// Call once for the current, successfully completed top-level navigation.
    /// The caller verifies the event's identity, outcome and regular origin.
    /// Each accepted call creates a visit, including a repeated address.
    pub fn record_success(&mut self, url: &str) -> Result<Snapshot> {
        let owner = self.owner;
        self.edit(None, |db, next| {
            if next.entries.len() >= MAX_ENTRIES {
                return Err(InvalidChange);
            }
            let url = address::sanitize(url).ok_or(InvalidChange)?;
            let id = owner.id(next.revision);
            let changed = db.execute("INSERT INTO visits VALUES (?1,?2)", params![id, url])?;
            next.entries.push(Visit { id, url });
            Ok((changed, 1))
        })
    }

    /// Remove one occurrence after the user confirms that exact selection.
    pub fn remove(&mut self, confirmation: Confirmation, id: u64) -> Result<Snapshot> {
        self.edit(Some(confirmation), |db, next| {
            let index = next
                .entries
                .iter()
                .position(|visit| visit.id == id)
                .ok_or(InvalidId)?;
            next.entries.remove(index);
            Ok((db.execute("DELETE FROM visits WHERE id=?1", [id])?, 1))
        })
    }

    /// Clear the collection after the user confirms the displayed revision.
    pub fn clear(&mut self, confirmation: Confirmation) -> Result<Snapshot> {
        self.edit(Some(confirmation), |db, next| {
            let expected = next.entries.len();
            next.entries.clear();
            Ok((db.execute("DELETE FROM visits", [])?, expected))
        })
    }

    fn edit(
        &mut self,
        confirmation: Option<Confirmation>,
        apply: impl FnOnce(&Connection, &mut Snapshot) -> Result<(usize, usize)>,
    ) -> Result<Snapshot> {
        if self.uncertain || !self.db.is_autocommit() {
            return Err(OutcomeUnknown);
        }
        if confirmation.is_some_and(|confirmed| confirmed.owner != self.owner) {
            return Err(ProfileMismatch);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut next = read(&tx, self.owner).map_err(recovery_error)?;
        let revision = next.revision;
        if confirmation.is_some_and(|confirmed| confirmed.revision != revision) {
            return Err(Conflict(revision));
        }
        if revision == MAX_REVISION {
            return Err(RevisionExhausted);
        }
        next.revision += 1;
        next.confirmation = self.owner.confirmation(next.revision);
        let (changed, expected) = apply(&tx, &mut next)?;
        if changed != expected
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
        // Do not publish a candidate or replay a visit after a lost reply.
        match self.snapshot() {
            Ok(saved) if saved == next => Ok(saved),
            _ => {
                self.uncertain = true;
                Err(OutcomeUnknown)
            }
        }
    }
}

fn read(db: &Connection, owner: Owner) -> Result<Snapshot> {
    let (profile, identity, revision, digest): ([u8; 16], [u8; 16], u64, [u8; 32]) = db.query_row(
        "SELECT profile,identity,revision,digest FROM collection WHERE singleton=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    if profile != owner.profile.get().to_be_bytes() || identity != owner.identity.to_be_bytes() {
        return Err(ProfileMismatch);
    }
    if revision > MAX_REVISION {
        return Err(RecoveryRequired);
    }
    let mut entries = Vec::new();
    let mut stmt = db.prepare("SELECT id,url FROM visits ORDER BY id")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let id = row.get(0)?;
        if entries.len() == MAX_ENTRIES || id <= owner.id(0) || id > owner.id(revision) {
            return Err(RecoveryRequired);
        }
        let url: String = row.get(1)?;
        if address::sanitize(&url).as_deref() != Some(&url) {
            return Err(RecoveryRequired);
        }
        entries.push(Visit { id, url });
    }
    let state = Snapshot {
        revision,
        entries,
        confirmation: owner.confirmation(revision),
    };
    if digest != owner.digest(&state) {
        return Err(RecoveryRequired);
    }
    Ok(state)
}
