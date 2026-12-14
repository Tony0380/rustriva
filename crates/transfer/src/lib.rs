//! An explicit, local import into a dedicated SQLite destination.
//!
//! The caller owns consent and file selection. The plan retains exactly the
//! data it reviewed. No source path, browser engine or network client enters
//! the mapping or commit path.
mod plan;
pub mod receive;

pub use plan::{Plan, Policy};
pub use rustriva_core::transfer::{Counts, ImportGraph};
use rustriva_edge_import::ImportError;
pub use rustriva_store::import::ImportReceipt as Receipt;
use rustriva_store::import::{ImportStore, ImportStoreError};
use std::fmt;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Input(ImportError),
    Invalid,
    ProfileMismatch,
    Stale,
    Expired,
    Policy,
    Confirmation,
    Conflict { affected: usize },
    CopyRequired,
    Unavailable,
    RecoveryRequired,
    InUse,
    DiskFull,
}

impl From<ImportStoreError> for Error {
    fn from(error: ImportStoreError) -> Self {
        match error {
            ImportStoreError::Invalid => Self::Invalid,
            ImportStoreError::ProfileMismatch => Self::ProfileMismatch,
            ImportStoreError::Stale => Self::Stale,
            ImportStoreError::Conflict { affected } => Self::Conflict { affected },
            ImportStoreError::CopyRequired => Self::CopyRequired,
            ImportStoreError::Unavailable => Self::Unavailable,
            ImportStoreError::RecoveryRequired => Self::RecoveryRequired,
            ImportStoreError::InUse => Self::InUse,
            ImportStoreError::DiskFull => Self::DiskFull,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Input(reason) => return reason.fmt(f),
            Self::Invalid => "Invalid import.",
            Self::ProfileMismatch => "The destination changed.",
            Self::Stale => "The destination changed. Review the files again.",
            Self::Expired => "The preview expired.",
            Self::Policy => "Import policy changed or blocks this selection.",
            Self::Confirmation => "The confirmation does not match the preview.",
            Self::Conflict { .. } => "The imported items have changed.",
            Self::CopyRequired => "Confirm importing another copy.",
            Self::Unavailable => "The import destination is unavailable.",
            Self::RecoveryRequired => "Reopen the import destination and check the result.",
            Self::InUse => "The import destination is in use.",
            Self::DiskFull => "There is not enough space to store the import.",
        })
    }
}

impl std::error::Error for Error {}

/// Only active batches contribute to counts. A fully undone destination
/// retains its last receipt and revision for recovery.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Status {
    pub revision: u64,
    pub latest: Option<Receipt>,
    pub active_batches: usize,
    pub counts: Counts,
}

pub struct Destination {
    directory: PathBuf,
    profile: u128,
    store: Option<ImportStore>,
}

fn location(path: &Path, profile: u128) -> Result<PathBuf, Error> {
    if profile == 0
        || path.as_os_str().is_empty()
        || path.components().any(|c| c == Component::ParentDir)
    {
        return Err(Error::Invalid);
    }
    std::path::absolute(path).map_err(|_| Error::Unavailable)
}

