//! Simulate 0.4 rollback with the unchanged desktop and import APIs.
//! Only the 0.5 side of the exercise opens the new Favorites directory.
use rustriva_store::{Book, Desktop, DesktopStore, StoreError, favorites::Favorites};
use rustriva_transfer::{Destination, Error, Plan, Policy, Receipt, Status};
use std::{collections::BTreeMap, env, fs, path::Path, process};
use tempfile::tempdir;

const HTML: &[u8] = include_bytes!("../../../fixtures/favorites.html");
const SESSION: &[u8] = include_bytes!("../../../fixtures/session-v1.json");

fn review(dest: &Destination) -> Plan {
    dest.plan(Some(HTML), Some(SESSION), Policy::default())
        .unwrap()
}

fn confirm(dest: &mut Destination, plan: &Plan) -> Result<Receipt, Error> {
    dest.apply(
        plan,
        plan.fingerprint(),
        plan.duplicate(),
        Policy::default(),
    )
}

// Include the marker and any journal. Never dump a database on mismatch.
fn files(path: &Path) -> BTreeMap<String, Vec<u8>> {
    fs::read_dir(path)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (
                entry.file_name().into_string().unwrap(),
                fs::read(entry.path()).unwrap(),
            )
        })
        .collect()
}

fn save_desktop(path: &Path) -> (u128, Desktop) {
    fs::create_dir_all(path).unwrap();
    let mut store = DesktopStore::open(path, 1).unwrap();
    let mut saved = Desktop {
        revision: 0,
        active: 1,
        high_water: 1,
        windows: vec![(1, Book::default())],
    };
    saved.revision = store.commit(1, &saved).unwrap().receipt().revision;
    (store.identity(), saved)
}

fn check_local_retry(path: &Path) {
    let mut local = Favorites::open(path, 1).unwrap();
    let snapshot = local.snapshot().unwrap();
    assert_eq!(snapshot.revision, 1);
    assert_eq!(snapshot.entries.len(), 1);
    assert_eq!(snapshot.entries[0].title, "Local");
    assert_eq!(snapshot.entries[0].url, "https://example.org/");
    assert!(matches!(
        local.add(0, "Local", "https://example.org/"),
        Err(StoreError::Conflict(1))
    ));
    assert!(local.snapshot().unwrap() == snapshot);
}

