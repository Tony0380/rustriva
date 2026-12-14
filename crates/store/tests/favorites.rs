use rusqlite::Connection;
use rustriva_store::{
    DesktopStore, Store, StoreError::*, favorites::Favorites, import::ImportStore,
};
use std::fs;
use tempfile::tempdir;

const PROFILE: u128 = u128::MAX;
const URL: &str = "https://example.test/duplicate";

#[test]
fn duplicates_keep_their_own_ids_titles_and_insertion_order() {
    let dir = tempdir().unwrap();
    let mut store = Favorites::open(dir.path(), PROFILE).unwrap();
    let empty = store.snapshot().unwrap();
    assert_eq!(empty.revision, 0);
    assert!(empty.entries.is_empty());
    let first = store.add(0, "Città", URL).unwrap().entries[0].clone();
    let pair = store.add(1, "Città", URL).unwrap();
    assert_eq!(pair.entries.len(), 2);
    let second = pair.entries[1].id;
    assert!(first.id > 0 && first.id < second && second < (1 << 53));
    let edited = store.rename(2, second, "Portal").unwrap();
    assert_eq!(edited.revision, 3);
    assert!(edited.entries[0] == first);
    assert_eq!(edited.entries[1].id, second);
    assert_eq!(edited.entries[1].title, "Portal");
    assert_eq!(edited.entries[1].url, URL);
    drop(store);
    let mut store = Favorites::open(dir.path(), PROFILE).unwrap();
    assert!(store.snapshot().unwrap() == edited);
    assert!(matches!(store.remove(2, first.id), Err(Conflict(3))));
    assert!(matches!(store.rename(1, second, "Stale"), Err(Conflict(3))));
    assert!(matches!(store.add(2, "Stale", URL), Err(Conflict(3))));
    let removed = store.remove(3, second).unwrap();
    assert_eq!(removed.revision, 4);
    assert!(removed.entries == [first.clone()]);
    drop(store);
    let mut store = Favorites::open(dir.path(), PROFILE).unwrap();
    assert!(store.snapshot().unwrap() == removed);
    let added = store.add(4, "Portal", URL).unwrap();
    assert!(added.entries[0] == first);
    assert_ne!(added.entries[1].id, second);
    assert!(matches!(store.remove(5, second), Err(InvalidId)));
    assert!(matches!(store.rename(5, second, "Retired"), Err(InvalidId)));
    assert!(store.snapshot().unwrap() == added);
}

#[test]
fn input_is_bounded_and_invalid_edits_leave_no_changes_or_sensitive_errors() {
    let dir = tempdir().unwrap();
    let mut store = Favorites::open(dir.path(), PROFILE).unwrap();
    let value = store.add(0, "Città", "https://EXAMPLE.test").unwrap();
    let entry = &value.entries[0];
    assert_eq!(entry.url, "https://example.test/");
    for title in [
        "",
        " ",
        " padded",
        "padded ",
        "control\n",
        &"🏡".repeat(257),
    ] {
        assert!(matches!(store.add(1, title, URL), Err(InvalidChange)));
        assert!(matches!(
            store.rename(1, entry.id, title),
            Err(InvalidChange)
        ));
    }
    for url in [
        "https://canary:private@example.test/",
        "file:///canary",
        "data:,canary",
        "javascript:canary()",
        "https://example.test/canary\n",
        &format!("https://example.test/{}", "u".repeat(4096)),
        &format!("https://example.test/{}", "é".repeat(1024)),
    ] {
        let error = store.add(1, "Canary", url).err().unwrap();
        assert_eq!(error.to_string(), "InvalidChange");
    }
    assert!(store.snapshot().unwrap() == value);
}

#[test]
fn capacity_exhaustion_and_removal_survive_reopen() {
    let dir = tempdir().unwrap();
    let mut store = Favorites::open(dir.path(), PROFILE).unwrap();
    for revision in 0..256 {
        store.add(revision, "Portal", URL).unwrap();
    }
    assert!(matches!(
        store.add(256, "Overflow", URL),
        Err(InvalidChange)
    ));
    drop(store);
    let mut store = Favorites::open(dir.path(), PROFILE).unwrap();
    let all = store.snapshot().unwrap();
    assert_eq!(all.entries.len(), 256);
    let removed = store.remove(256, all.entries[10].id).unwrap();
    assert_eq!(removed.entries.len(), 255);
    assert_eq!(store.add(257, "Restored", URL).unwrap().entries.len(), 256);
}

