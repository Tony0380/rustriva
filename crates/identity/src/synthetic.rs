//! In-memory C08 event ordering for one synthetic regular profile.
//! The harness supplies distinct profile keys. No private sessions or live account data.

use crate::Audience;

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

/// The original binding stays visible while a replacement is pending.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkState<P> {
    Unlinked,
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
    /// Simulates verification of both the staged vault entry and committed reference.
    LinkCommitted(Audience, SubjectRef),
    Refreshed,
    Revoked,
    CleanupComplete,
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
}

pub struct LinkController<P> {
    profile: P,
    epoch: u64,
    last_attempt: u64,
    state: LinkState<P>,
    pending: Option<Attempt<P>>,
}

impl<P: Copy + Eq> LinkController<P> {
    /// Create once for a fresh fixture. Use `restart` to retain its history.
    pub fn new(profile: P) -> Self {
        Self {
            profile,
            epoch: 0,
            last_attempt: 0,
            state: LinkState::Unlinked,
            pending: None,
        }
    }

    pub fn state(&self) -> LinkState<P> {
        self.state
    }

    pub fn pending(&self) -> Option<Attempt<P>> {
        self.pending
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
        let expected_link = match (self.state, request) {
            (LinkState::Unlinked, Request::Link(_)) => None,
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
        match (attempt.request, outcome) {
            (Request::Link(expected), Outcome::LinkCommitted(audience, subject))
                if audience == expected =>
            {
                self.epoch = self.epoch.checked_add(1).ok_or(Rejected::Exhausted)?;
                self.state = LinkState::Linked(Link {
                    profile: self.profile,
                    epoch: self.epoch,
                    id: attempt.id,
                    audience,
                    subject,
                });
            }
            (Request::Refresh, Outcome::Revoked | Outcome::Denied) => {
                let LinkState::Linked(link) = self.state else {
                    return Err(Rejected::InvalidState);
                };
                self.state = LinkState::NeedsReauth(link);
            }
            (Request::Cleanup, Outcome::CleanupComplete) => self.state = LinkState::Unlinked,
            (Request::Refresh, Outcome::Refreshed)
            | (Request::Link(_), Outcome::Denied)
            | (_, Outcome::Cancelled | Outcome::Unavailable) => {}
            _ => return Err(Rejected::Mismatch),
        }
        self.pending = None;
        Ok(())
    }

    /// Simulate a committed unlink. Cleanup remains outstanding until acknowledged.
    pub fn unlink(&mut self, expected: Link<P>) -> Result<(), Rejected> {
        match self.state {
            LinkState::Linked(link) | LinkState::NeedsReauth(link) if link == expected => {
                self.epoch = self.epoch.checked_add(1).ok_or(Rejected::Exhausted)?;
                self.pending = None;
                self.state = LinkState::CleanupPending(link);
                Ok(())
            }
            _ => Err(Rejected::Mismatch),
        }
    }

    /// Lose only in-flight work. The harness keeps the last simulated commit.
    pub fn restart(mut self) -> Self {
        self.pending = None;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_attempt_number_cannot_override_epoch_or_expected_link() {
        let mut profile = LinkController::new(1);
        let audience = Audience::PersonalMicrosoft;
        let initial = profile.begin(Request::Link(audience)).unwrap();
        profile
            .complete(initial, Outcome::LinkCommitted(audience, SubjectRef(1)))
            .unwrap();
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
