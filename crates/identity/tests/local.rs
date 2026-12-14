use rustriva_identity::{
    Audience, Capability, Gate,
    local::{Action, Denial, LocalSession},
    synthetic::{Commit, LinkController, LinkState, Outcome, Request, SubjectRef},
};

const PROFILE: u128 = 17;
const POLICY: u64 = 3;
const APPLY: Action = Action::Apply([1; 32]);
const UNDO: Action = Action::Undo {
    batch: 9,
    revision: 4,
};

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
    let apply = session.review(APPLY);
    let undo = session.review(UNDO);
    session.revoke();
    assert_eq!(session.owns(PROFILE), Ok(()));
    for (review, action) in [(apply, APPLY), (undo, UNDO)] {
        assert_eq!(
            session.authorize(review, PROFILE, POLICY, action),
            Err(Denial::StaleReview)
        );
        let fresh = session.review(action);
        assert_eq!(session.authorize(fresh, PROFILE, POLICY, action), Ok(()));
    }
}

#[test]
fn changed_profile_or_policy_denies_both_actions() {
    let session = LocalSession::regular(PROFILE, POLICY);
    for action in [APPLY, UNDO] {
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
fn confirmation_cannot_be_redirected_to_a_different_plan_action_batch_or_revision() {
    let session = LocalSession::regular(PROFILE, POLICY);
    let mut changed = [1; 32];
    changed[31] ^= 1;
    for (reviewed, requested) in [
        (APPLY, Action::Apply(changed)),
        (APPLY, UNDO),
        (UNDO, APPLY),
        (
            UNDO,
            Action::Undo {
                batch: 8,
                revision: 4,
            },
        ),
        (
            UNDO,
            Action::Undo {
                batch: 9,
                revision: 5,
            },
        ),
    ] {
        assert_eq!(
            session.authorize(session.review(reviewed), PROFILE, POLICY, requested),
            Err(Denial::ActionChanged)
        );
    }
}

#[test]
fn unassigned_profile_and_batch_ids_never_match() {
    let missing = LocalSession::regular(0, POLICY);
    assert_eq!(missing.owns(0), Err(Denial::WrongProfile));
    assert_eq!(
        missing.authorize(missing.review(APPLY), 0, POLICY, APPLY),
        Err(Denial::WrongProfile)
    );
    let session = LocalSession::regular(PROFILE, POLICY);
    let action = Action::Undo {
        batch: 0,
        revision: 4,
    };
    assert_eq!(
        session.authorize(session.review(action), PROFILE, POLICY, action),
        Err(Denial::InvalidBatch)
    );
}

#[test]
fn simulated_account_revocation_preserves_local_control_and_grants_no_sync_access() {
    for audience in [Audience::PersonalMicrosoft, Audience::EntraWorkOrSchool] {
        let session = LocalSession::regular(PROFILE, POLICY);
        let mut controller = LinkController::new(PROFILE);
        let attempt = controller.begin(Request::Link(audience)).unwrap();
        controller
            .complete(attempt, Outcome::Verified(audience, SubjectRef(7)))
            .unwrap();
        controller.receipt(attempt, Commit::Confirmed).unwrap();
        let LinkState::Linked(link) = controller.state() else {
            panic!("expected a simulated link")
        };
        let refresh = controller.begin(Request::Refresh).unwrap();
        controller.complete(refresh, Outcome::Revoked).unwrap();
        assert!(!controller.can_use(link));
        assert_eq!(session.owns(PROFILE), Ok(()));
        let review = session.review(UNDO);
        assert_eq!(session.authorize(review, PROFILE, POLICY, UNDO), Ok(()));
        assert_eq!(
            Capability::EdgeSync(audience).gate(),
            Gate::MissingReadWriteContract
        );
    }
}