#[test]
fn foreign_collections_and_ids_cannot_overwrite_the_target() {
    let dir = tempdir().unwrap();
    let other = tempdir().unwrap();
    assert!(matches!(Favorites::open(dir.path(), 0), Err(InvalidId)));
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    let mut a = Favorites::open(dir.path(), PROFILE).unwrap();
    let identity = a.identity();
    let mut b = Favorites::open(other.path(), 2).unwrap();
    let first = a.add(0, "Portal", URL).unwrap();
    let second = b.add(0, "Portal", URL).unwrap();
    let id = first.entries[0].id;
    assert!(matches!(b.remove(1, id), Err(InvalidId)));
    assert!(matches!(b.rename(1, id, "Foreign"), Err(InvalidId)));
    assert!(b.snapshot().unwrap() == second);
    drop(a);
    drop(b);
    assert!(matches!(
        Favorites::open(dir.path(), 2),
        Err(ProfileMismatch)
    ));
    assert!(
        Favorites::open(dir.path(), PROFILE)
            .unwrap()
            .snapshot()
            .unwrap()
            == first
    );
    let replacement = tempdir().unwrap();
    assert!(matches!(
        Favorites::reopen(replacement.path(), PROFILE, identity),
        Err(RecoveryRequired)
    ));
    assert_eq!(replacement.path().read_dir().unwrap().count(), 0);
    drop(Favorites::open(replacement.path(), PROFILE).unwrap());
    assert!(matches!(
        Favorites::reopen(replacement.path(), PROFILE, identity),
        Err(ProfileMismatch)
    ));
    fs::copy(
        dir.path().join("favorites.lock"),
        replacement.path().join("favorites.lock"),
    )
    .unwrap();
    assert!(matches!(
        Favorites::open(replacement.path(), PROFILE),
        Err(ProfileMismatch)
    ));
}

#[test]
fn old_readers_partial_stores_and_unrelated_files_fail_closed() {
    let dir = tempdir().unwrap();
    drop(Favorites::open(dir.path(), PROFILE).unwrap());
    assert!(DesktopStore::open(&dir, PROFILE).is_err());
    assert!(ImportStore::open(&dir, PROFILE).is_err());
    assert!(Store::open(&dir, PROFILE).is_err());
    assert!(!dir.path().join("profile.lock").exists());
    assert!(!dir.path().join("imports.lock").exists());
    let old = tempdir().unwrap();
    drop(DesktopStore::open(&old, PROFILE).unwrap());
    assert!(matches!(
        Favorites::open(old.path(), PROFILE),
        Err(RecoveryRequired)
    ));
    assert!(!old.path().join("favorites.lock").exists());
    for name in [
        "favorites.sqlite",
        "favorites.lock",
        "favorites.sqlite-journal",
        "canary",
    ] {
        let incomplete = tempdir().unwrap();
        let path = incomplete.path().join(name);
        fs::write(&path, "synthetic").unwrap();
        assert!(matches!(
            Favorites::open(incomplete.path(), PROFILE),
            Err(RecoveryRequired)
        ));
        assert_eq!(incomplete.path().read_dir().unwrap().count(), 1);
        assert_eq!(fs::read(path).unwrap(), b"synthetic");
    }
}

#[test]
fn newer_version_and_bad_data_are_preserved_for_recovery() {
    for sql in [
        "PRAGMA user_version=2",
        "PRAGMA application_id=0",
        "CREATE TRIGGER changed AFTER UPDATE ON favorites BEGIN DELETE FROM favorites; END;",
        "UPDATE collection SET revision=revision+1",
        "UPDATE collection SET digest=zeroblob(32)",
        "UPDATE favorites SET title='Other'",
        "UPDATE favorites SET url='https://other.example.test/'",
        "DELETE FROM favorites",
    ] {
        let dir = tempdir().unwrap();
        let mut writer = Favorites::open(dir.path(), PROFILE).unwrap();
        writer.add(0, "First", URL).unwrap();
        drop(writer);
        let path = dir.path().join("favorites.sqlite");
        Connection::open(&path).unwrap().execute_batch(sql).unwrap();
        let before = fs::read(&path).unwrap();
        assert!(
            matches!(Favorites::open(dir.path(), PROFILE), Err(RecoveryRequired)),
            "{sql}"
        );
        assert!(fs::read(path).unwrap() == before);
    }
}
