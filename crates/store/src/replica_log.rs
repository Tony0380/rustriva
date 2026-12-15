//! A bounded SQLite journal for one offline replica of a regular profile.

mod directory;
#[cfg(test)]
mod tests;

use super::{
    StoreError::{self, *},
    WriterLock, finish, recovery_error,
};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use rustriva_core::identity::ProfileId;
use sha2::{Digest, Sha256};
use std::{path::Path, slice};

type Result<T> = std::result::Result<T, StoreError>;
type Hash = [u8; 32];

pub const MAX_RECORDS: usize = 64;
pub const MAX_RECORD_BYTES: usize = 64 * 1024;
/// Includes the four-byte length before each record.
pub const MAX_BATCH_BYTES: usize = 1024 * 1024;
pub const MAX_JOURNAL_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_COMMITS: u64 = 1024;
pub const MAX_PAGE: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    profile: ProfileId,
    replica: u64,
}

impl Binding {
    /// Resolve regular context ownership before constructing this binding.
    pub fn new(profile: ProfileId, replica: u64) -> Result<Self> {
        if replica == 0 {
            return Err(InvalidId);
        }
        Ok(Self { profile, replica })
    }

    pub fn profile(self) -> ProfileId {
        self.profile
    }

    pub fn replica(self) -> u64 {
        self.replica
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub binding: Binding,
    pub revision: u64,
    pub epoch: u64,
}

pub enum Change<'a> {
    Operations(&'a [&'a [u8]]),
    /// A logical revocation, with replayable membership evidence from the caller.
    Revoke {
        payload: &'a [u8],
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Receipt {
    pub intent: u128,
    pub state: State,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Commit {
    Committed(Receipt),
    AlreadyCommitted(Receipt),
}

#[derive(Clone, PartialEq, Eq)]
pub struct Entry {
    pub receipt: Receipt,
    pub change: Record,
}

/// Recovered data is opaque to the writer. Replay it through the caller's model.
#[derive(Clone, PartialEq, Eq)]
pub enum Record {
    Operations(Vec<Vec<u8>>),
    Revoke(Vec<u8>),
}

pub struct ReplicaLog {
    db: Connection,
    // Drop SQLite before releasing the file lock.
    _lock: WriterLock,
    binding: Binding,
    identity: u128,
    uncertain: bool,
    #[cfg(test)]
    interrupt: Option<super::tests::Cut>,
}

impl ReplicaLog {
    /// Open a dedicated directory or initialize it if empty.
    pub fn open(dir: &Path, binding: Binding) -> Result<Self> {
        directory::open(dir, binding, None)
    }

    /// Reopen the same physical journal without initializing a missing one.
    pub fn reopen(dir: &Path, binding: Binding, identity: u128) -> Result<Self> {
        directory::open(dir, binding, Some(identity))
    }

    pub fn identity(&self) -> u128 {
        self.identity
    }

    pub fn state(&self) -> Result<State> {
        self.check()?;
        Ok(head(&self.db, self.binding, self.identity)?.state)
    }

    /// Recover at most one page of committed entries, in order after the given revision.
    pub fn entries_after(&self, revision: u64, limit: usize) -> Result<Vec<Entry>> {
        let current = self.state()?.revision;
        if limit == 0 || limit > MAX_PAGE || revision > current {
            return Err(InvalidChange);
        }
        let mut stmt = self.db.prepare(
            "SELECT revision, intent, epoch, kind, payload FROM commits
             WHERE revision > ?1 ORDER BY revision LIMIT ?2",
        )?;
        let mut rows = stmt.query(params![revision, limit])?;
        let count = ((current - revision) as usize).min(limit);
        let mut entries = Vec::with_capacity(count);
        while let Some(row) = rows.next()? {
            let committed = Stored::read(self.binding, row)
                .map_err(StoreError::from)
                .map_err(recovery_error)?;
            if committed.receipt.state.revision != revision + entries.len() as u64 + 1 {
                return Err(RecoveryRequired);
            }
            entries.push(committed.into_entry()?);
        }
        if entries.len() != count {
            return Err(RecoveryRequired);
        }
        Ok(entries)
    }

    /// Commit one ordered batch or revocation and its receipt in a single transaction.
    /// Retry with the original state, intent and bytes even after later commits.
    pub fn commit(&mut self, expected: State, intent: u128, change: Change<'_>) -> Result<Commit> {
        self.check()?;
        if expected.binding != self.binding {
            return Err(ProfileMismatch);
        }
        if intent == 0 {
            return Err(InvalidId);
        }
        let (kind, payload) = encode(change)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let previous = tx
            .query_row(
                "SELECT revision, intent, epoch, kind, payload FROM commits WHERE intent = ?1",
                [intent.to_be_bytes()],
                |row| Stored::read(self.binding, row),
            )
            .optional()
            .map_err(StoreError::from)
            .map_err(recovery_error)?;
        let epoch = expected.epoch.checked_add(kind.epoch_increment());
        if let Some(previous) = previous {
            return if Some(previous.receipt.state.revision) == expected.revision.checked_add(1)
                && Some(previous.receipt.state.epoch) == epoch
                && previous.kind == kind
                && previous.payload == payload
            {
                Ok(Commit::AlreadyCommitted(previous.receipt))
            } else {
                Err(IntentMismatch)
            };
        }
        let before = head(&tx, self.binding, self.identity)?;
        if before.state != expected {
            return Err(Conflict(before.state.revision));
        }
        let bytes = before.bytes + payload.len() as u64;
        if before.state.revision == MAX_COMMITS || bytes > MAX_JOURNAL_BYTES {
            return Err(InvalidChange);
        }
        let state = State {
            revision: expected.revision + 1,
            epoch: epoch.ok_or(RevisionExhausted)?,
            ..expected
        };
        let saved = Stored {
            receipt: Receipt { intent, state },
            kind,
            payload,
        };
        let digest = saved.extend(before.digest);
        if tx.execute(
            "UPDATE journal SET revision = ?1, epoch = ?2, bytes = ?3, digest = ?4
             WHERE singleton = 1 AND revision = ?5 AND epoch = ?6",
            params![
                state.revision,
                state.epoch,
                bytes,
                digest,
                expected.revision,
                expected.epoch,
            ],
        )? != 1
        {
            return Err(RecoveryRequired);
        }
        tx.execute(
            "INSERT INTO commits VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                state.revision,
                intent.to_be_bytes(),
                state.epoch,
                kind as u8,
                saved.payload
            ],
        )?;
        finish(
            tx,
            &mut self.uncertain,
            #[cfg(test)]
            self.interrupt,
        )?;
        Ok(Commit::Committed(saved.receipt))
    }

    fn check(&self) -> Result<()> {
        if self.uncertain || !self.db.is_autocommit() {
            return Err(OutcomeUnknown);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Operations = 0,
    Revoke = 1,
}

impl Kind {
    fn epoch_increment(self) -> u64 {
        u64::from(self == Self::Revoke)
    }
}

fn encode(change: Change<'_>) -> Result<(Kind, Vec<u8>)> {
    let (kind, records) = match &change {
        Change::Operations(records) => (Kind::Operations, *records),
        Change::Revoke { payload } => (Kind::Revoke, slice::from_ref(payload)),
    };
    if records.is_empty() || records.len() > MAX_RECORDS {
        return Err(InvalidChange);
    }
    let mut payload = Vec::new();
    for record in records {
        if record.is_empty()
            || record.len() > MAX_RECORD_BYTES
            || payload.len() + 4 + record.len() > MAX_BATCH_BYTES
        {
            return Err(InvalidChange);
        }
        payload.extend((record.len() as u32).to_be_bytes());
        payload.extend_from_slice(record);
    }
    Ok((kind, payload))
}

fn records(mut payload: &[u8], kind: Kind, mut visit: impl FnMut(&[u8])) -> Result<()> {
    if payload.is_empty() || payload.len() > MAX_BATCH_BYTES {
        return Err(RecoveryRequired);
    }
    let mut count = 0;
    while !payload.is_empty() {
        let (size, remaining) = payload.split_first_chunk().ok_or(RecoveryRequired)?;
        let size = u32::from_be_bytes(*size) as usize;
        count += 1;
        if count > MAX_RECORDS || size == 0 || size > MAX_RECORD_BYTES {
            return Err(RecoveryRequired);
        }
        let (record, rest) = remaining.split_at_checked(size).ok_or(RecoveryRequired)?;
        visit(record);
        payload = rest;
    }
    if kind == Kind::Revoke && count != 1 {
        return Err(RecoveryRequired);
    }
    Ok(())
}

struct Stored {
    receipt: Receipt,
    kind: Kind,
    payload: Vec<u8>,
}

impl Stored {
    fn read(binding: Binding, row: &Row<'_>) -> rusqlite::Result<Self> {
        let kind = match row.get::<_, u8>(3)? {
            0 => Kind::Operations,
            1 => Kind::Revoke,
            _ => return Err(rusqlite::Error::InvalidQuery),
        };
        Ok(Self {
            receipt: Receipt {
                intent: u128::from_be_bytes(row.get(1)?),
                state: State {
                    binding,
                    revision: row.get(0)?,
                    epoch: row.get(2)?,
                },
            },
            kind,
            payload: row.get(4)?,
        })
    }

    fn into_entry(self) -> Result<Entry> {
        let mut decoded = Vec::new();
        records(&self.payload, self.kind, |bytes| {
            decoded.push(bytes.to_vec())
        })?;
        let change = match self.kind {
            Kind::Operations => Record::Operations(decoded),
            Kind::Revoke => Record::Revoke(decoded.pop().ok_or(RecoveryRequired)?),
        };
        Ok(Entry {
            receipt: self.receipt,
            change,
        })
    }

    fn extend(&self, previous: Hash) -> Hash {
        let mut digest = Sha256::new();
        digest.update(previous);
        digest.update(self.receipt.intent.to_be_bytes());
        digest.update(self.receipt.state.revision.to_be_bytes());
        digest.update(self.receipt.state.epoch.to_be_bytes());
        digest.update([self.kind as u8]);
        digest.update(&self.payload);
        digest.finalize().into()
    }
}

struct Head {
    state: State,
    bytes: u64,
    digest: Hash,
}

fn head(db: &Connection, binding: Binding, identity: u128) -> Result<Head> {
    let (revision, epoch, bytes, digest) = db
        .query_row(
            "SELECT revision, epoch, bytes, digest FROM journal
             WHERE singleton = 1 AND profile = ?1 AND replica = ?2 AND identity = ?3",
            params![
                binding.profile.get().to_be_bytes(),
                binding.replica.to_be_bytes(),
                identity.to_be_bytes(),
            ],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .map_err(StoreError::from)
        .map_err(recovery_error)?;
    if revision > MAX_COMMITS || epoch > revision || bytes > MAX_JOURNAL_BYTES {
        return Err(RecoveryRequired);
    }
    Ok(Head {
        state: State {
            binding,
            revision,
            epoch,
        },
        bytes,
        digest,
    })
}
