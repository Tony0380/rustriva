//! Deterministic replication for a regular profile's synthetic local records.
//! The caller owns membership, consent, durable append, and delivery.

use crate::local::{Denial, Origin};
use std::{collections::BTreeMap, fmt};

/// A Lamport clock followed by a stable tie-breaking replica identifier.
/// A creation's stamp also identifies that occurrence for its entire life.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Stamp {
    pub clock: u64,
    pub replica: u64,
}

#[derive(Clone, Eq, PartialEq)]
pub enum Change {
    Create { address: String, title: String },
    Rename { id: Stamp, title: String },
    Delete { id: Stamp },
}

#[derive(Clone, Eq, PartialEq)]
pub struct Operation {
    pub profile: u128,
    pub stamp: Stamp,
    pub change: Change,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Item<'a> {
    pub id: Stamp,
    pub address: &'a str,
    pub title: &'a str,
}

impl fmt::Debug for Operation {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("Operation(..)")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    TemporarySession,
    WrongProfile,
    InvalidId,
    InvalidValue,
    InvalidCausality,
    UnknownItem,
    RemovedItem,
    StampConflict,
    ClockExhausted,
}

impl fmt::Display for Error {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::TemporarySession => "Replication requires a regular profile.",
            Self::WrongProfile => "The profile does not match the replication scope.",
            Self::InvalidId => "A replica or operation identity is invalid.",
            Self::InvalidValue => "The operation contains invalid record data.",
            Self::InvalidCausality => "The operation does not follow the item's creation clock.",
            Self::UnknownItem => "The item does not exist in this replica.",
            Self::RemovedItem => "The item has been deleted.",
            Self::StampConflict => "An operation identity already has different data.",
            Self::ClockExhausted => "The replica clock cannot advance.",
        })
    }
}

impl std::error::Error for Error {}

#[derive(Default)]
struct Occurrence {
    title: Option<Stamp>,
    deleted: bool,
}

/// An in-memory projection. The owner must use a distinct nonzero replica ID
/// for each independently editing log and replay that log before making edits.
pub struct Replica {
    profile: u128,
    replica: u64,
    clock: u64,
    operations: BTreeMap<Stamp, Operation>,
    occurrences: BTreeMap<Stamp, Occurrence>,
}

impl Replica {
    pub fn new(origin: Origin<u128>, replica: u64) -> Result<Self, Error> {
        let profile = regular_profile(origin)?;
        if replica == 0 {
            return Err(Error::InvalidId);
        }
        Ok(Self {
            profile,
            replica,
            clock: 0,
            operations: BTreeMap::new(),
            occurrences: BTreeMap::new(),
        })
    }

    /// Stage one local action. The caller serializes prepare, durable append,
    /// and apply. Retain the staged operation when acknowledgement is uncertain.
    pub fn prepare(&self, change: Change) -> Result<Operation, Error> {
        if let Change::Rename { id, .. } | Change::Delete { id } = &change {
            if id.replica == 0 || id.clock == 0 {
                return Err(Error::InvalidId);
            }
            if self.occurrences.get(id).is_some_and(|item| item.deleted) {
                return Err(Error::RemovedItem);
            }
            if !matches!(
                self.operations.get(id).map(|op| &op.change),
                Some(Change::Create { .. })
            ) {
                return Err(Error::UnknownItem);
            }
        }
        let operation = Operation {
            profile: self.profile,
            stamp: Stamp {
                clock: self.clock.checked_add(1).ok_or(Error::ClockExhausted)?,
                replica: self.replica,
            },
            change,
        };
        self.check(Origin::Regular(self.profile), &operation)?;
        Ok(operation)
    }

    /// Validate within the caller's already authorized regular scope. A false
    /// result is a byte-for-byte logical retry. No state is changed here.
    pub fn check(&self, origin: Origin<u128>, operation: &Operation) -> Result<bool, Error> {
        if regular_profile(origin)? != self.profile || operation.profile != self.profile {
            return Err(Error::WrongProfile);
        }
        if let Some(previous) = self.operations.get(&operation.stamp) {
            return if previous == operation {
                Ok(false)
            } else {
                Err(Error::StampConflict)
            };
        }
        if operation.stamp.clock == 0 || operation.stamp.replica == 0 {
            return Err(Error::InvalidId);
        }
        match &operation.change {
            Change::Create { address, title } => {
                if address.is_empty() || !bounded_text(address, 4096) || !bounded_text(title, 1024)
                {
                    return Err(Error::InvalidValue);
                }
            }
            Change::Rename { id, title } => {
                validate_target(operation.stamp, *id)?;
                if !bounded_text(title, 1024) {
                    return Err(Error::InvalidValue);
                }
            }
            Change::Delete { id } => validate_target(operation.stamp, *id)?,
        }
        Ok(true)
    }

    /// Project an authorized operation after durable append or during replay.
    /// Even a new operation with no visible effect is recorded for exact retry.
    pub fn apply(&mut self, origin: Origin<u128>, operation: &Operation) -> Result<bool, Error> {
        if !self.check(origin, operation)? {
            return Ok(false);
        }
        let stamp = operation.stamp;
        let target = match operation.change {
            Change::Create { .. } => stamp,
            Change::Rename { id, .. } | Change::Delete { id } => id,
        };
        let item = self.occurrences.entry(target).or_default();
        if matches!(operation.change, Change::Delete { .. }) {
            item.deleted = true;
        } else {
            item.title = item.title.max(Some(stamp));
        }
        self.clock = self.clock.max(stamp.clock);
        self.operations.insert(stamp, operation.clone());
        Ok(true)
    }

    pub fn operations(&self) -> impl ExactSizeIterator<Item = &Operation> {
        self.operations.values()
    }

    pub fn items(&self) -> impl Iterator<Item = Item<'_>> {
        self.occurrences.iter().filter_map(|(&id, item)| {
            if item.deleted {
                return None;
            }
            let Change::Create { address, .. } = &self.operations.get(&id)?.change else {
                return None;
            };
            let title = match &self.operations.get(&item.title?)?.change {
                Change::Create { title, .. } | Change::Rename { title, .. } => title,
                Change::Delete { .. } => return None,
            };
            Some(Item { id, address, title })
        })
    }
}

fn validate_target(stamp: Stamp, id: Stamp) -> Result<(), Error> {
    if id.replica == 0 || id.clock == 0 {
        return Err(Error::InvalidId);
    }
    if stamp.clock <= id.clock {
        return Err(Error::InvalidCausality);
    }
    Ok(())
}

fn regular_profile(origin: Origin<u128>) -> Result<u128, Error> {
    origin.persistent_profile().map_err(|error| match error {
        Denial::TemporarySession => Error::TemporarySession,
        _ => Error::WrongProfile,
    })
}

fn bounded_text(value: &str, max_bytes: usize) -> bool {
    value.len() <= max_bytes && !value.chars().any(char::is_control)
}
