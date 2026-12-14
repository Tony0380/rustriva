use rustriva_identity::{
    Audience, Capability, Gate,
    local::{Action, Denial, LocalSession, Origin::*, Review},
    synthetic::{Commit, Link, LinkController, LinkState, Outcome, Rejected, Request, SubjectRef},
};

const PROFILE: u128 = 1;
const POLICY: u64 = 3;
const APPLY: Action = Action::Apply([1; 32]);
const UNDO: Action = undo(9, 4);
const BROWSE: Action = browse(9, 4);
const OPEN: Action = open(9, 4, 17);
const ACTIONS: [Action; 4] = [APPLY, UNDO, BROWSE, OPEN];

const fn undo(batch: u128, revision: u64) -> Action {
    Action::Undo { batch, revision }
}

const fn browse(batch: u128, revision: u64) -> Action {
    Action::BrowseImport { batch, revision }
}

const fn open(batch: u128, revision: u64, item: u128) -> Action {
    Action::OpenImport {
        batch,
        revision,
        item,
    }
}

#[test]
fn restart_preserves_the_owner_but_requires_fresh_undo_consent() {
    let pending = {
        let session = LocalSession::regular(PROFILE, POLICY);
        let review = session.review(APPLY);
        session.authorize(review, PROFILE, POLICY, APPLY).unwrap();
        session.review(UNDO)
    };

    let reopened = LocalSession::regular(PROFILE, POLICY);
    assert_eq!(reopened.owns(PROFILE), Ok(()));
    assert_eq!(
        reopened.authorize(pending, PROFILE, POLICY, UNDO),
        Err(Denial::StaleReview)
    );
    let fresh = reopened.review(UNDO);
    assert_eq!(reopened.authorize(fresh, PROFILE, POLICY, UNDO), Ok(()));
    let other = LocalSession::regular(PROFILE + 1, POLICY);
    assert_eq!(other.owns(PROFILE), Err(Denial::WrongProfile));
}

#[test]
fn revocation_retires_all_pending_actions_without_removing_ownership() {
    let mut session = LocalSession::regular(PROFILE, POLICY);
    let pending = ACTIONS.map(|action| (session.review(action), action));
    session.revoke();
    assert_eq!(session.owns(PROFILE), Ok(()));
    for (review, action) in pending {
        assert_eq!(
            session.authorize(review, PROFILE, POLICY, action),
            Err(Denial::StaleReview)
        );
        let fresh = session.review(action);
        assert_eq!(session.authorize(fresh, PROFILE, POLICY, action), Ok(()));
    }
}

#[test]
fn changed_profile_or_policy_denies_every_action() {
    let session = LocalSession::regular(PROFILE, POLICY);
    for action in ACTIONS {
        assert_eq!(
            session.authorize(session.review(action), PROFILE + 1, POLICY, action),
            Err(Denial::WrongProfile)
        );
        assert_eq!(
            session.authorize(session.review(action), PROFILE, POLICY + 1, action),
            Err(Denial::InvalidPolicy)
        );
        let replacement = LocalSession::regular(PROFILE, POLICY + 1);
        assert_eq!(replacement.owns(PROFILE), Ok(()));
        assert_eq!(
            replacement.authorize(session.review(action), PROFILE, POLICY + 1, action),
            Err(Denial::StaleReview)
        );
        let missing = LocalSession::regular(PROFILE, 0);
        assert_eq!(
            missing.authorize(missing.review(action), PROFILE, 0, action),
            Err(Denial::InvalidPolicy)
        );
    }
}

