use super::*;
use crate::{Book, Desktop, DesktopStore, Store, import::ImportStore, tests::Cut};
use std::{env, fs, process};
use tempfile::tempdir;

const URL: &str = "https://example.test/duplicate";

fn profile() -> ProfileId {
    ProfileId::new(u128::MAX).unwrap()
}

fn other() -> ProfileId {
    ProfileId::new(2).unwrap()
}

#[test]
fn each_visit_keeps_its_id_and_removal_requires_the_current_confirmation() {
    let dir = tempdir().unwrap();
    let mut store = History::open(dir.path(), profile()).unwrap();
    let identity = store.identity();
    let empty = store.snapshot().unwrap();
    assert_eq!(empty.revision, 0);
    assert!(empty.entries.is_empty());
    let first = store.record_success(URL).unwrap();
    let pair = store.record_success(URL).unwrap();
    assert_eq!(pair.revision, 2);
    assert_eq!(pair.entries.len(), 2);
    assert!(pair.entries[0] == first.entries[0]);
    let a = pair.entries[0].id;
    let b = pair.entries[1].id;
    assert!(0 < a && a < b && b < (1 << 53));
    assert_eq!(pair.entries[1].url, URL);
    assert!(matches!(
        store.remove(first.confirmation(), a),
        Err(Conflict(2))
    ));
    assert!(matches!(
        store.clear(empty.confirmation()),
        Err(Conflict(2))
    ));
    assert!(matches!(
        store.remove(pair.confirmation(), 0),
        Err(InvalidId)
    ));
    drop(store);

    let mut store = History::reopen(dir.path(), profile(), identity).unwrap();
    assert!(store.snapshot().unwrap() == pair);
    let removed = store.remove(pair.confirmation(), b).unwrap();
    assert_eq!(removed.revision, 3);
    assert!(removed.entries == first.entries);
    assert!(matches!(store.clear(pair.confirmation()), Err(Conflict(3))));
    let cleared = store.clear(removed.confirmation()).unwrap();
    assert_eq!(cleared.revision, 4);
    assert!(cleared.entries.is_empty());
    drop(store);

    let mut store = History::open(dir.path(), profile()).unwrap();
    assert!(store.snapshot().unwrap() == cleared);
    let added = store.record_success(URL).unwrap();
    assert_eq!(added.revision, 5);
    assert!(added.entries[0].id > b);
}

#[test]
fn addresses_are_sanitized_before_writing_and_validation_errors_are_redacted() {
    let dir = tempdir().unwrap();
    let mut store = History::open(dir.path(), profile()).unwrap();
    for (input, expected) in [
        (
            "HTTPS://EXAMPLE.test:443/caf%C3%A9?q=QUERY_CANARY#FRAGMENT_CANARY",
            "https://example.test/caf%C3%A9",
        ),
        ("https://example.test?skip#skip", "https://example.test/"),
        (
            "http://127.0.0.1:8080/doc?skip",
            "http://127.0.0.1:8080/doc",
        ),
        ("http://[::1]:8080/#skip", "http://[::1]:8080/"),
        (
            "http://fixture.localhost:8080",
            "http://fixture.localhost:8080/",
        ),
        ("http://localhost", "http://localhost/"),
    ] {
        let saved = store.record_success(input).unwrap();
        assert_eq!(saved.entries.last().unwrap().url, expected);
    }
    let saved = store.snapshot().unwrap();
    for input in [
        "https://USERINFO_CANARY:SECRET_CANARY@example.test/",
        "https://@example.test/",
        "https:///example.test/",
        "https:example.test/",
        "https://example.test\\other",
        "https://example.test/two\nlines",
        "https://example.test/a%0d%0a",
        "https://example.test/a%7f",
        "https://example.test/%C2%85",
        "https://example.test/%E2%80%AE",
        "https://example.test/a%",
        "https://example.test/ ",
        "https://printer/",
        "https://printer.local/",
        "https://printer.home.arpa/",
        "https://192.168.1.1/",
        "https://0xC0A80101/",
        "https://[::ffff:192.168.1.1]/",
        "https://[fc00::1]/",
        "edge://settings",
        "file:///synthetic",
        "data:,synthetic",
        "javascript:alert(0)",
        &format!("https://example.test/{}", "u".repeat(4096)),
        &format!("https://example.test/{}", "é".repeat(685)),
    ] {
        let error = store.record_success(input).err().unwrap();
        assert_eq!(error, InvalidChange);
        assert_eq!(error.to_string(), "InvalidChange");
    }
    assert!(store.snapshot().unwrap() == saved);
    drop(store);
    let contents = fs::read(dir.path().join("history.sqlite")).unwrap();
    assert!(
        !contents
            .windows(b"_CANARY".len())
            .any(|part| part == b"_CANARY")
    );
}

