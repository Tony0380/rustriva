use super::*;
use crate::{DesktopStore, tests::Cut};
use std::{env, fs, process};
use tempfile::tempdir;

const PROFILE: u128 = u128::MAX;
const A: u64 = 1;
const B: u64 = u64::MAX;
const FIRST: &[u8] = b"\0operation\xff";
const SECOND: &[u8] = b"second";
const REVOKE: &[u8] = b"membership";

fn binding(profile: u128, replica: u64) -> Binding {
    Binding::new(ProfileId::new(profile).unwrap(), replica).unwrap()
}

fn commit(log: &mut ReplicaLog, intent: u128, change: Change<'_>) -> Receipt {
    match log.commit(log.state().unwrap(), intent, change).unwrap() {
        Commit::Committed(receipt) => receipt,
        Commit::AlreadyCommitted(_) => panic!("expected a new commit"),
    }
}

#[test]
fn two_replica_journals_bind_owner_order_receipts_and_epoch() {
    let first = tempdir().unwrap();
    let second = tempdir().unwrap();
    let left = binding(PROFILE, A);
    let right = binding(PROFILE, B);
    let mut left_log = ReplicaLog::open(first.path(), left).unwrap();
    let mut right_log = ReplicaLog::open(second.path(), right).unwrap();
    let start = left_log.state().unwrap();
    let other_start = right_log.state().unwrap();
    assert_eq!((start.revision, start.epoch), (0, 0));
    assert_eq!(
        right_log.commit(start, 11, Change::Operations(&[FIRST])),
        Err(ProfileMismatch)
    );
    assert_eq!(right_log.state().unwrap(), other_start);

    let batch = commit(
        &mut left_log,
        11,
        Change::Operations(&[FIRST, SECOND, FIRST]),
    );
    let other = commit(&mut right_log, 11, Change::Operations(&[SECOND]));
    let revocation = commit(&mut left_log, 12, Change::Revoke { payload: REVOKE });
    assert_eq!((revocation.state.revision, revocation.state.epoch), (2, 1));
    assert_eq!((other.state.revision, other.state.epoch), (1, 0));
    assert_eq!(
        left_log.commit(batch.state, 13, Change::Operations(&[FIRST])),
        Err(Conflict(2))
    );
    assert_eq!(
        left_log.commit(
            State {
                epoch: 0,
                ..revocation.state
            },
            13,
            Change::Operations(&[FIRST]),
        ),
        Err(Conflict(2))
    );
    let last = commit(&mut left_log, 13, Change::Operations(&[SECOND]));
    let identity = left_log.identity();
    drop(left_log);
    assert!(matches!(
        ReplicaLog::open(first.path(), right),
        Err(ProfileMismatch)
    ));
    assert!(matches!(
        ReplicaLog::open(first.path(), binding(7, A)),
        Err(ProfileMismatch)
    ));
    drop(right_log);
    assert!(matches!(
        ReplicaLog::reopen(second.path(), right, identity),
        Err(ProfileMismatch)
    ));
    let mut left_log = ReplicaLog::reopen(first.path(), left, identity).unwrap();
    assert_eq!(left_log.state().unwrap(), last.state);
    assert_eq!(
        left_log.commit(start, 11, Change::Operations(&[FIRST, SECOND, FIRST])),
        Ok(Commit::AlreadyCommitted(batch))
    );
    assert_eq!(
        left_log.commit(batch.state, 12, Change::Revoke { payload: REVOKE }),
        Ok(Commit::AlreadyCommitted(revocation))
    );
    for (state, change) in [
        (start, Change::Operations(&[SECOND, FIRST, FIRST])),
        (start, Change::Operations(&[FIRST, SECOND])),
        (start, Change::Operations(&[FIRST, SECOND, SECOND])),
        (start, Change::Revoke { payload: FIRST }),
        (batch.state, Change::Operations(&[FIRST, SECOND, FIRST])),
    ] {
        assert_eq!(left_log.commit(state, 11, change), Err(IntentMismatch));
    }
    assert_eq!(
        left_log.commit(batch.state, 12, Change::Operations(&[REVOKE])),
        Err(IntentMismatch)
    );
    assert_eq!(
        left_log.commit(
            State {
                epoch: 1,
                ..batch.state
            },
            12,
            Change::Revoke { payload: REVOKE }
        ),
        Err(IntentMismatch)
    );
    let first_page = left_log.entries_after(0, 2).unwrap();
    assert_eq!(first_page[0].receipt, batch);
    assert!(
        first_page[0].change
            == Record::Operations(vec![FIRST.to_vec(), SECOND.to_vec(), FIRST.to_vec()])
    );
    assert_eq!(first_page[1].receipt, revocation);
    assert!(first_page[1].change == Record::Revoke(REVOKE.to_vec()));
    assert_eq!(left_log.entries_after(2, 2).unwrap()[0].receipt, last);
    assert!(left_log.entries_after(3, 2).unwrap().is_empty());
    assert_eq!(
        ReplicaLog::open(second.path(), right)
            .unwrap()
            .entries_after(0, 1)
            .unwrap()[0]
            .receipt,
        other
    );
}

