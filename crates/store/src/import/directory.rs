use super::{Destination, Error, ImportStore, Result, WriterLock, record};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use std::fs::{self, File, TryLockError};
use std::io::{ErrorKind, Read, Write};
use std::path::Path;
use std::time::Duration;

const LOCK: &str = "imports.lock";
const DB: &str = "imports.sqlite";
const JOURNAL: &str = "imports.sqlite-journal";
const MARKER: &[u8] = b"Rustriva import destination v1\n";

/// Even a partial destination must not be initialized as a desktop profile.
pub(crate) fn reserved(path: &Path) -> bool {
    [LOCK, DB, JOURNAL].into_iter().any(|name| {
        !matches!(path.join(name).symlink_metadata(), Err(e) if e.kind() == ErrorKind::NotFound)
    })
}

fn initialized(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Ok(m) if m.is_dir() => (),
        _ => return Err(Error::Unavailable),
    }
    let mut lock = false;
    let mut db = false;
    let mut journal = false;
    for entry in path.read_dir().map_err(|_| Error::Unavailable)? {
        let entry = entry.map_err(|_| Error::Unavailable)?;
        if !entry.file_type().is_ok_and(|t| t.is_file()) {
            return Err(Error::RecoveryRequired);
        }
        match entry.file_name().to_str() {
            Some(LOCK) => lock = true,
            Some(DB) => db = true,
            Some(JOURNAL) => journal = true,
            _ => return Err(Error::RecoveryRequired),
        }
    }
    if lock != db || journal && !db {
        return Err(Error::RecoveryRequired);
    }
    Ok(db)
}