#[test]
fn full_history_preserves_prior_visits_until_confirmed_removal() {
    let dir = tempdir().unwrap();
    let mut store = History::open(dir.path(), profile()).unwrap();
    for _ in 0..MAX_ENTRIES {
        store.record_success(URL).unwrap();
    }
    let full = store.snapshot().unwrap();
    assert!(matches!(store.record_success(URL), Err(InvalidChange)));
    assert!(store.snapshot().unwrap() == full);
    drop(store);
    let mut store = History::open(dir.path(), profile()).unwrap();
    let cleared = store.clear(full.confirmation()).unwrap();
    assert_eq!(cleared.revision, full.revision + 1);
    assert!(cleared.entries.is_empty());
    let next = store.record_success(URL).unwrap();
    assert!(next.entries[0].id > full.entries[MAX_ENTRIES - 1].id);
}

#[test]
fn confirmation_and_recovery_cannot_target_another_collection() {
    let first = tempdir().unwrap();
    let second = tempdir().unwrap();
    let foreign = tempdir().unwrap();
    let source = History::open(first.path(), profile()).unwrap();
    let original = source.snapshot().unwrap();
    let identity = source.identity();
    for (dir, profile) in [(&second, profile()), (&foreign, other())] {
        let mut dest = History::open(dir.path(), profile).unwrap();
        assert!(matches!(
            dest.clear(original.confirmation()),
            Err(ProfileMismatch)
        ));
        assert!(matches!(
            dest.remove(original.confirmation(), 0),
            Err(ProfileMismatch)
        ));
        assert_eq!(dest.snapshot().unwrap().revision, 0);
    }
    drop(source);
    assert!(matches!(
        History::open(first.path(), other()),
        Err(ProfileMismatch)
    ));
    assert!(matches!(
        History::reopen(second.path(), profile(), identity),
        Err(ProfileMismatch)
    ));
    let empty = tempdir().unwrap();
    assert!(matches!(
        History::reopen(empty.path(), profile(), identity),
        Err(RecoveryRequired)
    ));
    assert_eq!(empty.path().read_dir().unwrap().count(), 0);

    fs::copy(
        first.path().join("history.lock"),
        second.path().join("history.lock"),
    )
    .unwrap();
    assert!(matches!(
        History::open(second.path(), profile()),
        Err(ProfileMismatch)
    ));
}

#[test]
fn incomplete_unknown_and_damaged_stores_are_preserved() {
    for name in [
        "history.lock",
        "history.sqlite",
        "history.sqlite-journal",
        "unrelated",
    ] {
        let dir = tempdir().unwrap();
        let path = dir.path().join(name);
        fs::write(&path, "synthetic").unwrap();
        assert!(matches!(
            History::open(dir.path(), profile()),
            Err(RecoveryRequired)
        ));
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
        assert_eq!(fs::read(path).unwrap(), b"synthetic");
    }
    for sql in [
        "PRAGMA application_id=0",
        "PRAGMA user_version=2",
        "CREATE TRIGGER changed AFTER DELETE ON visits BEGIN DELETE FROM visits; END;",
        "UPDATE collection SET revision=revision+1",
        "UPDATE visits SET url='https://other.example.test/'",
        "DELETE FROM visits",
    ] {
        let dir = tempdir().unwrap();
        let mut store = History::open(dir.path(), profile()).unwrap();
        store.record_success(URL).unwrap();
        drop(store);
        let path = dir.path().join("history.sqlite");
        Connection::open(&path).unwrap().execute_batch(sql).unwrap();
        let before = fs::read(&path).unwrap();
        assert!(
            matches!(History::open(dir.path(), profile()), Err(RecoveryRequired)),
            "{sql}"
        );
        assert_eq!(fs::read(path).unwrap(), before);
    }
    let dir = tempdir().unwrap();
    drop(History::open(dir.path(), profile()).unwrap());
    assert!(Store::open(&dir, profile().get()).is_err());
    assert!(DesktopStore::open(&dir, profile().get()).is_err());
    assert!(ImportStore::open(&dir, profile().get()).is_err());
    assert!(!dir.path().join("profile.lock").exists());
    assert!(!dir.path().join("imports.lock").exists());
}

