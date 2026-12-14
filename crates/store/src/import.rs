//! Write explicit, confirmed imports to a separate SQLite destination.
//! Neither the browser's regular profile nor an Edge source is writable here.
//! The caller owns consent and policy. This ledger verifies the exact request,
//! graph, revision and destination and retains receipts across edits and undo.
use crate::{StoreError, WriterLock};
use rusqlite::{Connection, TransactionBehavior, params};
use rustriva_core::transfer::{Counts, ImportGraph};
use sha2::{Digest, Sha256};
use std::path::Path;

mod directory;
pub(super) use directory::reserved;
mod rows;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ImportRequest {
    pub profile: u128,
    pub destination: u128,
    pub source: u128,
    pub batch: u128,
    pub base_revision: u64,
    pub input_digest: [u8; 32],
    /// The caller's confirmation hash binds the mapping, policy and choices.
    pub fingerprint: [u8; 32],
    pub allow_copy: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImportReceipt {
    pub profile: u128,
    pub destination: u128,
    pub batch: u128,
    /// The original apply revision survives both edits and reversal.
    pub revision: u64,
    pub undone_at: Option<u64>,
    pub counts: Counts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportStoreError {
    Invalid,
    ProfileMismatch,
    Stale,
    Conflict { affected: usize },
    CopyRequired,
    Unavailable,
    RecoveryRequired,
    InUse,
    DiskFull,
}

use ImportStoreError as Error;
type Result<T> = std::result::Result<T, Error>;

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        match StoreError::from(error) {
            StoreError::DiskFull => Self::DiskFull,
            StoreError::ProfileInUse => Self::InUse,
            StoreError::RecoveryRequired => Self::RecoveryRequired,
            _ => Self::Unavailable,
        }
    }
}

#[derive(Clone, Copy)]
struct Destination {
    profile: u128,
    identity: u128,
}

pub struct ImportStore {
    db: Connection,
    _lock: WriterLock,
    destination: Destination,
    writable: bool,
    uncertain: bool,
    #[cfg(test)]
    interrupt: Option<crate::tests::Cut>,
}

impl ImportStore {
    /// Require an empty, absent or previously initialized import directory.
    pub fn open(directory: impl AsRef<Path>, profile: u128) -> Result<Self> {
        directory::open(directory.as_ref(), profile, None, true)?.ok_or(Error::Unavailable)
    }

    /// Seed a fresh destination with the approved identity or check a prior one.
    pub fn open_bound(
        directory: impl AsRef<Path>,
        profile: u128,
        destination: u128,
    ) -> Result<Self> {
        directory::open(directory.as_ref(), profile, Some(destination), true)?
            .ok_or(Error::Unavailable)
    }

    /// Never create files, take a writer lock or recover a hot journal here.
    pub fn inspect(directory: impl AsRef<Path>, profile: u128) -> Result<Option<Self>> {
        directory::open(directory.as_ref(), profile, None, false)
    }

    pub fn identity(&self) -> u128 {
        self.destination.identity
    }

    pub fn profile(&self) -> u128 {
        self.destination.profile
    }

    fn check(&self) -> Result<()> {
        if self.uncertain || !self.db.is_autocommit() {
            return Err(Error::RecoveryRequired);
        }
        Ok(())
    }

    pub fn revision(&self) -> Result<u64> {
        self.check()?;
        revision(&self.db)
    }

    /// Newest apply first, including undone batches. No source strings.
    pub fn history(&self) -> Result<Vec<ImportReceipt>> {
        self.check()?;
        let mut stmt = self
            .db
            .prepare("SELECT batch FROM batches ORDER BY revision DESC")?;
        let ids = stmt.query_map([], |r| r.get::<_, [u8; 16]>(0))?;
        ids.map(|id| {
            let item = record(&self.db, self.destination, u128::from_be_bytes(id?))?;
            Ok(item.ok_or(Error::RecoveryRequired)?.receipt)
        })
        .collect()
    }

    pub fn get(&self, batch: u128) -> Result<Option<ImportGraph>> {
        self.check()?;
        match record(&self.db, self.destination, batch)? {
            Some(data) if data.receipt.undone_at.is_none() => Ok(Some(data.load(&self.db)?)),
            _ => Ok(None),
        }
    }

    /// Only current copies require a second-copy confirmation.
    pub fn has_copy(&self, source: u128, input_digest: [u8; 32]) -> Result<bool> {
        self.check()?;
        has_copy(&self.db, source, input_digest)
    }

    pub fn lookup(&self, request: &ImportRequest) -> Result<Option<ImportReceipt>> {
        self.check()?;
        Ok(lookup(&self.db, self.destination, request)?.map(|old| old.receipt))
    }

