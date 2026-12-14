use crate::{Destination, Error, ImportGraph};
use rustriva_edge_import::{FavoriteKind, Preview, bounded_inventory};
use rustriva_store::import::ImportRequest;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    io::{self, Write},
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant, SystemTime},
};

const EXPIRY: Duration = Duration::from_secs(300);

/// The caller supplies the current effective rules at preview and confirmation.
/// Advance the epoch even when a temporary override has already been removed.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
pub struct Policy {
    pub epoch: u64,
    pub allow_favorites: bool,
    pub allow_session: bool,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            epoch: 1,
            allow_favorites: true,
            allow_session: true,
        }
    }
}

/// An immutable local snapshot. Only counts and a one-plan confirmation token
/// need to leave this module. The graph contains addresses and titles.
pub struct Plan {
    pub(crate) request: ImportRequest,
    pub(crate) graph: ImportGraph,
    fresh: bool,
    may_initialize: AtomicBool,
    pub(crate) directory: PathBuf,
    preview: Preview,
    policy: Policy,
    started: Instant,
    issued: SystemTime,
}

impl std::fmt::Debug for Plan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Plan")
            .field("preview", &self.preview)
            .field("duplicate", &self.duplicate())
            .finish_non_exhaustive()
    }
}

impl Plan {
    pub fn preview(&self) -> Preview {
        self.preview
    }

    pub fn duplicate(&self) -> bool {
        self.request.allow_copy
    }

    pub fn batch(&self) -> u128 {
        self.request.batch
    }

    pub fn revision(&self) -> u64 {
        self.request.base_revision
    }

    /// Retain the exact token associated with the preview the user reviewed.
    /// The token identifies the plan, it does not grant consent on its own.
    pub fn fingerprint(&self) -> [u8; 32] {
        self.request.fingerprint
    }

    /// Once the destination has been initialized, a retry must find it.
    /// An externally removed ledger must never be recreated by replay.
    pub(crate) fn claim_initialization(&self) -> Result<(), Error> {
        self.may_initialize
            .swap(false, Ordering::Relaxed)
            .then_some(())
            .ok_or(Error::Stale)
    }

    pub(crate) fn check(
        &self,
        destination: &Destination,
        confirmed: [u8; 32],
        allow_copy: bool,
        policy: Policy,
    ) -> Result<(), Error> {
        if self.request.profile != destination.profile() || self.directory != destination.directory
        {
            return Err(Error::ProfileMismatch);
        }
        if self.policy != policy {
            return Err(Error::Policy);
        }
        if self.fingerprint() != confirmed {
            return Err(Error::Confirmation);
        }
        if self.duplicate() != allow_copy {
            return Err(if self.duplicate() {
                Error::CopyRequired
            } else {
                Error::Confirmation
            });
        }
        // Some monotonic clocks pause during standby. Reject wall clock
        // rollback and check both clocks to bound a suspended approval.
        if self.started.elapsed() >= EXPIRY || !self.issued.elapsed().is_ok_and(|age| age < EXPIRY)
        {
            return Err(Error::Expired);
        }
        if fingerprint(self)? != confirmed {
            return Err(Error::Confirmation);
        }
        Ok(())
    }
}

impl Destination {
    /// The optional byte slices are the user's category selection. Retain the
    /// validated graph, never a path that could refer to different input later.
    pub fn plan(
        &self,
        favorites: Option<&[u8]>,
        session: Option<&[u8]>,
        policy: Policy,
    ) -> Result<Plan, Error> {
        if policy.epoch == 0
            || (favorites.is_some() && !policy.allow_favorites)
            || (session.is_some() && !policy.allow_session)
        {
            return Err(Error::Policy);
        }
        let inventory = bounded_inventory(favorites, session).map_err(Error::Input)?;
        let preview = inventory.summary();
        let skipped = inventory
            .favorite_occurrences()
            .filter_map(|item| matches!(item.kind, FavoriteKind::Excluded(_)).then_some(item.path))
            .collect();
        let batch = random_id()?;
        let graph = ImportGraph::map(
            batch,
            inventory.favorites().map(|plan| plan.items.as_slice()),
            inventory.windows(),
            skipped,
        )
        .map_err(|_| Error::Invalid)?;
        drop(inventory);
        let counts = graph.counts();
        if counts.folders != preview.folders
            || counts.favorites != preview.favorites
            || counts.skipped_links != preview.skipped_links
            || counts.layouts != preview.windows
            || counts.groups != preview.groups
            || counts.tabs != preview.tabs
            || counts.pinned != preview.pinned
        {
            return Err(Error::Invalid);
        }

        let input_digest = digest_inputs(favorites, session);
        let (destination, base_revision) = match &self.store {
            Some(store) => (store.identity(), store.revision()?),
            None => (random_id()?, 0),
        };
        // This reference is local to one exact, explicitly selected capture.
        // Never infer an Edge profile identity from titles, URLs or labels.
        let source = source_ref(destination, &input_digest);
        let allow_copy = match &self.store {
            None => false,
            Some(store) => store.has_copy(source, input_digest)?,
        };
        let mut plan = Plan {
            request: ImportRequest {
                profile: self.profile(),
                destination,
                source,
                batch,
                base_revision,
                input_digest,
                allow_copy,
                fingerprint: [0; 32],
            },
            directory: self.directory.clone(),
            fresh: self.store.is_none(),
            may_initialize: AtomicBool::new(self.store.is_none()),
            graph,
            preview,
            policy,
            started: Instant::now(),
            issued: SystemTime::now(),
        };
        plan.request.fingerprint = fingerprint(&plan)?;
        Ok(plan)
    }
}

