//! One regular profile per directory. [`Store`], [`ProfileStore`] and
//! [`DesktopStore`] share writer exclusion but use distinct schemas.
//! Keep the database and writer lock together in a dedicated local directory.

use std::{
    fs::{File, TryLockError},
    io::ErrorKind,
    path::Path,
    time::Duration,
};

use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, TransactionBehavior, params};

pub mod daily_preferences;
pub use daily_preferences::DailyPreferences;
mod desktop;
pub use desktop::{
    Book, Desktop, DesktopStore, Group, Layout, MAX_TABS, MAX_WINDOWS, MAX_WORKSPACES, SavedTab,
    valid_color, valid_name, valid_order,
};
pub mod favorites;
pub mod history;
pub mod import;
mod profile;
pub mod replica_log;
pub use profile::{Command, ProfileCommit, ProfileIntent, ProfileReceipt, ProfileStore, Recovered};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Schema {
    Opaque = 1,
    Profile = 2,
    Desktop = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreError {
    InvalidId,
    ProfileInUse,
    ProfileMismatch,
    IntentMismatch,
    InvalidChange,
    Conflict(u64),
    RevisionExhausted,
    DiskFull,
    Unavailable,
    RecoveryRequired,
    OutcomeUnknown,
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        match error.sqlite_error_code() {
            Some(ErrorCode::DiskFull) => Self::DiskFull,
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => Self::ProfileInUse,
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => Self::RecoveryRequired,
            _ => Self::Unavailable,
        }
    }
}