    fn transact<T>(&mut self, f: impl FnOnce(&Connection, Destination) -> Result<T>) -> Result<T> {
        self.check()?;
        if !self.writable {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let value = f(&tx, self.destination)?;
        crate::finish(
            tx,
            &mut self.uncertain,
            #[cfg(test)]
            self.interrupt,
        )
        .map_err(|_| Error::RecoveryRequired)?;
        Ok(value)
    }

    pub fn apply(&mut self, request: &ImportRequest, graph: &ImportGraph) -> Result<ImportReceipt> {
        if graph.batch != request.batch || (graph.favorites.is_empty() && graph.layouts.is_empty())
        {
            return Err(Error::Invalid);
        }
        graph.validate().map_err(|_| Error::Invalid)?;
        let hash = digest(graph)?;
        self.transact(|db, dest| {
            if let Some(old) = lookup(db, dest, request)? {
                if old.original != hash {
                    return Err(Error::Conflict { affected: 1 });
                }
                return Ok(old.receipt);
            }
            let rev = advance(db, request.base_revision)?;
            if has_copy(db, request.source, request.input_digest)? != request.allow_copy {
                return Err(Error::CopyRequired);
            }
            let batch = request.batch.to_be_bytes();
            let counts = rows::encode(&graph.counts())?;
            let seal = seal(request, hash, &counts);
            db.execute(
                "INSERT INTO batches(batch, source, input, fingerprint, allow_copy,
                                      revision, counts, original, seal)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    batch,
                    request.source.to_be_bytes(),
                    request.input_digest,
                    request.fingerprint,
                    request.allow_copy,
                    rev,
                    counts,
                    hash,
                    seal
                ],
            )?;
            rows::insert(db, graph)?;
            db.execute(
                "INSERT INTO changes VALUES (?1, ?2, 'apply', NULL, ?3)",
                params![rev, batch, hash],
            )?;
            let saved = lookup(db, dest, request)?.ok_or(Error::RecoveryRequired)?;
            if saved.load(db)? != *graph {
                return Err(Error::RecoveryRequired);
            }
            Ok(saved.receipt)
        })
    }

    /// An exact batch has one undo receipt. Resolve that receipt before
    /// checking the revision so a lost response remains safe to retry.
    pub fn undo(&mut self, batch: u128, expected_revision: u64) -> Result<ImportReceipt> {
        self.transact(|db, dest| {
            let saved = record(db, dest, batch)?.ok_or(Error::Invalid)?;
            if saved.receipt.undone_at.is_some() {
                return Ok(saved.receipt);
            }
            let key = batch.to_be_bytes();
            let affected: usize = db.query_row(
                "SELECT count(DISTINCT target) FROM changes WHERE batch = ?1",
                [key],
                |r| r.get(0),
            )?;
            if affected > 0 {
                return Err(Error::Conflict { affected });
            }
            let graph = saved.load(db)?;
            if digest(&graph)? != saved.original {
                return Err(Error::RecoveryRequired);
            }
            let rev = advance(db, expected_revision)?;
            let removed = db.execute("DELETE FROM objects WHERE batch = ?1", [key])?;
            let changed = db.execute(
                "UPDATE batches SET undone = ?1 WHERE batch = ?2 AND undone IS NULL",
                params![rev, key],
            )?;
            if changed != 1
                || removed
                    != graph.favorites.len()
                        + graph.groups.len()
                        + graph.layouts.len()
                        + graph.tabs.len()
                        + graph.skipped.len()
            {
                return Err(Error::RecoveryRequired);
            }
            db.execute(
                "INSERT INTO changes VALUES (?1, ?2, 'undo', NULL, ?3)",
                params![rev, key, saved.original],
            )?;
            Ok(ImportReceipt {
                undone_at: Some(rev),
                ..saved.receipt
            })
        })
    }

    pub fn rename(
        &mut self,
        batch: u128,
        id: u128,
        title: String,
        expected_revision: u64,
    ) -> Result<u64> {
        self.change(batch, id, Some(title), expected_revision)
    }

    /// Record a local dependency before publishing an external reference.
    /// This version deliberately requires review to detach a dependent.
    pub fn record_dependency(
        &mut self,
        batch: u128,
        id: u128,
        expected_revision: u64,
    ) -> Result<u64> {
        self.change(batch, id, None, expected_revision)
    }

    fn change(
        &mut self,
        batch: u128,
        id: u128,
        title: Option<String>,
        expected_revision: u64,
    ) -> Result<u64> {
        self.transact(|db, dest| {
            let saved = record(db, dest, batch)?
                .filter(|b| b.receipt.undone_at.is_none())
                .ok_or(Error::Invalid)?;
            let rev = advance(db, expected_revision)?;
            let mut graph = saved.load(db)?;
            let target = rows::row_id(&graph, id);
            let key = batch.to_be_bytes();
            let kind = if let Some(title) = title {
                graph.rename(id, title).map_err(|_| Error::Invalid)?;
                rows::update(db, &graph, target)?;
                "edit"
            } else {
                if !db
                    .prepare("SELECT 1 FROM objects WHERE batch = ?1 AND id = ?2")?
                    .exists(params![key, target])?
                {
                    return Err(Error::Invalid);
                }
                "depend"
            };
            db.execute(
                "INSERT INTO changes VALUES (?1,?2,?3,?4,?5)",
                params![rev, key, kind, target, digest(&graph)?],
            )?;
            if saved.load(db)? != graph {
                return Err(Error::RecoveryRequired);
            }
            Ok(rev)
        })
    }
}

