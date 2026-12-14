//! In-memory C08 event ordering for one synthetic regular profile.
//! The harness supplies distinct profile keys. No private sessions or live account data.

use crate::{Audience, local::LocalSession};

pub mod ownership;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubjectRef(pub u128);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link<P> {
    profile: P,
    epoch: u64,
    id: u64,
    pub audience: Audience,
    pub subject: SubjectRef,
}

/// A pending replacement hides the original binding only while its write is in doubt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkState<P> {
    Unlinked,
    CheckingCommit,
    Linked(Link<P>),
    NeedsReauth(Link<P>),
    CleanupPending(Link<P>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Link(Audience),
    Refresh,
    Cleanup,
}

/// Return the value captured at dispatch. A retry gets a new attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attempt<P> {
    profile: P,
    epoch: u64,
    id: u64,
    expected_link: Option<u64>,
    request: Request,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    MfaRequired,
    Verified(Audience, SubjectRef),
    VerifiedAfterMfa(Audience, SubjectRef),
    BrokerUnavailable,
    InvalidResponse,
    Refreshed,
    Revoked,
    Cleanup { deleted: bool, revoked: bool },
    Denied,
    Cancelled,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejected {
    Busy,
    InvalidState,
    Mismatch,
    Exhausted,
    VaultUnavailable,
}

