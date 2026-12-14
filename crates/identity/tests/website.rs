use rustriva_identity::{
    Audience, Capability, Gate,
    local::Origin::{Agent, Private, Regular},
    synthetic::{Commit, LinkController, LinkState, Outcome, Request as LinkRequest, SubjectRef},
    website::{Evidence, Rejected, Request, Session, Status},
};

const ALPHA: &str = "https://example.test";
const BETA: &str = "https://example.test:8443";

fn session(profile: u128, site: &'static str) -> Session<&'static str> {
    Session::new(profile.try_into().unwrap(), site)
}

fn sign_in(control: &mut Session<&'static str>, profile: u128, site: &'static str) {
    let attempt = control
        .begin(Regular(profile), &site, Request::Observe)
        .unwrap();
    assert_eq!(
        control.complete(Regular(profile), &site, &attempt, Evidence::SiteSignedIn),
        Ok(Status::SignedIn)
    );
}

#[test]
fn only_the_regular_owner_and_exact_site_can_access_the_control() {
    let mut control = session(1, ALPHA);
    let attempt = control.begin(Regular(1), &ALPHA, Request::Observe).unwrap();
    for (origin, site, denial) in [
        (Regular(0), ALPHA, Rejected::WrongProfile),
        (Regular(2), ALPHA, Rejected::WrongProfile),
        (Private, ALPHA, Rejected::DisposableContext),
        (Agent, ALPHA, Rejected::DisposableContext),
        (Regular(1), BETA, Rejected::WrongSite),
    ] {
        assert_eq!(control.status(origin, &site), Err(denial));
        assert_eq!(
            control.begin(origin, &site, Request::SignOut).unwrap_err(),
            denial
        );
        assert_eq!(
            control.complete(origin, &site, &attempt, Evidence::SiteSignedOut),
            Err(denial)
        );
    }
    assert_eq!(
        control.complete(Regular(1), &ALPHA, &attempt, Evidence::SiteSignedIn),
        Ok(Status::SignedIn)
    );
}

#[test]
fn verified_logout_is_site_and_profile_local() {
    let mut target = session(1, ALPHA);
    let mut other_profile = session(2, ALPHA);
    let mut other_site = session(1, BETA);
    for (control, profile, site) in [
        (&mut target, 1, ALPHA),
        (&mut other_profile, 2, ALPHA),
        (&mut other_site, 1, BETA),
    ] {
        sign_in(control, profile, site);
    }
    let stale = target.begin(Regular(1), &ALPHA, Request::Observe).unwrap();
    let logout = target.begin(Regular(1), &ALPHA, Request::SignOut).unwrap();
    assert_eq!(target.status(Regular(1), &ALPHA), Ok(Status::Unverified));
    assert_eq!(
        target.complete(Regular(1), &ALPHA, &stale, Evidence::SiteSignedIn),
        Err(Rejected::StaleAttempt)
    );
    assert_eq!(
        target
            .begin(Regular(1), &ALPHA, Request::ClearLocalData)
            .unwrap_err(),
        Rejected::Busy
    );
    assert_eq!(
        target.complete(Regular(1), &ALPHA, &logout, Evidence::SiteSignedOut),
        Ok(Status::SignedOut)
    );
    assert_eq!(
        target.complete(Regular(1), &ALPHA, &logout, Evidence::SiteRevoked),
        Err(Rejected::StaleAttempt)
    );
    assert_eq!(target.status(Regular(1), &ALPHA), Ok(Status::SignedOut));
    assert_eq!(
        other_profile.status(Regular(2), &ALPHA),
        Ok(Status::SignedIn)
    );
    assert_eq!(other_site.status(Regular(1), &BETA), Ok(Status::SignedIn));
}

#[test]
fn clearing_local_data_and_unverified_website_responses_never_claim_logout() {
    let mut control = session(1, ALPHA);
    for (request, evidence, result) in [
        (
            Request::ClearLocalData,
            Evidence::LocalDataCleared,
            Ok(Status::Unverified),
        ),
        (
            Request::SignOut,
            Evidence::Unavailable,
            Ok(Status::Unverified),
        ),
        (
            Request::SignOut,
            Evidence::SiteSignedIn,
            Err(Rejected::UnexpectedEvidence),
        ),
        (
            Request::SignOut,
            Evidence::LocalDataCleared,
            Err(Rejected::UnexpectedEvidence),
        ),
        (
            Request::ClearLocalData,
            Evidence::SiteRevoked,
            Err(Rejected::UnexpectedEvidence),
        ),
        (
            Request::Observe,
            Evidence::LocalDataCleared,
            Err(Rejected::UnexpectedEvidence),
        ),
    ] {
        sign_in(&mut control, 1, ALPHA);
        let attempt = control.begin(Regular(1), &ALPHA, request).unwrap();
        assert_eq!(
            control.complete(Regular(1), &ALPHA, &attempt, evidence),
            result
        );
        assert_eq!(control.status(Regular(1), &ALPHA), Ok(Status::Unverified));
        assert_eq!(
            control.complete(Regular(1), &ALPHA, &attempt, evidence),
            Err(Rejected::StaleAttempt)
        );
    }
}

#[test]
fn new_evidence_is_required_after_retirement_or_reopen() {
    let mut prior = session(1, ALPHA);
    let attempt = prior.begin(Regular(1), &ALPHA, Request::SignOut).unwrap();
    prior.retire();
    assert_eq!(prior.status(Regular(1), &ALPHA), Err(Rejected::Retired));
    assert_eq!(
        prior.complete(Regular(1), &ALPHA, &attempt, Evidence::SiteSignedOut),
        Err(Rejected::Retired)
    );
    assert_eq!(
        prior
            .begin(Regular(1), &ALPHA, Request::Observe)
            .unwrap_err(),
        Rejected::Retired
    );

    let mut current = session(1, ALPHA);
    assert_eq!(current.status(Regular(1), &ALPHA), Ok(Status::Unverified));
    let fresh = current.begin(Regular(1), &ALPHA, Request::Observe).unwrap();
    assert_eq!(
        current.complete(Regular(1), &ALPHA, &attempt, Evidence::SiteSignedIn),
        Err(Rejected::StaleAttempt)
    );
    assert_eq!(
        current.complete(Regular(1), &ALPHA, &fresh, Evidence::SiteRevoked),
        Ok(Status::Revoked)
    );
}

#[test]
fn website_evidence_never_confers_profile_link_sso_or_sync_authority() {
    let mut website = session(1, ALPHA);
    let mut broker = LinkController::new(1u128);
    let audience = Audience::PersonalMicrosoft;
    sign_in(&mut website, 1, ALPHA);
    assert_eq!(broker.state(), LinkState::Unlinked);

    let link = broker.begin(LinkRequest::Link(audience)).unwrap();
    broker
        .complete(link, Outcome::Verified(audience, SubjectRef(1)))
        .unwrap();
    broker.receipt(link, Commit::Confirmed).unwrap();
    let linked = broker.state();
    let LinkState::Linked(link) = linked else {
        panic!("expected a synthetic profile link");
    };

    let observe = website.begin(Regular(1), &ALPHA, Request::Observe).unwrap();
    assert_eq!(
        website.complete(Regular(1), &ALPHA, &observe, Evidence::SiteRevoked),
        Ok(Status::Revoked)
    );
    assert_eq!(broker.state(), linked);
    sign_in(&mut website, 1, ALPHA);
    broker.unlink(link).unwrap();
    assert_eq!(broker.state(), LinkState::CleanupPending(link));
    assert_eq!(website.status(Regular(1), &ALPHA), Ok(Status::SignedIn));
    for (capability, gate) in [
        (Capability::Website(audience), Gate::EngineSessionTest),
        (
            Capability::ProfileLink(audience),
            Gate::RegisteredClientTest,
        ),
        (Capability::EnterpriseSso, Gate::ManagedDeviceAndTenantTest),
        (
            Capability::EdgeSync(audience),
            Gate::MissingReadWriteContract,
        ),
        (Capability::RustrivaSync, Gate::OwnerDecision),
    ] {
        assert_eq!(capability.gate(), gate);
    }
}