pub struct Snapshot {
    pub revision: u64,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Receipt {
    pub revision: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Commit {
    Committed(Receipt),
    AlreadyCommitted(Receipt),
}

impl Commit {
    pub fn receipt(&self) -> Receipt {
        match self {
            Self::Committed(receipt) | Self::AlreadyCommitted(receipt) => *receipt,
        }
    }
}

struct WriterLock(File);

impl Drop for WriterLock {
    fn drop(&mut self) {
        // A duplicated descriptor (including a concurrent child launch on
        // Unix) can outlive this writer. Unlock after SQLite has shut down
        // instead of waiting for the last descriptor to close.
        let _ = self.0.unlock();
    }
}

pub struct Store {
    profile: u128,
    db: Connection,
    // Drop the database first. Unlinking the lock file would let another
    // process lock a different file while a writer still holds this one.
    _writer: WriterLock,
    uncertain: bool,
    #[cfg(test)]
    interrupt: Option<tests::Cut>,
}

impl Store {
    /// Open an existing directory. Initialize a new profile only on first use.
    pub fn open(directory: impl AsRef<Path>, profile: u128) -> Result<Self, StoreError> {
        Self::open_schema(directory.as_ref(), profile, Schema::Opaque)
    }

    fn open_schema(directory: &Path, profile: u128, schema: Schema) -> Result<Self, StoreError> {
        Self::open_bound(directory, profile, schema, None)
    }

    fn open_bound(
        directory: &Path,
        profile: u128,
        schema: Schema,
        expected_identity: Option<u128>,
    ) -> Result<Self, StoreError> {
        if profile == 0 {
            return Err(StoreError::InvalidId);
        }
        if import::reserved(directory)
            || favorites::reserved(directory)
            || history::reserved(directory)
        {
            return Err(StoreError::RecoveryRequired);
        }
        let lock = directory.join("profile.lock");
        // An uncertain save must never initialize a new destination, even
        // if the previous lock vanished after the directory was inspected.
        let fresh = if expected_identity.is_some() {
            None
        } else {
            match File::create_new(&lock) {
                Ok(file) => Some(file),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => None,
                Err(_) => return Err(StoreError::Unavailable),
            }
        };
        let (writer, first_use) = match fresh {
            Some(file) => (file, true),
            None => (
                File::options()
                    .read(true)
                    .write(true)
                    .open(lock)
                    .map_err(|_| StoreError::Unavailable)?,
                false,
            ),
        };
        writer.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => StoreError::ProfileInUse,
            TryLockError::Error(_) => StoreError::Unavailable,
        })?;
        let writer = WriterLock(writer);
        let desktop_id = (schema == Schema::Desktop)
            .then(|| desktop::check_lock(&writer.0, first_use, profile))
            .transpose()?;
        if expected_identity.is_some() && desktop_id != expected_identity {
            return Err(StoreError::ProfileMismatch);
        }

        let path = directory.join("profile.sqlite");
        let initialize = match path.symlink_metadata() {
            Ok(metadata) if metadata.is_file() && metadata.len() > 0 => false,
            Ok(_) => return Err(StoreError::RecoveryRequired),
            Err(error) if error.kind() == ErrorKind::NotFound && first_use => {
                File::create_new(&path).map_err(|_| StoreError::Unavailable)?;
                true
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Err(StoreError::RecoveryRequired);
            }
            Err(_) => return Err(StoreError::Unavailable),
        };
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let flags = if schema == Schema::Desktop {
            flags | OpenFlags::SQLITE_OPEN_NOFOLLOW
        } else {
            flags
        };
        let mut db = Connection::open_with_flags(path, flags)?;
        db.busy_timeout(Duration::ZERO)?;
        // Also hold SQLite's own database lock. A second directory can
        // otherwise hold a different writer file for a hard-linked database.
        db.execute_batch(
            "PRAGMA trusted_schema = OFF;
             PRAGMA foreign_keys = ON;
             PRAGMA synchronous = EXTRA;
             PRAGMA fullfsync = ON;
             PRAGMA journal_size_limit = 0;
             PRAGMA locking_mode = EXCLUSIVE;",
        )?;
        if schema == Schema::Desktop {
            db.execute_batch("PRAGMA secure_delete = ON;")?;
        }
        let tx = db.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        if initialize && let Some(identity) = desktop_id {
            desktop::initialize(&tx, profile, identity)?;
        } else if initialize {
            tx.execute_batch(
                "CREATE TABLE profile (
                    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
                    id BLOB UNIQUE NOT NULL CHECK (length(id) = 16),
                    revision INTEGER NOT NULL CHECK (revision >= 0),
                    payload BLOB NOT NULL
                 ) STRICT;
                 CREATE TABLE receipts (
                    profile BLOB NOT NULL REFERENCES profile(id),
                    intent BLOB NOT NULL CHECK (length(intent) = 16),
                    revision INTEGER UNIQUE NOT NULL CHECK (revision > 0),
                    request BLOB NOT NULL,
                    PRIMARY KEY (profile, intent)
                 ) STRICT;
                 PRAGMA user_version = 1;",
            )?;
            tx.execute(
                "INSERT INTO profile VALUES (1, ?1, 0, x'')",
                [profile.to_be_bytes()],
            )?;
            if schema == Schema::Profile {
                profile::initialize(&tx, profile)?;
            }
        }
        verify(&tx, profile, schema).map_err(recovery_error)?;
        if let Some(identity) = desktop_id
            && desktop::identity(&tx)? != identity
        {
            return Err(StoreError::ProfileMismatch);
        }
        tx.commit()?;
        Ok(Self {
            profile,
            db,
            _writer: writer,
            uncertain: false,
            #[cfg(test)]
            interrupt: None,
        })
    }

    fn check(&self, profile: u128) -> Result<(), StoreError> {
        if self.profile != profile {
            return Err(StoreError::ProfileMismatch);
        }
        if self.uncertain || !self.db.is_autocommit() {
            return Err(StoreError::OutcomeUnknown);
        }
        Ok(())
    }

    pub fn load(&self, profile: u128) -> Result<Snapshot, StoreError> {
        self.check(profile)?;
        Ok(self.db.query_row(
            "SELECT revision, payload FROM profile WHERE id = ?1",
            [profile.to_be_bytes()],
            |row| {
                Ok(Snapshot {
                    revision: row.get(0)?,
                    payload: row.get(1)?,
                })
            },
        )?)
    }

    /// Check the exact input before resolving live targets or deriving a new
    /// snapshot. Only Ok(None) establishes the absence of a receipt.
    pub fn lookup(
        &self,
        profile: u128,
        intent: u128,
        expected_revision: u64,
        request: &[u8],
    ) -> Result<Option<Receipt>, StoreError> {
        self.check(profile)?;
        lookup(&self.db, profile, intent, expected_revision, request)
    }

    /// Bind the exact canonical request (including targets and options) and
    /// base revision to the intent. The derived payload is never replayed.
    /// After OutcomeUnknown, drop this store, reopen and look up the intent.
    pub fn commit(
        &mut self,
        profile: u128,
        intent: u128,
        expected_revision: u64,
        request: &[u8],
        payload: &[u8],
    ) -> Result<Commit, StoreError> {
        self.check(profile)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(receipt) = lookup(&tx, profile, intent, expected_revision, request)? {
            return Ok(Commit::AlreadyCommitted(receipt));
        }
        let id = profile.to_be_bytes();
        let current: u64 =
            tx.query_row("SELECT revision FROM profile WHERE id = ?1", [id], |row| {
                row.get(0)
            })?;
        if current != expected_revision {
            return Err(StoreError::Conflict(current));
        }
        if current == i64::MAX as u64 {
            return Err(StoreError::RevisionExhausted);
        }
        let revision = current + 1;
        let updated = tx.execute(
            "UPDATE profile SET revision = ?1, payload = ?2 WHERE id = ?3 AND revision = ?4",
            params![revision, payload, id, current],
        )?;
        let inserted = tx.execute(
            "INSERT INTO receipts (profile, intent, revision, request) VALUES (?1, ?2, ?3, ?4)",
            params![id, intent.to_be_bytes(), revision, request],
        )?;
        if updated != 1 || inserted != 1 {
            return Err(StoreError::RecoveryRequired);
        }
        finish(
            tx,
            &mut self.uncertain,
            #[cfg(test)]
            self.interrupt,
        )?;
        Ok(Commit::Committed(Receipt { revision }))
    }
}