/// Receipt from the simulated profile writer, independent of broker success.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Commit {
    Confirmed,
    Failed,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase<P> {
    Waiting,
    Mfa,
    Staged(Link<P>),
    CheckingCommit(Link<P>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cleanup {
    pub deletion_pending: bool,
    pub revocation_pending: bool,
}

pub struct LinkController<P> {
    profile: P,
    // Drop outstanding reviews at a binding boundary. The profile keeps its data.
    local: Option<LocalSession>,
    epoch: u64,
    last_attempt: u64,
    state: LinkState<P>,
    pending: Option<Attempt<P>>,
    phase: Phase<P>,
    // Opaque markers only. A replacement has a separate slot until C05 settles.
    vault: Vec<Link<P>>,
    locked: bool,
    cleanup: Option<Cleanup>,
}

impl<P: Copy + Eq> LinkController<P> {
    /// Create once for a fresh fixture. Use `restart` to retain its history.
    pub fn new(profile: P) -> Self {
        Self {
            profile,
            local: None,
            epoch: 0,
            last_attempt: 0,
            state: LinkState::Unlinked,
            pending: None,
            phase: Phase::Waiting,
            vault: Vec::new(),
            locked: false,
            cleanup: None,
        }
    }

    pub fn state(&self) -> LinkState<P> {
        match self.phase {
            Phase::CheckingCommit(_) => LinkState::CheckingCommit,
            _ => self.state,
        }
    }

    pub fn pending(&self) -> Option<Attempt<P>> {
        self.pending
    }

    pub fn cleanup(&self) -> Option<Cleanup> {
        self.cleanup
    }

    pub fn can_use(&self, expected: Link<P>) -> bool {
        expected.profile == self.profile
            && self.state() == LinkState::Linked(expected)
            && !self.locked
            && self.vault.contains(&expected)
    }

    /// Fixture controls for a locked vault or externally deleted entry.
    pub fn set_locked(&mut self, locked: bool) {
        self.locked = locked;
        if !locked {
            self.reconcile_vault();
        }
    }

    pub fn lose_entry(&mut self, expected: Link<P>) -> Result<(), Rejected> {
        if expected.profile != self.profile || !self.vault.contains(&expected) {
            return Err(Rejected::Mismatch);
        }
        self.vault.retain(|entry| *entry != expected);
        self.reconcile_vault();
        Ok(())
    }

    fn require_reauth(&mut self, link: Link<P>) {
        self.state = LinkState::NeedsReauth(link);
        self.local = None;
    }

    fn reconcile_vault(&mut self) {
        if self.locked || matches!(self.phase, Phase::CheckingCommit(_)) {
            return;
        }
        if let LinkState::Linked(link) = self.state
            && !self.vault.contains(&link)
        {
            self.require_reauth(link);
            if matches!(
                self.pending,
                Some(Attempt {
                    request: Request::Refresh,
                    ..
                })
            ) {
                self.pending = None;
            }
        }
        self.vault.retain(|entry| {
            matches!(self.phase, Phase::Staged(staged) if staged == *entry)
                || matches!(self.state,
                    LinkState::Linked(link) | LinkState::NeedsReauth(link)
                    | LinkState::CleanupPending(link) if link == *entry)
        });
    }

    pub fn begin(&mut self, request: Request) -> Result<Attempt<P>, Rejected> {
        if let Some(pending) = self.pending {
            // Replacement retires an in-flight refresh, even if later cancelled.
            if !matches!(
                (pending.request, request),
                (Request::Refresh, Request::Link(_))
            ) {
                return Err(Rejected::Busy);
            }
        }
        let expected_link = match (self.state(), request) {
            (LinkState::Unlinked, Request::Link(_)) => None,
            (LinkState::Linked(link), Request::Refresh) if !self.can_use(link) => {
                return Err(Rejected::VaultUnavailable);
            }
            (LinkState::Linked(link), Request::Link(_) | Request::Refresh)
            | (LinkState::NeedsReauth(link), Request::Link(_))
            | (LinkState::CleanupPending(link), Request::Cleanup) => Some(link.id),
            _ => return Err(Rejected::InvalidState),
        };
        let id = self
            .last_attempt
            .checked_add(1)
            .ok_or(Rejected::Exhausted)?;
        let attempt = Attempt {
            profile: self.profile,
            epoch: self.epoch,
            id,
            expected_link,
            request,
        };
        self.last_attempt = id;
        self.pending = Some(attempt);
        Ok(attempt)
    }

    pub fn complete(&mut self, attempt: Attempt<P>, outcome: Outcome) -> Result<(), Rejected> {
        if self.pending != Some(attempt) {
            return Err(Rejected::Mismatch);
        }
        match (attempt.request, self.phase, outcome) {
            (Request::Link(_), Phase::Waiting, Outcome::MfaRequired) => {
                self.phase = Phase::Mfa;
                return Ok(());
            }
            (Request::Link(expected), Phase::Waiting, Outcome::Verified(audience, subject))
            | (Request::Link(expected), Phase::Mfa, Outcome::VerifiedAfterMfa(audience, subject))
                if expected == audience =>
            {
                if self.locked {
                    self.retire();
                    return Err(Rejected::VaultUnavailable);
                }
                let staged = Link {
                    profile: self.profile,
                    epoch: self.epoch.checked_add(1).ok_or(Rejected::Exhausted)?,
                    id: attempt.id,
                    audience,
                    subject,
                };
                self.vault.push(staged);
                self.phase = Phase::Staged(staged);
                return Ok(());
            }
            (
                Request::Refresh,
                _,
                Outcome::Revoked
                | Outcome::Denied
                | Outcome::MfaRequired
                | Outcome::InvalidResponse,
            ) => {
                let LinkState::Linked(link) = self.state else {
                    return Err(Rejected::InvalidState);
                };
                self.require_reauth(link);
            }
            (Request::Cleanup, _, Outcome::Cleanup { deleted, revoked }) => {
                let cleanup = self.cleanup.as_mut().ok_or(Rejected::InvalidState)?;
                if deleted && !self.locked {
                    let LinkState::CleanupPending(target) = self.state else {
                        return Err(Rejected::InvalidState);
                    };
                    self.vault.retain(|entry| *entry != target);
                    cleanup.deletion_pending = false;
                }
                cleanup.revocation_pending &= !revoked;
                if !cleanup.deletion_pending && !cleanup.revocation_pending {
                    self.state = LinkState::Unlinked;
                    self.cleanup = None;
                }
            }
            (Request::Refresh, _, Outcome::Refreshed) if self.locked => {
                self.retire();
                return Err(Rejected::VaultUnavailable);
            }
            (Request::Refresh, _, Outcome::Refreshed | Outcome::BrokerUnavailable)
            | (
                Request::Link(_),
                Phase::Waiting | Phase::Mfa,
                Outcome::Denied
                | Outcome::Revoked
                | Outcome::BrokerUnavailable
                | Outcome::InvalidResponse,
            )
            | (_, Phase::Waiting | Phase::Mfa, Outcome::Cancelled | Outcome::Unavailable) => {}
            _ => return Err(Rejected::Mismatch),
        }
        self.retire();
        Ok(())
    }

    /// An indeterminate write can only be settled by its own receipt. Keep both
    /// slots across restart and suspend use of the old link until then.
    pub fn receipt(&mut self, attempt: Attempt<P>, result: Commit) -> Result<(), Rejected> {
        if self.pending != Some(attempt) {
            return Err(Rejected::Mismatch);
        }
        let (Phase::Staged(link) | Phase::CheckingCommit(link)) = self.phase else {
            return Err(Rejected::InvalidState);
        };
        match result {
            Commit::Unknown => {
                if matches!(self.phase, Phase::Staged(_)) {
                    self.local = None;
                }
                self.phase = Phase::CheckingCommit(link);
                return Ok(());
            }
            Commit::Confirmed => {
                self.local = None;
                self.epoch = link.epoch;
                self.state = if !self.locked && self.vault.contains(&link) {
                    LinkState::Linked(link)
                } else {
                    LinkState::NeedsReauth(link)
                };
            }
            Commit::Failed => {}
        }
        self.retire();
        Ok(())
    }

    fn retire(&mut self) {
        self.pending = None;
        self.phase = Phase::Waiting;
        self.reconcile_vault();
    }

    /// Simulate a committed unlink. Cleanup remains outstanding until acknowledged.
    pub fn unlink(&mut self, expected: Link<P>) -> Result<(), Rejected> {
        match self.state() {
            LinkState::Linked(link) | LinkState::NeedsReauth(link) if link == expected => {
                self.epoch = self.epoch.checked_add(1).ok_or(Rejected::Exhausted)?;
                self.local = None;
                self.state = LinkState::CleanupPending(link);
                self.cleanup = Some(Cleanup {
                    deletion_pending: true,
                    revocation_pending: true,
                });
                self.retire();
                Ok(())
            }
            _ => Err(Rejected::Mismatch),
        }
    }

    /// Drop broker callbacks. Keep the unresolved writer receipt and cleanup work.
    pub fn restart(mut self) -> Self {
        self.local = None;
        if !matches!(self.phase, Phase::CheckingCommit(_)) {
            self.retire();
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconcile_staged_slots_against_the_last_confirmed_reference() {
        let mut profile = LinkController::new(1);
        let request = Request::Link(Audience::PersonalMicrosoft);
        let verified = Outcome::Verified(Audience::PersonalMicrosoft, SubjectRef(1));
        let first = profile.begin(request).unwrap();
        profile.complete(first, verified).unwrap();
        assert_eq!(profile.vault.len(), 1);
        let mut profile = profile.restart();
        assert!(profile.vault.is_empty());
        assert_eq!(
            profile.receipt(first, Commit::Confirmed),
            Err(Rejected::Mismatch)
        );

        let retry = profile.begin(request).unwrap();
        profile.complete(retry, verified).unwrap();
        profile.receipt(retry, Commit::Confirmed).unwrap();
        let original = profile.vault[0];
        let replacement = profile.begin(request).unwrap();
        profile.complete(replacement, verified).unwrap();
        profile.receipt(replacement, Commit::Unknown).unwrap();
        let mut profile = profile.restart();
        assert_eq!(profile.vault.len(), 2);
        profile.receipt(replacement, Commit::Failed).unwrap();
        assert_eq!(profile.vault, [original]);

        let lost = profile.begin(request).unwrap();
        profile.complete(lost, verified).unwrap();
        let missing = profile.vault[1];
        profile.lose_entry(missing).unwrap();
        profile.receipt(lost, Commit::Confirmed).unwrap();
        assert!(profile.vault.is_empty());
        assert_eq!(profile.state(), LinkState::NeedsReauth(missing));
        assert!(!profile.can_use(original));
    }

    #[test]
    fn matching_attempt_number_cannot_override_epoch_or_expected_link() {
        let mut profile = LinkController::new(1);
        let audience = Audience::PersonalMicrosoft;
        let initial = profile.begin(Request::Link(audience)).unwrap();
        profile
            .complete(initial, Outcome::Verified(audience, SubjectRef(1)))
            .unwrap();
        profile.receipt(initial, Commit::Confirmed).unwrap();
        let active = profile.state();
        let refresh = profile.begin(Request::Refresh).unwrap();
        for stale in [
            Attempt {
                epoch: 0,
                ..refresh
            },
            Attempt {
                expected_link: None,
                ..refresh
            },
        ] {
            assert_eq!(
                profile.complete(stale, Outcome::Revoked),
                Err(Rejected::Mismatch)
            );
            assert_eq!(profile.state(), active);
            assert_eq!(profile.pending(), Some(refresh));
        }
        profile.complete(refresh, Outcome::Refreshed).unwrap();
    }
}
