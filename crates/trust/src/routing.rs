//! Offline simulation. A trusted controller must establish these facts outside the job.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Unknown,
    PullRequest,
    BranchChange,
    ManualDispatch,
    ProtectedBuild,
    ProtectedRelease,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Disposable, read-only and credential-free by construction.
    HostedCheck,
    SelfHostedBuild,
    Signing,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Input {
    #[default]
    Unknown,
    ReviewedSourceOnly,
    ContributorArtifact,
    VerifiedReleaseArtifact,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Evidence {
    pub restricted_workflow: bool,
    pub reviewed_commit: bool,
    pub isolated_runner: bool,
    pub approved_for_route: bool,
    pub input: Input,
    /// The proposed job has access to a protected signing service.
    pub protected_signer: bool,
}

/// No runner label or dispatch parameter can confer privileged access.
#[must_use]
pub fn permits(source: Source, route: Route, evidence: Evidence) -> bool {
    let approved = evidence.restricted_workflow
        && evidence.reviewed_commit
        && evidence.isolated_runner
        && evidence.approved_for_route;

    match (source, route) {
        (Source::Unknown, _) => false,
        (_, Route::HostedCheck) => !evidence.protected_signer,
        (Source::ProtectedBuild, Route::SelfHostedBuild) => {
            approved && !evidence.protected_signer && evidence.input == Input::ReviewedSourceOnly
        }
        (Source::ProtectedRelease, Route::Signing) => {
            approved
                && evidence.protected_signer
                && evidence.input == Input::VerifiedReleaseArtifact
        }
        _ => false,
    }
}
