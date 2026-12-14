use super::*;
use crate::tests::Cut;
use rustriva_core::{Favorite, Group, Tab, TabLayout, WebAddress, Window, WorkspaceLabel};
use std::{env, fs, process};
use tempfile::tempdir;

const PROFILE: u128 = u128::MAX;
const DEST: u128 = u128::MAX - 1;

fn request(batch: u128, base: u64) -> ImportRequest {
    ImportRequest {
        profile: PROFILE,
        destination: DEST,
        source: 449,
        batch,
        base_revision: base,
        input_digest: [76; 32],
        fingerprint: [95; 32],
        allow_copy: false,
    }
}

fn graph(batch: u128) -> ImportGraph {
    let address = WebAddress::parse("https://example.test/").unwrap();
    let link = Favorite::Link {
        title: "Home".into(),
        address: address.clone(),
    };
    let favorites = [
        Favorite::Folder {
            title: "Bar".into(),
            children: vec![
                link.clone(),
                Favorite::Folder {
                    title: "Research".into(),
                    children: vec![link.clone(), link.clone()],
                },
                Favorite::Folder {
                    title: "Empty".into(),
                    children: vec![],
                },
            ],
        },
        link,
    ];
    let label = WorkspaceLabel {
        name: "Study".into(),
        color: "teal".into(),
    };
    let group = Group {
        id: 7,
        title: "Research".into(),
        color: "blue".into(),
        collapsed: false,
    };
    let tabs = vec![
        Tab {
            title: "Portal".into(),
            address: address.clone(),
            pinned: true,
            group: None,
        },
        Tab {
            title: "Exercises".into(),
            address,
            pinned: false,
            group: Some(7),
        },
    ];
    let layout = TabLayout {
        groups: vec![group],
        tabs,
        active_index: 1,
    };
    let windows = [
        Window {
            workspace: Some(label),
            layout: layout.clone(),
        },
        Window {
            workspace: None,
            layout,
        },
    ];
    ImportGraph::map(batch, Some(&favorites), Some(&windows), vec![vec![0, 1, 1]]).unwrap()
}

fn start(dir: &Path) -> ImportStore {
    ImportStore::open_bound(dir, PROFILE, DEST).unwrap()
}

#[test]
fn preview_and_reopen_bind_the_destination_and_retain_ordered_occurrences() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("imports");
    assert!(ImportStore::inspect(&path, PROFILE).unwrap().is_none());
    assert!(!path.exists());
    fs::create_dir(&path).unwrap();
    assert!(ImportStore::inspect(&path, PROFILE).unwrap().is_none());
    assert_eq!(path.read_dir().unwrap().count(), 0);
    let mut store = start(&path);
    let req = request(5, 0);
    let first = graph(req.batch);
    assert_eq!(store.identity(), DEST);
    assert!(matches!(
        ImportStore::open(&path, PROFILE),
        Err(Error::InUse)
    ));
    assert!(matches!(
        ImportStore::inspect(&path, PROFILE),
        Err(Error::InUse)
    ));
    let receipt = store.apply(&req, &first).unwrap();
    assert_eq!(
        receipt.counts,
        Counts {
            folders: 3,
            favorites: 4,
            skipped_links: 1,
            layouts: 2,
            groups: 2,
            tabs: 4,
            pinned: 2
        }
    );
    assert_eq!(receipt.profile, PROFILE);
    assert_eq!(receipt.destination, DEST);
    drop(store);
    assert!(matches!(
        ImportStore::open_bound(&path, PROFILE, DEST - 1),
        Err(Error::ProfileMismatch)
    ));
    assert!(matches!(
        ImportStore::inspect(&path, 1),
        Err(Error::ProfileMismatch)
    ));
    let before = fs::read(path.join("imports.sqlite")).unwrap();
    let mut read = ImportStore::inspect(&path, PROFILE).unwrap().unwrap();
    assert_eq!(read.revision(), Ok(1));
    assert_eq!(read.history(), Ok(vec![receipt]));
    let recovered = read.get(5).unwrap().unwrap();
    assert_eq!(first, recovered);
    assert_ne!(recovered.tabs[0].id, recovered.tabs[2].id);
    assert_ne!(recovered.groups[0].id, recovered.groups[1].id);
    assert_eq!(read.undo(5, 1), Err(Error::Invalid));
    assert_eq!(read.apply(&req, &first), Err(Error::Invalid));
    assert_eq!(read.has_copy(req.source, req.input_digest), Ok(true));
    drop(read);
    assert!(fs::read(path.join("imports.sqlite")).unwrap() == before);
}

