//! Cross-crate rehearsal for two synthetic offline replicas.

use rustriva_core::identity::ProfileId;
use rustriva_identity::{
    local::Origin as IdentityOrigin,
    replication::{Change, Error as IdentityError, Operation, Replica, Stamp},
};
use rustriva_store::{
    StoreError,
    replica_log::{
        Binding, Change as LogChange, Commit, Entry, Receipt, Record, ReplicaLog, State,
    },
};
use rustriva_trust::replication::{
    Denial, Gate, Membership, Origin, Permit, ProfileId as TrustProfileId, ReplicaId,
};
use serde_json::{Value, json};
use std::{env, fs, path::Path, process};
use tempfile::tempdir;

const PROFILE: u128 = 7;
const FOREIGN_PROFILE: u128 = 8;
const A: u64 = 11;
const B: u64 = 22;
const ADDRESS: &str = "https://example.test/plan";
const FIRST: Stamp = stamp(1, A);
const SECOND: Stamp = stamp(2, A);
const UNDELIVERED: Stamp = stamp(4, A);
const CHILD: &str = "RUSTRIVA_TEST_REPLICA_WORKER";
const LOST_ACK: i32 = 73;
const REVOCATION_INTENT: u128 = 1;

// The reference is independent of prepare, journal delivery and replay.
const REFERENCE_HISTORY: &str = r#"[
    [7, [1,11], ["create", "https://example.test/plan", "Plan"]],
    [7, [2,11], ["create", "https://example.test/plan", "Plan"]],
    [7, [3,11], ["delete", [1,11]]],
    [7, [3,22], ["rename", [1,11], "Concurrent edit"]],
    [7, [4,11], ["create", "https://example.test/plan", "Undelivered"]],
    [7, [4,22], ["rename", [2,11], "Retained duplicate"]],
    [7, [5,11], ["delete", [4,11]]]
]"#;

const fn stamp(clock: u64, replica: u64) -> Stamp {
    Stamp { clock, replica }
}

fn profile() -> TrustProfileId {
    TrustProfileId::new(PROFILE).unwrap()
}

fn device(replica: u64) -> ReplicaId {
    ReplicaId::new(replica.into()).unwrap()
}

fn identity_origin() -> IdentityOrigin<u128> {
    IdentityOrigin::Regular(PROFILE)
}

fn origin() -> Origin {
    Origin::Regular(profile())
}

fn create(title: &str) -> Change {
    Change::Create {
        address: ADDRESS.to_owned(),
        title: title.to_owned(),
    }
}

fn rename(id: Stamp, title: &str) -> Change {
    Change::Rename {
        id,
        title: title.to_owned(),
    }
}

// A test-only encoding for the opaque DATA payloads. The ID crate owns the
// operation type, validation, and all projection rules.
fn encode(operation: &Operation) -> Value {
    let change = match &operation.change {
        Change::Create { address, title } => json!(["create", address, title]),
        Change::Rename { id, title } => json!(["rename", [id.clock, id.replica], title]),
        Change::Delete { id } => json!(["delete", [id.clock, id.replica]]),
    };
    let Stamp { clock, replica } = operation.stamp;
    json!([operation.profile, [clock, replica], change])
}

