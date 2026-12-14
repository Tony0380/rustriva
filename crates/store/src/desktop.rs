//! Ordered, unloaded windows for a regular desktop profile.

mod book;
mod rows;
#[cfg(test)]
mod tests;

use super::{
    Commit, Receipt, Schema, Store, StoreError,
    StoreError::{InvalidChange, RecoveryRequired, Unavailable},
    finish, lookup, recovery_error,
};
pub use book::{
    Book, Group, Layout, MAX_TABS, MAX_WORKSPACES, SavedTab, valid_color, valid_name, valid_order,
};
use rusqlite::{Connection, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::File,
    io::{Read, Write},
    path::Path,
};

type Result<T> = std::result::Result<T, StoreError>;
type Hash = [u8; 32];
pub const MAX_WINDOWS: usize = 8;

/// A loaded revision, or the expected predecessor when supplied to commit.
/// Window IDs are scoped to this desktop. Book IDs are scoped to a window.
#[derive(Clone, PartialEq, Eq)]
pub struct Desktop {
    pub revision: u64,
    pub active: u32,
    pub high_water: u32,
    pub windows: Vec<(u32, Book)>,
}

impl Desktop {
    /// Validate structure and limits independently of a store revision.
    pub fn validate(&self) -> Result<()> {
        if !(1..=MAX_WINDOWS).contains(&self.windows.len()) {
            return Err(InvalidChange);
        }
        let mut seen = HashSet::new();
        for (window, book) in &self.windows {
            if *window == 0 || *window > self.high_water || !seen.insert(*window) {
                return Err(InvalidChange);
            }
            book.validate().map_err(|_| InvalidChange)?;
        }
        if !seen.contains(&self.active) {
            return Err(InvalidChange);
        }
        Ok(())
    }

    // The entire ordered replacement is the command. Hash each canonical
    // Book without retaining a second copy of browsing data in the ledger.
    fn fingerprint(&self, profile: u128, base: u64) -> Result<Hash> {
        self.validate()?;
        let mut hash = Sha256::new();
        hash.update(b"Rustriva desktop save v1");
        hash.update(profile.to_be_bytes());
        hash.update(base.to_be_bytes());
        hash.update(self.active.to_be_bytes());
        hash.update(self.high_water.to_be_bytes());
        for (window, book) in &self.windows {
            let bytes = serde_json::to_vec(book).map_err(|_| InvalidChange)?;
            if bytes.len() > book::MAX_BYTES {
                return Err(InvalidChange);
            }
            hash.update(window.to_be_bytes());
            hash.update((bytes.len() as u64).to_be_bytes());
            hash.update(bytes);
        }
        Ok(hash.finalize().into())
    }

    // IDs absent below each high-water mark are permanently retired,
    // including gaps from allocations that were closed before a save.
    fn check_successor(&self, previous: &Self) -> Result<()> {
        if self.high_water < previous.high_water {
            return Err(InvalidChange);
        }
        for (id, book) in &self.windows {
            if *id > previous.high_water {
                continue;
            }
            let (_, old) = previous
                .windows
                .iter()
                .find(|(w, _)| w == id)
                .ok_or(InvalidChange)?;
            let live: HashSet<_> = identities(old).collect();
            if book.issued < old.issued
                || identities(book).any(|key| key.0 <= old.issued && !live.contains(&key))
            {
                return Err(InvalidChange);
            }
        }
        Ok(())
    }
}

fn identities(book: &Book) -> impl Iterator<Item = (u32, &'static str)> {
    book.layouts.iter().flat_map(|layout| {
        std::iter::once((layout.id, "workspace"))
            .chain(layout.tabs.iter().map(|tab| (tab.id, "tab")))
            .chain(layout.groups.iter().map(|group| (group.id, "group")))
    })
}

/// One writer bound to one regular profile. Restoring a saved window grants
/// no authority to open a page or reuse a previous renderer.
pub struct DesktopStore(Store, u128);

impl DesktopStore {
    /// Accept only an existing empty directory or a complete desktop store.
    /// Reject other products, version families and incomplete destinations.
    pub fn open(directory: impl AsRef<Path>, profile: u128) -> Result<Self> {
        Self::open_bound(directory.as_ref(), profile, None)
    }