fn random_id() -> Result<u128, Error> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| Error::Unavailable)?;
    let id = u128::from_be_bytes(bytes);
    if id == 0 {
        return Err(Error::Unavailable);
    }
    Ok(id)
}

fn digest_inputs(favorites: Option<&[u8]>, session: Option<&[u8]>) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"rustriva/explicit-inputs/v1");
    for bytes in [favorites, session] {
        hash.update([u8::from(bytes.is_some())]);
        if let Some(bytes) = bytes {
            hash.update((bytes.len() as u64).to_be_bytes());
            hash.update(bytes);
        }
    }
    hash.finalize().into()
}

fn source_ref(destination: u128, digest: &[u8; 32]) -> u128 {
    let hash = Sha256::new()
        .chain_update(b"rustriva/local-capture/v1")
        .chain_update(destination.to_be_bytes())
        .chain_update(digest)
        .finalize();
    let mut id = [0; 16];
    id.copy_from_slice(&hash[..16]);
    u128::from_be_bytes(id).max(1)
}

// Stream the canonical struct fields into the hash without allocating a
// second JSON copy of the user's graph or narrowing 128-bit IDs to floats.
struct HashWriter(Sha256);

impl Write for HashWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.update(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn fingerprint(plan: &Plan) -> Result<[u8; 32], Error> {
    let request = &plan.request;
    let summary = plan.preview();
    let mut writer = HashWriter(Sha256::new());
    let path = plan.directory.as_os_str().as_encoded_bytes();
    writer.0.update(b"rustriva/import-plan/mapping-v1");
    writer.0.update((path.len() as u64).to_be_bytes());
    writer.0.update(path);
    let issued = plan
        .issued
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(|_| Error::Unavailable)?;
    let consent = (
        request.profile,
        request.destination,
        request.source,
        request.batch,
        request.base_revision,
        request.input_digest,
        request.allow_copy,
        plan.fresh,
        plan.policy,
        issued,
        EXPIRY,
        summary.has_favorites,
        summary.has_session,
        [
            summary.folders,
            summary.favorites,
            summary.skipped_links,
            summary.windows,
            summary.tabs,
            summary.groups,
            summary.pinned,
            summary.exclusions.missing_href,
            summary.exclusions.unsupported_scheme,
            summary.exclusions.invalid_or_unsafe_address,
            summary.labeled_windows,
            summary.ambiguous_windows,
        ],
        &plan.graph,
    );
    serde_json::to_writer(&mut writer, &consent).map_err(|_| Error::Invalid)?;
    Ok(writer.0.finalize().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    const SESSION: &[u8] = include_bytes!("../../../fixtures/session-v1.json");

    #[test]
    fn v10_graph_or_choice_drift_disallows_commit_without_creating_a_ledger() {
        let dir = tempdir().unwrap();
        let mut dest = Destination::open(&dir, 1).unwrap();
        for change in ["title", "digest", "policy", "revision", "coverage", "copy"] {
            let mut plan = dest.plan(None, Some(SESSION), Policy::default()).unwrap();
            let confirmed = plan.fingerprint();
            match change {
                "title" => plan.graph.tabs[0].title.push('!'),
                "digest" => plan.request.input_digest[0] ^= 1,
                "policy" => plan.policy.epoch += 1,
                "revision" => plan.request.base_revision += 1,
                "coverage" => plan.preview.ambiguous_windows += 1,
                "copy" => plan.request.allow_copy = true,
                _ => unreachable!(),
            }
            assert_eq!(
                dest.apply(&plan, confirmed, plan.duplicate(), plan.policy),
                Err(Error::Confirmation)
            );
        }
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn an_expired_plan_writes_nothing() {
        let dir = tempdir().unwrap();
        let mut dest = Destination::open(&dir, 1).unwrap();
        let mut plan = dest.plan(None, Some(SESSION), Policy::default()).unwrap();
        plan.issued -= EXPIRY;
        assert_eq!(
            dest.apply(&plan, plan.fingerprint(), false, plan.policy),
            Err(Error::Expired)
        );
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn category_and_length_are_part_of_the_digest() {
        assert_ne!(
            digest_inputs(Some(b"ab"), Some(b"c")),
            digest_inputs(Some(b"a"), Some(b"bc"))
        );
        assert_ne!(
            digest_inputs(None, Some(b"")),
            digest_inputs(Some(b""), None)
        );
        assert_ne!(
            digest_inputs(Some(b"a"), None),
            digest_inputs(Some(b"a"), Some(b""))
        );
    }
}
