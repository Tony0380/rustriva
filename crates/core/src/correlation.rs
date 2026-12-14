//! Portable contract for a trusted, two-channel browser association probe.
//! The adapter must independently authenticate both sources, generate a
//! fresh unpredictable challenge and collect complete replies. Page content
//! or a value supplied by the other channel cannot attest to an identity.
use crate::identity::{HostSessionId, ProfileId};
use std::{
    collections::{HashMap, HashSet},
    num::{NonZeroU32, NonZeroU64, NonZeroU128},
};

/// Capture on the authenticated worker connection, never at reply time.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Worker {
    profile: ProfileId,
    session: HostSessionId,
    epoch: u64,
}

/// Capture on creation and renew on replacement or main-document commit.
/// A recycled CEF ID has a new lifetime.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct NativeObject {
    profile: ProfileId,
    session: HostSessionId,
    id: NonZeroU32,
    lifetime: u64,
}

impl NativeObject {
    pub fn id(self) -> NonZeroU32 {
        self.id
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Document {
    pub extension_tab: NonZeroU32,
    pub id: NonZeroU128,
}

/// Each owner must be read back in its own namespace.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Owners {
    pub native_root: NonZeroU64,
    pub extension_window: NonZeroU32,
}

#[derive(Clone, Copy)]
pub struct NativeEcho {
    pub object: NativeObject,
    pub native_root: NonZeroU64,
    pub challenge: NonZeroU128,
}

#[derive(Clone, Copy)]
pub struct ExtensionEcho {
    pub worker: Worker,
    pub document: Document,
    pub extension_window: NonZeroU32,
    pub challenge: NonZeroU128,
}

/// A capability for one specific proof. Revalidate it on every use.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    native: NativeObject,
    document: Document,
    owners: Owners,
    worker: Worker,
    challenge: NonZeroU128,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Ambiguous,
    Busy,
    Exhausted,
    Stale,
    ReusedChallenge,
    Mismatch,
}

struct Probe {
    challenge: NonZeroU128,
    document: Document,
    last_lifetime: u64,
    transfer: Option<(NativeObject, Owners)>,
}

// Retain the proven pair even when a worker disappears or a transfer
// suspends routing. A new proof cannot silently permute surviving objects.
struct Association {
    proof: Binding,
    routable: bool,
}

/// One regular profile on one host connection. Reconnect with a new session.
/// Serialize probes so duplicate replies cannot be paired by callback order.
pub struct Registry {
    worker: Worker,
    last_lifetime: u64,
    live: HashMap<NonZeroU32, NativeObject>,
    bindings: HashMap<NonZeroU32, Association>,
    retired: HashSet<NonZeroU128>,
    used: HashSet<NonZeroU128>,
    pending: Option<Probe>,
}

impl Registry {
    pub fn new(profile: ProfileId, session: HostSessionId) -> Self {
        Self {
            worker: Worker {
                profile,
                session,
                epoch: 1,
            },
            last_lifetime: 0,
            live: HashMap::new(),
            bindings: HashMap::new(),
            retired: HashSet::new(),
            used: HashSet::new(),
            pending: None,
        }
    }

    pub fn worker(&self) -> Worker {
        self.worker
    }

    pub fn restart_worker(&mut self) -> Result<Worker, Error> {
        for association in self.bindings.values_mut() {
            association.routable = false;
        }
        self.pending = None;
        if self.worker.epoch == 0 || self.worker.epoch == u64::MAX {
            self.worker.epoch = 0;
            return Err(Error::Exhausted);
        }
        self.worker.epoch += 1;
        Ok(self.worker)
    }

    pub fn created(&mut self, id: NonZeroU32) -> Result<NativeObject, Error> {
        if let Some(&old) = self.live.get(&id) {
            self.closed(old)?;
            return Err(Error::Ambiguous);
        }
        self.last_lifetime = self.last_lifetime.checked_add(1).ok_or(Error::Exhausted)?;
        let object = NativeObject {
            profile: self.worker.profile,
            session: self.worker.session,
            id,
            lifetime: self.last_lifetime,
        };
        self.live.insert(id, object);
        Ok(object)
    }

    /// Also call on replacement before registering the new object.
    pub fn closed(&mut self, object: NativeObject) -> Result<(), Error> {
        if self.live.get(&object.id) != Some(&object) {
            return Err(Error::Stale);
        }
        self.live.remove(&object.id);
        self.retire(object);
        Ok(())
    }

