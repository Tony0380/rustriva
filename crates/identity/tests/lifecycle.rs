use rustriva_identity::synthetic::ownership::{Action::*, Decision::*, Item::*, Origin::*};
use rustriva_identity::synthetic::{
    Attempt, Cleanup, Commit, Link, LinkController, LinkState, Outcome, Rejected, Request,
    SubjectRef,
};
use rustriva_identity::{
    Audience::{EntraWorkOrSchool as WORK, PersonalMicrosoft as MSA},
    Capability, Gate,
};

const VERIFIED: Outcome = Outcome::Verified(MSA, SubjectRef(7));
const CLEANED: Outcome = Outcome::Cleanup {
    deleted: true,
    revoked: true,
};

fn commit(controller: &mut LinkController<u8>, attempt: Attempt<u8>, outcome: Outcome) {
    let before = controller.state();
    controller.complete(attempt, outcome).unwrap();
    assert_eq!(controller.state(), before);
    controller.receipt(attempt, Commit::Confirmed).unwrap();
    assert!(controller.can_use(linked(controller)));
}

fn linked(controller: &LinkController<u8>) -> Link<u8> {
    let LinkState::Linked(link) = controller.state() else {
        panic!("expected a simulated link")
    };
    link
}

fn reject_unchanged(controller: &mut LinkController<u8>, attempt: Attempt<u8>, result: Outcome) {
    let before = (controller.state(), controller.pending());
    assert_eq!(
        controller.complete(attempt, result),
        Err(Rejected::Mismatch)
    );
    assert_eq!((controller.state(), controller.pending()), before);
}

#[test]
fn v12_cancel_retry_unlink_and_resume_interrupted_cleanup() {
    let mut p = LinkController::new(1);
    let cancelled = p.begin(Request::Link(MSA)).unwrap();
    p.complete(cancelled, Outcome::Cancelled).unwrap();
    let retry = p.begin(Request::Link(MSA)).unwrap();
    reject_unchanged(&mut p, cancelled, VERIFIED);
    commit(&mut p, retry, VERIFIED);
    let original = linked(&p);
    let refresh = p.begin(Request::Refresh).unwrap();
    p.unlink(original).unwrap();
    assert_eq!(p.state(), LinkState::CleanupPending(original));
    assert_eq!(p.begin(Request::Refresh), Err(Rejected::InvalidState));
    assert_eq!(p.begin(Request::Link(WORK)), Err(Rejected::InvalidState));
    reject_unchanged(&mut p, cancelled, VERIFIED);
    reject_unchanged(&mut p, retry, VERIFIED);
    reject_unchanged(&mut p, refresh, Outcome::Refreshed);

    let interrupted = p.begin(Request::Cleanup).unwrap();
    let mut p = p.restart();
    assert_eq!(p.state(), LinkState::CleanupPending(original));
    let resumed = p.begin(Request::Cleanup).unwrap();
    reject_unchanged(&mut p, interrupted, CLEANED);
    p.complete(resumed, Outcome::Unavailable).unwrap();
    assert_eq!(p.state(), LinkState::CleanupPending(original));
    let cleanup = p.begin(Request::Cleanup).unwrap();
    p.complete(cleanup, CLEANED).unwrap();
    assert_eq!(p.state(), LinkState::Unlinked);

    let next = p.begin(Request::Link(MSA)).unwrap();
    reject_unchanged(&mut p, retry, VERIFIED);
    commit(&mut p, next, VERIFIED);
    assert_ne!(linked(&p), original);
    assert_eq!(p.unlink(original), Err(Rejected::Mismatch));
    let current = p.begin(Request::Refresh).unwrap();
    reject_unchanged(&mut p, refresh, Outcome::Revoked);
    p.complete(current, Outcome::Refreshed).unwrap();
}

#[test]
fn equal_local_ids_do_not_authorize_another_profile_or_a_different_response() {
    let mut p = LinkController::new(1);
    let mut q = LinkController::new(2);
    let first = p.begin(Request::Link(MSA)).unwrap();
    let second = q.begin(Request::Link(MSA)).unwrap();
    reject_unchanged(&mut q, first, VERIFIED);
    reject_unchanged(&mut q, second, Outcome::Verified(WORK, SubjectRef(7)));
    reject_unchanged(&mut q, second, Outcome::Refreshed);
    commit(&mut p, first, VERIFIED);
    commit(&mut q, second, VERIFIED);
    let original = linked(&q);
    assert_eq!(q.unlink(linked(&p)), Err(Rejected::Mismatch));
    assert_eq!(linked(&q), original);
    let refresh = p.begin(Request::Refresh).unwrap();
    let other = q.begin(Request::Refresh).unwrap();
    reject_unchanged(&mut q, refresh, Outcome::Revoked);
    q.complete(other, Outcome::Refreshed).unwrap();
}