fn revision(db: &Connection) -> Result<u64> {
    Ok(db.query_row(
        "SELECT revision FROM destination WHERE singleton = 1",
        [],
        |r| r.get(0),
    )?)
}

fn advance(db: &Connection, expected: u64) -> Result<u64> {
    if expected >= i64::MAX as u64 {
        return Err(Error::Invalid);
    }
    if db.execute(
        "UPDATE destination SET revision = revision + 1 WHERE revision = ?1",
        [expected],
    )? != 1
    {
        return Err(Error::Stale);
    }
    Ok(expected + 1)
}

fn has_copy(db: &Connection, source: u128, input: [u8; 32]) -> Result<bool> {
    Ok(db
        .prepare("SELECT 1 FROM batches WHERE source = ?1 AND input = ?2 AND undone IS NULL")?
        .exists(params![source.to_be_bytes(), input])?)
}

fn lookup(db: &Connection, dest: Destination, request: &ImportRequest) -> Result<Option<Batch>> {
    if request.profile != dest.profile || request.destination != dest.identity {
        return Err(Error::ProfileMismatch);
    }
    if request.batch == 0 || request.source == 0 {
        return Err(Error::Invalid);
    }
    let old = record(db, dest, request.batch)?;
    if old.as_ref().is_some_and(|b| b.request != *request) {
        return Err(Error::Conflict { affected: 1 });
    }
    Ok(old)
}

struct Batch {
    request: ImportRequest,
    receipt: ImportReceipt,
    original: [u8; 32],
}

impl Batch {
    fn load(&self, db: &Connection) -> Result<ImportGraph> {
        let batch = self.receipt.batch;
        let expected: [u8; 32] = db.query_row(
            "SELECT digest FROM changes WHERE batch = ?1 ORDER BY revision DESC LIMIT 1",
            [batch.to_be_bytes()],
            |r| r.get(0),
        )?;
        let graph = rows::load(db, batch)?;
        if graph.counts() != self.receipt.counts || digest(&graph)? != expected {
            return Err(Error::RecoveryRequired);
        }
        Ok(graph)
    }
}

fn record(db: &Connection, dest: Destination, batch: u128) -> Result<Option<Batch>> {
    let mut statement = db.prepare(
        "SELECT source,input,fingerprint,allow_copy,revision,undone,counts,original,seal FROM batches WHERE batch = ?1"
    )?;
    let mut query = statement.query([batch.to_be_bytes()])?;
    let Some(row) = query.next()? else {
        return Ok(None);
    };
    let revision: u64 = row.get(4)?;
    let request = ImportRequest {
        profile: dest.profile,
        destination: dest.identity,
        source: u128::from_be_bytes(row.get(0)?),
        batch,
        base_revision: revision.checked_sub(1).ok_or(Error::RecoveryRequired)?,
        input_digest: row.get(1)?,
        fingerprint: row.get(2)?,
        allow_copy: row.get(3)?,
    };
    let counts = row
        .get_ref(6)?
        .as_blob()
        .map_err(|_| Error::RecoveryRequired)?;
    let original = row.get(7)?;
    if counts.len() > 512 || row.get::<_, [u8; 32]>(8)? != seal(&request, original, counts) {
        return Err(Error::RecoveryRequired);
    }
    let receipt = ImportReceipt {
        profile: dest.profile,
        destination: dest.identity,
        batch,
        revision,
        undone_at: row.get(5)?,
        counts: serde_json::from_slice(counts).map_err(|_| Error::RecoveryRequired)?,
    };
    Ok(Some(Batch {
        request,
        receipt,
        original,
    }))
}

fn seal(request: &ImportRequest, original: [u8; 32], counts: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(b"rustriva/import/receipt/1")
        .chain_update(request.profile.to_be_bytes())
        .chain_update(request.destination.to_be_bytes())
        .chain_update(request.source.to_be_bytes())
        .chain_update(request.batch.to_be_bytes())
        .chain_update(request.base_revision.to_be_bytes())
        .chain_update(request.input_digest)
        .chain_update(request.fingerprint)
        .chain_update([u8::from(request.allow_copy)])
        .chain_update(original)
        .chain_update(counts)
        .finalize()
        .into()
}

// Stream the graph to the hasher instead of allocating a second export.
fn digest(graph: &ImportGraph) -> Result<[u8; 32]> {
    struct Sink(Sha256);
    impl std::io::Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut sink = Sink(Sha256::new());
    serde_json::to_writer(&mut sink, graph).map_err(|_| Error::Invalid)?;
    Ok(sink.0.finalize().into())
}
