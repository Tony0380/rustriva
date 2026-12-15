use rustriva_trust::replication::{Denial, Gate, Membership, Origin, ProfileId, ReplicaId};

fn profile(id: u128) -> ProfileId {
    ProfileId::new(id).unwrap()
}

fn replica(id: u128) -> ReplicaId {
    ReplicaId::new(id).unwrap()
}

fn fixtures() -> (Membership, Origin, ReplicaId, ReplicaId) {
    let owner = profile(1);
    let [a, b] = [replica(9), replica(10)];
    (
        Membership::new(owner, [a, b]).unwrap(),
        Origin::Regular(owner),
        a,
        b,
    )
}

#[test]
fn enrollment_rejects_missing_identity_duplicate_members_and_invalid_revisions() {
    assert!(ProfileId::new(0).is_none());
    assert!(ReplicaId::new(0).is_none());
    let (_, _, a, b) = fixtures();
    let owner = profile(1);
    assert_eq!(
        Membership::new(owner, [a, a]).err(),
        Some(Denial::InvalidMembership)
    );
    for (epoch, revoked) in [
        (0, [false, false]),
        (1, [true, false]),
        (2, [false, false]),
        (2, [true, true]),
        (u64::MAX, [true, true]),
    ] {
        assert_eq!(
            Membership::restore(owner, [a, b], epoch, revoked).err(),
            Some(Denial::InvalidMembership)
        );
    }
}

#[test]
fn only_the_current_regular_owner_can_grant_verify_or_revoke() {
    let (membership, owner, a, b) = fixtures();
    let mut gate = Gate::new(membership);
    let permit = gate.grant(owner, a, b).unwrap();
    for (origin, denial) in [
        (Origin::Regular(profile(2)), Denial::WrongProfile),
        (Origin::Private, Denial::TemporaryOrigin),
        (Origin::Agent, Denial::TemporaryOrigin),
    ] {
        assert_eq!(gate.grant(origin, a, b).err(), Some(denial));
        assert_eq!(gate.verify(&permit, origin, a, b), Err(denial));
        assert_eq!(gate.revoke(origin, a), Err(denial));
    }
    assert!(gate.membership() == membership);
    assert_eq!(gate.verify(&permit, owner, a, b), Ok(()));
}

#[test]
fn directed_permits_reject_substitution_and_remain_valid_for_an_exact_retry() {
    let (membership, owner, a, b) = fixtures();
    let mut gate = Gate::new(membership);
    let c = replica(11);
    for (source, destination) in [(a, a), (b, b), (a, c), (c, a), (c, c)] {
        assert_eq!(
            gate.grant(owner, source, destination).err(),
            Some(Denial::InvalidPair)
        );
    }
    assert_eq!(gate.revoke(owner, c), Err(Denial::InvalidPair));
    let forward = gate.grant(owner, a, b).unwrap();
    let reverse = gate.grant(owner, b, a).unwrap();
    assert_eq!(gate.verify(&forward, owner, a, b), Ok(()));
    assert_eq!(gate.verify(&forward, owner, a, b), Ok(()));
    assert_eq!(gate.verify(&reverse, owner, b, a), Ok(()));
    assert_eq!(gate.verify(&forward, owner, b, a), Err(Denial::InvalidPair));
    assert_eq!(gate.verify(&reverse, owner, a, c), Err(Denial::InvalidPair));
}

#[test]
fn process_reopen_retires_permits_even_if_all_durable_values_repeat() {
    let (membership, owner, a, b) = fixtures();
    let original = Gate::new(membership);
    let permit = original.grant(owner, a, b).unwrap();
    drop(original);
    let reopened = Gate::new(membership);
    assert_eq!(
        reopened.verify(&permit, owner, a, b),
        Err(Denial::StalePermit)
    );
    let fresh = reopened.grant(owner, a, b).unwrap();
    assert_eq!(reopened.verify(&fresh, owner, a, b), Ok(()));
}

#[test]
fn a_valid_direction_does_not_authorize_another_replicas_operation() {
    let (membership, owner, a, b) = fixtures();
    let mut gate = Gate::new(membership);
    let permit = gate.grant(owner, a, b).unwrap();
    assert_eq!(gate.verify_author(&permit, owner, a, b, a), Ok(()));
    assert_eq!(gate.verify_author(&permit, owner, a, b, a), Ok(()));
    assert_eq!(
        gate.verify_author(&permit, owner, a, b, b),
        Err(Denial::InvalidAuthor)
    );
    assert_eq!(
        gate.verify_author(&permit, owner, a, b, replica(11)),
        Err(Denial::InvalidAuthor)
    );
    assert_eq!(
        gate.verify_author(&permit, owner, b, a, b),
        Err(Denial::InvalidPair)
    );
    gate.revoke(owner, a).unwrap();
    assert_eq!(
        gate.verify_author(&permit, owner, a, b, a),
        Err(Denial::StalePermit)
    );
}

#[test]
fn revocation_advances_once_disables_both_routes_and_survives_reopen() {
    let (membership, owner, a, b) = fixtures();
    let mut gate = Gate::new(membership);
    let forward = gate.grant(owner, a, b).unwrap();
    let reverse = gate.grant(owner, b, a).unwrap();
    gate.revoke(owner, b).unwrap();
    gate.revoke(owner, b).unwrap();
    let saved = gate.membership();
    assert_eq!(saved.epoch(), 2);
    assert_eq!(saved.revoked(), [false, true]);
    assert_eq!(saved.profile().get(), 1);
    assert_eq!(saved.peers().map(ReplicaId::get), [9, 10]);
    assert_eq!(gate.verify(&forward, owner, a, b), Err(Denial::StalePermit));
    assert_eq!(gate.verify(&reverse, owner, b, a), Err(Denial::StalePermit));

    let durable = Membership::restore(
        saved.profile(),
        saved.peers(),
        saved.epoch(),
        saved.revoked(),
    )
    .unwrap();
    let mut reopened = Gate::new(durable);
    assert_eq!(
        reopened.verify(&forward, owner, a, b),
        Err(Denial::StalePermit)
    );
    assert_eq!(
        reopened.grant(owner, a, b).err(),
        Some(Denial::MemberRevoked)
    );
    assert_eq!(
        reopened.grant(owner, b, a).err(),
        Some(Denial::MemberRevoked)
    );
    reopened.revoke(owner, a).unwrap();
    reopened.revoke(owner, b).unwrap();
    assert_eq!(reopened.membership().epoch(), 3);
    assert_eq!(reopened.membership().revoked(), [true, true]);
}