#[test]
fn cancelled_or_denied_replacement_preserves_the_original_binding() {
    let mut p = LinkController::new(1);
    let first = p.begin(Request::Link(MSA)).unwrap();
    commit(&mut p, first, VERIFIED);
    let original = linked(&p);
    let refresh = p.begin(Request::Refresh).unwrap();
    let work = Outcome::Verified(WORK, SubjectRef(8));
    for outcome in [Outcome::Cancelled, Outcome::Denied] {
        let replacement = p.begin(Request::Link(WORK)).unwrap();
        assert_eq!(p.begin(Request::Link(MSA)), Err(Rejected::Busy));
        p.complete(replacement, outcome).unwrap();
        reject_unchanged(&mut p, replacement, work);
        assert_eq!(linked(&p), original);
    }
    let replacement = p.begin(Request::Link(WORK)).unwrap();
    commit(&mut p, replacement, work);
    reject_unchanged(&mut p, refresh, Outcome::Revoked);
    assert_eq!(linked(&p).audience, WORK);
    assert_eq!(p.unlink(original), Err(Rejected::Mismatch));
    let pending = p.begin(Request::Link(MSA)).unwrap();
    p.unlink(linked(&p)).unwrap();
    reject_unchanged(&mut p, pending, VERIFIED);
}

#[test]
fn transient_failure_allows_retry_but_revocation_requires_reauthentication() {
    let mut p = LinkController::new(1);
    let first = p.begin(Request::Link(MSA)).unwrap();
    commit(&mut p, first, VERIFIED);
    let original = linked(&p);
    let refresh = p.begin(Request::Refresh).unwrap();
    assert_eq!(p.begin(Request::Refresh), Err(Rejected::Busy));
    p.complete(refresh, Outcome::Unavailable).unwrap();
    let retry = p.begin(Request::Refresh).unwrap();
    reject_unchanged(&mut p, refresh, Outcome::Revoked);
    p.complete(retry, Outcome::Revoked).unwrap();
    assert_eq!(p.state(), LinkState::NeedsReauth(original));
    assert_eq!(p.begin(Request::Refresh), Err(Rejected::InvalidState));
    reject_unchanged(&mut p, retry, Outcome::Refreshed);
    p.unlink(original).unwrap();
}

#[test]
fn both_audiences_require_the_current_mfa_result_and_a_separate_commit() {
    for (audience, other) in [(MSA, WORK), (WORK, MSA)] {
        let mut p = LinkController::new(1);
        let success = Outcome::VerifiedAfterMfa(audience, SubjectRef(7));
        for refusal in [
            Outcome::BrokerUnavailable,
            Outcome::InvalidResponse,
            Outcome::Cancelled,
            Outcome::Denied,
            Outcome::Revoked,
        ] {
            let attempt = p.begin(Request::Link(audience)).unwrap();
            if refusal != Outcome::BrokerUnavailable {
                p.complete(attempt, Outcome::MfaRequired).unwrap();
            }
            p.complete(attempt, refusal).unwrap();
            assert_eq!(p.state(), LinkState::Unlinked);
            assert_eq!(p.pending(), None);
            reject_unchanged(&mut p, attempt, success);
        }

        let attempt = p.begin(Request::Link(audience)).unwrap();
        reject_unchanged(&mut p, attempt, success);
        p.complete(attempt, Outcome::MfaRequired).unwrap();
        assert_eq!(
            p.receipt(attempt, Commit::Confirmed),
            Err(Rejected::InvalidState)
        );
        reject_unchanged(&mut p, attempt, Outcome::Verified(audience, SubjectRef(7)));
        reject_unchanged(
            &mut p,
            attempt,
            Outcome::VerifiedAfterMfa(other, SubjectRef(7)),
        );
        commit(&mut p, attempt, success);
        let original = linked(&p);

        for refusal in [
            Outcome::Cancelled,
            Outcome::Denied,
            Outcome::BrokerUnavailable,
        ] {
            let replace = p.begin(Request::Link(other)).unwrap();
            p.complete(replace, refusal).unwrap();
            assert!(p.can_use(original));
        }
        let offline = p.begin(Request::Refresh).unwrap();
        p.complete(offline, Outcome::BrokerUnavailable).unwrap();
        assert_eq!(p.pending(), None);
        assert_eq!(p.state(), LinkState::Linked(original));
        reject_unchanged(&mut p, offline, Outcome::Refreshed);
        for refusal in [
            Outcome::Denied,
            Outcome::Revoked,
            Outcome::MfaRequired,
            Outcome::InvalidResponse,
        ] {
            let current = linked(&p);
            let refresh = p.begin(Request::Refresh).unwrap();
            p.complete(refresh, refusal).unwrap();
            assert_eq!(p.state(), LinkState::NeedsReauth(current));
            assert!(!p.can_use(current));
            assert_eq!(p.begin(Request::Refresh), Err(Rejected::InvalidState));
            let retry = p.begin(Request::Link(audience)).unwrap();
            p.complete(retry, Outcome::MfaRequired).unwrap();
            commit(&mut p, retry, success);
            assert!(!p.can_use(current));
            reject_unchanged(&mut p, refresh, Outcome::Refreshed);
        }
    }
}