#[test]
fn truncated_edits_and_failed_commit_are_never_published() {
    let dir = tempdir().unwrap();
    let mut store = History::open(dir.path(), profile()).unwrap();
    let original = store.record_success(URL).unwrap();
    let long_url = format!("https://example.test/{}", "x".repeat(4050));
    store.db.execute_batch("PRAGMA max_page_count=1").unwrap();
    assert!(matches!(store.record_success(&long_url), Err(DiskFull)));
    assert!(store.snapshot().unwrap() == original);
    store
        .db
        .execute_batch(
            "CREATE TEMP TABLE parents (id INTEGER PRIMARY KEY);
             CREATE TEMP TABLE deferred (id REFERENCES parents(id) DEFERRABLE INITIALLY DEFERRED);
             CREATE TEMP TRIGGER fail_commit AFTER DELETE ON main.visits
             BEGIN INSERT INTO deferred VALUES (1); END;",
        )
        .unwrap();
    assert!(matches!(
        store.clear(original.confirmation()),
        Err(OutcomeUnknown)
    ));
    assert!(matches!(store.snapshot(), Err(OutcomeUnknown)));
    assert!(matches!(store.record_success(URL), Err(OutcomeUnknown)));
    let identity = store.identity();
    drop(store);
    let mut store = History::reopen(dir.path(), profile(), identity).unwrap();
    assert!(store.snapshot().unwrap() == original);
    assert!(
        store
            .clear(original.confirmation())
            .unwrap()
            .entries
            .is_empty()
    );
}

#[test]
fn writer_loss_preserves_the_desktop_and_resolves_visit_and_clear() {
    const MODE: &str = "RUSTRIVA_TEST_HISTORY_WRITER";
    if let Ok(mode) = env::var(MODE) {
        let opened = History::open(Path::new("."), profile());
        if mode == "locked" {
            assert!(matches!(opened, Err(ProfileInUse)));
            process::exit(70);
        }
        let mut store = opened.unwrap();
        let (action, cut) = mode.split_once('/').unwrap();
        store.interrupt = Some(match cut {
            "before" => Cut::BeforeCommit,
            "after" => Cut::AfterCommit,
            _ => panic!("Unknown interruption point"),
        });
        if action == "record" {
            store.record_success(URL).unwrap();
        } else {
            let confirmation = store.snapshot().unwrap().confirmation();
            store.clear(confirmation).unwrap();
        }
        panic!("Writer passed the interruption point");
    }
    let root = tempdir().unwrap();
    let old = root.path().join("Desktop-0.4");
    fs::create_dir(&old).unwrap();
    let mut book = Book::default();
    book.layouts[0].tabs[0].address = Some(URL.into());
    book.layouts[0].tabs[0].pinned = true;
    let mut graph = Desktop {
        revision: 0,
        high_water: 1,
        active: 1,
        windows: vec![(1, book)],
    };
    let mut prior = DesktopStore::open(&old, profile().get()).unwrap();
    prior.commit(1, &graph).unwrap();
    graph.revision = 1;
    drop(prior);
    let original = fs::read(old.join("profile.sqlite")).unwrap();
    for (mode, cut, count) in [
        ("record/before", Cut::BeforeCommit, 1),
        ("record/after", Cut::AfterCommit, 2),
        ("clear/before", Cut::BeforeCommit, 1),
        ("clear/after", Cut::AfterCommit, 0),
    ] {
        let dir = root.path().join(mode.replace('/', "-"));
        fs::create_dir(&dir).unwrap();
        let child = |mode: &str, expected: i32| {
            let output = process::Command::new(env::current_exe().unwrap())
                .args(["--exact", "history::tests::writer_loss_preserves_the_desktop_and_resolves_visit_and_clear"])
                .env(MODE, mode)
                .current_dir(&dir)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(expected));
        };
        let mut store = History::open(&dir, profile()).unwrap();
        let identity = store.identity();
        let first = store.record_success(URL).unwrap();
        child("locked", 70);
        drop(store);
        child(mode, cut as i32);
        let journal = dir.join("history.sqlite-journal");
        assert!(matches!(History::open(&dir, other()), Err(ProfileMismatch)));
        assert!(matches!(
            History::reopen(&dir, profile(), identity ^ 1),
            Err(ProfileMismatch)
        ));
        assert_eq!(
            journal.metadata().is_ok_and(|m| m.len() > 0),
            cut == Cut::BeforeCommit
        );
        let recovered = History::reopen(&dir, profile(), identity)
            .unwrap()
            .snapshot()
            .unwrap();
        assert_eq!(
            recovered.revision,
            if cut == Cut::BeforeCommit { 1 } else { 2 }
        );
        assert_eq!(recovered.entries.len(), count);
        if count > 0 {
            assert!(recovered.entries[0] == first.entries[0]);
        }
        if count == 2 {
            assert_ne!(recovered.entries[0].id, recovered.entries[1].id);
            assert_eq!(recovered.entries[1].url, URL);
        }
    }
    assert_eq!(fs::read(old.join("profile.sqlite")).unwrap(), original);
    assert!(
        DesktopStore::open(&old, profile().get())
            .unwrap()
            .load()
            .unwrap()
            == Some(graph)
    );
    root.close().unwrap();
}
