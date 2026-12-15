//! Local import consent and offline identity checks. No network or credential access.

pub mod local;
pub mod provisioning;
pub mod replication;
pub mod synthetic;
pub mod website;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Audience {
    PersonalMicrosoft,
    EntraWorkOrSchool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability {
    Website(Audience),
    ProfileLink(Audience),
    EnterpriseSso,
    EdgeSync(Audience),
    RustrivaSync,
}

/// Outstanding evidence for Rustriva, independent of any simulated link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    EngineSessionTest,
    RegisteredClientTest,
    ManagedDeviceAndTenantTest,
    MissingReadWriteContract,
    OwnerDecision,
}

impl Capability {
    pub fn gate(self) -> Gate {
        match self {
            Self::Website(_) => Gate::EngineSessionTest,
            Self::ProfileLink(_) => Gate::RegisteredClientTest,
            Self::EnterpriseSso => Gate::ManagedDeviceAndTenantTest,
            Self::EdgeSync(_) => Gate::MissingReadWriteContract,
            Self::RustrivaSync => Gate::OwnerDecision,
        }
    }
}