impl Destination {
    /// Open an existing import profile for writing and crash recovery.
    /// Empty and missing destinations stay empty until the first approval.
    pub fn open(path: impl AsRef<Path>, profile: u128) -> Result<Self, Error> {
        let directory = location(path.as_ref(), profile)?;
        let store = match directory.symlink_metadata() {
            Ok(meta) if !meta.is_dir() => return Err(Error::Invalid),
            Ok(_) => match directory.read_dir().map_err(|_| Error::Unavailable)?.next() {
                Some(Ok(_)) => Some(ImportStore::open(&directory, profile)?),
                Some(Err(_)) => return Err(Error::Unavailable),
                None => None,
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return Err(Error::Unavailable),
        };
        Ok(Self {
            directory,
            profile,
            store,
        })
    }

    fn inspect(path: &Path, profile: u128) -> Result<Self, Error> {
        let directory = location(path, profile)?;
        let store = ImportStore::inspect(&directory, profile)?;
        Ok(Self {
            directory,
            profile,
            store,
        })
    }

    /// Preview without opening a writer or creating any destination files.
    pub fn preview_at(
        path: impl AsRef<Path>,
        profile: u128,
        favorites: Option<&[u8]>,
        session: Option<&[u8]>,
        policy: Policy,
    ) -> Result<Plan, Error> {
        Self::inspect(path.as_ref(), profile)?.plan(favorites, session, policy)
    }

    pub fn status_at(path: impl AsRef<Path>, profile: u128) -> Result<Status, Error> {
        Self::inspect(path.as_ref(), profile)?.status()
    }

    pub fn profile(&self) -> u128 {
        self.profile
    }

    pub fn status(&self) -> Result<Status, Error> {
        let Some(store) = &self.store else {
            return Ok(Status::default());
        };
        let history = store.history()?;
        let mut status = Status {
            revision: store.revision()?,
            ..Default::default()
        };
        for receipt in &history {
            if receipt.undone_at.is_some() {
                continue;
            }
            status.latest.get_or_insert(*receipt);
            status.active_batches += 1;
            let c = receipt.counts;
            let total = &mut status.counts;
            total.folders += c.folders;
            total.favorites += c.favorites;
            total.skipped_links += c.skipped_links;
            total.layouts += c.layouts;
            total.groups += c.groups;
            total.tabs += c.tabs;
            total.pinned += c.pinned;
        }
        status.latest = status.latest.or_else(|| history.first().copied());
        Ok(status)
    }

    /// Original commit order, newest first. Undo retains a receipt.
    pub fn history(&self) -> Result<Vec<Receipt>, Error> {
        match &self.store {
            Some(store) => Ok(store.history()?),
            None => Ok(Vec::new()),
        }
    }

    pub fn read(&self, batch: u128) -> Result<Option<ImportGraph>, Error> {
        match &self.store {
            Some(store) => Ok(store.get(batch)?),
            None => Ok(None),
        }
    }

    /// Apply exactly one reviewed capture. The caller must pass the token
    /// shown for that request and obtain the current policy independently.
    pub fn apply(
        &mut self,
        plan: &Plan,
        fingerprint: [u8; 32],
        allow_copy: bool,
        policy: Policy,
    ) -> Result<Receipt, Error> {
        plan.check(self, fingerprint, allow_copy, policy)?;
        if plan.graph.favorites.is_empty() && plan.graph.layouts.is_empty() {
            return Err(Error::Invalid);
        }
        let request = &plan.request;
        if self.store.is_none() {
            plan.claim_initialization()?;
            self.store = Some(ImportStore::open_bound(
                &self.directory,
                self.profile,
                request.destination,
            )?);
        }
        let store = self.store.as_mut().ok_or(Error::Unavailable)?;
        if store.identity() != request.destination {
            return Err(Error::ProfileMismatch);
        }
        // A replay must return the original receipt even after later edits.
        // Never overwrite an edited row by projecting the old plan again.
        if let Some(receipt) = store.lookup(request)? {
            return Ok(receipt);
        }
        let receipt = store.apply(request, &plan.graph)?;
        self.verify(plan).map_err(|_| Error::RecoveryRequired)?;
        Ok(receipt)
    }

    /// Compare all mapped fields on first commit and again after reopening.
    /// Use history for older receipts whose data may have been edited or undone.
    pub fn verify(&self, plan: &Plan) -> Result<(), Error> {
        if self.profile != plan.request.profile || self.directory != plan.directory {
            return Err(Error::ProfileMismatch);
        }
        let store = self.store.as_ref().ok_or(Error::RecoveryRequired)?;
        let receipt = store
            .lookup(&plan.request)?
            .ok_or(Error::RecoveryRequired)?;
        if receipt.undone_at.is_some()
            || receipt.counts != plan.graph.counts()
            || store.get(plan.batch())?.as_ref() != Some(&plan.graph)
        {
            return Err(Error::RecoveryRequired);
        }
        Ok(())
    }

    pub fn undo(&mut self, batch: u128, expected_revision: u64) -> Result<Receipt, Error> {
        let store = self.store.as_mut().ok_or(Error::Stale)?;
        Ok(store.undo(batch, expected_revision)?)
    }

    /// Local edit used to exercise conflict-aware undo without touching Edge.
    pub fn rename(
        &mut self,
        batch: u128,
        id: u128,
        title: String,
        expected_revision: u64,
    ) -> Result<u64, Error> {
        let store = self.store.as_mut().ok_or(Error::Stale)?;
        Ok(store.rename(batch, id, title, expected_revision)?)
    }
}