#[test]
fn changed_plan_profile_choices_or_graph_never_replay_a_receipt() {
    let dir = tempdir().unwrap();
    let mut store = start(dir.path());
    let req = request(5, 0);
    let first = graph(5);
    assert_eq!(store.apply(&request(5, 1), &first), Err(Error::Stale));
    for skipped in [vec![], vec![vec![0]]] {
        let empty = ImportGraph::map(5, Some(&[]), None, skipped).unwrap();
        assert_eq!(store.apply(&req, &empty), Err(Error::Invalid));
    }
    let mut inconsistent = first.clone();
    inconsistent.tabs[0].group = Some(inconsistent.groups[1].id);
    assert_eq!(store.apply(&req, &inconsistent), Err(Error::Invalid));
    assert_eq!(store.revision(), Ok(0));
    let saved = store.apply(&req, &first).unwrap();
    for change in [
        ImportRequest { profile: 1, ..req },
        ImportRequest {
            destination: 99,
            ..req
        },
        ImportRequest { source: 74, ..req },
        ImportRequest {
            base_revision: 1,
            ..req
        },
        ImportRequest {
            fingerprint: [0; 32],
            ..req
        },
        ImportRequest {
            input_digest: [9; 32],
            ..req
        },
        ImportRequest {
            allow_copy: true,
            ..req
        },
    ] {
        assert!(store.lookup(&change).is_err());
        assert!(store.apply(&change, &first).is_err());
    }
    let mut different = first.clone();
    different.tabs[2].title = "title-canary".into();
    let refusal = store.apply(&req, &different).unwrap_err();
    assert_eq!(refusal, Error::Conflict { affected: 1 });
    assert!(!refusal.to_string().contains("title-canary"));
    assert_eq!(
        store.apply(&request(6, 1), &graph(6)),
        Err(Error::CopyRequired)
    );
    assert_eq!(store.revision(), Ok(1));
    assert_eq!(store.history(), Ok(vec![saved]));
    assert_eq!(store.get(5), Ok(Some(first)));
}

#[test]
fn undo_only_its_own_unchanged_batch_and_keep_user_edits() {
    let dir = tempdir().unwrap();
    let mut store = start(dir.path());
    let req = request(1, 0);
    let first = graph(1);
    let receipt = store.apply(&req, &first).unwrap();
    let copy = ImportRequest {
        allow_copy: true,
        ..request(2, 1)
    };
    let second = graph(2);
    let saved_copy = store.apply(&copy, &second).unwrap();
    assert_ne!(first.tabs[0].id, second.tabs[0].id);
    let id = second.favorites[2].id;
    let workspace = second.layouts[0].workspace.as_ref().unwrap().id;
    assert_eq!(store.rename(2, id, "Updated".into(), 2), Ok(3));
    assert_eq!(store.rename(2, workspace, "Updated".into(), 3), Ok(4));
    assert_eq!(store.rename(2, id, "Research".into(), 4), Ok(5));
    assert_eq!(store.record_dependency(2, second.tabs[0].id, 5), Ok(6));
    let mut edited = second.clone();
    edited.rename(workspace, "Updated".into()).unwrap();
    assert_eq!(store.apply(&copy, &second), Ok(saved_copy));
    assert_eq!(store.undo(2, 6), Err(Error::Conflict { affected: 3 }));
    assert_eq!(store.get(2), Ok(Some(edited.clone())));
    assert_eq!(store.undo(1, 2), Err(Error::Stale));
    let undone = store.undo(1, 6).unwrap();
    assert_eq!(
        undone,
        ImportReceipt {
            undone_at: Some(7),
            ..receipt
        }
    );
    drop(store);
    let mut reopened = start(dir.path());
    assert_eq!(reopened.undo(1, 6), Ok(undone));
    assert_eq!(reopened.apply(&req, &first), Ok(undone));
    assert_eq!(reopened.lookup(&req), Ok(Some(undone)));
    assert_eq!(reopened.revision(), Ok(7));
    assert_eq!(reopened.history(), Ok(vec![saved_copy, undone]));
    assert_eq!(reopened.get(1), Ok(None));
    assert_eq!(reopened.get(2), Ok(Some(edited)));
    assert_eq!(reopened.undo(2, 7), Err(Error::Conflict { affected: 3 }));
}