#[test]
fn interrupted_upgrade_preserves_edits_and_replay_across_rollback() {
    const CHILD: &str = "RUSTRIVA_TEST_UPGRADE_CHILD";
    const CUT: i32 = 73;
    if env::var_os(CHILD).is_some() {
        let desktop = DesktopStore::open("Desktop-0.4", 1).unwrap();
        assert_eq!(desktop.load().unwrap().unwrap().revision, 1);
        let imports = Destination::open("Imports", 1).unwrap();
        assert_eq!(imports.status().unwrap().revision, 4);
        let path = Path::new("Favorites");
        fs::create_dir(path).unwrap();
        let mut favorites = Favorites::open(path, 1).unwrap();
        assert!(favorites.snapshot().unwrap().entries.is_empty());
        favorites.add(0, "Local", "https://example.org/").unwrap();
        // Lose the response with all three handles still open.
        process::exit(CUT);
    }

    let root = tempdir().unwrap();
    let first = root.path().join("Preview-0.2");
    let second = root.path().join("Preview-0.4-Profile-2");
    let desktop = first.join("Desktop-0.4");
    let imports = first.join("Imports");
    let favorites = first.join("Favorites");
    let other = second.join("Imports");
    let (identity, saved) = save_desktop(&desktop);

    let mut prior = Destination::open(&imports, 1).unwrap();
    let original = review(&prior);
    let active = confirm(&mut prior, &original).unwrap();
    let copy = review(&prior);
    assert!(copy.duplicate());
    let duplicate = confirm(&mut prior, &copy).unwrap();
    let undone = prior.undo(duplicate.batch, 2).unwrap();
    assert_eq!(undone.undone_at, Some(3));
    let mut expected = prior.read(active.batch).unwrap().unwrap();
    assert_eq!(expected.favorites[1].url, expected.favorites[4].url);
    assert_ne!(expected.favorites[1].id, expected.favorites[4].id);
    assert_eq!(expected.tabs[0].url, expected.tabs[3].url);
    assert_ne!(expected.tabs[0].id, expected.tabs[3].id);
    let nested = &mut expected.favorites[4];
    nested.title = "Study home".into();
    assert_eq!(
        prior.rename(active.batch, nested.id, nested.title.clone(), 3),
        Ok(4)
    );
    let pending = review(&prior);
    drop(prior);

    let mut control = Destination::open(&other, 2).unwrap();
    let independent = review(&control);
    let receipt = confirm(&mut control, &independent).unwrap();
    assert_ne!(receipt.destination, active.destination);
    drop(control);
    let desktop_before = files(&desktop);
    assert_eq!(
        &desktop_before["profile.sqlite"][60..64],
        &3_u32.to_be_bytes()
    );
    assert_eq!(&desktop_before["profile.sqlite"][68..72], b"RVDS");
    let imports_before = files(&imports);
    let other_before = files(&other);
    let child = process::Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "interrupted_upgrade_preserves_edits_and_replay_across_rollback",
        ])
        .current_dir(&first)
        .env(CHILD, "1")
        .output()
        .unwrap();
    assert_eq!(child.status.code(), Some(CUT));
    assert!(files(&desktop) == desktop_before);
    assert!(files(&imports) == imports_before);
    assert!(files(&other) == other_before);
    let local_before = files(&favorites);

    // Simulated rollback. The previous API can still read and edit its data.
    let store = DesktopStore::reopen(&desktop, 1, identity).unwrap();
    assert!(store.load().unwrap() == Some(saved));
    drop(store);
    let mut prior = Destination::open(&imports, 1).unwrap();
    assert_eq!(prior.history().unwrap(), [undone, active]);
    assert_eq!(prior.read(active.batch).unwrap().as_ref(), Some(&expected));
    assert_eq!(prior.read(undone.batch), Ok(None));
    let portal = &mut expected.tabs[3];
    portal.title = "Second portal".into();
    assert_eq!(
        prior.rename(active.batch, portal.id, portal.title.clone(), 4),
        Ok(5)
    );
    drop(prior);
    assert!(files(&favorites) == local_before);
    let edited = files(&imports);

    // Retry from the surviving caller. Reopen the local collection separately.
    check_local_retry(&favorites);
    let mut current = Destination::open(&imports, 1).unwrap();
    assert_eq!(confirm(&mut current, &pending), Err(Error::Stale));
    assert_eq!(confirm(&mut current, &original), Ok(active));
    assert_eq!(confirm(&mut current, &copy), Ok(undone));
    assert_eq!(current.undo(duplicate.batch, 2), Ok(undone));
    assert_eq!(
        current.undo(active.batch, 5),
        Err(Error::Conflict { affected: 2 })
    );
    assert_eq!(current.history().unwrap(), [undone, active]);
    assert_eq!(current.read(undone.batch), Ok(None));
    assert_eq!(current.read(active.batch), Ok(Some(expected)));
    drop(current);
    assert_eq!(
        Destination::status_at(&imports, 1),
        Ok(Status {
            revision: 5,
            latest: Some(active),
            active_batches: 1,
            counts: active.counts,
        })
    );
    assert_eq!(
        Destination::status_at(&imports, 2),
        Err(Error::ProfileMismatch)
    );
    assert!(files(&imports) == edited);
    assert!(files(&desktop) == desktop_before);
    let mut control = Destination::open(&other, 2).unwrap();
    assert_eq!(
        confirm(&mut control, &original),
        Err(Error::ProfileMismatch)
    );
    assert_eq!(control.read(active.batch), Ok(None));
    assert_eq!(
        control.undo(active.batch, receipt.revision),
        Err(Error::Invalid)
    );
    assert_eq!(control.history().unwrap(), [receipt]);
    control.verify(&independent).unwrap();
    drop(control);
    assert!(files(&other) == other_before);
    assert!(!second.join("Favorites").exists());
    root.close().unwrap();
}