#[test]
fn v12_isolates_equal_vault_slots_and_resumes_each_cleanup_obligation() {
    for audience in [MSA, WORK] {
        let mut p = LinkController::new(1);
        let mut q = LinkController::new(2);
        let first = p.begin(Request::Link(audience)).unwrap();
        let second = q.begin(Request::Link(audience)).unwrap();
        let verified = Outcome::Verified(audience, SubjectRef(7));
        commit(&mut p, first, verified);
        commit(&mut q, second, verified);
        let (a, b) = (linked(&p), linked(&q));
        assert!(!q.can_use(a));
        assert!(!p.can_use(b));
        assert_eq!(q.lose_entry(a), Err(Rejected::Mismatch));
        p.unlink(a).unwrap();
        assert!(!p.can_use(a));
        p.set_locked(true);
        let cleanup = p.begin(Request::Cleanup).unwrap();
        p.complete(cleanup, CLEANED).unwrap();
        let mut p = p.restart();
        assert_eq!(
            p.cleanup(),
            Some(Cleanup {
                deletion_pending: true,
                revocation_pending: false
            })
        );
        p.set_locked(false);
        let retry = p.begin(Request::Cleanup).unwrap();
        p.complete(
            retry,
            Outcome::Cleanup {
                deleted: true,
                revoked: false,
            },
        )
        .unwrap();
        assert_eq!(p.state(), LinkState::Unlinked);
        assert_eq!(p.cleanup(), None);
        assert!(q.can_use(b));
        q.unlink(b).unwrap();
        let partial = q.begin(Request::Cleanup).unwrap();
        q.complete(
            partial,
            Outcome::Cleanup {
                deleted: true,
                revoked: false,
            },
        )
        .unwrap();
        let mut q = q.restart();
        assert_eq!(
            q.cleanup(),
            Some(Cleanup {
                deletion_pending: false,
                revocation_pending: true
            })
        );
        assert!(!q.can_use(b));
        let last = q.begin(Request::Cleanup).unwrap();
        q.complete(
            last,
            Outcome::Cleanup {
                deleted: false,
                revoked: true,
            },
        )
        .unwrap();
        assert_eq!(q.state(), LinkState::Unlinked);
    }
}

#[test]
fn interrupted_replacement_requires_the_exact_writer_receipt_before_cleanup() {
    for disposition in [Commit::Failed, Commit::Confirmed] {
        let mut p = LinkController::new(1);
        let first = p.begin(Request::Link(MSA)).unwrap();
        commit(&mut p, first, VERIFIED);
        let original = linked(&p);
        let change = p.begin(Request::Link(WORK)).unwrap();
        p.complete(change, Outcome::Verified(WORK, SubjectRef(8)))
            .unwrap();
        assert!(p.can_use(original));
        p.receipt(change, Commit::Unknown).unwrap();
        let mut p = p.restart();
        assert_eq!(p.state(), LinkState::CheckingCommit);
        assert!(!p.can_use(original));
        assert!(p.unlink(original).is_err());
        assert_eq!(p.begin(Request::Refresh), Err(Rejected::Busy));
        reject_unchanged(&mut p, change, Outcome::Cancelled);
        assert_eq!(p.receipt(first, disposition), Err(Rejected::Mismatch));
        p.receipt(change, disposition).unwrap();
        assert_eq!(p.can_use(original), disposition == Commit::Failed);
        assert_eq!(
            linked(&p).audience,
            if disposition == Commit::Failed {
                MSA
            } else {
                WORK
            }
        );
        assert!(p.can_use(linked(&p)));
        assert_eq!(p.receipt(change, disposition), Err(Rejected::Mismatch));
    }
}

#[test]
fn locked_or_missing_vault_cannot_supply_a_credential() {
    let mut p = LinkController::new(1);
    p.set_locked(true);
    let first = p.begin(Request::Link(MSA)).unwrap();
    assert_eq!(p.complete(first, VERIFIED), Err(Rejected::VaultUnavailable));
    assert_eq!(p.state(), LinkState::Unlinked);
    p.set_locked(false);
    reject_unchanged(&mut p, first, VERIFIED);
    let retry = p.begin(Request::Link(MSA)).unwrap();
    commit(&mut p, retry, VERIFIED);
    let original = linked(&p);
    p.set_locked(true);
    assert!(!p.can_use(original));
    assert_eq!(p.begin(Request::Refresh), Err(Rejected::VaultUnavailable));
    p.set_locked(false);
    let refresh = p.begin(Request::Refresh).unwrap();
    p.lose_entry(original).unwrap();
    assert!(!p.can_use(original));
    reject_unchanged(&mut p, refresh, Outcome::Refreshed);
    let p = p.restart();
    assert_eq!(p.state(), LinkState::NeedsReauth(original));
}