fn decode(bytes: &[u8]) -> Operation {
    let (profile, [clock, replica], change): (u128, [u64; 2], Value) =
        serde_json::from_slice(bytes).unwrap();
    let target = || {
        stamp(
            change[1][0].as_u64().unwrap(),
            change[1][1].as_u64().unwrap(),
        )
    };
    let string = |field: usize| change[field].as_str().unwrap().to_owned();
    let change = match change[0].as_str().unwrap() {
        "create" => Change::Create {
            address: string(1),
            title: string(2),
        },
        "rename" => Change::Rename {
            id: target(),
            title: string(2),
        },
        "delete" => Change::Delete { id: target() },
        _ => panic!("Unknown fixture operation"),
    };
    Operation {
        profile,
        stamp: stamp(clock, replica),
        change,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Rejection {
    Authorization(Denial),
    InvalidOperation(IdentityError),
}

fn binding(replica: u64) -> Binding {
    Binding::new(ProfileId::new(PROFILE).unwrap(), replica).unwrap()
}

struct Peer {
    number: u64,
    log: ReplicaLog,
    gate: Gate,
    view: Replica,
}

fn journal_entries(log: &ReplicaLog) -> Vec<Entry> {
    // This fixture always fits in a single page.
    log.entries_after(0, 16).unwrap()
}

impl Peer {
    fn rebuild(number: u64, log: ReplicaLog) -> Self {
        let peers = [device(A), device(B)];
        let mut membership = Membership::new(profile(), peers).unwrap();
        let mut view = Replica::new(identity_origin(), number).unwrap();
        for entry in journal_entries(&log) {
            match entry.change {
                Record::Operations(operations) => {
                    for bytes in operations {
                        assert!(view.apply(identity_origin(), &decode(&bytes)).unwrap());
                    }
                }
                Record::Revoke(payload) => {
                    let revoked = serde_json::from_slice(&payload).unwrap();
                    membership = Membership::restore(
                        profile(),
                        peers,
                        entry.receipt.state.epoch + 1,
                        revoked,
                    )
                    .unwrap();
                }
            }
        }
        assert_eq!(membership.epoch(), log.state().unwrap().epoch + 1);
        Self {
            number,
            log,
            gate: Gate::new(membership),
            view,
        }
    }

    fn open(path: &Path, number: u64) -> Self {
        fs::create_dir(path).unwrap();
        Self::rebuild(number, ReplicaLog::open(path, binding(number)).unwrap())
    }

    fn reopen(path: &Path, number: u64, identity: u128) -> Self {
        Self::rebuild(
            number,
            ReplicaLog::reopen(path, binding(number), identity).unwrap(),
        )
    }

    fn cursor(&self) -> State {
        self.log.state().unwrap()
    }

    fn grant(&self, source: u64) -> Result<Permit, Denial> {
        self.gate
            .grant(origin(), device(source), device(self.number))
    }

    fn append(&mut self, expected: State, operation: &Operation) -> Result<Commit, IdentityError> {
        let new = self.view.check(identity_origin(), operation)?;
        let bytes = serde_json::to_vec(&encode(operation)).unwrap();
        let intent =
            (u128::from(operation.stamp.replica) << 64) | u128::from(operation.stamp.clock);
        let commit = self
            .log
            .commit(expected, intent, LogChange::Operations(&[&bytes]))
            .unwrap();
        assert_eq!(matches!(commit, Commit::Committed(_)), new);
        assert_eq!(self.view.apply(identity_origin(), operation).unwrap(), new);
        Ok(commit)
    }

    fn edit(&mut self, change: Change) -> Operation {
        let operation = self.view.prepare(change).unwrap();
        assert!(matches!(
            self.append(self.cursor(), &operation).unwrap(),
            Commit::Committed(_)
        ));
        operation
    }

    fn receive(
        &mut self,
        permit: &Permit,
        active: Origin,
        source: u64,
        expected: State,
        operation: &Operation,
    ) -> Result<Commit, Rejection> {
        self.gate
            .verify_author(
                permit,
                active,
                device(source),
                device(self.number),
                device(operation.stamp.replica),
            )
            .map_err(Rejection::Authorization)?;
        self.append(expected, operation)
            .map_err(Rejection::InvalidOperation)
    }

    fn deliver(&mut self, permit: &Permit, source: u64, operation: &Operation) {
        assert!(matches!(
            self.receive(permit, origin(), source, self.cursor(), operation)
                .unwrap(),
            Commit::Committed(_)
        ));
    }

    fn revoke(&mut self, source: u64) {
        let mut staged = Gate::new(self.gate.membership());
        staged.revoke(origin(), device(source)).unwrap();
        let payload = serde_json::to_vec(&staged.membership().revoked()).unwrap();
        assert!(matches!(
            self.log
                .commit(
                    self.cursor(),
                    REVOCATION_INTENT,
                    LogChange::Revoke { payload: &payload }
                )
                .unwrap(),
            Commit::Committed(_)
        ));
        self.gate.revoke(origin(), device(source)).unwrap();
    }
}

fn assert_live(view: &Replica, occurrences: &[(Stamp, &str)]) {
    let expected = occurrences.iter().map(|&(id, title)| (id, ADDRESS, title));
    let observed = view.items().map(|item| (item.id, item.address, item.title));
    assert_eq!(observed.collect::<Vec<_>>(), expected.collect::<Vec<_>>());
}

fn assert_converged(peer: &Peer, delivery: &[usize]) {
    let expected: Vec<Value> = serde_json::from_str(REFERENCE_HISTORY).unwrap();
    assert_eq!(
        peer.view.operations().map(encode).collect::<Vec<_>>(),
        expected
    );
    assert_live(&peer.view, &[(SECOND, "Retained duplicate")]);
    let mut recorded = Vec::new();
    for entry in journal_entries(&peer.log) {
        if let Record::Operations(operations) = entry.change {
            assert_eq!(operations.len(), 1);
            recorded.push(serde_json::from_slice::<Value>(&operations[0]).unwrap());
        }
    }
    assert_eq!(
        recorded,
        delivery
            .iter()
            .map(|&index| expected[index].clone())
            .collect::<Vec<_>>()
    );
}

#[test]
#[ignore = "started by the offline recovery test in disposable journal directories"]
fn replica_worker() {
    let Some(identities) = env::var_os(CHILD) else {
        return;
    };
    let identities = identities.to_str().unwrap();
    let (left, right) = identities.split_once(',').unwrap();
    let mut a = Peer::reopen(Path::new("a"), A, left.parse().unwrap());
    let b = Peer::reopen(Path::new("b"), B, right.parse().unwrap());
    let late = b
        .view
        .operations()
        .find(|op| op.stamp == stamp(4, B))
        .unwrap();
    let permit = a.grant(B).unwrap();
    a.deliver(&permit, B, late);
    // Keep the handle open and provide no receipt to the sender.
    process::exit(LOST_ACK);
}

#[test]
fn offline_replicas_converge_after_interrupted_delivery() {
    let root = tempdir().unwrap();
    let a_path = root.path().join("a");
    let b_path = root.path().join("b");
    let mut a = Peer::open(&a_path, A);
    let mut b = Peer::open(&b_path, B);
    let first = a.edit(create("Plan"));
    let second = a.edit(create("Plan"));
    assert_eq!((first.stamp, second.stamp), (FIRST, SECOND));

    let a_to_b = b.grant(A).unwrap();
    b.deliver(&a_to_b, A, &second);
    let before_first = b.cursor();
    let Commit::Committed(first_receipt) = b
        .receive(&a_to_b, origin(), A, before_first, &first)
        .unwrap()
    else {
        panic!("First delivery did not commit");
    };
    for peer in [&a, &b] {
        assert_live(&peer.view, &[(FIRST, "Plan"), (SECOND, "Plan")]);
    }

    // Each side begins from the same base and edits before exchanging changes.
    let delete = a.edit(Change::Delete { id: FIRST });
    let undelivered = a.edit(create("Undelivered"));
    let hide = a.edit(Change::Delete { id: UNDELIVERED });
    let concurrent = b.edit(rename(FIRST, "Concurrent edit"));
    let retained = b.edit(rename(SECOND, "Retained duplicate"));
    assert_live(&a.view, &[(SECOND, "Plan")]);
    assert_live(
        &b.view,
        &[(FIRST, "Concurrent edit"), (SECOND, "Retained duplicate")],
    );

    let mut ordered = Replica::new(identity_origin(), A).unwrap();
    for operation in [
        &first,
        &second,
        &delete,
        &concurrent,
        &undelivered,
        &retained,
        &hide,
    ] {
        assert!(ordered.apply(identity_origin(), operation).unwrap());
    }
    assert_eq!(
        ordered.operations().map(encode).collect::<Vec<_>>(),
        serde_json::from_str::<Vec<Value>>(REFERENCE_HISTORY).unwrap()
    );
    assert_live(&ordered, &[(SECOND, "Retained duplicate")]);

    let before_lost_ack = a.cursor();
    let retired_with_worker = a.grant(B).unwrap();
    let (a_id, b_id) = (a.log.identity(), b.log.identity());
    assert_ne!(a_id, b_id);
    drop((a, b));

    let child = process::Command::new(env::current_exe().unwrap())
        .args(["--ignored", "--exact", "replica_worker"])
        .current_dir(root.path())
        .env(CHILD, format!("{a_id},{b_id}"))
        .output()
        .unwrap();
    assert_eq!(
        child.status.code(),
        Some(LOST_ACK),
        "Worker output\n{}\n{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr),
    );

    let mut a = Peer::reopen(&a_path, A, a_id);
    let mut b = Peer::reopen(&b_path, B, b_id);
    assert_live(&a.view, &[(SECOND, "Retained duplicate")]);
    let committed = a
        .log
        .entries_after(before_lost_ack.revision, 1)
        .unwrap()
        .pop()
        .expect("Expected the durable receipt");
    let after_worker = a.cursor();
    assert_eq!(after_worker.revision, before_lost_ack.revision + 1);
    assert_eq!(committed.receipt.state, after_worker);

    assert!(matches!(
        a.receive(
            &retired_with_worker,
            origin(),
            B,
            before_lost_ack,
            &retained
        ),
        Err(Rejection::Authorization(Denial::StalePermit))
    ));
    let b_to_a = a.grant(B).unwrap();
    assert_retry(
        a.receive(&b_to_a, origin(), B, before_lost_ack, &retained)
            .unwrap(),
        committed.receipt,
    );
    assert_eq!(a.cursor(), after_worker);

    a.deliver(&b_to_a, B, &concurrent);
    assert_live(&a.view, &[(SECOND, "Retained duplicate")]);
    let a_to_b = b.grant(A).unwrap();
    b.deliver(&a_to_b, A, &hide);
    b.deliver(&a_to_b, A, &delete);
    assert_live(&b.view, &[(SECOND, "Retained duplicate")]);
    b.deliver(&a_to_b, A, &undelivered);
    assert_retry(
        b.receive(&a_to_b, origin(), A, before_first, &first)
            .unwrap(),
        first_receipt,
    );
    assert_converged(&a, &[0, 1, 2, 4, 6, 5, 3]);
    assert_converged(&b, &[1, 0, 3, 5, 6, 2, 4]);

    assert_denials(&mut a, &b, &b_to_a, &retained, before_lost_ack);
    drop((a, b));

    let foreign_binding = Binding::new(ProfileId::new(FOREIGN_PROFILE).unwrap(), A).unwrap();
    assert!(matches!(
        ReplicaLog::reopen(&a_path, foreign_binding, a_id),
        Err(StoreError::ProfileMismatch)
    ));
    let a = Peer::reopen(&a_path, A, a_id);
    let b = Peer::reopen(&b_path, B, b_id);
    assert!(matches!(a.grant(B), Err(Denial::MemberRevoked)));
    assert_eq!(a.gate.membership().revoked(), [false, true]);
    assert_eq!((a.cursor().revision, a.cursor().epoch), (8, 1));
    assert_eq!((b.cursor().revision, b.cursor().epoch), (7, 0));
    assert_converged(&a, &[0, 1, 2, 4, 6, 5, 3]);
    assert_converged(&b, &[1, 0, 3, 5, 6, 2, 4]);

    drop((a, b));
    root.close().unwrap();
}

fn assert_retry(commit: Commit, original: Receipt) {
    let Commit::AlreadyCommitted(receipt) = commit else {
        panic!("Retry did not return the existing receipt");
    };
    assert_eq!(receipt, original);
}

fn assert_denials(a: &mut Peer, b: &Peer, permit: &Permit, retained: &Operation, retry: State) {
    let before = a.cursor();
    let mut foreign = b.view.prepare(create("Foreign profile payload")).unwrap();
    let other = TrustProfileId::new(FOREIGN_PROFILE).unwrap();
    foreign.profile = other.get();
    assert!(matches!(
        a.receive(permit, Origin::Regular(other), B, before, &foreign),
        Err(Rejection::Authorization(Denial::WrongProfile))
    ));
    assert!(matches!(
        a.receive(permit, origin(), B, before, &foreign),
        Err(Rejection::InvalidOperation(IdentityError::WrongProfile))
    ));
    for claimed_author in [A, 33] {
        let mut forged = b.view.prepare(create("Forged author")).unwrap();
        forged.stamp.replica = claimed_author;
        assert!(matches!(
            a.receive(permit, origin(), B, before, &forged),
            Err(Rejection::Authorization(Denial::InvalidAuthor))
        ));
    }
    let conflicting = Operation {
        change: rename(SECOND, "Conflicting retry"),
        ..retained.clone()
    };
    assert!(matches!(
        a.receive(permit, origin(), B, retry, &conflicting),
        Err(Rejection::InvalidOperation(IdentityError::StampConflict))
    ));
    assert_eq!(a.cursor(), before);

    let pending = b.view.prepare(create("Queued before revocation")).unwrap();
    a.revoke(B);
    let revoked = a.cursor();
    assert_eq!(
        (revoked.revision, revoked.epoch),
        (before.revision + 1, before.epoch + 1)
    );
    assert!(matches!(
        a.receive(permit, origin(), B, revoked, &pending),
        Err(Rejection::Authorization(Denial::StalePermit))
    ));
    assert!(matches!(
        a.receive(permit, origin(), B, retry, retained),
        Err(Rejection::Authorization(Denial::StalePermit))
    ));
    assert!(matches!(a.grant(B), Err(Denial::MemberRevoked)));
    assert_eq!(a.cursor(), revoked);
}