#[test]
fn confirmation_cannot_be_redirected_to_another_action_or_occurrence() {
    let session = LocalSession::regular(PROFILE, POLICY);
    for reviewed in ACTIONS {
        for requested in ACTIONS {
            let result = session.authorize(session.review(reviewed), PROFILE, POLICY, requested);
            if reviewed == requested {
                assert_eq!(result, Ok(()));
            } else {
                assert_eq!(result, Err(Denial::ActionChanged));
            }
        }
    }
    let mut changed = [1; 32];
    changed[31] ^= 1;
    for (reviewed, requested) in [
        (APPLY, Action::Apply(changed)),
        (OPEN, open(8, 4, 17)),
        (OPEN, open(9, 5, 17)),
        (OPEN, open(9, 4, 18)),
        (BROWSE, browse(8, 4)),
        (BROWSE, browse(9, 5)),
        (UNDO, undo(8, 4)),
        (UNDO, undo(9, 5)),
    ] {
        assert_eq!(
            session.authorize(session.review(reviewed), PROFILE, POLICY, requested),
            Err(Denial::ActionChanged)
        );
    }
}

#[test]
fn unassigned_ids_and_empty_ledger_revisions_never_match() {
    let missing = LocalSession::regular(0, POLICY);
    assert_eq!(missing.owns(0), Err(Denial::WrongProfile));
    assert_eq!(
        missing.authorize(missing.review(APPLY), 0, POLICY, APPLY),
        Err(Denial::WrongProfile)
    );
    let session = LocalSession::regular(PROFILE, POLICY);
    for (action, denial) in [
        (undo(0, 4), Denial::InvalidBatch),
        (browse(0, 4), Denial::InvalidBatch),
        (open(0, 4, 17), Denial::InvalidBatch),
        (open(9, 4, 0), Denial::InvalidItem),
        (undo(9, 0), Denial::InvalidRevision),
        (browse(9, 0), Denial::InvalidRevision),
        (open(9, 0, 17), Denial::InvalidRevision),
    ] {
        assert_eq!(
            session.authorize(session.review(action), PROFILE, POLICY, action),
            Err(denial)
        );
    }
}

#[test]
fn private_agent_and_other_profiles_cannot_reach_a_persistent_session() {
    let mut profile = LinkController::new(1);
    let session = profile.local_session(Regular(1), POLICY).unwrap();
    let pending = session.review(OPEN);
    for (origin, denial) in [
        (Private, Denial::TemporarySession),
        (Agent, Denial::TemporarySession),
        (Regular(0), Denial::WrongProfile),
        (Regular(2), Denial::WrongProfile),
    ] {
        assert_eq!(profile.local_session(origin, POLICY).err(), Some(denial));
    }
    let session = profile.local_session(Regular(1), POLICY).unwrap();
    assert_eq!(session.authorize(pending, 1, POLICY, OPEN), Ok(()));
}

fn pending(controller: &mut LinkController<u128>) -> Review {
    controller
        .local_session(Regular(1), POLICY)
        .unwrap()
        .review(OPEN)
}

fn require_new_review(controller: &mut LinkController<u128>, stale: Review) {
    let session = controller.local_session(Regular(1), POLICY).unwrap();
    assert_eq!(session.owns(1), Ok(()));
    assert_eq!(
        session.authorize(stale, 1, POLICY, OPEN),
        Err(Denial::StaleReview)
    );
    assert_eq!(
        session.authorize(session.review(OPEN), 1, POLICY, OPEN),
        Ok(())
    );
}

#[test]
fn returning_to_the_same_policy_or_restarting_cannot_revive_a_review() {
    let mut profile = LinkController::new(1);
    let disabled = pending(&mut profile);
    assert_eq!(
        profile.local_session(Regular(1), 0).err(),
        Some(Denial::InvalidPolicy)
    );
    require_new_review(&mut profile, disabled);
    let changed = pending(&mut profile);
    profile.local_session(Regular(1), POLICY + 1).unwrap();
    require_new_review(&mut profile, changed);
    let previous = pending(&mut profile);
    let mut profile = profile.restart();
    require_new_review(&mut profile, previous);
}

fn link(controller: &mut LinkController<u128>, audience: Audience) -> Link<u128> {
    let attempt = controller.begin(Request::Link(audience)).unwrap();
    controller
        .complete(attempt, Outcome::Verified(audience, SubjectRef(7)))
        .unwrap();
    controller.receipt(attempt, Commit::Confirmed).unwrap();
    let LinkState::Linked(link) = controller.state() else {
        panic!("expected a simulated link")
    };
    link
}

