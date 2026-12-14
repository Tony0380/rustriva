//! Fault injection through the same commit boundary as the desktop store.

use super::*;
use crate::{Book, Desktop, DesktopStore, SavedTab, tests::Cut};
use std::{env, fs, process};
use tempfile::tempdir;

const PROFILE: u128 = u128::MAX;
const URL: &str = "https://example.test/duplicate";

fn desktop() -> Desktop {
    let mut book = Book {
        issued: 3,
        language: "it".into(),
        ..Book::default()
    };
    let layout = &mut book.layouts[0];
    layout.tabs[0].address = Some(URL.into());
    layout.tabs[0].pinned = true;
    layout.tabs.push(SavedTab::plain(3, Some(URL.into())));
    layout.selected = 1;
    Desktop {
        revision: 0,
        high_water: 2,
        active: 2,
        windows: vec![(1, Book::default()), (2, book)],
    }
}

#[test]
fn writer_loss_preserves_the_prior_desktop_and_exactly_one_edit() {
    const MODE: &str = "RUSTRIVA_TEST_FAVORITES_WRITER";
    if let Ok(mode) = env::var(MODE) {
        assert!(Path::new("favorites.sqlite").is_file());
        let opened = Favorites::open(Path::new("."), PROFILE);
        if mode == "locked" {
            assert!(matches!(opened, Err(ProfileInUse)));
            process::exit(70);
        }
        let mut writer = opened.unwrap();
        writer.interrupt = Some(match mode.as_str() {
            "before" => Cut::BeforeCommit,
            "after" => Cut::AfterCommit,
            _ => panic!("Unknown interruption point"),
        });
        writer.add(1, "Duplicate", URL).unwrap();
        panic!("Writer passed the interruption point");
    }
    for (mode, cut) in [("before", Cut::BeforeCommit), ("after", Cut::AfterCommit)] {
        let root = tempdir().unwrap();
        let old = root.path().join("Desktop-0.4");
        let dir = root.path().join("Favorites");
        fs::create_dir(&old).unwrap();
        fs::create_dir(&dir).unwrap();
        let mut graph = desktop();
        let mut previous = DesktopStore::open(&old, PROFILE).unwrap();
        previous.commit(1, &graph).unwrap();
        graph.revision = 1;
        drop(previous);
        let original = fs::read(old.join("profile.sqlite")).unwrap();
        let child = |mode: &str, expected: i32| {
            let output = process::Command::new(env::current_exe().unwrap())
                .args(["--exact", "favorites::tests::writer_loss_preserves_the_prior_desktop_and_exactly_one_edit"])
                .env(MODE, mode)
                .current_dir(&dir)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(expected));
        };
        let mut writer = Favorites::open(&dir, PROFILE).unwrap();
        let identity = writer.identity();
        let first = writer.add(0, "Duplicate", URL).unwrap();
        child("locked", 70);
        drop(writer);
        child(mode, cut as i32);
        assert!(matches!(Favorites::open(&dir, 2), Err(ProfileMismatch)));
        assert!(matches!(
            Favorites::reopen(&dir, PROFILE, identity ^ 1),
            Err(ProfileMismatch)
        ));
        assert_eq!(
            dir.join("favorites.sqlite-journal")
                .metadata()
                .is_ok_and(|m| m.len() > 0),
            cut == Cut::BeforeCommit
        );
        let mut writer = Favorites::reopen(&dir, PROFILE, identity).unwrap();
        let saved = writer.snapshot().unwrap();
        let pair = if cut == Cut::BeforeCommit {
            assert!(saved == first);
            writer.add(1, "Duplicate", URL).unwrap()
        } else {
            assert!(matches!(writer.add(1, "Duplicate", URL), Err(Conflict(2))));
            saved
        };
        assert_eq!(pair.revision, 2);
        assert_eq!(pair.entries.len(), 2);
        assert!(pair.entries[0] == first.entries[0]);
        assert_ne!(pair.entries[0].id, pair.entries[1].id);
        assert_eq!(pair.entries[1].title, "Duplicate");
        assert_eq!(pair.entries[1].url, URL);
        drop(writer);
        assert!(fs::read(old.join("profile.sqlite")).unwrap() == original);
        assert!(DesktopStore::open(&old, PROFILE).unwrap().load().unwrap() == Some(graph));
        assert!(Favorites::open(&dir, PROFILE).unwrap().snapshot().unwrap() == pair);
        root.close().unwrap();
    }
}

#[test]
fn exhausted_database_rolls_back_an_update_and_allows_retry_on_reopen() {
    let dir = tempdir().unwrap();
    let mut store = Favorites::open(dir.path(), PROFILE).unwrap();
    let mut previous = store.add(0, "First", URL).unwrap();
    store.db.execute_batch("PRAGMA max_page_count=1").unwrap();
    let long_url = format!("https://example.test/{}", "u".repeat(4050));
    let title = "ä".repeat(256);
    // Let SQLite fill the current page regardless of the native page size.
    loop {
        match store.add(previous.revision, &title, &long_url) {
            Ok(saved) => previous = saved,
            Err(DiskFull) => break,
            Err(other) => panic!("Expected SQLite full, got {other}"),
        }
    }
    assert!(store.snapshot().unwrap() == previous);
    drop(store);
    let mut store = Favorites::open(dir.path(), PROFILE).unwrap();
    assert!(store.snapshot().unwrap() == previous);
    assert_eq!(
        store
            .add(previous.revision, &title, &long_url)
            .unwrap()
            .revision,
        previous.revision + 1
    );
}

#[test]
fn failed_readback_and_failed_commit_do_not_publish_changes() {
    let dir = tempdir().unwrap();
    let mut writer = Favorites::open(dir.path(), PROFILE).unwrap();
    let initial = writer.add(0, "First", URL).unwrap();
    let id = initial.entries[0].id;
    writer
        .db
        .execute_batch(
            "CREATE TEMP TRIGGER changed AFTER UPDATE ON main.favorites WHEN NEW.title!='Unexpected'
         BEGIN UPDATE favorites SET title='Unexpected'; END;",
        )
        .unwrap();
    assert!(matches!(
        writer.rename(1, id, "Second"),
        Err(RecoveryRequired)
    ));
    assert!(writer.snapshot().unwrap() == initial);
    writer
        .db
        .execute_batch(
            "CREATE TEMP TABLE parents (id INTEGER PRIMARY KEY);
         CREATE TEMP TABLE deferred (id REFERENCES parents(id) DEFERRABLE INITIALLY DEFERRED);
         CREATE TEMP TRIGGER fail_commit AFTER DELETE ON main.favorites
         BEGIN INSERT INTO deferred VALUES (1); END;",
        )
        .unwrap();
    assert!(matches!(writer.remove(1, id), Err(OutcomeUnknown)));
    assert!(matches!(writer.snapshot(), Err(OutcomeUnknown)));
    assert!(matches!(writer.add(1, "Second", URL), Err(OutcomeUnknown)));
    let identity = writer.identity();
    drop(writer);
    let mut writer = Favorites::reopen(dir.path(), PROFILE, identity).unwrap();
    assert!(writer.snapshot().unwrap() == initial);
    assert!(writer.remove(1, id).unwrap().entries.is_empty());
}
