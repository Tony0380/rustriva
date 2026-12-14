use super::*;
use crate::{ProfileStore, import::ImportStore, tests::Cut};
use rustriva_core::identity::ProfileId;
use std::{env, fs, process};
use tempfile::tempdir;

const PROFILE: u128 = u128::MAX;
const X: u128 = 55;
const ADDRESS: &str = "https://example.test/duplicate";

fn before(revision: u64) -> Desktop {
    let mut book = Book {
        issued: 11,
        language: "it".into(),
        compact: true,
        active: 1,
        ..Book::default()
    };
    let mut tabs: Vec<_> = (4..=7)
        .map(|id| SavedTab::plain(id, Some(ADDRESS.into())))
        .collect();
    tabs[0].pinned = true;
    tabs[1].group = Some(8);
    tabs[2].group = Some(8);
    book.layouts.push(Layout {
        id: 3,
        name: "Study".into(),
        selected: 3,
        tabs,
        groups: vec![Group {
            id: 8,
            name: "Città".into(),
            color: "red".into(),
            collapsed: true,
        }],
    });
    Desktop {
        revision,
        active: 8,
        high_water: 9,
        windows: vec![(8, book), (2, Book::default())],
    }
}

fn moved(revision: u64) -> Desktop {
    let mut desktop = before(revision);
    let source = &mut desktop.windows[0].1.layouts[1];
    let mut tab = source.tabs.pop().unwrap();
    source.selected = 0;
    let target = &mut desktop.windows[1].1;
    target.issued = 3;
    tab.id = 3;
    target.layouts[0].tabs.push(tab);
    target.layouts[0].selected = 1;
    desktop.active = 2;
    desktop
}

fn seed(directory: &Path, revision: u64) -> DesktopStore {
    let mut store = DesktopStore::open(directory, PROFILE).unwrap();
    assert!(store.load().unwrap().is_none());
    for r in 0..revision {
        assert_eq!(
            store.commit(1 + u128::from(r), &before(r)),
            Ok(Commit::Committed(Receipt { revision: r + 1 }))
        );
    }
    store
}