#[test]
fn partial_favorites_setup_never_claims_the_import_ledger_or_its_approval() {
    let root = tempdir().unwrap();
    let imports = root.path().join("Imports");
    let favorites = root.path().join("Favorites");
    let mut prior = Destination::open(&imports, 1).unwrap();
    let original = review(&prior);
    let receipt = confirm(&mut prior, &original).unwrap();
    let pending = review(&prior);
    drop(prior);
    let before = files(&imports);

    // Fail between creating the new writer lock and creating the database.
    fs::create_dir(&favorites).unwrap();
    fs::File::create_new(favorites.join("favorites.lock")).unwrap();
    let partial = files(&favorites);
    for path in [&favorites, &imports] {
        assert!(matches!(
            Favorites::open(path, 1),
            Err(StoreError::RecoveryRequired)
        ));
    }
    assert!(matches!(
        Destination::open(&favorites, 1),
        Err(Error::RecoveryRequired)
    ));
    assert!(files(&favorites) == partial);
    assert!(files(&imports) == before);

    let mut prior = Destination::open(&imports, 1).unwrap();
    prior.verify(&original).unwrap();
    assert_eq!(confirm(&mut prior, &original), Ok(receipt));
    assert_eq!(
        prior.apply(&pending, pending.fingerprint(), false, Policy::default()),
        Err(Error::CopyRequired)
    );
    assert_eq!(prior.history().unwrap(), [receipt]);
    drop(prior);
    assert!(files(&imports) == before);
    root.close().unwrap();
}

#[test]
fn newer_and_corrupt_ledgers_are_refused_in_place() {
    let root = tempdir().unwrap();
    let path = root.path().join("Imports");
    let mut prior = Destination::open(&path, 1).unwrap();
    let plan = review(&prior);
    let receipt = confirm(&mut prior, &plan).unwrap();
    drop(prior);
    let original = files(&path);
    let database = &original["imports.sqlite"];
    // Pin the SQLite header fields for the prior ledger format.
    assert_eq!(&database[..16], b"SQLite format 3\0");
    assert_eq!(&database[60..64], &1_u32.to_be_bytes());
    assert_eq!(&database[68..72], b"RVIM");
    for variant in ["newer", "damaged"] {
        let candidate = root.path().join(variant);
        fs::create_dir(&candidate).unwrap();
        let mut bytes = database.clone();
        if variant == "newer" {
            bytes[60..64].copy_from_slice(&2_u32.to_be_bytes());
        } else {
            // Corrupt a stored title while leaving SQLite and the JSON valid.
            let title = b"Lectures";
            let position = bytes.windows(title.len()).position(|s| s == title).unwrap();
            bytes[position] = b'M';
        }
        fs::write(candidate.join("imports.sqlite"), bytes).unwrap();
        fs::write(candidate.join("imports.lock"), &original["imports.lock"]).unwrap();
        let before = files(&candidate);
        assert_eq!(
            Destination::status_at(&candidate, 1),
            Err(Error::RecoveryRequired)
        );
        assert_eq!(
            Destination::preview_at(&candidate, 1, Some(HTML), None, Policy::default())
                .unwrap_err(),
            Error::RecoveryRequired
        );
        assert!(matches!(
            Destination::open(&candidate, 1),
            Err(Error::RecoveryRequired)
        ));
        assert!(files(&candidate) == before);
    }
    let prior = Destination::open(&path, 1).unwrap();
    prior.verify(&plan).unwrap();
    assert_eq!(prior.history().unwrap(), [receipt]);
    drop(prior);
    assert!(files(&path) == original);
    root.close().unwrap();
}