#[test]
fn uncertain_replacement_and_lost_link_leave_local_items_available_for_review() {
    let mut profile = LinkController::new(1);
    let original = link(&mut profile, Audience::PersonalMicrosoft);
    let before = pending(&mut profile);
    let audience = Audience::EntraWorkOrSchool;
    let change = profile.begin(Request::Link(audience)).unwrap();
    profile
        .complete(change, Outcome::Verified(audience, SubjectRef(8)))
        .unwrap();
    profile.receipt(change, Commit::Unknown).unwrap();
    assert!(!profile.can_use(original));
    require_new_review(&mut profile, before);
    let renewed = pending(&mut profile);
    profile.receipt(change, Commit::Unknown).unwrap();
    profile.receipt(change, Commit::Failed).unwrap();
    assert!(profile.can_use(original));
    let session = profile.local_session(Regular(1), POLICY).unwrap();
    assert_eq!(session.authorize(renewed, 1, POLICY, OPEN), Ok(()));
    let before_loss = session.review(OPEN);
    profile.lose_entry(original).unwrap();
    require_new_review(&mut profile, before_loss);
}

#[test]
fn identical_accounts_and_occurrence_ids_do_not_transfer_ownership_or_consent() {
    let mut one = LinkController::new(1);
    let mut two = LinkController::new(2);
    let audience = Audience::PersonalMicrosoft;
    let first = link(&mut one, audience);
    let second = link(&mut two, audience);
    assert!(!two.can_use(first));
    let p = one.local_session(Regular(1), POLICY).unwrap();
    let q = two.local_session(Regular(2), POLICY).unwrap();
    assert_eq!(p.owns(2), Err(Denial::WrongProfile));
    assert_eq!(q.owns(1), Err(Denial::WrongProfile));
    for action in ACTIONS {
        assert_eq!(
            q.authorize(p.review(action), 2, POLICY, action),
            Err(Denial::StaleReview)
        );
        assert_eq!(
            p.authorize(q.review(action), 1, POLICY, action),
            Err(Denial::StaleReview)
        );
    }
    let unaffected = q.review(OPEN);
    one.unlink(first).unwrap();
    assert!(two.can_use(second));
    let q = two.local_session(Regular(2), POLICY).unwrap();
    assert_eq!(q.authorize(unaffected, 2, POLICY, OPEN), Ok(()));
}

#[test]
fn simulated_link_revocation_and_logout_require_fresh_consent_without_losing_local_control() {
    for audience in [Audience::PersonalMicrosoft, Audience::EntraWorkOrSchool] {
        let mut controller = LinkController::new(PROFILE);
        let before_link = pending(&mut controller);
        let original = link(&mut controller, audience);
        require_new_review(&mut controller, before_link);
        let before_revocation = pending(&mut controller);
        let refresh = controller.begin(Request::Refresh).unwrap();
        controller.complete(refresh, Outcome::Revoked).unwrap();
        assert!(!controller.can_use(original));
        require_new_review(&mut controller, before_revocation);

        let current = link(&mut controller, audience);
        let before_logout = pending(&mut controller);
        let delayed = controller.begin(Request::Refresh).unwrap();
        controller.unlink(current).unwrap();
        assert!(!controller.can_use(current));
        require_new_review(&mut controller, before_logout);
        let renewed = pending(&mut controller);
        assert_eq!(
            controller.complete(delayed, Outcome::Refreshed),
            Err(Rejected::Mismatch)
        );
        let cleanup = controller.begin(Request::Cleanup).unwrap();
        controller
            .complete(
                cleanup,
                Outcome::Cleanup {
                    deleted: true,
                    revoked: true,
                },
            )
            .unwrap();
        assert_eq!(controller.state(), LinkState::Unlinked);
        let session = controller.local_session(Regular(1), POLICY).unwrap();
        assert_eq!(session.authorize(renewed, 1, POLICY, OPEN), Ok(()));
        assert_eq!(
            Capability::EdgeSync(audience).gate(),
            Gate::MissingReadWriteContract
        );
    }
}
