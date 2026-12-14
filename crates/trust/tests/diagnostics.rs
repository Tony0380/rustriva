use rustriva_trust::{Diagnostic, Origin, Rejection, Scope, Session, Status};
use std::io::{self, Write};

fn measurement(status: Status) -> Diagnostic {
    Diagnostic {
        status,
        count: 3,
        latency_ms: 12,
        queue_high_water: 7,
    }
}

#[test]
fn v13_success_and_failure_emit_only_the_allowlist() {
    let session = Session::new(Scope::Regular);
    let origin = session.origin();
    let mut output = Vec::new();
    let payload = (
        "title-canary\nstatus=forged",
        "/synthetic/path-canary",
        "https://example.org/?q=query-canary",
    );
    for result in [Ok(payload), Err(("provider-canary", payload))] {
        let event = measurement(Status::provider_result(&result));
        session.record(&origin, event, &mut output).unwrap();
    }
    assert_eq!(
        output,
        b"status=ok count=3 latency_ms=12 queue_high_water=7\n\
          status=provider_failed count=3 latency_ms=12 queue_high_water=7\n"
    );
}

#[derive(Default)]
struct Ports {
    diagnostics: Vec<u8>,
    store: usize,
    export: usize,
    sync: usize,
    broker: usize,
}

impl Ports {
    fn deliver(
        &mut self,
        session: &Session,
        origin: &Origin,
        event: Diagnostic,
    ) -> Result<(), Rejection> {
        if session.check_regular(origin).is_ok() {
            self.store += 1;
            self.export += 1;
            self.sync += 1;
            self.broker += 1;
        }
        // Exercise the sink independently of the simulated service guards.
        session.record(origin, event, &mut self.diagnostics)
    }

    fn calls(&self) -> [usize; 4] {
        [self.store, self.export, self.sync, self.broker]
    }
}

#[test]
fn v13_private_and_delayed_callbacks_cannot_use_regular_ports() {
    let private = Session::new(Scope::Private);
    let origin = private.origin();
    let mut ports = Ports::default();
    let queued = [
        (origin.clone(), measurement(Status::Ok)),
        (origin.clone(), measurement(Status::ProviderFailed)),
    ];

    for (source, event) in &queued {
        assert_eq!(
            ports.deliver(&private, source, *event),
            Err(Rejection::PrivateSession)
        );
    }
    assert_eq!(ports.calls(), [0; 4]);
    assert!(ports.diagnostics.is_empty());

    drop(private); // Last private slot closes before queued callbacks run.
    let replacement = Session::new(Scope::Regular);
    for (source, event) in queued {
        assert_eq!(
            ports.deliver(&replacement, &source, event),
            Err(Rejection::StaleOrigin)
        );
    }
    assert_eq!(ports.calls(), [0; 4]);
    assert!(ports.diagnostics.is_empty());

    ports
        .deliver(&replacement, &replacement.origin(), measurement(Status::Ok))
        .unwrap();
    assert_eq!(ports.calls(), [1; 4]);
    assert!(!ports.diagnostics.is_empty());
}

#[test]
fn regular_sessions_cannot_exchange_origins() {
    let first = Session::new(Scope::Regular);
    let second = Session::new(Scope::Regular);
    let mut output = Vec::new();
    assert_eq!(
        second.record(&first.origin(), measurement(Status::Busy), &mut output),
        Err(Rejection::StaleOrigin)
    );
    assert!(output.is_empty());
}

#[test]
fn output_failures_cannot_expose_backend_errors() {
    struct Broken;
    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("/synthetic/backend-canary"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let session = Session::new(Scope::Regular);
    assert_eq!(
        session.record(
            &session.origin(),
            measurement(Status::InvalidInput),
            &mut Broken
        ),
        Err(Rejection::OutputUnavailable)
    );
}