#[test]
fn website_link_sso_and_replication_have_separate_evidence_gates() {
    for audience in [MSA, WORK] {
        assert_eq!(
            Capability::Website(audience).gate(),
            Gate::EngineSessionTest
        );
        assert_eq!(
            Capability::ProfileLink(audience).gate(),
            Gate::RegisteredClientTest
        );
        assert_eq!(
            Capability::EdgeSync(audience).gate(),
            Gate::MissingReadWriteContract
        );
    }
    assert_eq!(
        Capability::EnterpriseSso.gate(),
        Gate::ManagedDeviceAndTenantTest
    );
    assert_eq!(Capability::RustrivaSync.gate(), Gate::OwnerDecision);
}

#[test]
fn local_edits_survive_revocation_without_authority_over_the_originals() {
    for audience in [MSA, WORK] {
        let mut p = LinkController::new(1);
        let check_owners = |p: &LinkController<u8>| {
            for item in [Workspace, ImportedOccurrence] {
                assert_eq!(p.decide(Regular(1), item, Change), LocalProfileOnly);
                assert_eq!(
                    p.decide(Regular(1), item, ReplicateToRustriva),
                    Blocked(Gate::OwnerDecision)
                );
            }
            assert_eq!(p.decide(Regular(1), EdgeFavorite, Change), EdgeOnly);
            assert_eq!(
                p.decide(Regular(1), WebsiteSession(audience), Change),
                WebsiteOnly(Gate::EngineSessionTest)
            );
            for item in [EdgeFavorite, WebsiteSession(audience)] {
                assert_eq!(
                    p.decide(Regular(1), item, ReplicateToRustriva),
                    OutsideReplicationScope
                );
            }
        };
        check_owners(&p);
        assert_eq!(p.state(), LinkState::Unlinked);
        let attempt = p.begin(Request::Link(audience)).unwrap();
        let verified = Outcome::Verified(audience, SubjectRef(7));
        commit(&mut p, attempt, verified);
        let link = linked(&p);
        check_owners(&p);
        let check_edge = |p: &LinkController<u8>, expected| {
            for item in [Workspace, ImportedOccurrence, EdgeFavorite] {
                assert_eq!(p.decide(Regular(1), item, ReplicateToEdge(link)), expected);
            }
            assert_eq!(
                p.decide(Regular(1), WebsiteSession(audience), ReplicateToEdge(link)),
                OutsideReplicationScope
            );
        };
        check_edge(&p, Blocked(Gate::MissingReadWriteContract));
        let refresh = p.begin(Request::Refresh).unwrap();
        p.complete(refresh, Outcome::Revoked).unwrap();
        check_edge(&p, NeedsReauth);
        check_owners(&p);

        let retry = p.begin(Request::Link(audience)).unwrap();
        commit(&mut p, retry, verified);
        check_edge(&p, LinkUnavailable);
        let current = linked(&p);
        assert_eq!(
            p.decide(Regular(1), EdgeFavorite, ReplicateToEdge(current)),
            Blocked(Gate::MissingReadWriteContract)
        );
        p.unlink(current).unwrap();
        check_owners(&p);
        assert_eq!(
            p.decide(Regular(1), EdgeFavorite, ReplicateToEdge(current)),
            LinkUnavailable
        );
    }
}

#[test]
fn private_agent_and_stale_origins_are_rejected_before_item_or_link_checks() {
    for audience in [MSA, WORK] {
        let mut p = LinkController::new(1);
        let mut q = LinkController::new(2);
        for controller in [&mut p, &mut q] {
            let attempt = controller.begin(Request::Link(audience)).unwrap();
            commit(
                controller,
                attempt,
                Outcome::Verified(audience, SubjectRef(7)),
            );
        }
        for item in [
            Workspace,
            ImportedOccurrence,
            WebsiteSession(audience),
            EdgeFavorite,
        ] {
            for action in [Change, ReplicateToEdge(linked(&p)), ReplicateToRustriva] {
                assert_eq!(p.decide(Private, item, action), PrivateSession);
                assert_eq!(p.decide(Agent, item, action), AgentSession);
                assert_eq!(q.decide(Regular(1), item, action), StaleProfile);
            }
        }
        assert_eq!(
            q.decide(Regular(2), Workspace, ReplicateToEdge(linked(&p))),
            LinkUnavailable
        );
        assert_eq!(q.decide(Regular(2), Workspace, Change), LocalProfileOnly);
    }
}
