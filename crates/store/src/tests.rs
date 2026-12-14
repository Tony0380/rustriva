use super::*;
use std::{env, fs, process};
use tempfile::tempdir;

const P: u128 = u128::MAX;
const Q: u128 = 2;
const X: u128 = 5;
const MOVE: &[u8] = b"move A before B";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Cut {
    BeforeCommit = 71,
    AfterCommit = 72,
    AfterBackup = 74,
}

fn child(directory: &Path, mode: &str, expected: i32) {
    let output = process::Command::new(env::current_exe().unwrap())
        .args(["--exact", "tests::writer_exclusion_and_crash_recovery"])
        .env("RUSTRIVA_TEST_WRITER", mode)
        .current_dir(directory)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(expected));
}

fn assert_record(store: &Store, revision: u64, payload: &[u8]) {
    let snapshot = store.load(P).unwrap();
    assert_eq!(snapshot.revision, revision);
    assert!(snapshot.payload == payload);
}

#[test]
fn writer_exclusion_and_crash_recovery() {
    if let Ok(mode) = env::var("RUSTRIVA_TEST_WRITER") {
        assert!(Path::new("profile.sqlite").is_file());
        if mode == "locked" {
            assert!(matches!(Store::open(".", P), Err(StoreError::ProfileInUse)));
            process::exit(70);
        }
        let mut writer = Store::open(".", P).unwrap();
        writer.interrupt = Some(match mode.as_str() {
            "before" => Cut::BeforeCommit,
            "after" => Cut::AfterCommit,
            _ => panic!("unrecognized test cut"),
        });
        writer.commit(P, X, 4, MOVE, b"AB").unwrap();
        panic!("child passed the interruption point");
    }

    for (mode, cut) in [("before", Cut::BeforeCommit), ("after", Cut::AfterCommit)] {
        let directory = tempdir().unwrap();
        let mut store = Store::open(&directory, P).unwrap();
        assert_record(&store, 0, b"");
        for revision in 0..4 {
            store
                .commit(P, u128::from(revision) + 1, revision, b"seed", b"BA")
                .unwrap();
        }
        child(directory.path(), "locked", 70);
        drop(store);
        child(directory.path(), mode, cut as i32);
        assert_eq!(
            directory
                .path()
                .join("profile.sqlite-journal")
                .metadata()
                .is_ok_and(|file| file.len() > 0),
            cut == Cut::BeforeCommit
        );

        let mut store = Store::open(&directory, P).unwrap();
        let receipt = Receipt { revision: 5 };
        let expected = if cut == Cut::BeforeCommit {
            assert_record(&store, 4, b"BA");
            assert_eq!(store.lookup(P, X, 4, MOVE), Ok(None));
            Commit::Committed(receipt)
        } else {
            assert_record(&store, 5, b"AB");
            assert_eq!(store.lookup(P, X, 4, MOVE), Ok(Some(receipt)));
            Commit::AlreadyCommitted(receipt)
        };
        assert_eq!(store.commit(P, X, 4, MOVE, b"AB"), Ok(expected));
        assert_record(&store, 5, b"AB");
        store.commit(P, 6, 5, b"append C", b"ABC").unwrap();
        drop(store);
        let mut store = Store::open(&directory, P).unwrap();
        assert_eq!(
            store.commit(P, X, 4, MOVE, b"AB"),
            Ok(Commit::AlreadyCommitted(receipt))
        );
        assert_eq!(
            store.commit(P, X, 4, b"change", b""),
            Err(StoreError::IntentMismatch)
        );
        assert_eq!(
            store.commit(P, X, 6, MOVE, b""),
            Err(StoreError::IntentMismatch)
        );
        assert_eq!(
            store.commit(P, 7, 4, MOVE, b""),
            Err(StoreError::Conflict(6))
        );
        assert_record(&store, 6, b"ABC");
        drop(store);
        directory.close().unwrap();
    }
}

#[test]
fn writer_release_does_not_depend_on_the_last_duplicate_descriptor() {
    let directory = tempdir().unwrap();
    let store = Store::open(&directory, P).unwrap();
    let duplicate = store._writer.0.try_clone().unwrap();
    assert!(matches!(
        Store::open(&directory, P),
        Err(StoreError::ProfileInUse)
    ));
    drop(store);
    let next = Store::open(&directory, P).unwrap();
    drop(duplicate);
    assert!(matches!(
        Store::open(&directory, P),
        Err(StoreError::ProfileInUse)
    ));
    drop(next);
    Store::open(&directory, P).unwrap();
}

#[test]
fn writer_exclusion_covers_hard_linked_database() {
    let directory = tempdir().unwrap();
    let alias = tempdir().unwrap();
    let _writer = Store::open(&directory, P).unwrap();
    fs::hard_link(
        directory.path().join("profile.sqlite"),
        alias.path().join("profile.sqlite"),
    )
    .unwrap();
    assert!(matches!(
        Store::open(&alias, P),
        Err(StoreError::ProfileInUse)
    ));
}