#[test]
fn dependency_alone_blocks_undo_and_an_undone_copy_does_not_count_as_active() {
    let dir = tempdir().unwrap();
    let mut store = start(dir.path());
    let req = request(1, 0);
    store.apply(&req, &graph(1)).unwrap();
    store.undo(1, 1).unwrap();
    assert_eq!(store.has_copy(req.source, req.input_digest), Ok(false));
    let next = graph(2);
    store.apply(&request(2, 2), &next).unwrap();
    assert_eq!(
        store.record_dependency(2, graph(1).tabs[0].id, 3),
        Err(Error::Invalid)
    );
    assert_eq!(store.record_dependency(2, next.tabs[1].id, 3), Ok(4));
    drop(store);
    let mut store = start(dir.path());
    assert_eq!(store.undo(2, 4), Err(Error::Conflict { affected: 1 }));
    assert_eq!(store.get(2), Ok(Some(next)));
}

#[test]
fn crash_recovery_for_apply_and_undo() {
    const CHILD: &str = "RUSTRIVA_LEDGER_TEST_CUT";
    if let Ok(mode) = env::var(CHILD) {
        let mut writer = start(Path::new("."));
        writer.interrupt = Some(if mode.ends_with("before") {
            Cut::BeforeCommit
        } else {
            Cut::AfterCommit
        });
        if mode.starts_with("apply") {
            writer.apply(&request(1, 0), &graph(1)).unwrap();
        } else {
            writer.undo(1, 1).unwrap();
        }
        panic!("writer did not stop");
    }
    for op in ["apply", "undo"] {
        for (stage, cut) in [("before", Cut::BeforeCommit), ("after", Cut::AfterCommit)] {
            let dir = tempdir().unwrap();
            let req = request(1, 0);
            let graph = graph(1);
            let mut store = start(dir.path());
            if op == "undo" {
                store.apply(&req, &graph).unwrap();
            }
            drop(store);
            let child = process::Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "import::tests::crash_recovery_for_apply_and_undo",
                ])
                .current_dir(dir.path())
                .env(CHILD, format!("{op}-{stage}"))
                .output()
                .unwrap();
            assert_eq!(child.status.code(), Some(cut as i32));
            let mut restored = start(dir.path());
            let revision = u64::from(op == "undo") + u64::from(stage == "after");
            assert_eq!(restored.revision(), Ok(revision));
            assert_eq!(
                restored.get(1),
                Ok((revision == 1).then_some(graph.clone()))
            );
            if op == "apply" {
                assert_eq!(restored.lookup(&req).unwrap().is_some(), revision == 1);
                let receipt = restored.apply(&req, &graph).unwrap();
                restored
                    .rename(1, graph.tabs[0].id, "Later".into(), 1)
                    .unwrap();
                drop(restored);
                let mut second = start(dir.path());
                assert_eq!(second.apply(&req, &graph), Ok(receipt));
                assert_eq!(second.revision(), Ok(2));
                assert_eq!(second.get(1).unwrap().unwrap().tabs[0].title, "Later");
            } else {
                let receipt = restored.undo(1, 1).unwrap();
                assert_eq!(receipt.undone_at, Some(2));
                assert_eq!(restored.apply(&req, &graph), Ok(receipt));
                assert_eq!(restored.revision(), Ok(2));
                assert_eq!(restored.get(1), Ok(None));
            }
        }
    }
}