    /// Resolve uncertain commits only against the original destination.
    /// A replacement with the same profile number is a different ledger.
    pub fn reopen(directory: impl AsRef<Path>, profile: u128, identity: u128) -> Result<Self> {
        Self::open_bound(directory.as_ref(), profile, Some(identity))
    }

    pub fn identity(&self) -> u128 {
        self.1
    }

    fn open_bound(directory: &Path, profile: u128, bound: Option<u128>) -> Result<Self> {
        if !directory
            .symlink_metadata()
            .map_err(|_| Unavailable)?
            .is_dir()
        {
            return Err(RecoveryRequired);
        }
        let mut lock = false;
        let mut database = false;
        let mut journal = false;
        for entry in directory.read_dir().map_err(|_| Unavailable)? {
            let entry = entry.map_err(|_| Unavailable)?;
            if !entry.file_type().map_err(|_| Unavailable)?.is_file() {
                return Err(RecoveryRequired);
            }
            match entry.file_name().to_str() {
                Some("profile.lock") => lock = true,
                Some("profile.sqlite") => database = true,
                Some("profile.sqlite-journal") => journal = true,
                _ => return Err(RecoveryRequired),
            }
        }
        if lock != database || (journal || bound.is_some()) && !database {
            return Err(RecoveryRequired);
        }
        // A macOS temporary directory can have /var as a symlink ancestor.
        // SQLITE_OPEN_NOFOLLOW still protects the database itself.
        #[cfg(unix)]
        let canonical = directory.canonicalize().map_err(|_| Unavailable)?;
        #[cfg(unix)]
        let directory = canonical.as_path();
        let store = Store::open_bound(directory, profile, Schema::Desktop, bound)?;
        let id = identity(&store.db)?;
        Ok(Self(store, id))
    }

    /// Only a new desktop without a first save yields None.
    pub fn load(&self) -> Result<Option<Desktop>> {
        self.0.check(self.0.profile)?;
        rows::recover(&self.0.db, self.0.profile).map_err(recovery_error)
    }

    /// Check the exact original command after a lost reply. Only Ok(None)
    /// confirms absence, including when a later save has already succeeded.
    pub fn lookup(&self, intent: u128, desktop: &Desktop) -> Result<Option<Receipt>> {
        let profile = self.0.profile;
        self.0.check(profile)?;
        let request = desktop.fingerprint(profile, desktop.revision)?;
        self.0.lookup(profile, intent, desktop.revision, &request)
    }

    /// Use the original expected revision on retry. After OutcomeUnknown,
    /// drop the handle, reopen and look up this intent before another save.
    pub fn commit(&mut self, intent: u128, desktop: &Desktop) -> Result<Commit> {
        let profile = self.0.profile;
        self.0.check(profile)?;
        let request = desktop.fingerprint(profile, desktop.revision)?;
        let tx = self
            .0
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(receipt) = lookup(&tx, profile, intent, desktop.revision, &request)? {
            return Ok(Commit::AlreadyCommitted(receipt));
        }
        let previous = rows::recover(&tx, profile).map_err(recovery_error)?;
        let current = previous.as_ref().map_or(0, |d| d.revision);
        if current != desktop.revision {
            return Err(StoreError::Conflict(current));
        }
        if current == i64::MAX as u64 {
            return Err(StoreError::RevisionExhausted);
        }
        if let Some(previous) = &previous {
            desktop.check_successor(previous)?;
        }
        let revision = current + 1;
        let history = extend(history(&tx)?, revision, intent.to_be_bytes(), request);
        one(tx.execute(
            "UPDATE profile SET revision=?1, high_water=?2, active=?3, history=?4
             WHERE id=?5 AND revision=?6",
            params![
                revision,
                desktop.high_water,
                desktop.active,
                history,
                profile.to_be_bytes(),
                current
            ],
        )?)?;
        one(tx.execute(
            "INSERT INTO receipts VALUES (?1,?2,?3,?4)",
            params![
                profile.to_be_bytes(),
                intent.to_be_bytes(),
                revision,
                request
            ],
        )?)?;
        rows::replace(&tx, profile, desktop)?;
        // Verify readback through the normal recovery path before COMMIT.
        let mut saved = rows::recover(&tx, profile)?.ok_or(RecoveryRequired)?;
        saved.revision = current;
        if &saved != desktop {
            return Err(RecoveryRequired);
        }
        finish(
            tx,
            &mut self.0.uncertain,
            #[cfg(test)]
            self.0.interrupt,
        )?;
        Ok(Commit::Committed(Receipt { revision }))
    }
}

