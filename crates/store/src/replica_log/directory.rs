use super::{
    Binding, MAX_COMMITS, MAX_JOURNAL_BYTES, ReplicaLog, Result, Stored, WriterLock, head, records,
    recovery_error,
};
use crate::StoreError::{self, *};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, TryLockError},
    io::{ErrorKind, Read, Write},
    path::Path,
    time::Duration,
};

const LOCK: &str = "profile.lock";
const DB: &str = "profile.sqlite";
const ROLLBACK: &str = "profile.sqlite-journal";
const MARKER: &[u8] = b"Rustriva replica journal v1\n";

const JOURNAL: &str = "CREATE TABLE journal (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    profile BLOB NOT NULL CHECK (length(profile) = 16),
    replica BLOB NOT NULL CHECK (length(replica) = 8),
    identity BLOB NOT NULL CHECK (length(identity) = 16),
    revision INTEGER NOT NULL CHECK (revision >= 0),
    epoch INTEGER NOT NULL CHECK (epoch BETWEEN 0 AND revision),
    bytes INTEGER NOT NULL CHECK (bytes >= 0),
    digest BLOB NOT NULL CHECK (length(digest) = 32)
) STRICT";
const COMMITS: &str = "CREATE TABLE commits (
    revision INTEGER PRIMARY KEY CHECK (revision > 0),
    intent BLOB NOT NULL UNIQUE CHECK (length(intent) = 16 AND intent <> zeroblob(16)),
    epoch INTEGER NOT NULL CHECK (epoch BETWEEN 0 AND revision),
    kind INTEGER NOT NULL CHECK (kind IN (0, 1)),
    payload BLOB NOT NULL CHECK (length(payload) BETWEEN 5 AND 1048576)
) STRICT";

fn initialized(dir: &Path) -> Result<bool> {
    if !dir.symlink_metadata().map_err(|_| Unavailable)?.is_dir() {
        return Err(RecoveryRequired);
    }
    let (mut lock, mut db, mut rollback) = (false, false, false);
    for entry in dir.read_dir().map_err(|_| Unavailable)? {
        let entry = entry.map_err(|_| Unavailable)?;
        if !entry.file_type().map_err(|_| Unavailable)?.is_file() {
            return Err(RecoveryRequired);
        }
        match entry.file_name().to_str() {
            Some(LOCK) => lock = true,
            Some(DB) => db = true,
            Some(ROLLBACK) => rollback = true,
            _ => return Err(RecoveryRequired),
        }
    }
    if lock != db || rollback && !db {
        return Err(RecoveryRequired);
    }
    Ok(db)
}

fn bind(dir: &Path, binding: Binding, existing: bool) -> Result<(WriterLock, u128)> {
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
    let profile = binding.profile().get().to_be_bytes();
    let replica = binding.replica().to_be_bytes();
    if existing {
        let mut marker = [0; MARKER.len()];
        let mut stored_profile = [0; 16];
        let mut stored_replica = [0; 8];
        if lock.0.metadata().map_err(|_| Unavailable)?.len() != (MARKER.len() + 40) as u64
            || lock.0.read_exact(&mut marker).is_err()
            || marker != MARKER
            || lock.0.read_exact(&mut stored_profile).is_err()
            || lock.0.read_exact(&mut stored_replica).is_err()
            || lock.0.read_exact(&mut identity).is_err()
            || identity == [0; 16]
            || !dir.join(DB).metadata().is_ok_and(|m| m.len() > 0)
        {
            return Err(RecoveryRequired);
        }
        if (stored_profile, stored_replica) != (profile, replica) {
            return Err(ProfileMismatch);
        }
    } else {
        getrandom::fill(&mut identity).map_err(|_| Unavailable)?;
        if identity == [0; 16] {
            return Err(Unavailable);
        }
        lock.0
            .write_all(MARKER)
            .and_then(|_| lock.0.write_all(&profile))
            .and_then(|_| lock.0.write_all(&replica))
            .and_then(|_| lock.0.write_all(&identity))
            .and_then(|_| lock.0.sync_all())
            .map_err(|_| Unavailable)?;
        File::create_new(dir.join(DB)).map_err(|_| Unavailable)?;
    }
    Ok((lock, u128::from_be_bytes(identity)))
}