fn finish(
    tx: rusqlite::Transaction<'_>,
    uncertain: &mut bool,
    #[cfg(test)] interrupt: Option<tests::Cut>,
) -> Result<(), StoreError> {
    #[cfg(test)]
    if interrupt == Some(tests::Cut::BeforeCommit) {
        // Force dirty pages out of SQLite's cache before killing the writer.
        tx.cache_flush().unwrap();
        std::process::exit(tests::Cut::BeforeCommit as i32);
    }
    if tx.commit().is_err() {
        *uncertain = true;
        return Err(StoreError::OutcomeUnknown);
    }
    #[cfg(test)]
    if interrupt == Some(tests::Cut::AfterCommit) {
        std::process::exit(tests::Cut::AfterCommit as i32);
    }
    Ok(())
}

fn recovery_error(error: StoreError) -> StoreError {
    match error {
        StoreError::Unavailable => StoreError::RecoveryRequired,
        _ => error,
    }
}

fn verify(db: &Connection, profile: u128, schema: Schema) -> Result<(), StoreError> {
    let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version != schema as i64 {
        return Err(StoreError::RecoveryRequired);
    }
    let stored: [u8; 16] =
        db.query_row("SELECT id FROM profile WHERE singleton = 1", [], |row| {
            row.get(0)
        })?;
    if stored != profile.to_be_bytes() {
        return Err(StoreError::ProfileMismatch);
    }
    // Every successful revision has one unique, positive receipt. A missing
    // receipt must never be treated as permission to repeat an old operation.
    let consistent: bool = db.query_row(
        "SELECT revision = (SELECT count(*) FROM receipts)
            AND revision = coalesce((SELECT max(revision) FROM receipts), 0)
            AND NOT EXISTS (SELECT 1 FROM receipts WHERE profile != ?1 OR intent = zeroblob(16))
         FROM profile WHERE id = ?1",
        [stored],
        |row| row.get(0),
    )?;
    let integrity: String = db.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
    if !consistent || integrity != "ok" || db.prepare("PRAGMA foreign_key_check")?.exists([])? {
        return Err(StoreError::RecoveryRequired);
    }
    match schema {
        Schema::Opaque => {
            db.prepare("SELECT payload FROM profile")?;
        }
        Schema::Profile => {
            profile::recover(db, profile)?;
        }
        Schema::Desktop => desktop::verify(db, profile)?,
    }
    Ok(())
}

fn lookup(
    db: &Connection,
    profile: u128,
    intent: u128,
    expected_revision: u64,
    request: &[u8],
) -> Result<Option<Receipt>, StoreError> {
    if intent == 0 {
        return Err(StoreError::InvalidId);
    }
    let existing: Option<(u64, bool)> = db
        .query_row(
            "SELECT revision, request = ?3 FROM receipts WHERE profile = ?1 AND intent = ?2",
            params![profile.to_be_bytes(), intent.to_be_bytes(), request],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match existing {
        Some((revision, true)) if expected_revision.checked_add(1) == Some(revision) => {
            Ok(Some(Receipt { revision }))
        }
        Some(_) => Err(StoreError::IntentMismatch),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests;
