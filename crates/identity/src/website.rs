//! In-memory control for one website origin in one regular profile.
//! The host supplies trusted scope and verified evidence. This module never
//! accesses a website, reads cookies, or manages a browser account.

use std::{num::NonZeroU128, sync::Arc};

use crate::local::Origin;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Unverified,
    SignedIn,
    SignedOut,
    Revoked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Observe,
    SignOut,
    ClearLocalData,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Evidence {
    SiteSignedIn,
    SiteSignedOut,
    SiteRevoked,
    LocalDataCleared,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejected {
    WrongProfile,
    DisposableContext,
    WrongSite,
    Retired,
    Busy,
    StaleAttempt,
    UnexpectedEvidence,
}

/// Keep in the trusted host across dispatch and readback.
#[derive(Debug)]
pub struct Attempt(Arc<()>);

pub struct Session<S> {
    profile: NonZeroU128,
    site: S,
    status: Status,
    pending: Option<(Request, Arc<()>)>,
    retired: bool,
}

impl<S: Eq> Session<S> {
    /// `site` is the canonical origin identity, including scheme and port.
    /// Derive it from trusted native context. Create a fresh session after a
    /// profile, site, document or policy boundary and on application restart.
    pub fn new(profile: NonZeroU128, site: S) -> Self {
        Self {
            profile,
            site,
            status: Status::Unverified,
            pending: None,
            retired: false,
        }
    }

    pub fn status(&self, origin: Origin<u128>, site: &S) -> Result<Status, Rejected> {
        self.check_scope(origin, site)?;
        Ok(self.status)
    }

    /// Call from a trusted controller. Sign-out and local data clearing each
    /// require separate explicit user intent. A newer action can supersede an
    /// observation. A pending mutation must settle before any further dispatch.
    pub fn begin(
        &mut self,
        origin: Origin<u128>,
        site: &S,
        request: Request,
    ) -> Result<Attempt, Rejected> {
        self.check_scope(origin, site)?;
        if matches!(
            self.pending,
            Some((Request::SignOut | Request::ClearLocalData, _))
        ) {
            return Err(Rejected::Busy);
        }
        self.status = Status::Unverified;
        let attempt = Arc::new(());
        self.pending = Some((request, Arc::clone(&attempt)));
        Ok(Attempt(attempt))
    }

    /// Resolve once with evidence from the original trusted operation. A
    /// timeout or unexpected response leaves website status unverified. Local
    /// clearing supplies no evidence about the server's session or revocation.
    pub fn complete(
        &mut self,
        origin: Origin<u128>,
        site: &S,
        attempt: &Attempt,
        evidence: Evidence,
    ) -> Result<Status, Rejected> {
        self.check_scope(origin, site)?;
        let Some((request, current)) = self.pending.as_ref() else {
            return Err(Rejected::StaleAttempt);
        };
        if !Arc::ptr_eq(current, &attempt.0) {
            return Err(Rejected::StaleAttempt);
        }
        let request = *request;
        self.pending = None;
        self.status = match (request, evidence) {
            (Request::Observe, Evidence::SiteSignedIn) => Status::SignedIn,
            (Request::Observe | Request::SignOut, Evidence::SiteSignedOut) => Status::SignedOut,
            (Request::Observe | Request::SignOut, Evidence::SiteRevoked) => Status::Revoked,
            (Request::ClearLocalData, Evidence::LocalDataCleared) | (_, Evidence::Unavailable) => {
                Status::Unverified
            }
            _ => return Err(Rejected::UnexpectedEvidence),
        };
        Ok(self.status)
    }

    /// Retire the control on a scope or authority change. The caller must also
    /// retire the old native route and keep any already dispatched work scoped
    /// to its original target. The retirement itself makes no claim about it.
    pub fn retire(&mut self) {
        self.retired = true;
        self.pending = None;
        self.status = Status::Unverified;
    }

    fn check_scope(&self, origin: Origin<u128>, site: &S) -> Result<(), Rejected> {
        match origin {
            Origin::Regular(profile) if profile == self.profile.get() => {}
            Origin::Regular(_) => return Err(Rejected::WrongProfile),
            Origin::Private | Origin::Agent => return Err(Rejected::DisposableContext),
        }
        if self.site != *site {
            return Err(Rejected::WrongSite);
        }
        if self.retired {
            return Err(Rejected::Retired);
        }
        Ok(())
    }
}