fn seed(binding: Binding, identity: u128) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(MARKER);
    digest.update(binding.profile().get().to_be_bytes());
    digest.update(binding.replica().to_be_bytes());
    digest.update(identity.to_be_bytes());
    digest.finalize().into()
}

pub(super) fn open(
    dir: &Path,
    binding: Binding,
    expected_identity: Option<u128>,
) -> Result<ReplicaLog> {
    let existing = initialized(dir)?;
    if !existing && expected_identity.is_some() {
        return Err(RecoveryRequired);
    }
    // macOS temporary directories can have a symlink ancestor such as /var.
    #[cfg(unix)]
    let dir = dir.canonicalize().map_err(|_| Unavailable)?;
    #[cfg(unix)]
    let dir = dir.as_path();
    // Refuse the wrong profile, replica or physical journal before SQLite opens it.
    let (lock, identity) = bind(dir, binding, existing)?;
    if expected_identity.is_some_and(|expected| identity != expected) {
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
        "PRAGMA trusted_schema = OFF; PRAGMA foreign_keys = ON; PRAGMA locking_mode = EXCLUSIVE;
         PRAGMA synchronous = EXTRA; PRAGMA fullfsync = ON; PRAGMA journal_size_limit = 0;",
    )?;
    if db.query_row("PRAGMA journal_mode", [], |row| row.get::<_, String>(0))? != "delete" {
        return Err(RecoveryRequired);
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    if !existing {
        tx.execute_batch("PRAGMA application_id = 0x5256524C; PRAGMA user_version = 1;")?;
        tx.execute(JOURNAL, [])?;
        tx.execute(COMMITS, [])?;
        tx.execute(
            "INSERT INTO journal VALUES (1, ?1, ?2, ?3, 0, 0, 0, ?4)",
            params![
                binding.profile().get().to_be_bytes(),
                binding.replica().to_be_bytes(),
                identity.to_be_bytes(),
                seed(binding, identity)
            ],
        )?;
    }
    verify(&tx, binding, identity).map_err(recovery_error)?;
    tx.commit()?;
    Ok(ReplicaLog {
        db,
        _lock: lock,
        binding,
        identity,
        uncertain: false,
        #[cfg(test)]
        interrupt: None,
    })
}

fn verify(db: &Connection, binding: Binding, identity: u128) -> Result<()> {
    let known: bool = db.query_row(
        "SELECT (SELECT application_id FROM pragma_application_id) = 0x5256524C
            AND (SELECT user_version FROM pragma_user_version) = 1
            AND (SELECT count(*) FROM sqlite_schema) = 3
            AND EXISTS (SELECT 1 FROM sqlite_schema WHERE name = 'journal' AND sql = ?1)
            AND EXISTS (SELECT 1 FROM sqlite_schema WHERE name = 'commits' AND sql = ?2)",
        [JOURNAL, COMMITS],
        |r| r.get(0),
    )?;
    if !known || db.query_row("PRAGMA integrity_check(1)", [], |r| r.get::<_, String>(0))? != "ok" {
        return Err(RecoveryRequired);
    }
    let expected = head(db, binding, identity)?;
    let (mut revision, mut epoch, mut bytes) = (0, 0, 0);
    let mut digest = seed(binding, identity);
    let mut stmt =
        db.prepare("SELECT revision, intent, epoch, kind, payload FROM commits ORDER BY revision")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let entry = Stored::read(binding, row).map_err(StoreError::from)?;
        records(&entry.payload, entry.kind, |_| {})?;
        revision += 1;
        epoch += entry.kind.epoch_increment();
        bytes += entry.payload.len() as u64;
        if revision > MAX_COMMITS
            || bytes > MAX_JOURNAL_BYTES
            || (revision, epoch) != (entry.receipt.state.revision, entry.receipt.state.epoch)
        {
            return Err(RecoveryRequired);
        }
        digest = entry.extend(digest);
    }
    if (revision, epoch, bytes, digest)
        != (
            expected.state.revision,
            expected.state.epoch,
            expected.bytes,
            expected.digest,
        )
    {
        return Err(RecoveryRequired);
    }
    Ok(())
}
