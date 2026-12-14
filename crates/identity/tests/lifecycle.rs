use rustriva_identity::synthetic::{
    Attempt, Link, LinkController, LinkState, Outcome, Rejected, Request, SubjectRef,
};
use rustriva_identity::{
    Audience::{EntraWorkOrSchool as WORK, PersonalMicrosoft as MSA},
    Capability, Gate,
};

const COMMITTED: Outcome = Outcome::LinkCommitted(MSA, SubjectRef(7));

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
    reject_unchanged(&mut p, cancelled, COMMITTED);
    p.complete(retry, COMMITTED).unwrap();
    let original = linked(&p);
    let refresh = p.begin(Request::Refresh).unwrap();
    p.unlink(original).unwrap();
    assert_eq!(p.state(), LinkState::CleanupPending(original));
    assert_eq!(p.begin(Request::Refresh), Err(Rejected::InvalidState));
    assert_eq!(p.begin(Request::Link(WORK)), Err(Rejected::InvalidState));
    reject_unchanged(&mut p, cancelled, COMMITTED);
    reject_unchanged(&mut p, retry, COMMITTED);
    reject_unchanged(&mut p, refresh, Outcome::Refreshed);

    let interrupted = p.begin(Request::Cleanup).unwrap();
    let mut p = p.restart();
    assert_eq!(p.state(), LinkState::CleanupPending(original));
    let resumed = p.begin(Request::Cleanup).unwrap();
    reject_unchanged(&mut p, interrupted, Outcome::CleanupComplete);
    p.complete(resumed, Outcome::Unavailable).unwrap();
    assert_eq!(p.state(), LinkState::CleanupPending(original));
    let cleanup = p.begin(Request::Cleanup).unwrap();
    p.complete(cleanup, Outcome::CleanupComplete).unwrap();
    assert_eq!(p.state(), LinkState::Unlinked);

    let next = p.begin(Request::Link(MSA)).unwrap();
    reject_unchanged(&mut p, retry, COMMITTED);
    p.complete(next, COMMITTED).unwrap();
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
    reject_unchanged(&mut q, first, COMMITTED);
    reject_unchanged(&mut q, second, Outcome::LinkCommitted(WORK, SubjectRef(7)));
    reject_unchanged(&mut q, second, Outcome::Refreshed);
    p.complete(first, COMMITTED).unwrap();
    q.complete(second, COMMITTED).unwrap();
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
    p.complete(first, COMMITTED).unwrap();
    let original = linked(&p);
    let refresh = p.begin(Request::Refresh).unwrap();
    let work = Outcome::LinkCommitted(WORK, SubjectRef(8));
    for outcome in [Outcome::Cancelled, Outcome::Denied] {
        let replacement = p.begin(Request::Link(WORK)).unwrap();
        assert_eq!(p.begin(Request::Link(MSA)), Err(Rejected::Busy));
        p.complete(replacement, outcome).unwrap();
        reject_unchanged(&mut p, replacement, work);
        assert_eq!(linked(&p), original);
    }
    let replacement = p.begin(Request::Link(WORK)).unwrap();
    p.complete(replacement, work).unwrap();
    reject_unchanged(&mut p, refresh, Outcome::Revoked);
    assert_eq!(linked(&p).audience, WORK);
    assert_eq!(p.unlink(original), Err(Rejected::Mismatch));
    let pending = p.begin(Request::Link(MSA)).unwrap();
    p.unlink(linked(&p)).unwrap();
    reject_unchanged(&mut p, pending, COMMITTED);
}

#[test]
fn transient_failure_allows_retry_but_revocation_requires_reauthentication() {
    let mut p = LinkController::new(1);
    let first = p.begin(Request::Link(MSA)).unwrap();
    p.complete(first, COMMITTED).unwrap();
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
