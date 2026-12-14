use super::{History, Owner, ProfileId, Result, Snapshot, WriterLock, read, recovery_error};
use crate::StoreError::*;
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use std::fs::{File, TryLockError};
use std::io::{ErrorKind, Read, Write};
use std::path::Path;
use std::time::Duration;

const LOCK: &str = "history.lock";
const DB: &str = "history.sqlite";
const JOURNAL: &str = "history.sqlite-journal";
const MARKER: &[u8] = b"Rustriva history v1\n";

const COLLECTION: &str = "CREATE TABLE collection (
    singleton INTEGER PRIMARY KEY CHECK (singleton=1),
    profile BLOB NOT NULL CHECK (length(profile)=16),
    identity BLOB NOT NULL CHECK (length(identity)=16),
    revision INTEGER NOT NULL CHECK (revision>=0),
    digest BLOB NOT NULL CHECK (length(digest)=32)
) STRICT";
const VISITS: &str = "CREATE TABLE visits (
    id INTEGER PRIMARY KEY CHECK (id>0),
    url TEXT NOT NULL CHECK (length(CAST(url AS BLOB)) BETWEEN 1 AND 4096)
) STRICT";

pub(crate) fn reserved(dir: &Path) -> bool {
    [LOCK, DB, JOURNAL].into_iter().any(|name| {
        !matches!(dir.join(name).symlink_metadata(), Err(error) if error.kind() == ErrorKind::NotFound)
    })
}

fn initialized(dir: &Path) -> Result<bool> {
    if !dir.symlink_metadata().map_err(|_| Unavailable)?.is_dir() {
        return Err(RecoveryRequired);
    }
    let (mut lock, mut db, mut journal) = (false, false, false);
    for entry in dir.read_dir().map_err(|_| Unavailable)? {
        let entry = entry.map_err(|_| Unavailable)?;
        if !entry.file_type().map_err(|_| Unavailable)?.is_file() {
            return Err(RecoveryRequired);
        }
        match entry.file_name().to_str() {
            Some(LOCK) => lock = true,
            Some(DB) => db = true,
            Some(JOURNAL) => journal = true,
            _ => return Err(RecoveryRequired),
        }
    }
    if lock != db || journal && !db {
        return Err(RecoveryRequired);
    }
    Ok(db)
}

// Check the owner and collection identity before SQLite can recover a hot journal.
fn bind(dir: &Path, profile: ProfileId, existing: bool) -> Result<(WriterLock, Owner)> {
    let file = if existing {
        File::options().read(true).write(true).open(dir.join(LOCK))
    } else {
        File::create_new(dir.join(LOCK))
    }
    .map_err(|error| {
        if !existing && error.kind() == ErrorKind::AlreadyExists {
            ProfileInUse
        } else {
            Unavailable
        }
    })?;
    file.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => ProfileInUse,
        TryLockError::Error(_) => Unavailable,
    })?;
    let mut lock = WriterLock(file);
    let mut identity = [0; 16];
    if existing {
        let mut marker = [0; MARKER.len()];
        let mut stored = [0; 16];
        if lock.0.metadata().map_err(|_| Unavailable)?.len() != (MARKER.len() + 32) as u64
            || lock.0.read_exact(&mut marker).is_err()
            || marker != MARKER
            || lock.0.read_exact(&mut stored).is_err()
            || lock.0.read_exact(&mut identity).is_err()
            || identity == [0; 16]
            || !dir.join(DB).metadata().is_ok_and(|m| m.len() > 0)
        {
            return Err(RecoveryRequired);
        }
        if stored != profile.get().to_be_bytes() {
            return Err(ProfileMismatch);
        }
    } else {
        getrandom::fill(&mut identity).map_err(|_| Unavailable)?;
        if identity == [0; 16] {
            return Err(Unavailable);
        }
        lock.0
            .write_all(MARKER)
            .and_then(|_| lock.0.write_all(&profile.get().to_be_bytes()))
            .and_then(|_| lock.0.write_all(&identity))
            .and_then(|_| lock.0.sync_all())
            .map_err(|_| Unavailable)?;
        File::create_new(dir.join(DB)).map_err(|_| Unavailable)?;
    }
    Ok((
        lock,
        Owner {
            profile,
            identity: u128::from_be_bytes(identity),
        },
    ))
}

pub(super) fn open(dir: &Path, profile: ProfileId, bound: Option<u128>) -> Result<History> {
    let existing = initialized(dir)?;
    if !existing && bound.is_some() {
        return Err(RecoveryRequired);
    }
    // macOS temporary directories can have /var as a symlink ancestor.
    #[cfg(unix)]
    let dir = dir.canonicalize().map_err(|_| Unavailable)?;
    #[cfg(unix)]
    let dir = dir.as_path();
    let (lock, owner) = bind(dir, profile, existing)?;
    if bound.is_some_and(|expected| expected != owner.identity) {
        return Err(ProfileMismatch);
    }
    let mut db = Connection::open_with_flags(
        dir.join(DB),
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(Duration::ZERO)?;
    db.execute_batch(
        "PRAGMA trusted_schema = OFF; PRAGMA foreign_keys = ON;
         PRAGMA locking_mode = EXCLUSIVE; PRAGMA synchronous = EXTRA;
         PRAGMA fullfsync = ON; PRAGMA journal_size_limit = 0; PRAGMA secure_delete = ON;",
    )?;
    if db.query_row("PRAGMA journal_mode", [], |row| row.get::<_, String>(0))? != "delete" {
        return Err(RecoveryRequired);
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    if !existing {
        tx.execute_batch("PRAGMA application_id=0x52564849; PRAGMA user_version=1;")?;
        tx.execute(COLLECTION, [])?;
        tx.execute(VISITS, [])?;
        let empty = Snapshot {
            revision: 0,
            entries: Vec::new(),
            confirmation: owner.confirmation(0),
        };
        tx.execute(
            "INSERT INTO collection VALUES (1,?1,?2,0,?3)",
            params![
                profile.get().to_be_bytes(),
                owner.identity.to_be_bytes(),
                owner.digest(&empty)
            ],
        )?;
    }
    verify(&tx, owner).map_err(recovery_error)?;
    tx.commit()?;
    Ok(History {
        db,
        _lock: lock,
        owner,
        uncertain: false,
        #[cfg(test)]
        interrupt: None,
    })
}

fn verify(db: &Connection, owner: Owner) -> Result<()> {
    let known: bool = db.query_row(
        "SELECT (SELECT application_id FROM pragma_application_id)=0x52564849
            AND (SELECT user_version FROM pragma_user_version)=1
            AND (SELECT count(*) FROM sqlite_schema)=2
            AND EXISTS (SELECT 1 FROM sqlite_schema WHERE name='collection' AND sql=?1)
            AND EXISTS (SELECT 1 FROM sqlite_schema WHERE name='visits' AND sql=?2)",
        [COLLECTION, VISITS],
        |r| r.get(0),
    )?;
    if !known || db.query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0))? != "ok" {
        return Err(RecoveryRequired);
    }
    read(db, owner)?;
    Ok(())
}