#[test]
fn another_profile_or_missing_ledger_is_never_replaced() {
    let dir = tempdir().unwrap();
    let ordinary = dir.path().join("ordinary");
    fs::create_dir(&ordinary).unwrap();
    let file = ordinary.join("profile.sqlite");
    fs::write(&file, b"canary").unwrap();
    assert!(ImportStore::open(&ordinary, PROFILE).is_err());
    assert_eq!(ordinary.read_dir().unwrap().count(), 1);
    assert!(fs::read(file).unwrap() == b"canary");
    let dest = dir.path().join("import");
    let store = ImportStore::open(&dest, PROFILE).unwrap();
    assert_ne!(store.identity(), 0);
    drop(store);
    for schema in [crate::Schema::Opaque, crate::Schema::Profile] {
        assert!(matches!(
            crate::Store::open_schema(&dest, PROFILE, schema),
            Err(crate::StoreError::RecoveryRequired)
        ));
    }
    assert!(!dest.join("profile.lock").exists());
    assert!(!dest.join("profile.sqlite").exists());
    fs::remove_file(dest.join("imports.sqlite")).unwrap();
    assert!(matches!(
        crate::Store::open(&dest, PROFILE),
        Err(crate::StoreError::RecoveryRequired)
    ));
    assert!(!dest.join("profile.lock").exists());
    assert!(matches!(
        ImportStore::open(&dest, PROFILE),
        Err(Error::RecoveryRequired)
    ));
    assert!(!dest.join("imports.sqlite").exists());
}

#[test]
#[cfg(unix)]
fn allow_an_alias_above_the_destination_but_never_a_link_in_it() {
    let root = tempdir().unwrap();
    let parent = root.path().join("real");
    let alias = root.path().join("alias");
    fs::create_dir(&parent).unwrap();
    std::os::unix::fs::symlink(&parent, &alias).unwrap();
    let path = alias.join("imports");
    let mut store = start(&path);
    store.apply(&request(1, 0), &graph(1)).unwrap();
    drop(store);
    assert_eq!(start(&parent.join("imports")).revision(), Ok(1));
    let file = path.join("imports.sqlite");
    let moved = root.path().join("other.sqlite");
    fs::rename(&file, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &file).unwrap();
    assert!(matches!(
        ImportStore::open(&path, PROFILE),
        Err(Error::RecoveryRequired)
    ));
}

#[test]
fn failed_write_rolls_back_and_unknown_commit_requires_reopen() {
    let dir = tempdir().unwrap();
    let mut store = start(dir.path());
    let req = request(1, 0);
    let mut large = graph(1);
    large.tabs[0].title = "x".repeat(16_384);
    store
        .db
        .execute_batch("PRAGMA max_page_count = 1;")
        .unwrap();
    assert_eq!(store.apply(&req, &large), Err(Error::DiskFull));
    assert_eq!(store.revision(), Ok(0));
    assert_eq!(store.lookup(&req), Ok(None));
    drop(store);
    let mut store = start(dir.path());
    // The trigger adds a reference whose foreign key is checked only at
    // COMMIT. The connection must stop accepting requests until reopened.
    store
        .db
        .execute_batch(
            "CREATE TEMP TRIGGER fail_commit AFTER INSERT ON changes WHEN NEW.kind = 'apply' BEGIN
           INSERT INTO changes VALUES (10,NEW.batch,'depend',zeroblob(16),NEW.digest);
         END;",
        )
        .unwrap();
    assert_eq!(store.apply(&req, &graph(1)), Err(Error::RecoveryRequired));
    assert_eq!(store.revision(), Err(Error::RecoveryRequired));
    assert_eq!(store.lookup(&req), Err(Error::RecoveryRequired));
    assert_eq!(store.apply(&req, &graph(1)), Err(Error::RecoveryRequired));
    drop(store);
    let store = start(dir.path());
    assert_eq!(store.revision(), Ok(0));
    assert_eq!(store.lookup(&req), Ok(None));
    assert_eq!(store.get(1), Ok(None));
}

#[test]
fn invalid_receipts_order_and_foreign_key_damage_stop_reopen() {
    for sql in [
        "UPDATE batches SET fingerprint = zeroblob(32)",
        "UPDATE batches SET counts = x'00'",
        "UPDATE objects SET path=x'ff' WHERE kind=0 AND position=0",
        "UPDATE objects SET payload=x'00' WHERE kind=1 AND position=1",
        "DELETE FROM changes",
        "UPDATE objects SET owner=NULL WHERE kind=3 AND position=1",
        "UPDATE changes SET digest=zeroblob(32)",
        "PRAGMA user_version=9",
    ] {
        let dir = tempdir().unwrap();
        let mut store = start(dir.path());
        store.apply(&request(1, 0), &graph(1)).unwrap();
        store.db.execute_batch(sql).unwrap();
        drop(store);
        assert!(matches!(
            ImportStore::open(&dir, PROFILE),
            Err(Error::RecoveryRequired)
        ));
    }
}