#[test]
fn positions_are_distinct_from_ids_across_windows_and_reopen() {
    let directory = tempdir().unwrap();
    let mut store = seed(directory.path(), 1);
    let graph: (u32, u32, u32) = store
        .0
        .db
        .query_row(
            "SELECT profile.active, windows.active, workspaces.selected
         FROM profile JOIN windows ON profile.active=windows.id
         JOIN workspaces ON windows.id=workspaces.window_id AND windows.active=workspaces.id",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(graph, (8, 3, 7));
    let mut reordered = before(1);
    reordered.windows.reverse();
    reordered.windows[1].1.layouts.reverse();
    reordered.windows[1].1.active = 0;
    store.commit(2, &reordered).unwrap();
    reordered.revision = 2;
    drop(store);
    let store = DesktopStore::open(&directory, PROFILE).unwrap();
    assert!(store.load().unwrap() == Some(reordered));
}

#[test]
fn sqlite_enforces_order_and_selection_within_each_owner() {
    let directory = tempdir().unwrap();
    let store = seed(directory.path(), 1);
    for sql in [
        "UPDATE profile SET active=9",
        "UPDATE windows SET active=3 WHERE id=2",
        "UPDATE workspaces SET selected=7 WHERE window_id=2",
        "UPDATE tabs SET group_id=8 WHERE window_id=2 AND id=2",
        "UPDATE tabs SET position=1 WHERE window_id=8 AND id=4",
        "UPDATE tabs SET group_id=8 WHERE window_id=8 AND id=4",
    ] {
        let error = store.0.db.execute(sql, []).unwrap_err();
        assert_eq!(
            error.sqlite_error_code(),
            Some(rusqlite::ErrorCode::ConstraintViolation)
        );
    }
    assert!(store.load().unwrap() == Some(before(1)));
}

#[test]
fn writer_loss_on_both_sides_of_commit() {
    const MODE: &str = "RUSTRIVA_TEST_DESKTOP_WRITER";
    if let Ok(mode) = env::var(MODE) {
        assert!(Path::new("profile.sqlite").is_file());
        let opened = DesktopStore::open(".", PROFILE);
        if mode == "locked" {
            assert!(matches!(opened, Err(StoreError::ProfileInUse)));
            process::exit(70);
        }
        let mut writer = opened.unwrap();
        assert!(writer.load().unwrap() == Some(before(4)));
        writer.0.interrupt = Some(match mode.as_str() {
            "before" => Cut::BeforeCommit,
            "after" => Cut::AfterCommit,
            _ => panic!("Unknown test cut"),
        });
        writer.commit(X, &moved(4)).unwrap();
        panic!("Writer passed the interruption point");
    }
    for (mode, cut) in [("before", Cut::BeforeCommit), ("after", Cut::AfterCommit)] {
        let directory = tempdir().unwrap();
        let child = |mode: &str, expected: i32| {
            let output = process::Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "desktop::tests::writer_loss_on_both_sides_of_commit",
                ])
                .env(MODE, mode)
                .current_dir(directory.path())
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(expected));
        };
        let store = seed(directory.path(), 4);
        let id = store.identity();
        child("locked", 70);
        drop(store);
        child(mode, cut as i32);
        // An unrelated ledger must not recover this writer's hot journal.
        assert!(matches!(
            DesktopStore::reopen(&directory, PROFILE, id ^ 1),
            Err(StoreError::ProfileMismatch)
        ));
        assert_eq!(
            directory
                .path()
                .join("profile.sqlite-journal")
                .metadata()
                .is_ok_and(|m| m.len() > 0),
            cut == Cut::BeforeCommit
        );
        let mut store = DesktopStore::reopen(&directory, PROFILE, id).unwrap();
        let x = moved(4);
        let receipt = Receipt { revision: 5 };
        let retry = if cut == Cut::BeforeCommit {
            assert!(store.load().unwrap() == Some(before(4)));
            assert_eq!(store.lookup(X, &x), Ok(None));
            Commit::Committed(receipt)
        } else {
            assert!(store.load().unwrap() == Some(moved(5)));
            assert_eq!(store.lookup(X, &x), Ok(Some(receipt)));
            Commit::AlreadyCommitted(receipt)
        };
        assert_eq!(store.commit(X, &x), Ok(retry));
        assert!(store.load().unwrap() == Some(moved(5)));
        let mut later = moved(5);
        later.windows[0].1.layouts[1].name = "Edited".into();
        store.commit(6, &later).unwrap();
        drop(store);
        let mut store = DesktopStore::open(&directory, PROFILE).unwrap();
        assert_eq!(store.lookup(X, &x), Ok(Some(receipt)));
        assert_eq!(store.commit(X, &x), Ok(Commit::AlreadyCommitted(receipt)));
        assert_eq!(store.commit(X, &before(4)), Err(StoreError::IntentMismatch));
        assert_eq!(store.lookup(X, &moved(5)), Err(StoreError::IntentMismatch));
        assert_eq!(store.commit(7, &x), Err(StoreError::Conflict(6)));
        later.revision = 6;
        assert!(store.load().unwrap() == Some(later));
        drop(store);
        directory.close().unwrap();
    }
}

#[test]
fn removed_windows_workspaces_and_id_gaps_cannot_be_resurrected() {
    let directory = tempdir().unwrap();
    let mut store = seed(directory.path(), 7);
    let mut desktop = before(7);
    desktop.windows[0].1.layouts.pop();
    desktop.windows[0].1.active = 0;
    store.commit(8, &desktop).unwrap();
    drop(store);
    let mut store = DesktopStore::open(&directory, PROFILE).unwrap();
    assert_eq!(store.commit(X, &before(7)), Err(StoreError::Conflict(8)));
    assert_eq!(store.commit(X, &before(8)), Err(InvalidChange));
    desktop.revision = 8;
    for id in [3, 7, 8, 9] {
        let mut bad = desktop.clone();
        bad.windows[0].1.layouts[0]
            .tabs
            .push(SavedTab::plain(id, None));
        assert_eq!(store.commit(X, &bad), Err(InvalidChange));
    }
    let mut changed_kind = desktop.clone();
    changed_kind.windows[0].1.layouts[0].id = 2;
    changed_kind.windows[0].1.layouts[0].tabs[0].id = 1;
    assert_eq!(store.commit(X, &changed_kind), Err(InvalidChange));
    let mut lowered = desktop.clone();
    lowered.windows[0].1.issued -= 1;
    assert_eq!(store.commit(X, &lowered), Err(InvalidChange));
    let mut closed = desktop.clone();
    closed.windows.pop();
    store.commit(9, &closed).unwrap();
    desktop.revision = 9;
    assert_eq!(store.commit(X, &desktop), Err(InvalidChange));
    desktop.windows[1].0 = 9;
    assert_eq!(store.commit(X, &desktop), Err(InvalidChange));
    closed.revision = 9;
    closed.high_water = 8;
    assert_eq!(store.commit(X, &closed), Err(InvalidChange));
    desktop.windows[1].0 = 10;
    desktop.high_water = 10;
    store.commit(X, &desktop).unwrap();
}