    pub fn resolve(&self, binding: Binding) -> Result<(NativeObject, Document), Error> {
        if !self
            .bindings
            .get(&binding.native.id)
            .is_some_and(|a| a.routable && a.proof == binding)
        {
            return Err(Error::Stale);
        }
        Ok((binding.native, binding.document))
    }

    fn retire(&mut self, object: NativeObject) {
        if let Some(old) = self.bindings.remove(&object.id) {
            let document = old.proof.document.id;
            self.retired.insert(document);
            if self
                .pending
                .as_ref()
                .is_some_and(|p| p.document.id == document)
            {
                self.pending = None;
            }
        }
    }

    /// Also valid during a pending transfer, while routing is suspended.
    pub fn retire_document(&mut self, binding: Binding) -> Result<(), Error> {
        if binding.worker != self.worker
            || self.bindings.get(&binding.native.id).map(|a| a.proof) != Some(binding)
        {
            return Err(Error::Stale);
        }
        self.retire(binding.native);
        Ok(())
    }

    /// A replacement notification retires the old lifetime unconditionally.
    /// A collision also retires the ambiguous destination until resnapshot.
    pub fn replaced(&mut self, old: NativeObject, id: NonZeroU32) -> Result<NativeObject, Error> {
        self.closed(old)?;
        self.created(id)
    }

    /// Target the exact extension document. Only the authenticated native
    /// reply identifies the corresponding object. No native guess is needed.
    pub fn begin(&mut self, document: Document, challenge: NonZeroU128) -> Result<(), Error> {
        self.start(document, challenge, None)
    }

    pub fn transfer(
        &mut self,
        binding: Binding,
        destination: Owners,
        challenge: NonZeroU128,
    ) -> Result<(), Error> {
        let (native, document) = self.resolve(binding)?;
        if destination.native_root == binding.owners.native_root
            || destination.extension_window == binding.owners.extension_window
        {
            return Err(Error::Mismatch);
        }
        self.start(document, challenge, Some((native, destination)))
    }

    fn start(
        &mut self,
        document: Document,
        challenge: NonZeroU128,
        transfer: Option<(NativeObject, Owners)>,
    ) -> Result<(), Error> {
        if self.worker.epoch == 0 {
            return Err(Error::Exhausted);
        }
        if self.retired.contains(&document.id) {
            return Err(Error::Stale);
        }
        if self.pending.is_some() {
            return Err(Error::Busy);
        }
        if !self.used.insert(challenge) {
            return Err(Error::ReusedChallenge);
        }
        // Suspend routing before detach or reproof. An incomplete result
        // cannot leave an older capability active for the same target.
        for old in self.bindings.values_mut() {
            if old.proof.document.extension_tab == document.extension_tab
                || old.proof.document.id == document.id
            {
                old.routable = false;
            }
        }
        self.pending = Some(Probe {
            challenge,
            document,
            last_lifetime: self.last_lifetime,
            transfer,
        });
        Ok(())
    }

