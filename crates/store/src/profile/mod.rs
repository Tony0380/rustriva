mod intent;
mod migration;
mod rows;

use super::{Receipt, Schema, Store, StoreError, finish, recovery_error};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use rustriva_core::{
    identity::{LayoutId, ProfileId},
    intents::IntentKey,
    reducer::{Deletion, Graph},
};
use std::path::Path;

pub use intent::Command;
use intent::Fingerprint;
pub(super) use migration::initialize;
pub(super) use rows::recover;

pub struct Recovered {
    pub graph: Graph,
    pub language: String,
    pub active_layout: Option<LayoutId>,
    /// Reserve every old ID, even gaps left by tabs absent from a desktop save.
    pub legacy_issued: u32,
}

#[derive(Clone)]
pub struct ProfileIntent {
    pub key: IntentKey,
    pub expected_revision: u64,
    pub command: Command,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProfileReceipt {
    pub key: IntentKey,
    pub revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileCommit {
    Committed(ProfileReceipt),
    AlreadyCommitted(ProfileReceipt),
}

/// A single-writer port for regular CORE graphs. No native connection,
/// navigation authority, private session or slot binding survives recovery.
pub struct ProfileStore(Store);

impl ProfileStore {
    /// Create a new profile or validate an existing normalized profile. This
    /// never silently upgrades a desktop database. See [Self::migrate].
    pub fn open(directory: impl AsRef<Path>, profile: ProfileId) -> Result<Self, StoreError> {
        Store::open_schema(directory.as_ref(), profile.get(), Schema::Profile).map(Self)
    }

    pub fn load(&self, profile: ProfileId) -> Result<Recovered, StoreError> {
        self.0.check(profile.get())?;
        recover(&self.0.db, profile.get()).map_err(recovery_error)
    }

    /// Check the ledger before consulting host state, requesting a close
    /// decision or preparing a change. Only Ok(None) establishes absence.
    pub fn lookup(&self, intent: &ProfileIntent) -> Result<Option<ProfileReceipt>, StoreError> {
        self.0.check(intent.key.profile.get())?;
        lookup(&self.0.db, intent, &intent.fingerprint()?)
    }

    /// Resolve a v1 ledger entry after upgrading, without permitting opaque writes.
    pub fn lookup_legacy(
        &self,
        key: IntentKey,
        base: u64,
        request: &[u8],
    ) -> Result<Option<Receipt>, StoreError> {
        self.0.check(key.profile.get())?;
        let found = super::lookup(&self.0.db, key.profile.get(), key.id.get(), base, request)?;
        if found.is_some() && !self.0.db.prepare(
            "SELECT 1 FROM receipts WHERE profile = ?1 AND intent = ?2 AND command = 'legacy'",
        )?.exists([key.profile.get().to_be_bytes(), key.id.get().to_be_bytes()])? {
            return Err(StoreError::IntentMismatch);
        }
        Ok(found)
    }

    /// The caller resolves host readiness first. A delete also needs CORE's
    /// confirmation for the current owners. A retry resolves before either
    /// membership or confirmation is consulted. Publish only after COMMIT.
    pub fn commit(
        &mut self,
        live: &mut Graph,
        intent: &ProfileIntent,
        review: Option<&Deletion>,
    ) -> Result<ProfileCommit, StoreError> {
        let key = intent.key;
        self.0.check(key.profile.get())?;
        if live.snapshot().profile != key.profile {
            return Err(StoreError::ProfileMismatch);
        }
        let fingerprint = intent.fingerprint()?;
        let tx = self
            .0
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(receipt) = lookup(&tx, intent, &fingerprint)? {
            return Ok(ProfileCommit::AlreadyCommitted(receipt));
        }
        let saved = recover(&tx, key.profile.get()).map_err(recovery_error)?;
        let current = saved.graph.snapshot();
        if intent.expected_revision != current.revision || live.snapshot() != current {
            return Err(StoreError::Conflict(current.revision));
        }
        if current.revision == i64::MAX as u64 {
            return Err(StoreError::RevisionExhausted);
        }
        let candidate = intent.reduce(live, review, saved.legacy_issued)?;
        let next = candidate.snapshot();
        let active = match &intent.command {
            Command::OpenWindow(_, layout) => Some(layout.target.layout),
            Command::Show(_, target) => Some(target.layout),
            _ => saved
                .active_layout
                .filter(|id| !next.retired.layouts.contains(id)),
        };
        let profile = key.profile.get().to_be_bytes();
        rows::one(tx.execute(
            "UPDATE profile SET revision = ?1 WHERE id = ?2 AND revision = ?3",
            params![next.revision, profile, current.revision],
        )?)?;
        rows::one(tx.execute(
            "INSERT INTO receipts (profile, intent, revision, request, command)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                profile,
                key.id.get().to_be_bytes(),
                next.revision,
                fingerprint.digest,
                fingerprint.kind
            ],
        )?)?;
        rows::save(&tx, next, active, &current.retired)?;
        let receipt = ProfileReceipt {
            key,
            revision: next.revision,
        };
        finish(
            tx,
            &mut self.0.uncertain,
            #[cfg(test)]
            self.0.interrupt,
        )?;
        *live = candidate;
        Ok(ProfileCommit::Committed(receipt))
    }
}

fn lookup(
    db: &Connection,
    intent: &ProfileIntent,
    input: &Fingerprint,
) -> Result<Option<ProfileReceipt>, StoreError> {
    let key = intent.key;
    let found: Option<(u64, bool)> = db
        .query_row(
            "SELECT revision, command = ?3 AND request = ?4 FROM receipts
         WHERE profile = ?1 AND intent = ?2",
            params![
                key.profile.get().to_be_bytes(),
                key.id.get().to_be_bytes(),
                input.kind,
                input.digest
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match found {
        Some((revision, true)) if intent.expected_revision.checked_add(1) == Some(revision) => {
            Ok(Some(ProfileReceipt { key, revision }))
        }
        Some(_) => Err(StoreError::IntentMismatch),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests;