#[test]
fn scope_is_checked_before_receipts() {
    let directory = tempdir().unwrap();
    let mut store = Store::open(&directory, P).unwrap();
    assert!(matches!(
        Store::open(directory.path().join("."), P),
        Err(StoreError::ProfileInUse)
    ));
    assert_eq!(
        store.commit(P, 0, 0, MOVE, b"A"),
        Err(StoreError::InvalidId)
    );
    store.commit(P, X, 0, MOVE, b"AB").unwrap();
    assert_eq!(
        store.lookup(Q, X, 0, MOVE),
        Err(StoreError::ProfileMismatch)
    );
    assert_eq!(
        store.commit(Q, X, 0, MOVE, b"AB"),
        Err(StoreError::ProfileMismatch)
    );
    assert!(matches!(store.load(Q), Err(StoreError::ProfileMismatch)));
    assert_record(&store, 1, b"AB");
    drop(store);
    assert!(matches!(
        Store::open(&directory, Q),
        Err(StoreError::ProfileMismatch)
    ));
    assert_record(&Store::open(&directory, P).unwrap(), 1, b"AB");
}

#[test]
fn sqlite_full_during_receipt_insert_rolls_back_record() {
    let directory = tempdir().unwrap();
    let mut store = Store::open(&directory, P).unwrap();
    store.commit(P, 1, 0, b"seed", b"BA").unwrap();
    // SQLite clamps this to the current page count. The small update still
    // fits but the new receipt cannot allocate overflow pages.
    store
        .db
        .execute_batch("PRAGMA max_page_count = 1;")
        .unwrap();
    let request = vec![0; 128 * 1024];
    assert_eq!(
        store.commit(P, X, 1, &request, b"AB"),
        Err(StoreError::DiskFull)
    );
    assert_record(&store, 1, b"BA");
    drop(store);
    let mut recovered = Store::open(&directory, P).unwrap();
    assert_record(&recovered, 1, b"BA");
    assert_eq!(recovered.lookup(P, X, 1, &request), Ok(None));
    assert_eq!(
        recovered
            .commit(P, X, 1, &request, b"AB")
            .unwrap()
            .receipt()
            .revision,
        2
    );
}

#[test]
fn failed_commit_blocks_writes_until_reopen_and_lookup() {
    let directory = tempdir().unwrap();
    let mut store = Store::open(&directory, P).unwrap();
    // A deferred constraint fails at COMMIT, after both writes succeeded.
    store
        .db
        .execute_batch(
            "CREATE TEMP TABLE parents (id INTEGER PRIMARY KEY);
         CREATE TEMP TABLE deferred (id REFERENCES parents(id) DEFERRABLE INITIALLY DEFERRED);
         CREATE TEMP TRIGGER fail_commit AFTER INSERT ON main.receipts
         BEGIN INSERT INTO deferred VALUES (1); END;",
        )
        .unwrap();
    assert_eq!(
        store.commit(P, X, 0, MOVE, b"AB"),
        Err(StoreError::OutcomeUnknown)
    );
    assert_eq!(
        store.commit(P, 6, 0, MOVE, b"AB"),
        Err(StoreError::OutcomeUnknown)
    );
    assert_eq!(store.lookup(P, X, 0, MOVE), Err(StoreError::OutcomeUnknown));
    drop(store);
    let recovered = Store::open(&directory, P).unwrap();
    assert_eq!(recovered.lookup(P, X, 0, MOVE), Ok(None));
    assert_record(&recovered, 0, b"");
}

#[test]
fn unexpected_database_is_preserved_and_errors_are_redacted() {
    let directory = tempdir().unwrap();
    let path = directory.path().join("profile.sqlite");
    for bytes in [b"private-canary".as_slice(), b""] {
        fs::write(&path, bytes).unwrap();
        let error = Store::open(&directory, P).err().unwrap();
        assert_eq!(error, StoreError::RecoveryRequired);
        assert_eq!(error.to_string(), "RecoveryRequired");
        assert!(fs::read(&path).unwrap() == bytes);
    }
    fs::remove_file(&path).unwrap();
    assert!(matches!(
        Store::open(&directory, P),
        Err(StoreError::RecoveryRequired)
    ));
    assert!(!path.exists());
}

#[test]
fn incompatible_version_or_lost_receipt_blocks_open() {
    for damage in ["PRAGMA user_version = 2", "DELETE FROM receipts"] {
        let directory = tempdir().unwrap();
        let mut store = Store::open(&directory, P).unwrap();
        store.commit(P, X, 0, MOVE, b"AB").unwrap();
        store.db.execute_batch(damage).unwrap();
        drop(store);
        assert!(matches!(
            Store::open(&directory, P),
            Err(StoreError::RecoveryRequired)
        ));
    }
}

#[test]
fn opaque_snapshot_survives_restart() {
    let directory = tempdir().unwrap();
    let mut store = Store::open(&directory, P).unwrap();
    let payload = vec![0xff; 1024 * 1024];
    store.commit(P, X, 0, &[0; 32], &payload).unwrap();
    drop(store);
    let recovered = Store::open(&directory, P).unwrap();
    assert_record(&recovered, 1, &payload);
    assert_eq!(
        recovered.lookup(P, X, 0, &[1; 32]),
        Err(StoreError::IntentMismatch)
    );
}