    /// Supply both complete sets, including duplicates. An empty set cancels
    /// this probe. A delayed result cannot consume a newer probe.
    pub fn verify(
        &mut self,
        challenge: NonZeroU128,
        native: &[NativeEcho],
        extension: &[ExtensionEcho],
    ) -> Result<Binding, Error> {
        if self.pending.as_ref().map(|p| p.challenge) != Some(challenge) {
            return Err(Error::Stale);
        }
        let probe = self.pending.take().ok_or(Error::Stale)?;
        let ([n], [e]) = (native, extension) else {
            return Err(Error::Ambiguous);
        };
        if self.live.get(&n.object.id) != Some(&n.object)
            || n.object.lifetime > probe.last_lifetime
            || e.worker != self.worker
        {
            return Err(Error::Stale);
        }
        let owners = Owners {
            native_root: n.native_root,
            extension_window: e.extension_window,
        };
        if n.challenge != challenge
            || e.challenge != challenge
            || e.document != probe.document
            || probe
                .transfer
                .is_some_and(|expected| expected != (n.object, owners))
        {
            return Err(Error::Mismatch);
        }
        let mut ambiguous = false;
        for old in self.bindings.values_mut() {
            let previous = old.proof;
            let conflict = if previous.native == n.object {
                previous.document != e.document
                    || (probe.transfer.is_none() && previous.owners != owners)
            } else {
                previous.document.extension_tab == e.document.extension_tab
                    || previous.document.id == e.document.id
                    || (previous.owners.native_root == owners.native_root)
                        != (previous.owners.extension_window == owners.extension_window)
            };
            if conflict {
                old.routable = false;
                ambiguous = true;
            }
        }
        if ambiguous {
            if let Some(old) = self.bindings.get_mut(&n.object.id) {
                old.routable = false;
            }
            return Err(Error::Ambiguous);
        }
        let binding = Binding {
            native: n.object,
            document: e.document,
            owners,
            worker: e.worker,
            challenge,
        };
        self.bindings.insert(
            n.object.id,
            Association {
                proof: binding,
                routable: true,
            },
        );
        Ok(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u32) -> NonZeroU32 {
        NonZeroU32::new(n).unwrap()
    }

    fn nonce(n: u128) -> NonZeroU128 {
        NonZeroU128::new(n).unwrap()
    }

    fn registry(profile: u128, session: u128) -> Registry {
        Registry::new(
            ProfileId::new(profile).unwrap(),
            HostSessionId::new(session).unwrap(),
        )
    }

    fn doc(tab: u32) -> Document {
        Document {
            extension_tab: id(tab),
            id: nonce(1000 + u128::from(tab)),
        }
    }

    fn owners(root: u32) -> Owners {
        Owners {
            native_root: NonZeroU64::new(u64::from(root)).unwrap(),
            extension_window: id(root + 10),
        }
    }

    fn echoes(
        r: &Registry,
        native: NativeObject,
        document: Document,
        root: u32,
        challenge: NonZeroU128,
    ) -> (NativeEcho, ExtensionEcho) {
        let owners = owners(root);
        (
            NativeEcho {
                object: native,
                native_root: owners.native_root,
                challenge,
            },
            ExtensionEcho {
                worker: r.worker(),
                document,
                extension_window: owners.extension_window,
                challenge,
            },
        )
    }

    fn associate(
        r: &mut Registry,
        object: NativeObject,
        target: Document,
        token: u128,
    ) -> Result<Binding, Error> {
        let challenge = nonce(token);
        r.begin(target, challenge)?;
        let (n, e) = echoes(r, object, target, 1, challenge);
        r.verify(challenge, &[n], &[e])
    }

    #[test]
    fn independent_namespaces_and_single_use_challenges() {
        let mut r = registry(1, 1);
        let a = r.created(id(8)).unwrap();
        let b = r.created(id(9)).unwrap();
        let y = associate(&mut r, b, doc(8), 11).unwrap();
        let x = associate(&mut r, a, doc(9), 12).unwrap();
        assert!(r.resolve(x) == Ok((a, doc(9))));
        assert!(r.resolve(y) == Ok((b, doc(8))));
        assert_eq!(r.begin(doc(10), nonce(12)), Err(Error::ReusedChallenge));
        assert_eq!(r.verify(nonce(12), &[], &[]).err(), Some(Error::Stale));
        // Even equal numbers need a complete, matching proof.
        let c = r.created(id(10)).unwrap();
        r.begin(doc(10), nonce(13)).unwrap();
        let (n, mut e) = echoes(&r, c, doc(10), 1, nonce(13));
        e.challenge = nonce(14);
        assert_eq!(r.verify(nonce(13), &[n], &[e]).err(), Some(Error::Mismatch));
        assert_eq!(r.begin(doc(10), nonce(13)), Err(Error::ReusedChallenge));
    }

    #[test]
    fn incomplete_ambiguous_and_conflicting_assignments_fail_closed() {
        let mut r = registry(1, 1);
        let a = r.created(id(8)).unwrap();
        let b = r.created(id(9)).unwrap();
        for (i, (native, extension)) in [(0, 1), (1, 0), (2, 1), (1, 2)].into_iter().enumerate() {
            let token = nonce(i as u128 + 1);
            r.begin(doc(55), token).unwrap();
            let (n, e) = echoes(&r, a, doc(55), 1, token);
            assert_eq!(
                r.verify(token, &[n, n][..native], &[e, e][..extension])
                    .err(),
                Some(Error::Ambiguous)
            );
        }
        let old = associate(&mut r, a, doc(55), 11).unwrap();
        assert_eq!(
            associate(&mut r, b, doc(55), 12).err(),
            Some(Error::Ambiguous)
        );
        assert!(r.resolve(old).is_err());
        let next = associate(&mut r, b, doc(56), 13).unwrap();
        assert_eq!(
            associate(&mut r, b, doc(57), 14).err(),
            Some(Error::Ambiguous)
        );
        assert!(r.resolve(next).is_err());
    }

    #[test]
    fn identical_numbers_in_other_profiles_sessions_and_workers_grant_no_access() {
        let mut r = registry(1, 1);
        let a = r.created(id(8)).unwrap();
        for (i, mut other) in [registry(2, 1), registry(1, 2)].into_iter().enumerate() {
            let foreign = other.created(a.id()).unwrap();
            assert_eq!(r.closed(foreign), Err(Error::Stale));
            let token = nonce(i as u128 + 1);
            r.begin(doc(55), token).unwrap();
            let (n, e) = echoes(&other, a, doc(55), 1, token);
            assert_eq!(r.verify(token, &[n], &[e]).err(), Some(Error::Stale));
            assert_eq!(
                associate(&mut r, foreign, doc(55), i as u128 + 10).err(),
                Some(Error::Stale)
            );
        }
        let binding = associate(&mut r, a, doc(55), 20).unwrap();
        let previous = r.worker();
        r.begin(doc(56), nonce(21)).unwrap();
        r.restart_worker().unwrap();
        assert!(r.resolve(binding).is_err());
        assert_eq!(r.begin(doc(55), nonce(21)), Err(Error::ReusedChallenge));
        r.begin(doc(55), nonce(22)).unwrap();
        let (n, mut e) = echoes(&r, a, doc(55), 1, nonce(22));
        e.worker = previous;
        assert_eq!(r.verify(nonce(22), &[n], &[e]).err(), Some(Error::Stale));
        assert!(associate(&mut r, a, doc(55), 23).is_ok());
    }

    #[test]
    fn replacement_and_close_retire_both_proof_and_object_lifetime() {
        let mut r = registry(1, 1);
        let old = r.created(id(8)).unwrap();
        let binding = associate(&mut r, old, doc(55), 1).unwrap();
        r.begin(doc(56), nonce(2)).unwrap();
        let current = r.replaced(old, old.id()).unwrap();
        assert!(r.resolve(binding).is_err());
        let (n, e) = echoes(&r, current, doc(56), 1, nonce(2));
        assert_eq!(r.verify(nonce(2), &[n], &[e]).err(), Some(Error::Stale));
        let latest = associate(&mut r, current, doc(56), 3).unwrap();
        assert_eq!(r.closed(old), Err(Error::Stale));
        assert!(r.resolve(latest).is_ok());
        r.closed(current).unwrap();
        assert!(r.resolve(latest).is_err());
        assert_eq!(
            associate(&mut r, current, doc(56), 4).err(),
            Some(Error::Stale)
        );
    }

    #[test]
    fn replacement_collision_retires_old_and_ambiguous_lifetimes() {
        let mut r = registry(1, 1);
        let a = r.created(id(8)).unwrap();
        let b = r.created(id(9)).unwrap();
        let x = associate(&mut r, a, doc(55), 1).unwrap();
        let y = associate(&mut r, b, doc(56), 2).unwrap();
        assert_eq!(r.replaced(a, b.id()).err(), Some(Error::Ambiguous));
        assert!(r.resolve(x).is_err() && r.resolve(y).is_err());
        assert_eq!(r.closed(a), Err(Error::Stale));
        assert_eq!(r.closed(b), Err(Error::Stale));
        assert_eq!(r.begin(doc(55), nonce(3)), Err(Error::Stale));
        assert_eq!(r.begin(doc(56), nonce(4)), Err(Error::Stale));
    }

    #[test]
    fn incomplete_reproof_or_duplicate_creation_suspends_routing() {
        let mut r = registry(1, 1);
        let a = r.created(id(8)).unwrap();
        let original = associate(&mut r, a, doc(55), 1).unwrap();
        r.begin(doc(55), nonce(2)).unwrap();
        assert_eq!(r.verify(nonce(2), &[], &[]).err(), Some(Error::Ambiguous));
        assert!(r.resolve(original).is_err());
        let latest = associate(&mut r, a, doc(55), 3).unwrap();
        assert_eq!(r.created(a.id()).err(), Some(Error::Ambiguous));
        assert!(r.resolve(latest).is_err());
        assert_eq!(r.closed(a), Err(Error::Stale));
    }

    #[test]
    fn exhausted_worker_requires_a_fresh_host_session() {
        let mut r = registry(1, 1);
        r.worker.epoch = u64::MAX;
        let a = r.created(id(8)).unwrap();
        let old = associate(&mut r, a, doc(55), 1).unwrap();
        assert_eq!(r.restart_worker().err(), Some(Error::Exhausted));
        assert!(r.resolve(old).is_err());
        assert_eq!(r.begin(doc(55), nonce(2)), Err(Error::Exhausted));
        assert_eq!(r.restart_worker().err(), Some(Error::Exhausted));
    }

    #[test]
    fn retired_documents_cannot_return_through_pending_reproof_or_transfer() {
        for transfer in [false, true] {
            let mut r = registry(1, 1);
            let a = r.created(id(8)).unwrap();
            let binding = associate(&mut r, a, doc(55), 1).unwrap();
            let root = if transfer {
                r.transfer(binding, owners(2), nonce(2)).unwrap();
                2
            } else {
                r.begin(doc(55), nonce(2)).unwrap();
                1
            };
            let (n, e) = echoes(&r, a, doc(55), root, nonce(2));
            r.retire_document(binding).unwrap();
            assert_eq!(r.verify(nonce(2), &[n], &[e]).err(), Some(Error::Stale));
            assert_eq!(r.begin(doc(55), nonce(3)), Err(Error::Stale));
            let replacement = r.replaced(a, a.id()).unwrap();
            assert_eq!(
                associate(&mut r, replacement, doc(55), 4).err(),
                Some(Error::Stale)
            );
            let mut fresh = doc(55);
            fresh.id = nonce(99);
            assert!(associate(&mut r, replacement, fresh, 5).is_ok());
        }
    }

    #[test]
    fn worker_restart_preserves_continuity_even_when_tabs_have_identical_content() {
        let mut r = registry(1, 1);
        let a = r.created(id(8)).unwrap();
        let b = r.created(id(9)).unwrap();
        let x = associate(&mut r, a, doc(55), 1).unwrap();
        let y = associate(&mut r, b, doc(56), 2).unwrap();
        r.restart_worker().unwrap();
        assert_eq!(
            associate(&mut r, b, doc(55), 3).err(),
            Some(Error::Ambiguous)
        );
        assert_eq!(
            associate(&mut r, a, doc(56), 4).err(),
            Some(Error::Ambiguous)
        );
        assert!(r.resolve(x).is_err() && r.resolve(y).is_err());
        let fresh = associate(&mut r, a, doc(55), 5).unwrap();
        assert!(r.retire_document(x).is_err());
        assert!(r.resolve(fresh).is_ok());
        assert!(associate(&mut r, b, doc(56), 6).is_ok());
    }

    #[test]
    fn shared_owners_must_agree_in_both_namespaces() {
        for same_native in [true, false] {
            let mut r = registry(1, 1);
            let a = r.created(id(8)).unwrap();
            let b = r.created(id(9)).unwrap();
            let x = associate(&mut r, a, doc(55), 1).unwrap();
            r.begin(doc(56), nonce(2)).unwrap();
            let (mut n, mut e) = echoes(&r, b, doc(56), 1, nonce(2));
            if same_native {
                e.extension_window = owners(2).extension_window;
            } else {
                n.native_root = owners(2).native_root;
            }
            assert_eq!(r.verify(nonce(2), &[n], &[e]).err(), Some(Error::Ambiguous));
            assert!(r.resolve(x).is_err());
            assert!(associate(&mut r, b, doc(56), 3).is_ok());
        }
    }

    #[test]
    fn transfer_requires_same_document_object_and_both_destination_owners() {
        for change in 0..5 {
            let mut r = registry(1, 1);
            let a = r.created(id(8)).unwrap();
            let b = r.created(id(9)).unwrap();
            let binding = associate(&mut r, a, doc(55), 1).unwrap();
            r.transfer(binding, owners(2), nonce(2)).unwrap();
            assert!(r.resolve(binding).is_err());
            let (mut n, mut e) = echoes(&r, a, doc(55), 2, nonce(2));
            match change {
                0 => n.object = b,
                1 => e.document.extension_tab = id(56),
                2 => e.document.id = nonce(88),
                3 => n.native_root = owners(1).native_root,
                _ => e.extension_window = owners(1).extension_window,
            }
            assert_eq!(r.verify(nonce(2), &[n], &[e]).err(), Some(Error::Mismatch));
            assert!(r.resolve(binding).is_err());
        }
    }

    #[test]
    fn transfer_round_trip_rejects_stale_results_without_consuming_current_probe() {
        let mut r = registry(1, 1);
        let a = r.created(id(8)).unwrap();
        let first = associate(&mut r, a, doc(55), 1).unwrap();
        let mut current = first;
        for (token, root) in [(2, 2), (3, 1)] {
            r.transfer(current, owners(root), nonce(token)).unwrap();
            assert_eq!(r.begin(doc(56), nonce(4)), Err(Error::Busy));
            assert_eq!(r.verify(nonce(1), &[], &[]).err(), Some(Error::Stale));
            let (n, e) = echoes(&r, a, doc(55), root, nonce(token));
            current = r.verify(nonce(token), &[n], &[e]).unwrap();
        }
        assert!(r.resolve(first).is_err());
        assert!(r.resolve(current) == Ok((a, doc(55))));
    }
}
