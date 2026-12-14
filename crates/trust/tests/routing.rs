use rustriva_trust::routing::{Evidence, Input, Route, Source, permits};

const BUILD: Evidence = Evidence {
    restricted_workflow: true,
    reviewed_commit: true,
    isolated_runner: true,
    approved_for_route: true,
    input: Input::ReviewedSourceOnly,
    protected_signer: false,
};
const RELEASE: Evidence = Evidence {
    input: Input::VerifiedReleaseArtifact,
    protected_signer: true,
    ..BUILD
};

#[test]
fn untrusted_jobs_cannot_dispatch_to_personal_machines_or_signers() {
    for source in [
        Source::PullRequest,
        Source::BranchChange,
        Source::ManualDispatch,
    ] {
        assert!(permits(source, Route::HostedCheck, Evidence::default()));
        assert!(!permits(source, Route::SelfHostedBuild, BUILD));
        assert!(!permits(source, Route::Signing, RELEASE));
    }
    assert!(!permits(Source::Unknown, Route::HostedCheck, BUILD));
    assert!(!permits(Source::Unknown, Route::SelfHostedBuild, BUILD));
    assert!(!permits(Source::Unknown, Route::Signing, RELEASE));
}

#[test]
fn each_privileged_route_requires_independent_evidence() {
    for (source, route, evidence) in [
        (Source::ProtectedBuild, Route::SelfHostedBuild, BUILD),
        (Source::ProtectedRelease, Route::Signing, RELEASE),
    ] {
        assert!(permits(source, route, evidence));
        assert!(!permits(source, route, Evidence::default()));
        for incomplete in [
            Evidence {
                restricted_workflow: false,
                ..evidence
            },
            Evidence {
                reviewed_commit: false,
                ..evidence
            },
            Evidence {
                isolated_runner: false,
                ..evidence
            },
            Evidence {
                approved_for_route: false,
                ..evidence
            },
            Evidence {
                input: Input::Unknown,
                ..evidence
            },
            Evidence {
                input: Input::ContributorArtifact,
                ..evidence
            },
        ] {
            assert!(
                !permits(source, route, incomplete),
                "{route:?} {incomplete:?}"
            );
        }
    }
}

#[test]
fn check_and_build_jobs_must_have_no_signing_access() {
    let exposed = Evidence {
        protected_signer: true,
        ..BUILD
    };
    assert!(!permits(Source::PullRequest, Route::HostedCheck, exposed));
    assert!(!permits(
        Source::ProtectedBuild,
        Route::SelfHostedBuild,
        exposed
    ));
}

#[test]
fn build_authority_cannot_substitute_for_release_approval_or_provenance() {
    assert!(!permits(Source::ProtectedBuild, Route::Signing, RELEASE));
    assert!(!permits(
        Source::ProtectedRelease,
        Route::SelfHostedBuild,
        BUILD
    ));
    assert!(!permits(
        Source::ProtectedRelease,
        Route::Signing,
        Evidence {
            protected_signer: false,
            ..RELEASE
        }
    ));
    assert!(!permits(
        Source::ProtectedRelease,
        Route::Signing,
        Evidence {
            input: Input::ReviewedSourceOnly,
            ..RELEASE
        }
    ));
}