#[test]
fn exact_retries_compare_record_boundaries_and_validate_request_limits() {
    let dir = tempdir().unwrap();
    let profile = ProfileId::new(PROFILE).unwrap();
    assert_eq!(Binding::new(profile, 0), Err(InvalidId));
    let mut log = ReplicaLog::open(dir.path(), binding(PROFILE, A)).unwrap();
    let base = log.state().unwrap();
    let too_large = vec![b'X'; MAX_RECORD_BYTES + 1];
    let max = vec![b'X'; MAX_RECORD_BYTES];
    let too_many = [FIRST; MAX_RECORDS + 1];
    let oversized_batch = [&max[..]; MAX_BATCH_BYTES / MAX_RECORD_BYTES];
    for change in [
        Change::Operations(&[]),
        Change::Operations(&[b""]),
        Change::Operations(&[FIRST, &too_large]),
        Change::Operations(&too_many),
        Change::Operations(&oversized_batch),
        Change::Revoke { payload: b"" },
        Change::Revoke {
            payload: &too_large,
        },
    ] {
        assert_eq!(log.commit(base, 1, change), Err(InvalidChange));
        assert_eq!(log.state().unwrap(), base);
    }
    assert_eq!(
        log.commit(base, 0, Change::Operations(&[FIRST])),
        Err(InvalidId)
    );
    for (after, limit) in [(0, 0), (0, MAX_PAGE + 1), (1, MAX_PAGE)] {
        assert!(matches!(
            log.entries_after(after, limit),
            Err(InvalidChange)
        ));
    }
    let receipt = commit(&mut log, 1, Change::Operations(&[b"a", b"bc"]));
    assert_eq!(
        log.commit(base, 1, Change::Operations(&[b"ab", b"c"])),
        Err(IntentMismatch)
    );
    assert_eq!(
        log.commit(base, 1, Change::Operations(&[b"a", b"bc"])),
        Ok(Commit::AlreadyCommitted(receipt))
    );
    let count = [FIRST; MAX_RECORDS];
    commit(&mut log, 2, Change::Operations(&count));
    commit(&mut log, 3, Change::Operations(&[&max]));
}

#[test]
fn bounded_capacity_retains_old_receipts() {
    let dir = tempdir().unwrap();
    let mut log = ReplicaLog::open(dir.path(), binding(PROFILE, A)).unwrap();
    let start = log.state().unwrap();
    for i in 1..=MAX_COMMITS {
        commit(&mut log, i as u128, Change::Operations(&[FIRST]));
    }
    let full = log.state().unwrap();
    assert_eq!(full.revision, MAX_COMMITS);
    assert_eq!(
        log.commit(full, u128::MAX, Change::Revoke { payload: REVOKE }),
        Err(InvalidChange)
    );
    assert!(matches!(
        log.commit(start, 1, Change::Operations(&[FIRST])),
        Ok(Commit::AlreadyCommitted(receipt)) if receipt.state.revision == 1
    ));
    assert_eq!(log.state().unwrap(), full);
    assert_eq!(
        log.entries_after(MAX_COMMITS - 1, MAX_PAGE).unwrap()[0]
            .receipt
            .state,
        full
    );
}

