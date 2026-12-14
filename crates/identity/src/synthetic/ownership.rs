//! C08 ownership decisions only. No command, credential or replication is issued.

use super::{Link, LinkController, LinkState};
pub use crate::local::Origin;
use crate::{
    Audience, Capability, Gate,
    local::{Denial, LocalSession},
};

impl LinkController<u128> {
    /// Simulate a trusted desktop dispatch. Only borrow the session so an
    /// account transition can retire all its reviews before the next dispatch.
    pub fn local_session(
        &mut self,
        origin: Origin<u128>,
        policy: u64,
    ) -> Result<&LocalSession, Denial> {
        let profile = origin.persistent_profile()?;
        if self.profile != profile {
            return Err(Denial::WrongProfile);
        }
        if self
            .local
            .as_ref()
            .is_some_and(|s| s.check_policy(policy).is_err())
        {
            self.local = None;
        }
        if policy == 0 {
            return Err(Denial::InvalidPolicy);
        }
        Ok(self
            .local
            .get_or_insert_with(|| LocalSession::regular(profile, policy)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Workspace,
    /// The destination copy after a confirmed import, never the source.
    ImportedOccurrence,
    WebsiteSession(Audience),
    EdgeFavorite,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action<P> {
    Change,
    ReplicateToEdge(Link<P>),
    ReplicateToRustriva,
}

/// Only `LocalProfileOnly` routes an edit to the regular profile's own writer.
/// The website and Edge retain authority over their respective originals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    LocalProfileOnly,
    WebsiteOnly(Gate),
    EdgeOnly,
    Blocked(Gate),
    OutsideReplicationScope,
    PrivateSession,
    AgentSession,
    StaleProfile,
    NeedsReauth,
    LinkUnavailable,
}

impl<P: Copy + Eq> LinkController<P> {
    #[must_use]
    pub fn decide(&self, origin: Origin<P>, item: Item, action: Action<P>) -> Decision {
        use Action::*;
        use Decision::*;
        use Item::*;

        match origin {
            Origin::Private => return PrivateSession,
            Origin::Agent => return AgentSession,
            Origin::Regular(key) if key != self.profile => return StaleProfile,
            Origin::Regular(_) => {}
        }

        match (item, action) {
            (Workspace | ImportedOccurrence, Change) => LocalProfileOnly,
            (WebsiteSession(audience), Change) => WebsiteOnly(Capability::Website(audience).gate()),
            (EdgeFavorite, Change) => EdgeOnly,
            (WebsiteSession(_), _) | (EdgeFavorite, ReplicateToRustriva) => OutsideReplicationScope,
            (Workspace | ImportedOccurrence, ReplicateToRustriva) => {
                Blocked(Capability::RustrivaSync.gate())
            }
            (_, ReplicateToEdge(link)) => {
                if self.state() == LinkState::NeedsReauth(link) {
                    NeedsReauth
                } else if !self.can_use(link) {
                    LinkUnavailable
                } else {
                    Blocked(Capability::EdgeSync(link.audience).gate())
                }
            }
        }
    }
}
