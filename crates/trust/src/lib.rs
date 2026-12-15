//! Session-scoped diagnostics, desktop policy and offline runner routing.
use std::{io::Write, sync::Arc};

pub mod policy;
pub mod replication;
pub mod routing;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Regular,
    Private,
}

/// One owner per controller session. Drop it when the last slot closes.
pub struct Session {
    scope: Scope,
    binding: Arc<()>,
}

/// Capture at callback registration. Clones keep only an opaque marker alive.
#[derive(Clone)]
pub struct Origin(Arc<()>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejection {
    StaleOrigin,
    PrivateSession,
    OutputUnavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ok,
    Busy,
    InvalidInput,
    MissingComponent,
    ProviderFailed,
}

impl Status {
    /// Project either result variant without formatting its payload.
    pub fn provider_result<T, E>(result: &Result<T, E>) -> Self {
        match result {
            Ok(_) => Self::Ok,
            Err(_) => Self::ProviderFailed,
        }
    }

    fn code(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Busy => "busy",
            Self::InvalidInput => "invalid_input",
            Self::MissingComponent => "missing_component",
            Self::ProviderFailed => "provider_failed",
        }
    }
}

/// Only trusted aggregate measurements belong here. Never encode identifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub status: Status,
    pub count: u32,
    pub latency_ms: u32,
    pub queue_high_water: u16,
}

impl Session {
    /// The trusted shell selects the scope, independently of event contents.
    pub fn new(scope: Scope) -> Self {
        Self {
            scope,
            binding: Arc::new(()),
        }
    }

    pub fn origin(&self) -> Origin {
        Origin(Arc::clone(&self.binding))
    }

    /// Necessary for regular-only effects. Each service still checks its own rights.
    pub fn check_regular(&self, origin: &Origin) -> Result<(), Rejection> {
        if !Arc::ptr_eq(&self.binding, &origin.0) {
            return Err(Rejection::StaleOrigin);
        }
        if self.scope == Scope::Private {
            return Err(Rejection::PrivateSession);
        }
        Ok(())
    }

    /// Write one fixed-schema line on the consumer thread. Never echo sink errors.
    pub fn record(
        &self,
        origin: &Origin,
        event: Diagnostic,
        output: &mut impl Write,
    ) -> Result<(), Rejection> {
        self.check_regular(origin)?;
        writeln!(
            output,
            "status={} count={} latency_ms={} queue_high_water={}",
            event.status.code(),
            event.count,
            event.latency_ms,
            event.queue_high_water
        )
        .map_err(|_| Rejection::OutputUnavailable)
    }
}
