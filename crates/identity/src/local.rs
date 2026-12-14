//! Consent for a regular profile's destination copies. The trusted desktop
//! supplies the active profile and effective policy. Only the writer can
//! establish that a batch exists or that its contents are safe to remove.

use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// MIG's fingerprint of the complete reviewed plan, including its revision.
    Apply([u8; 32]),
    /// The committed batch and the destination revision shown for undo.
    Undo { batch: u128, revision: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Denial {
    WrongProfile,
    StaleReview,
    InvalidPolicy,
    ActionChanged,
    InvalidBatch,
}

/// Keep in the trusted controller while the user reviews the action.
/// Dropping it cancels that review. It cannot be cloned or restored from disk.
#[must_use]
pub struct Review {
    generation: Arc<()>,
    action: Action,
}

/// A regular destination selected by trusted desktop code.
pub struct LocalSession {
    profile: u128,
    policy: u64,
    generation: Arc<()>,
}

impl LocalSession {
    /// Create only for an enabled destination with a nonzero policy epoch.
    /// Replace on a profile switch, policy change or restart, even if IDs repeat.
    pub fn regular(profile: u128, policy: u64) -> Self {
        Self {
            profile,
            policy,
            generation: Arc::new(()),
        }
    }

    /// Check the owner from a verified local receipt, including after restart.
    /// Ownership alone grants no permission to change a copy.
    pub fn owns(&self, receipt_profile: u128) -> Result<(), Denial> {
        if self.profile == 0 || self.profile != receipt_profile {
            return Err(Denial::WrongProfile);
        }
        Ok(())
    }

    /// Capture the exact action before presenting the confirmation prompt.
    pub fn review(&self, action: Action) -> Review {
        Review {
            generation: Arc::clone(&self.generation),
            action,
        }
    }

    /// Invalidate all pending local reviews without changing committed copies.
    pub fn revoke(&mut self) {
        self.generation = Arc::new(());
    }

    /// Call once on explicit confirmation, immediately before dispatch.
    /// Derive the current values independently from the active destination
    /// and request. The writer still checks the revision and retry ledger.
    ///
    /// ```compile_fail,E0382
    /// use rustriva_identity::local::{Action, LocalSession};
    /// let session = LocalSession::regular(1, 2);
    /// let action = Action::Apply([3; 32]);
    /// let review = session.review(action);
    /// session.authorize(review, 1, 2, action).unwrap();
    /// session.authorize(review, 1, 2, action).unwrap();
    /// ```
    pub fn authorize(
        &self,
        review: Review,
        current_profile: u128,
        current_policy: u64,
        current_action: Action,
    ) -> Result<(), Denial> {
        self.owns(current_profile)?;
        // A pending review keeps its allocation alive, so another session
        // cannot reuse the same identity, including on an A -> B -> A switch.
        if !Arc::ptr_eq(&self.generation, &review.generation) {
            return Err(Denial::StaleReview);
        }
        if self.policy == 0 || self.policy != current_policy {
            return Err(Denial::InvalidPolicy);
        }
        if review.action != current_action {
            return Err(Denial::ActionChanged);
        }
        if matches!(current_action, Action::Undo { batch: 0, .. }) {
            return Err(Denial::InvalidBatch);
        }
        Ok(())
    }
}
