//! Profile admission for moves. The reducer still checks pins, groups and
//! selection. DATA must repeat the receipt and revision checks at commit.
use crate::identity::{
    GroupId, IntentId, LayoutRef, Membership, MembershipError, ProfileId, Scope, TabId,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IntentKey {
    pub profile: ProfileId,
    pub id: IntentId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupAction {
    Preserve,
    Detach,
    Join(GroupId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoveRequest {
    pub key: IntentKey,
    pub expected_revision: u64,
    pub source: LayoutRef,
    pub destination: LayoutRef,
    pub tabs: Vec<TabId>,
    pub before: Option<TabId>,
    pub group_action: GroupAction,
    pub activate: bool,
}

/// Exact typed equality avoids lossy hashes and unstable wire encodings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoveFingerprint(MoveRequest);

impl MoveFingerprint {
    pub fn request(&self) -> &MoveRequest {
        &self.0
    }

    /// Only call after a successful single-revision commit. Admission checks
    /// revision headroom before issuing this fingerprint.
    pub fn committed(self) -> Receipt {
        Receipt {
            revision: self.0.expected_revision + 1,
            fingerprint: self,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receipt {
    revision: u64,
    fingerprint: MoveFingerprint,
}

impl Receipt {
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn key(&self) -> IntentKey {
        self.fingerprint.request().key
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Admission {
    Fresh(MoveFingerprint),
    Replay(Receipt),
}

#[derive(Debug, PartialEq, Eq)]
pub enum IntentError {
    WrongScope,
    Unavailable,
    WrongReceipt,
    ChangedInput,
    Conflict(u64),
    Exhausted,
    Membership(MembershipError),
    InvalidOrder,
    InvalidAnchor,
}

/// The trusted caller supplies the committed snapshot. Message fields cannot
/// select another endpoint. Private sessions cannot obtain a durable endpoint.
pub struct ProfileEndpoint<'a> {
    profile: ProfileId,
    membership: &'a Membership,
    revision: u64,
}

impl<'a> ProfileEndpoint<'a> {
    pub fn new(membership: &'a Membership, revision: u64) -> Result<Self, IntentError> {
        let Scope::Profile(profile) = membership.scope() else {
            return Err(IntentError::WrongScope);
        };
        Ok(Self {
            profile,
            membership,
            revision,
        })
    }

    pub fn lookup(
        &self,
        key: IntentKey,
        read: impl FnOnce(IntentKey) -> Result<Option<Receipt>, IntentError>,
    ) -> Result<Option<Receipt>, IntentError> {
        if key.profile != self.profile {
            return Err(IntentError::WrongScope);
        }
        let receipt = read(key)?;
        if receipt.as_ref().is_some_and(|receipt| receipt.key() != key) {
            return Err(IntentError::WrongReceipt);
        }
        Ok(receipt)
    }

    pub fn admit(
        &self,
        request: MoveRequest,
        read: impl FnOnce(IntentKey) -> Result<Option<Receipt>, IntentError>,
    ) -> Result<Admission, IntentError> {
        if request.source.scope != self.membership.scope()
            || request.destination.scope != self.membership.scope()
        {
            return Err(IntentError::WrongScope);
        }
        if let Some(receipt) = self.lookup(request.key, read)? {
            if receipt.fingerprint.request() != &request {
                return Err(IntentError::ChangedInput);
            }
            return Ok(Admission::Replay(receipt));
        }
        if request.expected_revision != self.revision {
            return Err(IntentError::Conflict(self.revision));
        }
        self.revision.checked_add(1).ok_or(IntentError::Exhausted)?;
        self.membership
            .check(request.destination)
            .map_err(IntentError::Membership)?;
        if request.tabs.is_empty() {
            return Err(IntentError::InvalidOrder);
        }
        let mut previous = None;
        for &tab in &request.tabs {
            let position = self
                .membership
                .position(request.source, tab)
                .map_err(IntentError::Membership)?;
            if previous.is_some_and(|index| position <= index) {
                return Err(IntentError::InvalidOrder);
            }
            previous = Some(position);
        }
        if let Some(anchor) = request.before {
            self.membership
                .position(request.destination, anchor)
                .map_err(IntentError::Membership)?;
            if request.tabs.contains(&anchor) {
                return Err(IntentError::InvalidAnchor);
            }
        }
        Ok(Admission::Fresh(MoveFingerprint(request)))
    }
}