#[test]
fn mixed_unrecognized_or_corrupt_journal_files_fail_closed() {
    let owner = binding(PROFILE, A);
    let dir = tempdir().unwrap();
    let same_binding = tempdir().unwrap();
    let empty = tempdir().unwrap();
    let desktop = tempdir().unwrap();
    let existing = ReplicaLog::open(dir.path(), owner).unwrap();
    let identity = existing.identity();
    assert!(matches!(
        ReplicaLog::reopen(empty.path(), owner, identity),
        Err(RecoveryRequired)
    ));
    assert_eq!(empty.path().read_dir().unwrap().count(), 0);
    drop(existing);
    drop(ReplicaLog::open(same_binding.path(), owner).unwrap());
    fs::copy(
        dir.path().join("profile.sqlite"),
        same_binding.path().join("profile.sqlite"),
    )
    .unwrap();
    assert!(matches!(
        ReplicaLog::open(same_binding.path(), owner),
        Err(RecoveryRequired)
    ));

    drop(DesktopStore::open(desktop.path(), PROFILE).unwrap());
    assert!(matches!(
        ReplicaLog::open(desktop.path(), owner),
        Err(RecoveryRequired)
    ));
    assert!(DesktopStore::open(desktop.path(), PROFILE).is_ok());
    for name in [
        "profile.lock",
        "profile.sqlite",
        "profile.sqlite-journal",
        "foreign",
    ] {
        let incomplete = tempdir().unwrap();
        fs::write(incomplete.path().join(name), b"incomplete").unwrap();
        assert!(matches!(
            ReplicaLog::open(incomplete.path(), owner),
            Err(RecoveryRequired)
        ));
        assert_eq!(incomplete.path().read_dir().unwrap().count(), 1);
        assert_eq!(
            fs::read(incomplete.path().join(name)).unwrap(),
            b"incomplete"
        );
    }
    for sql in [
        "PRAGMA user_version = 2",
        "CREATE TRIGGER foreign_trigger AFTER DELETE ON commits BEGIN DELETE FROM commits; END;",
        "UPDATE journal SET epoch = 0",
        "UPDATE journal SET revision = revision + 1",
        "UPDATE commits SET intent = randomblob(16) WHERE revision = 1",
        "UPDATE commits SET payload = x'0000000178' WHERE revision = 1",
        "UPDATE commits SET payload = x'0000000278' WHERE revision = 1",
        "DELETE FROM commits WHERE revision = 1",
    ] {
        let corrupt = tempdir().unwrap();
        let mut log = ReplicaLog::open(corrupt.path(), owner).unwrap();
        commit(&mut log, 1, Change::Operations(&[b"y"]));
        commit(&mut log, 2, Change::Revoke { payload: REVOKE });
        drop(log);
        let path = corrupt.path().join("profile.sqlite");
        Connection::open(&path).unwrap().execute_batch(sql).unwrap();
        let before = fs::read(&path).unwrap();
        assert!(
            matches!(
                ReplicaLog::open(corrupt.path(), owner),
                Err(RecoveryRequired)
            ),
            "{sql}"
        );
        assert_eq!(fs::read(path).unwrap(), before);
    }
}

#[test]
fn disk_full_rolls_back_and_unknown_outcome_requires_reopen() {
    let dir = tempdir().unwrap();
    let owner = binding(PROFILE, A);
    let mut log = ReplicaLog::open(dir.path(), owner).unwrap();
    let base = commit(&mut log, 1, Change::Operations(&[FIRST])).state;
    log.db.execute_batch("PRAGMA max_page_count = 1").unwrap();
    let large = vec![b'x'; MAX_RECORD_BYTES];
    assert_eq!(
        log.commit(base, 2, Change::Operations(&[FIRST, &large])),
        Err(DiskFull)
    );
    assert_eq!(log.state().unwrap(), base);
    assert_eq!(log.entries_after(0, MAX_PAGE).unwrap().len(), 1);
    log.db
        .execute_batch(
            "PRAGMA max_page_count = 1073741823;
         CREATE TEMP TABLE parents (id INTEGER PRIMARY KEY);
         CREATE TEMP TABLE deferred (id REFERENCES parents(id) DEFERRABLE INITIALLY DEFERRED);
         CREATE TEMP TRIGGER fail_commit AFTER INSERT ON main.commits
         BEGIN INSERT INTO deferred VALUES (1); END;",
        )
        .unwrap();
    assert_eq!(
        log.commit(base, 2, Change::Revoke { payload: REVOKE }),
        Err(OutcomeUnknown)
    );
    assert_eq!(log.state(), Err(OutcomeUnknown));
    assert!(matches!(log.entries_after(0, 1), Err(OutcomeUnknown)));
    assert_eq!(
        log.commit(base, 2, Change::Revoke { payload: REVOKE }),
        Err(OutcomeUnknown)
    );
    let identity = log.identity();
    drop(log);
    let mut log = ReplicaLog::reopen(dir.path(), owner, identity).unwrap();
    assert_eq!(log.state().unwrap(), base);
    let receipt = commit(&mut log, 2, Change::Revoke { payload: REVOKE });
    assert_eq!(receipt.state.epoch, 1);
    assert_eq!(log.entries_after(0, MAX_PAGE).unwrap().len(), 2);
}