#[test]
fn bad_graph_or_intent_leaves_no_receipt_or_partial_changes() {
    let directory = tempdir().unwrap();
    let mut store = seed(directory.path(), 1);
    assert_eq!(store.commit(0, &before(1)), Err(StoreError::InvalidId));
    let mut reject = |change: fn(&mut Desktop)| {
        let mut bad = before(1);
        change(&mut bad);
        assert_eq!(store.commit(X, &bad), Err(InvalidChange));
    };
    reject(|d| d.windows.clear());
    reject(|d| d.windows = (1..=9).map(|id| (id, Book::default())).collect());
    reject(|d| d.active = 3);
    reject(|d| d.windows[1].0 = 8);
    reject(|d| d.windows[1].0 = 0);
    reject(|d| d.windows[0].1.language = "unknown".into());
    reject(|d| d.windows[0].1.layouts[1].selected = 1);
    reject(|d| d.windows[0].1.layouts[1].tabs.swap(0, 1));
    reject(|d| d.windows[0].1.layouts[1].tabs[1].group = Some(2));
    reject(|d| d.windows[0].1.layouts[1].tabs[2].address = Some("file:///canary".into()));
    assert_eq!(store.lookup(X, &moved(1)), Ok(None));
    assert!(store.load().unwrap() == Some(before(1)));
}

#[test]
fn sqlite_full_rolls_back_replacement_and_receipt() {
    let directory = tempdir().unwrap();
    let mut store = seed(directory.path(), 1);
    // Clamp allocation to the current file size. The first inserts fit,
    // but SQLite must allocate pages for the large replacement.
    store.0.db.execute_batch("PRAGMA max_page_count=1").unwrap();
    let mut large = moved(1);
    let target = &mut large.windows[1].1;
    let address = format!("https://example.test/{}", "a".repeat(3800));
    target.issued = 34;
    target.layouts[0]
        .tabs
        .extend((4..=34).map(|id| SavedTab::plain(id, Some(address.clone()))));
    assert_eq!(store.commit(X, &large), Err(StoreError::DiskFull));
    assert!(store.load().unwrap() == Some(before(1)));
    drop(store);
    let mut store = DesktopStore::open(&directory, PROFILE).unwrap();
    assert!(store.load().unwrap() == Some(before(1)));
    assert_eq!(store.lookup(X, &large), Ok(None));
    store.commit(X, &large).unwrap();
    large.revision = 2;
    assert!(store.load().unwrap() == Some(large));
}

#[test]
fn deferred_commit_failure_requires_reopen_and_lookup() {
    let directory = tempdir().unwrap();
    let mut store = seed(directory.path(), 1);
    store
        .0
        .db
        .execute_batch(
            "CREATE TEMP TABLE parents (id INTEGER PRIMARY KEY);
         CREATE TEMP TABLE deferred (id REFERENCES parents(id) DEFERRABLE INITIALLY DEFERRED);
         CREATE TEMP TRIGGER fail_commit AFTER INSERT ON main.receipts
         BEGIN INSERT INTO deferred VALUES (1); END;",
        )
        .unwrap();
    let x = moved(1);
    assert_eq!(store.commit(X, &x), Err(StoreError::OutcomeUnknown));
    assert_eq!(store.commit(X + 1, &x), Err(StoreError::OutcomeUnknown));
    assert_eq!(store.lookup(X, &x), Err(StoreError::OutcomeUnknown));
    assert!(matches!(store.load(), Err(StoreError::OutcomeUnknown)));
    drop(store);
    let store = DesktopStore::open(&directory, PROFILE).unwrap();
    assert_eq!(store.lookup(X, &x), Ok(None));
    assert!(store.load().unwrap() == Some(before(1)));
}