fn one(count: usize) -> Result<()> {
    if count == 1 {
        Ok(())
    } else {
        Err(RecoveryRequired)
    }
}

// Check the owner before even opening SQLite in a legacy directory.
pub(super) fn check_lock(mut file: &File, first: bool, profile: u128) -> Result<u128> {
    const MARKER: &[u8] = b"Rustriva desktop v3\n";
    let mut id = [0; 16];
    if first {
        getrandom::fill(&mut id).map_err(|_| Unavailable)?;
        file.write_all(MARKER)
            .and_then(|_| file.write_all(&profile.to_be_bytes()))
            .and_then(|_| file.write_all(&id))
            .and_then(|_| file.sync_all())
            .map_err(|_| Unavailable)?;
    } else {
        let mut marker = [0; MARKER.len()];
        let mut owner = [0; 16];
        if file.metadata().map_err(|_| Unavailable)?.len() != (MARKER.len() + 32) as u64
            || file.read_exact(&mut marker).is_err()
            || marker != MARKER
            || file.read_exact(&mut owner).is_err()
            || file.read_exact(&mut id).is_err()
        {
            return Err(RecoveryRequired);
        }
        if owner != profile.to_be_bytes() {
            return Err(StoreError::ProfileMismatch);
        }
    }
    Ok(u128::from_be_bytes(id))
}

pub(super) fn identity(db: &Connection) -> Result<u128> {
    let id = db.query_row(
        "SELECT identity FROM profile WHERE singleton=1",
        [],
        |row| row.get(0),
    )?;
    Ok(u128::from_be_bytes(id))
}

pub(super) fn initialize(db: &Connection, profile: u128, identity: u128) -> Result<()> {
    db.execute_batch(include_str!("desktop/schema.sql"))?;
    one(db.execute(
        "INSERT INTO profile VALUES (1,?1,?2,0,0,NULL,?3)",
        params![
            profile.to_be_bytes(),
            identity.to_be_bytes(),
            seed(db, profile, identity)?
        ],
    )?)
}

// Bind every receipt, including obsolete ones, to a history digest. Replay
// this chain once under the writer lock on open. Each save appends in O(1).
fn seed(db: &Connection, profile: u128, identity: u128) -> Result<Hash> {
    let mut hash = Sha256::new();
    hash.update(b"Rustriva desktop receipts v1");
    hash.update(profile.to_be_bytes());
    hash.update(identity.to_be_bytes());
    let mut schema =
        db.prepare("SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY name")?;
    for sql in schema.query_map([], |row| row.get::<_, String>(0))? {
        hash.update(sql?.as_bytes());
        hash.update([0]);
    }
    Ok(hash.finalize().into())
}

fn extend(previous: Hash, revision: u64, intent: [u8; 16], request: Hash) -> Hash {
    let mut hash = Sha256::new();
    hash.update(previous);
    hash.update(revision.to_be_bytes());
    hash.update(intent);
    hash.update(request);
    hash.finalize().into()
}

fn history(db: &Connection) -> Result<Hash> {
    Ok(
        db.query_row("SELECT history FROM profile WHERE singleton=1", [], |row| {
            row.get(0)
        })?,
    )
}

pub(super) fn verify(db: &Connection, profile: u128) -> Result<()> {
    if db.query_row("PRAGMA application_id", [], |row| row.get::<_, u32>(0))? != 0x52564453 {
        return Err(RecoveryRequired);
    }
    let mut digest = seed(db, profile, identity(db)?)?;
    let mut receipts =
        db.prepare("SELECT revision, intent, request FROM receipts ORDER BY revision")?;
    let mut rows = receipts.query([])?;
    while let Some(row) = rows.next()? {
        digest = extend(digest, row.get(0)?, row.get(1)?, row.get(2)?);
    }
    if digest != history(db)? {
        return Err(RecoveryRequired);
    }
    rows::recover(db, profile)?;
    Ok(())
}