fn crash_request(revoke: bool) -> Change<'static> {
    if revoke {
        Change::Revoke { payload: REVOKE }
    } else {
        Change::Operations(&[FIRST, SECOND])
    }
}

#[test]
fn independent_process_cuts_preserve_both_replica_journals() {
    const MODE: &str = "RUSTRIVA_TEST_REPLICA_LOG_WRITER";
    if let Ok(mode) = env::var(MODE) {
        let (replica, action, cut) = serde_json::from_str::<(u64, bool, u8)>(&mode).unwrap();
        let opened = ReplicaLog::open(Path::new("."), binding(PROFILE, replica));
        if cut == 70 {
            assert!(matches!(opened, Err(ProfileInUse)));
            process::exit(70);
        }
        let mut log = opened.unwrap();
        log.interrupt = Some(match cut {
            71 => Cut::BeforeCommit,
            72 => Cut::AfterCommit,
            _ => panic!("unexpected cut"),
        });
        commit(&mut log, 2, crash_request(action));
        panic!("child did not exit at its commit boundary");
    }

    let run = |dir: &Path, replica, revoke, cut| {
        let output = process::Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "replica_log::tests::independent_process_cuts_preserve_both_replica_journals",
            ])
            .env(
                MODE,
                serde_json::to_string(&(replica, revoke, cut)).unwrap(),
            )
            .current_dir(dir)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(cut as i32), "{output:?}");
    };

    for (replica, peer, revoke) in [(A, B, false), (B, A, true)] {
        for (cut, saved) in [(71_u8, false), (72, true)] {
            let first = tempdir().unwrap();
            let second = tempdir().unwrap();
            let owner = binding(PROFILE, replica);
            let other = binding(PROFILE, peer);
            let mut writer = ReplicaLog::open(first.path(), owner).unwrap();
            let mut peer_writer = ReplicaLog::open(second.path(), other).unwrap();
            let base = commit(&mut writer, 1, Change::Operations(&[FIRST])).state;
            let peer_state = commit(&mut peer_writer, 1, Change::Operations(&[SECOND])).state;
            let identity = writer.identity();
            run(first.path(), replica, revoke, 70);
            drop(writer);
            run(first.path(), replica, revoke, cut);
            if !saved {
                let rollback = first.path().join("profile.sqlite-journal");
                let before = fs::read(&rollback).unwrap();
                assert!(matches!(
                    ReplicaLog::open(first.path(), other),
                    Err(ProfileMismatch)
                ));
                assert_eq!(fs::read(&rollback).unwrap(), before);
            }
            let mut reopened = ReplicaLog::reopen(first.path(), owner, identity).unwrap();
            assert_eq!(
                reopened.state().unwrap().revision,
                if saved { 2 } else { 1 }
            );
            let retry = reopened.commit(base, 2, crash_request(revoke)).unwrap();
            assert!(matches!(
                (saved, retry),
                (true, Commit::AlreadyCommitted(_)) | (false, Commit::Committed(_))
            ));
            let history = reopened.entries_after(0, MAX_PAGE).unwrap();
            assert_eq!(history.len(), 2);
            assert_eq!(history[1].receipt.state, reopened.state().unwrap());
            assert_eq!(history[1].receipt.state.epoch, u64::from(revoke));
            let expected = if revoke {
                Record::Revoke(REVOKE.to_vec())
            } else {
                Record::Operations(vec![FIRST.to_vec(), SECOND.to_vec()])
            };
            assert!(history[1].change == expected);
            assert_eq!(peer_writer.state().unwrap(), peer_state);
            assert_eq!(peer_writer.entries_after(0, MAX_PAGE).unwrap().len(), 1);
            let peer_identity = peer_writer.identity();
            drop(peer_writer);
            assert_eq!(
                ReplicaLog::reopen(second.path(), other, peer_identity)
                    .unwrap()
                    .state(),
                Ok(peer_state)
            );
        }
    }
}