pub(super) fn open(
    path: &Path,
    profile: u128,
    bound: Option<u128>,
    writable: bool,
) -> Result<Option<ImportStore>> {
    if profile == 0 || bound == Some(0) || path.as_os_str().is_empty() {
        return Err(Error::Invalid);
    }
    let existing = initialized(path)?;
    if !existing && !writable {
        return Ok(None);
    }
    let file = if existing {
        File::options()
            .read(true)
            .write(writable)
            .open(path.join(LOCK))
            .map_err(|_| Error::Unavailable)?
    } else {
        fs::create_dir_all(path).map_err(|_| Error::Unavailable)?;
        File::create_new(path.join(LOCK)).map_err(|_| Error::InUse)?
    };
    (if writable {
        file.try_lock()
    } else {
        file.try_lock_shared()
    })
    .map_err(|e| match e {
        TryLockError::WouldBlock => Error::InUse,
        _ => Error::Unavailable,
    })?;
    let mut lock = WriterLock(file);
    if existing {
        let mut marker = Vec::new();
        (&mut lock.0)
            .take(MARKER.len() as u64 + 1)
            .read_to_end(&mut marker)
            .map_err(|_| Error::Unavailable)?;
        if marker != MARKER || !path.join(DB).metadata().is_ok_and(|m| m.len() > 0) {
            return Err(Error::RecoveryRequired);
        }
    } else {
        lock.0
            .write_all(MARKER)
            .and_then(|_| lock.0.sync_all())
            .map_err(|_| Error::Unavailable)?;
        File::create_new(path.join(DB)).map_err(|_| Error::Unavailable)?;
    }
    // macOS may place temporary directories below /var, a symlink to
    // /private/var. Resolve the checked directory only. SQLite must still
    // reject a symlink substituted for the database itself.
    #[cfg(unix)]
    let path = path.canonicalize().map_err(|_| Error::Unavailable)?;
    let flags = if writable {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let mut db = Connection::open_with_flags(
        path.join(DB),
        flags | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(Duration::ZERO)?;
    db.execute_batch("PRAGMA trusted_schema = OFF; PRAGMA foreign_keys = ON;")?;
    if writable {
        db.execute_batch(
            "PRAGMA locking_mode = EXCLUSIVE; PRAGMA synchronous = EXTRA;
            PRAGMA fullfsync = ON; PRAGMA journal_size_limit = 0; PRAGMA secure_delete = ON;",
        )?;
    } else {
        db.execute_batch("PRAGMA query_only = ON;")?;
    }
    if !existing {
        let identity = if let Some(identity) = bound {
            identity
        } else {
            let mut bytes = [0; 16];
            getrandom::fill(&mut bytes).map_err(|_| Error::Unavailable)?;
            u128::from_be_bytes(bytes)
        };
        let tx = db.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        tx.execute_batch(include_str!("schema.sql"))?;
        tx.execute(
            "INSERT INTO destination VALUES (1,?1,?2,0)",
            params![profile.to_be_bytes(), identity.to_be_bytes()],
        )?;
        tx.commit()?;
    }
    let destination = verify(&db, profile, bound).map_err(|e| {
        if e == Error::Unavailable {
            Error::RecoveryRequired
        } else {
            e
        }
    })?;
    Ok(Some(ImportStore {
        db,
        _lock: lock,
        destination,
        writable,
        uncertain: false,
        #[cfg(test)]
        interrupt: None,
    }))
}

fn verify(db: &Connection, profile: u128, bound: Option<u128>) -> Result<Destination> {
    let checked: bool = db.query_row(
        "SELECT (SELECT application_id FROM pragma_application_id) = 0x5256494d
         AND (SELECT user_version FROM pragma_user_version) = 1
         AND NOT EXISTS (SELECT 1 FROM sqlite_schema WHERE type IN ('trigger','view'))",
        [],
        |r| r.get(0),
    )?;
    if !checked
        || db.query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0))? != "ok"
        || db.prepare("PRAGMA foreign_key_check")?.exists([])?
    {
        return Err(Error::RecoveryRequired);
    }
    let (owner, id, consistent): ([u8; 16], [u8; 16], bool) = db.query_row(
        "SELECT profile,identity,revision = (SELECT count(*) FROM changes)
            AND revision = coalesce((SELECT max(revision) FROM changes),0)
         FROM destination WHERE singleton = 1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let identity = u128::from_be_bytes(id);
    if owner != profile.to_be_bytes() || bound.is_some_and(|expected| identity != expected) {
        return Err(Error::ProfileMismatch);
    }
    // Require one original receipt, optionally one undo receipt, and no
    // intervening edits in a reversed batch. Successful undo purges its rows.
    if !consistent || db.prepare(
        "SELECT 1 FROM batches b WHERE
         NOT EXISTS (SELECT 1 FROM changes c WHERE c.batch=b.batch AND c.kind='apply'
            AND c.revision=b.revision AND c.digest=b.original)
         OR (b.undone IS NOT NULL AND (
             NOT EXISTS (SELECT 1 FROM changes c WHERE c.batch=b.batch AND c.kind='undo'
                 AND c.revision=b.undone AND c.digest=b.original)
             OR EXISTS (SELECT 1 FROM objects o WHERE o.batch=b.batch)))
         OR EXISTS (SELECT 1 FROM changes c WHERE c.batch=b.batch AND
              ((c.kind='apply' AND c.revision!=b.revision)
               OR (c.kind='undo' AND c.revision IS NOT b.undone)
               OR (c.kind IN ('edit','depend') AND (c.revision<=b.revision OR b.undone IS NOT NULL))))"
    )?.exists([])? {
        return Err(Error::RecoveryRequired);
    }
    let dest = Destination { profile, identity };
    let mut stmt = db.prepare("SELECT batch FROM batches")?;
    let ids = stmt.query_map([], |r| r.get::<_, [u8; 16]>(0))?;
    for id in ids {
        let item = record(db, dest, u128::from_be_bytes(id?))?.ok_or(Error::RecoveryRequired)?;
        if item.receipt.undone_at.is_none() {
            item.load(db)?;
        }
    }
    Ok(dest)
}
