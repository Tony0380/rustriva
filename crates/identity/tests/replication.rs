use rustriva_identity::{
    local::Origin,
    replication::{Change, Error, Operation, Replica, Stamp},
};

const PROFILE: Origin<u128> = Origin::Regular(21);
const ADDRESS: &str = "https://example.test/duplicate";

fn replica(id: u64) -> Replica {
    Replica::new(PROFILE, id).unwrap()
}

fn create(title: &str) -> Change {
    Change::Create {
        address: ADDRESS.into(),
        title: title.into(),
    }
}

fn rename(id: Stamp, title: &str) -> Change {
    Change::Rename {
        id,
        title: title.into(),
    }
}

fn commit(replica: &mut Replica, change: Change) -> Operation {
    let operation = replica.prepare(change).unwrap();
    assert!(replica.apply(PROFILE, &operation).unwrap());
    operation
}

#[test]
fn equal_addresses_are_independent_and_concurrent_renames_converge() {
    let mut left = replica(1);
    let mut right = replica(2);
    let first = commit(&mut left, create("Left original"));
    let second = commit(&mut right, create("Right original"));
    assert_ne!(first.stamp, second.stamp);
    assert!(left.apply(PROFILE, &second).unwrap());
    assert!(right.apply(PROFILE, &first).unwrap());

    let left_edit = commit(&mut left, rename(first.stamp, "Left edition"));
    let right_edit = commit(&mut right, rename(first.stamp, "Right edition"));
    assert_eq!(left_edit.stamp.clock, right_edit.stamp.clock);
    assert!(left.apply(PROFILE, &right_edit).unwrap());
    assert!(right.apply(PROFILE, &left_edit).unwrap());

    assert!(left.items().eq(right.items()));
    let items = left.items().collect::<Vec<_>>();
    assert_eq!(items.len(), 2);
    assert_eq!(
        (items[0].id, items[0].address, items[0].title),
        (first.stamp, ADDRESS, "Right edition")
    );
    assert_eq!(
        (items[1].id, items[1].address, items[1].title),
        (second.stamp, ADDRESS, "Right original")
    );
}

#[test]
fn retry_recovers_proposed_identity_without_doubling_after_restart() {
    let mut original = replica(1);
    let first = original.prepare(create("First")).unwrap();
    assert_eq!(original.prepare(create("First")).unwrap(), first);
    assert!(original.check(PROFILE, &first).unwrap());
    assert_eq!(original.operations().len(), 0);
    assert!(original.apply(PROFILE, &first).unwrap());
    let second = commit(&mut original, rename(first.stamp, "Edited"));

    let mut reopened = replica(1);
    // The restarted writer has the accepted records but lost the first reply.
    assert!(reopened.apply(PROFILE, &second).unwrap());
    assert_eq!(reopened.items().count(), 0);
    assert!(reopened.apply(PROFILE, &first).unwrap());
    assert!(!reopened.apply(PROFILE, &first).unwrap());
    assert!(!reopened.apply(PROFILE, &second).unwrap());
    assert_eq!(reopened.operations().len(), 2);
    assert!(reopened.items().eq(original.items()));
    assert!(reopened.prepare(create("New")).unwrap().stamp > second.stamp);
}

#[test]
fn every_delivery_order_keeps_original_deleted_and_duplicate_visible() {
    let mut left = replica(1);
    let mut right = replica(2);
    let first = commit(&mut left, create("Delete this"));
    let duplicate = commit(&mut left, create("Keep this"));
    assert!(right.apply(PROFILE, &first).unwrap());
    let edit = commit(&mut right, rename(first.stamp, "Concurrent rename"));
    let delete = commit(&mut left, Change::Delete { id: first.stamp });
    let later = commit(
        &mut right,
        rename(first.stamp, "Rename without deletion knowledge"),
    );
    assert!(later.stamp > delete.stamp);

    fn replay(operations: &mut [&Operation], offset: usize, survivor: Stamp, removed: Stamp) {
        if offset == operations.len() {
            let mut left = replica(1);
            let mut right = replica(2);
            for operation in operations.iter() {
                assert!(left.apply(PROFILE, operation).unwrap());
            }
            for operation in operations.iter().rev() {
                assert!(right.apply(PROFILE, operation).unwrap());
            }
            assert!(left.items().eq(right.items()));
            let [item]: [_; 1] = left.items().collect::<Vec<_>>().try_into().ok().unwrap();
            assert_eq!(
                (item.id, item.address, item.title),
                (survivor, ADDRESS, "Keep this")
            );
            assert_eq!(
                left.prepare(rename(removed, "Resurrect")),
                Err(Error::RemovedItem)
            );
            return;
        }
        for index in offset..operations.len() {
            operations.swap(offset, index);
            replay(operations, offset + 1, survivor, removed);
            operations.swap(offset, index);
        }
    }
    replay(
        &mut [&first, &duplicate, &edit, &delete, &later],
        0,
        duplicate.stamp,
        first.stamp,
    );
}

#[test]
fn private_wrong_scope_and_stamp_conflict_leave_state_unchanged() {
    let mut local = replica(1);
    let first = commit(&mut local, create("Original"));
    assert!(matches!(
        Replica::new(Origin::Agent, 1),
        Err(Error::TemporarySession)
    ));
    assert!(matches!(
        Replica::new(Origin::Private, 1),
        Err(Error::TemporarySession)
    ));
    assert!(matches!(
        Replica::new(Origin::Regular(0), 1),
        Err(Error::WrongProfile)
    ));
    assert!(matches!(Replica::new(PROFILE, 0), Err(Error::InvalidId)));
    let conflict = Operation {
        change: create("Changed at the same identity"),
        ..first.clone()
    };
    let wrong_profile = Operation {
        profile: 999,
        ..first.clone()
    };
    assert_eq!(
        local.apply(Origin::Private, &first),
        Err(Error::TemporarySession)
    );
    assert_eq!(
        local.apply(Origin::Agent, &first),
        Err(Error::TemporarySession)
    );
    assert_eq!(
        local.apply(Origin::Regular(999), &first),
        Err(Error::WrongProfile)
    );
    assert_eq!(
        local.apply(PROFILE, &wrong_profile),
        Err(Error::WrongProfile)
    );
    assert_eq!(local.apply(PROFILE, &conflict), Err(Error::StampConflict));
    assert_eq!(local.operations().len(), 1);
    assert_eq!(local.items().next().unwrap().title, "Original");
}

#[test]
fn invalid_events_and_clock_overflow_do_not_create_partial_edits() {
    let mut local = replica(1);
    let first = commit(&mut local, create("Original"));
    let invalid = Operation {
        profile: first.profile,
        stamp: Stamp {
            clock: first.stamp.clock,
            replica: 2,
        },
        change: Change::Delete { id: first.stamp },
    };
    assert_eq!(local.apply(PROFILE, &invalid), Err(Error::InvalidCausality));
    assert_eq!(
        local.prepare(create("bad\0value")),
        Err(Error::InvalidValue)
    );
    assert_eq!(
        local.prepare(create(&"x".repeat(1025))),
        Err(Error::InvalidValue)
    );
    assert_eq!(local.operations().len(), 1);

    let last = Operation {
        stamp: Stamp {
            clock: u64::MAX,
            replica: 2,
        },
        change: create("Ends clock"),
        ..first
    };
    assert!(local.apply(PROFILE, &last).unwrap());
    assert_eq!(
        local.prepare(create("Overflow")),
        Err(Error::ClockExhausted)
    );
    assert_eq!(local.operations().len(), 2);
    assert_eq!(local.items().count(), 2);
}