#[test]
fn unknown_schemas_damaged_receipts_and_structurally_valid_edits_block_recovery() {
    for sql in [
        "PRAGMA user_version=9",
        "PRAGMA application_id=0",
        "CREATE TABLE unexpected(id INTEGER)",
        "DELETE FROM receipts WHERE revision=1",
        "UPDATE receipts SET request=zeroblob(32) WHERE revision=1",
        "UPDATE receipts SET intent=randomblob(16) WHERE revision=1",
        "UPDATE profile SET history=zeroblob(32)",
        "UPDATE profile SET high_water=high_water+1",
        "UPDATE windows SET position=5 WHERE id=2",
        "UPDATE tabs SET address=NULL WHERE id=7",
        "UPDATE workspaces SET selected=4 WHERE id=3",
        "UPDATE tab_groups SET collapsed=0",
        "PRAGMA foreign_keys=OFF; UPDATE workspaces SET selected=2 WHERE id=3",
    ] {
        let directory = tempdir().unwrap();
        let store = seed(directory.path(), 2);
        store.0.db.execute_batch(sql).unwrap();
        drop(store);
        let path = directory.path().join("profile.sqlite");
        let damaged = fs::read(&path).unwrap();
        assert!(
            matches!(
                DesktopStore::open(&directory, PROFILE),
                Err(RecoveryRequired)
            ),
            "{sql}"
        );
        assert!(fs::read(path).unwrap() == damaged);
    }
}

#[test]
fn recovery_requires_the_same_ledger_and_matching_lock_even_when_profiles_match() {
    let original = tempdir().unwrap();
    let other = tempdir().unwrap();
    let id = seed(original.path(), 1).identity();
    assert!(matches!(
        DesktopStore::reopen(&other, PROFILE, id),
        Err(RecoveryRequired)
    ));
    assert_eq!(other.path().read_dir().unwrap().count(), 0);
    let second = seed(other.path(), 1).identity();
    assert_ne!(id, second);
    assert!(matches!(
        DesktopStore::reopen(&other, PROFILE, id),
        Err(StoreError::ProfileMismatch)
    ));
    fs::copy(
        original.path().join("profile.lock"),
        other.path().join("profile.lock"),
    )
    .unwrap();
    assert!(matches!(
        DesktopStore::open(&other, PROFILE),
        Err(StoreError::ProfileMismatch)
    ));
    let store = DesktopStore::reopen(&original, PROFILE, id).unwrap();
    assert!(store.load().unwrap() == Some(before(1)));
}

#[test]
fn directory_and_profile_ownership_are_exclusive() {
    let desktop = tempdir().unwrap();
    assert!(matches!(
        DesktopStore::open(&desktop, 0),
        Err(StoreError::InvalidId)
    ));
    let writer = seed(desktop.path(), 1);
    assert!(matches!(
        DesktopStore::open(&desktop, PROFILE),
        Err(StoreError::ProfileInUse)
    ));
    drop(writer);
    assert!(matches!(
        DesktopStore::open(&desktop, 2),
        Err(StoreError::ProfileMismatch)
    ));
    let profile = ProfileId::new(PROFILE).unwrap();
    assert!(Store::open(&desktop, PROFILE).is_err());
    assert!(ProfileStore::open(&desktop, profile).is_err());
    assert!(ImportStore::open(&desktop, PROFILE).is_err());
    assert!(
        DesktopStore::open(&desktop, PROFILE)
            .unwrap()
            .load()
            .unwrap()
            == Some(before(1))
    );
    for schema in [Schema::Opaque, Schema::Profile] {
        let directory = tempdir().unwrap();
        drop(Store::open_schema(directory.path(), PROFILE, schema).unwrap());
        let path = directory.path().join("profile.sqlite");
        let original = fs::read(&path).unwrap();
        assert!(matches!(
            DesktopStore::open(&directory, PROFILE),
            Err(RecoveryRequired)
        ));
        assert!(fs::read(path).unwrap() == original);
    }
    let imports = tempdir().unwrap();
    drop(ImportStore::open(&imports, PROFILE).unwrap());
    assert!(DesktopStore::open(&imports, PROFILE).is_err());
    assert!(!imports.path().join("profile.lock").exists());
    for name in [
        "unrelated",
        "profile.lock",
        "profile.sqlite",
        "profile.sqlite-journal",
    ] {
        let directory = tempdir().unwrap();
        let path = directory.path().join(name);
        fs::write(&path, "synthetic canary").unwrap();
        let error = DesktopStore::open(&directory, PROFILE).err().unwrap();
        assert_eq!(error.to_string(), "RecoveryRequired");
        assert_eq!(directory.path().read_dir().unwrap().count(), 1);
        assert_eq!(fs::read(path).unwrap(), b"synthetic canary");
    }
}
