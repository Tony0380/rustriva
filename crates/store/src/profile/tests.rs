use super::*;
use crate::tests::Cut;
use rustriva_core::{
    WebAddress, WorkspaceLabel,
    bindings::Bindings,
    identity::{
        GroupId, HostSessionId, IntentId, LayoutRef, PrivateSessionId, Scope, SlotId, TabId,
        WorkspaceId,
    },
    intents::{GroupAction, MoveRequest},
    reducer::{Group, Layout, Tab, Workspace},
};
use sha2::{Digest, Sha256};
use std::{env, fs, process};
use tempfile::tempdir;

fn profile() -> ProfileId {
    ProfileId::new(u128::MAX).unwrap()
}

fn intent(revision: u64, command: Command) -> ProfileIntent {
    ProfileIntent {
        key: IntentKey {
            profile: profile(),
            id: IntentId::new(u128::from(revision)).unwrap(),
        },
        expected_revision: revision - 1,
        command,
    }
}

fn workspace(id: u128) -> Workspace {
    Workspace {
        id: WorkspaceId::new(id).unwrap(),
        label: WorkspaceLabel {
            name: "Study".into(),
            color: "red".into(),
        },
    }
}

#[test]
fn empty_graph_and_first_commit() {
    let dir = tempdir().unwrap();
    let mut store = ProfileStore::open(&dir, profile()).unwrap();
    let mut live = store.load(profile()).unwrap().graph;
    assert_eq!(live.snapshot().revision, 0);
    let request = intent(1, Command::Create(workspace(1)));
    store.commit(&mut live, &request, None).unwrap();
    drop(store);
    let store = ProfileStore::open(&dir, profile()).unwrap();
    assert!(store.load(profile()).unwrap().graph.snapshot() == live.snapshot());
    assert_eq!(store.lookup(&request).unwrap().unwrap().revision, 1);
}

const PIN: u128 = 1;
const A: u128 = 2;
const B: u128 = (1 << 64) + A;
const C: u128 = 3;
const D: u128 = 4;
const CHILD: &str = "RUSTRIVA_PROFILE_CHILD";

fn target(id: u128) -> LayoutRef {
    LayoutRef {
        scope: Scope::Profile(profile()),
        layout: LayoutId::new(id).unwrap(),
        workspace: WorkspaceId::new(1),
    }
}

fn layout(id: u128, order: &[u128], selected: u128) -> Layout {
    let group = GroupId::new(1).unwrap();
    Layout {
        target: target(id),
        selected: TabId::new(selected),
        tabs: order
            .iter()
            .map(|&id| Tab {
                id: TabId::new(id).unwrap(),
                address: matches!(id, A | B)
                    .then(|| WebAddress::parse("https://example.test/").unwrap()),
                title: "Portal".into(),
                pinned: id == PIN,
                group: matches!(id, A | B).then_some(group),
            })
            .collect(),
        groups: if order.contains(&A) {
            vec![Group {
                id: group,
                title: "Lab notes".into(),
                color: "blue".into(),
                collapsed: true,
            }]
        } else {
            Vec::new()
        },
    }
}

fn seed(dir: &Path) -> (ProfileStore, Graph) {
    let mut store = ProfileStore::open(dir, profile()).unwrap();
    let mut live = store.load(profile()).unwrap().graph;
    for req in [
        intent(1, Command::Create(workspace(1))),
        intent(2, Command::Create(workspace(2))),
        intent(
            3,
            Command::OpenWindow(SlotId::new(1).unwrap(), layout(1, &[PIN, A, B, C], A)),
        ),
        intent(
            4,
            Command::OpenWindow(SlotId::new(2).unwrap(), layout(2, &[D], D)),
        ),
    ] {
        store.commit(&mut live, &req, None).unwrap();
    }
    assert!(live.snapshot().recent == [workspace(1), workspace(2)]);
    (store, live)
}

fn transfer() -> MoveRequest {
    MoveRequest {
        key: IntentKey {
            profile: profile(),
            id: IntentId::new(5).unwrap(),
        },
        expected_revision: 4,
        source: target(1),
        destination: target(2),
        tabs: vec![TabId::new(A).unwrap(), TabId::new(B).unwrap()],
        before: TabId::new(D),
        group_action: GroupAction::Preserve,
        activate: false,
    }
}

fn interrupt(dir: &Path, mode: &str, expected: i32) {
    let child = process::Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "profile::tests::restart_move_retry_after_later_edit_and_partial_projection",
        ])
        .env(CHILD, mode)
        .current_dir(dir)
        .output()
        .unwrap();
    assert_eq!(child.status.code(), Some(expected));
}

fn interrupted_writer(mode: &str) -> ! {
    assert!(Path::new("profile.sqlite").is_file());
    let cut = match mode {
        "move_before" | "upgrade_before" => Some(Cut::BeforeCommit),
        "move_after" | "upgrade_after" => Some(Cut::AfterCommit),
        "upgrade_backup" => Some(Cut::AfterBackup),
        "projection" => None,
        _ => panic!("unexpected cut"),
    };
    if mode.starts_with("upgrade") {
        let mut store = Store::open(".", profile().get()).unwrap();
        store.interrupt = cut;
        ProfileStore::upgrade(store, Path::new("."), profile()).unwrap();
    } else {
        let mut store = ProfileStore::open(".", profile()).unwrap();
        store.0.interrupt = cut;
        let mut graph = store.load(profile()).unwrap().graph;
        store.commit(&mut graph, &transfer().into(), None).unwrap();
        if mode == "projection" {
            // The scripted host attached the first tab and then died.
            let mut bindings = Bindings::new(HostSessionId::new(1).unwrap(), graph.membership());
            let window = bindings.show(SlotId::new(1).unwrap(), target(2)).unwrap();
            bindings.attach(window, TabId::new(A).unwrap()).unwrap();
            process::exit(73);
        }
    }
    panic!("writer missed its cut");
}

#[test]
fn restart_move_retry_after_later_edit_and_partial_projection() {
    if let Ok(mode) = env::var(CHILD) {
        interrupted_writer(&mode);
    }
    for (mode, code) in [("move_before", 71), ("move_after", 72), ("projection", 73)] {
        let dir = tempdir().unwrap();
        let (store, live) = seed(dir.path());
        drop(store);
        interrupt(dir.path(), mode, code);
        let mut store = ProfileStore::open(&dir, profile()).unwrap();
        let mut graph = store.load(profile()).unwrap().graph;
        assert!(graph.owner(target(1)).is_none() && graph.owner(target(2)).is_none());
        let request: ProfileIntent = transfer().into();
        let receipt = ProfileReceipt {
            key: request.key,
            revision: 5,
        };
        let expected = if mode == "move_before" {
            assert!(graph.snapshot() == live.snapshot());
            assert_eq!(store.lookup(&request), Ok(None));
            ProfileCommit::Committed(receipt)
        } else {
            assert_eq!(graph.snapshot().revision, 5);
            assert_eq!(store.lookup(&request), Ok(Some(receipt)));
            ProfileCommit::AlreadyCommitted(receipt)
        };
        assert_eq!(store.commit(&mut graph, &request, None), Ok(expected));
        let moved = [layout(1, &[PIN, C], C), layout(2, &[A, B, D], D)];
        assert!(graph.snapshot().layouts == moved);
        let mut renamed = workspace(1);
        renamed.label.name = "Work".into();
        store
            .commit(
                &mut graph,
                &intent(6, Command::Rename(renamed.clone())),
                None,
            )
            .unwrap();
        drop(store);
        let mut store = ProfileStore::open(&dir, profile()).unwrap();
        let mut current = store.load(profile()).unwrap().graph;
        assert_eq!(
            store.commit(&mut current, &request, None),
            Ok(ProfileCommit::AlreadyCommitted(receipt))
        );
        assert_eq!(current.snapshot().revision, 6);
        assert!(current.snapshot().layouts == moved && current.snapshot().recent[0] == renamed);
        assert!(store.load(profile()).unwrap().graph.snapshot() == current.snapshot());
        let count: u64 = store
            .0
            .db
            .query_row(
                "SELECT count(*) FROM receipts WHERE command = 'move'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
    }
}

#[test]
fn exact_input_and_profile_scope_precede_membership() {
    let dir = tempdir().unwrap();
    let (mut store, mut live) = seed(dir.path());
    store.commit(&mut live, &transfer().into(), None).unwrap();
    let q = ProfileId::new(1).unwrap();
    let mut other = transfer();
    other.key.profile = q;
    assert_eq!(
        store.lookup(&other.into()),
        Err(StoreError::ProfileMismatch)
    );
    for scope in [
        Scope::Profile(q),
        Scope::Private(PrivateSessionId::new(1).unwrap()),
    ] {
        let mut changed = transfer();
        changed.destination.scope = scope;
        assert_eq!(
            store.commit(&mut live, &changed.into(), None),
            Err(StoreError::ProfileMismatch)
        );
    }
    for field in 0..7 {
        let mut changed = transfer();
        match field {
            0 => changed.expected_revision = 5,
            1 => changed.source.workspace = WorkspaceId::new(2),
            2 => changed.destination = target(1),
            3 => changed.tabs.reverse(),
            4 => changed.before = None,
            5 => changed.group_action = GroupAction::Detach,
            _ => changed.activate = true,
        }
        let request = changed.into();
        assert_eq!(store.lookup(&request), Err(StoreError::IntentMismatch));
        assert_eq!(
            store.commit(&mut live, &request, None),
            Err(StoreError::IntentMismatch)
        );
    }
    assert_eq!(
        store.lookup(&intent(5, Command::Create(workspace(9)))),
        Err(StoreError::IntentMismatch)
    );
    assert!(store.load(profile()).unwrap().graph.snapshot() == live.snapshot());
}

#[test]
fn older_manifest_and_retried_delete_never_restore_retired_ids() {
    let dir = tempdir().unwrap();
    let (mut store, mut live) = seed(dir.path());
    let movement: ProfileIntent = transfer().into();
    store.commit(&mut live, &movement, None).unwrap();
    let mut blank = layout(3, &[], 0);
    blank.target.workspace = None;
    store
        .commit(
            &mut live,
            &intent(
                6,
                Command::OpenWindow(SlotId::new(3).unwrap(), blank.clone()),
            ),
            None,
        )
        .unwrap();
    let id = workspace(1).id;
    let stale = live.review_delete(id).unwrap();
    store
        .commit(
            &mut live,
            &intent(7, Command::Select(target(2), TabId::new(B).unwrap())),
            None,
        )
        .unwrap();
    let mut manifest = Graph::restore(live.snapshot().clone()).unwrap();
    let delete = intent(8, Command::DeleteWorkspace(id));
    for review in [None, Some(&stale)] {
        assert_eq!(
            store.commit(&mut live, &delete, review),
            Err(StoreError::InvalidChange)
        );
    }
    assert_eq!(store.lookup(&delete), Ok(None));
    let review = live.review_delete(id).unwrap();
    store.commit(&mut live, &delete, Some(&review)).unwrap();
    drop(store);
    let mut store = ProfileStore::open(&dir, profile()).unwrap();
    let mut current = store.load(profile()).unwrap().graph;
    assert!(current.snapshot().recent == [workspace(2)] && current.snapshot().layouts == [blank]);
    assert!(current.snapshot() == live.snapshot());
    assert_eq!(current.snapshot().retired.workspaces.len(), 1);
    assert_eq!(current.snapshot().retired.layouts.len(), 2);
    assert_eq!(current.snapshot().retired.groups.len(), 1);
    assert_eq!(current.snapshot().retired.tabs.len(), 5);
    assert_eq!(manifest.snapshot().revision, 7);
    let new = intent(9, Command::Create(workspace(1)));
    assert_eq!(
        store.commit(&mut manifest, &new, None),
        Err(StoreError::Conflict(8))
    );
    assert_eq!(
        store.commit(&mut current, &new, None),
        Err(StoreError::InvalidChange)
    );
    for (req, revision) in [(movement, 5), (delete, 8)] {
        assert_eq!(
            store.commit(&mut current, &req, None),
            Ok(ProfileCommit::AlreadyCommitted(ProfileReceipt {
                key: req.key,
                revision
            }))
        );
    }
    assert!(store.load(profile()).unwrap().graph.snapshot() == live.snapshot());
}

const BOOK_ONE: &[u8] = br#"{"version":1,"intent":77,"book":{"language":"it","active":1,"layouts":[{"name":"Study","selected":1,"tabs":["https://example.test/","https://example.test/"]},{"name":"Work","selected":0,"tabs":[null]}]}}"#;
const BOOK_TWO: &[u8] = br#"{"version":2,"intent":77,"book":{"issued":30,"language":"it","active":1,"layouts":[{"id":11,"name":"Study","selected":1,"tabs":[{"id":13,"address":"https://example.test/"},{"id":12,"address":"https://example.test/"}]},{"id":16,"name":"Work","selected":0,"tabs":[{"id":19,"address":null}]}]}}"#;

fn old_save(dir: &Path, bytes: &[u8]) {
    let mut store = Store::open(dir, profile().get()).unwrap();
    store
        .commit(profile().get(), 77, 0, &Sha256::digest(bytes), bytes)
        .unwrap();
}

#[test]
fn explicit_upgrade_preserves_both_books_and_blocks_downgrade() {
    for (book, selected, active, issued) in [(BOOK_ONE, 3, 4, 5), (BOOK_TWO, 12, 16, 30)] {
        let dir = tempdir().unwrap();
        old_save(dir.path(), book);
        assert!(matches!(
            ProfileStore::open(&dir, profile()),
            Err(StoreError::RecoveryRequired)
        ));
        let mut store = ProfileStore::migrate(&dir, profile()).unwrap();
        let recovered = store.load(profile()).unwrap();
        assert_eq!(recovered.language, "it");
        assert_eq!(recovered.active_layout, LayoutId::new(active));
        assert_eq!(recovered.legacy_issued, issued);
        let mut live = recovered.graph;
        let layouts = &live.snapshot().layouts;
        assert_eq!(layouts.len(), 2);
        assert_eq!(layouts[0].selected, TabId::new(selected));
        assert_eq!(layouts[0].tabs.len(), 2);
        assert_ne!(layouts[0].tabs[0].id, layouts[0].tabs[1].id);
        assert!(layouts[0].tabs[0].address == layouts[0].tabs[1].address);
        assert!(layouts[1].tabs[0].address.is_none());
        let next = intent(2, Command::Create(workspace(31)));
        let reuse = intent(2, Command::Create(workspace(u128::from(issued))));
        assert_eq!(
            store.commit(&mut live, &reuse, None),
            Err(StoreError::InvalidChange)
        );
        store.commit(&mut live, &next, None).unwrap();
        drop(store);
        assert!(matches!(
            Store::open(&dir, profile().get()),
            Err(StoreError::RecoveryRequired)
        ));
        let store = ProfileStore::open(&dir, profile()).unwrap();
        assert!(store.load(profile()).unwrap().graph.snapshot() == live.snapshot());
        let key = IntentKey {
            profile: profile(),
            id: IntentId::new(77).unwrap(),
        };
        assert_eq!(
            store.lookup_legacy(key, 0, &Sha256::digest(book)),
            Ok(Some(Receipt { revision: 1 }))
        );
        assert_eq!(
            store.lookup_legacy(key, 0, b"changed"),
            Err(StoreError::IntentMismatch)
        );
        assert_eq!(
            store.lookup(&ProfileIntent { key, ..next }),
            Err(StoreError::IntentMismatch)
        );
    }
}

#[test]
fn interrupted_upgrade_retains_openable_backup_and_one_compatible_writer() {
    for (mode, code) in [
        ("upgrade_backup", 74),
        ("upgrade_before", 71),
        ("upgrade_after", 72),
    ] {
        let dir = tempdir().unwrap();
        old_save(dir.path(), BOOK_TWO);
        interrupt(dir.path(), mode, code);
        let recovery = dir.path().join("profile-v1-r1.sqlite");
        let copy =
            Connection::open_with_flags(&recovery, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        crate::verify(&copy, profile().get(), Schema::Opaque).unwrap();
        let original: Vec<u8> = copy
            .query_row("SELECT payload FROM profile", [], |row| row.get(0))
            .unwrap();
        assert!(original == BOOK_TWO);
        drop(copy);
        let before = fs::read(&recovery).unwrap();
        if mode != "upgrade_after" {
            let old = Store::open(&dir, profile().get()).unwrap();
            assert!(old.load(profile().get()).unwrap().payload == BOOK_TWO);
            drop(old);
            drop(ProfileStore::migrate(&dir, profile()).unwrap());
        }
        let current = ProfileStore::open(&dir, profile()).unwrap();
        assert_eq!(
            current.load(profile()).unwrap().graph.snapshot().revision,
            1
        );
        assert!(fs::read(&recovery).unwrap() == before);
        assert!(matches!(
            Store::open(&dir, profile().get()),
            Err(StoreError::ProfileInUse)
        ));
    }
}

#[test]
fn invalid_source_or_blocked_backup_never_overwrites_existing_data() {
    for damage in [
        "selection",
        "foreign",
        "address",
        "identity",
        "digest",
        "backup",
        "full",
    ] {
        let dir = tempdir().unwrap();
        let mut book: serde_json::Value = serde_json::from_slice(BOOK_TWO).unwrap();
        match damage {
            "selection" => book["book"]["active"] = 2.into(),
            "foreign" => book["version"] = 3.into(),
            "address" => {
                book["book"]["layouts"][0]["tabs"][0]["address"] = "file:///private-canary".into()
            }
            "identity" => book["book"]["layouts"][0]["tabs"][0]["id"] = 12.into(),
            "backup" => fs::write(dir.path().join("profile-v1-r1.sqlite"), b"keep").unwrap(),
            _ => {}
        }
        let bytes = serde_json::to_vec(&book).unwrap();
        let mut old = Store::open(&dir, profile().get()).unwrap();
        let mut digest = Sha256::digest(&bytes);
        if damage == "digest" {
            digest[0] ^= 1;
        }
        old.commit(profile().get(), 77, 0, &digest, &bytes).unwrap();
        if damage == "full" {
            old.db.execute_batch("PRAGMA max_page_count = 1;").unwrap();
        }
        let error = ProfileStore::upgrade(old, dir.path(), profile())
            .err()
            .unwrap();
        assert!(!error.to_string().contains("private-canary"));
        if damage == "full" {
            assert_eq!(error, StoreError::DiskFull);
        }
        if damage == "backup" {
            assert!(fs::read(dir.path().join("profile-v1-r1.sqlite")).unwrap() == b"keep");
        }
        let original = Store::open(&dir, profile().get()).unwrap();
        assert!(original.load(profile().get()).unwrap().payload == bytes);
    }
}

#[test]
fn sqlite_rejects_wrong_window_links_and_duplicate_order() {
    let dir = tempdir().unwrap();
    let (store, graph) = seed(dir.path());
    for sql in [
        "UPDATE tabs SET group_id = (SELECT id FROM tab_groups) WHERE layout = (SELECT id FROM layouts WHERE position = 1)",
        "UPDATE layouts SET selected = (SELECT selected FROM layouts WHERE position = 0) WHERE position = 1",
        "UPDATE tabs SET position = 0 WHERE position = 1",
        "UPDATE tabs SET profile = zeroblob(16)",
        "UPDATE tabs SET pinned = 1 WHERE group_id IS NOT NULL",
        "INSERT INTO tombstones SELECT profile, 'tab', id, 42 FROM tabs",
    ] {
        let error = store.0.db.execute(sql, []).unwrap_err();
        assert_eq!(
            error.sqlite_error_code(),
            Some(rusqlite::ErrorCode::ConstraintViolation)
        );
    }
    assert!(store.load(profile()).unwrap().graph.snapshot() == graph.snapshot());
}

#[test]
fn corruption_and_missing_deletions_block_reopening() {
    for damage in [
        "PRAGMA user_version = 3",
        "DELETE FROM receipts WHERE revision = 2",
        "DELETE FROM tombstones",
        "UPDATE receipts SET request = zeroblob(32) WHERE revision = 1",
        "UPDATE tabs SET address = 'file:///private-canary'",
        "UPDATE tabs SET position = 90 WHERE position = 1",
        "UPDATE layouts SET selected = NULL",
        "PRAGMA foreign_keys = OFF; UPDATE tabs SET layout = zeroblob(16) WHERE position = 1",
    ] {
        let dir = tempdir().unwrap();
        let (mut store, mut graph) = seed(dir.path());
        store
            .commit(
                &mut graph,
                &intent(5, Command::CloseTab(target(1), TabId::new(C).unwrap())),
                None,
            )
            .unwrap();
        store.0.db.execute_batch(damage).unwrap();
        drop(store);
        let path = dir.path().join("profile.sqlite");
        let before = fs::read(&path).unwrap();
        assert!(matches!(
            ProfileStore::open(&dir, profile()),
            Err(StoreError::RecoveryRequired)
        ));
        assert!(fs::read(path).unwrap() == before);
    }
}

#[test]
fn full_disk_and_deferred_failure_keep_graph_receipt_and_tombstones_atomic() {
    for full in [true, false] {
        let dir = tempdir().unwrap();
        let (mut store, mut live) = seed(dir.path());
        let original = live.snapshot().clone();
        let (command, expected) = if full {
            store
                .0
                .db
                .execute_batch("PRAGMA max_page_count = 1")
                .unwrap();
            let tab = Tab {
                id: TabId::new(88).unwrap(),
                title: "x".repeat(256 * 1024),
                address: None,
                pinned: false,
                group: None,
            };
            (Command::NewTab(target(2), tab), StoreError::DiskFull)
        } else {
            store.0.db.execute_batch(
                "CREATE TEMP TABLE parents (id INTEGER PRIMARY KEY);
                 CREATE TEMP TABLE deferred (id REFERENCES parents(id) DEFERRABLE INITIALLY DEFERRED);
                 CREATE TEMP TRIGGER fail_commit AFTER INSERT ON main.tombstones
                 BEGIN INSERT INTO deferred VALUES (1); END;",
            ).unwrap();
            (
                Command::CloseTab(target(1), TabId::new(A).unwrap()),
                StoreError::OutcomeUnknown,
            )
        };
        let request = intent(5, command);
        assert_eq!(store.commit(&mut live, &request, None), Err(expected));
        assert!(live.snapshot() == &original);
        if !full {
            assert_eq!(store.lookup(&request), Err(StoreError::OutcomeUnknown));
            assert_eq!(
                store.commit(&mut live, &request, None),
                Err(StoreError::OutcomeUnknown)
            );
        }
        drop(store);
        let mut store = ProfileStore::open(&dir, profile()).unwrap();
        assert_eq!(store.lookup(&request), Ok(None));
        assert!(store.load(profile()).unwrap().graph.snapshot() == &original);
        store.commit(&mut live, &request, None).unwrap();
        assert_eq!(live.snapshot().revision, 5);
        assert!(store.load(profile()).unwrap().graph.snapshot() == live.snapshot());
    }
}

#[test]
fn close_retains_saved_windows_and_removal_retires_group_permanently() {
    let dir = tempdir().unwrap();
    let (mut store, mut graph) = seed(dir.path());
    let a = TabId::new(A).unwrap();
    let b = TabId::new(B).unwrap();
    let c = TabId::new(C).unwrap();
    let slot = SlotId::new(1).unwrap();
    let w = workspace(1).id;
    let group = GroupId::new(1).unwrap();
    for req in [
        intent(5, Command::CloseWindow(slot)),
        intent(6, Command::Show(slot, target(1))),
        intent(7, Command::CloseWorkspace(w)),
        intent(8, Command::CloseTab(target(1), a)),
        intent(9, Command::CloseTab(target(1), b)),
        intent(10, Command::Pin(target(1), c, true)),
    ] {
        store.commit(&mut graph, &req, None).unwrap();
    }
    let retired = &graph.snapshot().retired;
    assert!(retired.groups.contains(&group));
    assert!(retired.tabs.contains(&a) && retired.tabs.contains(&b));
    assert!(retired.layouts.is_empty() && retired.workspaces.is_empty());
    assert!(graph.owner(target(1)).is_none() && graph.owner(target(2)).is_none());
    assert!(graph.snapshot().layouts[0].tabs.iter().all(|t| t.pinned));
    let reused = Tab {
        id: a,
        address: None,
        title: String::new(),
        pinned: false,
        group: None,
    };
    assert_eq!(
        store.commit(
            &mut graph,
            &intent(11, Command::NewTab(target(2), reused)),
            None
        ),
        Err(StoreError::InvalidChange)
    );
    let first_deleted: u64 = store
        .0
        .db
        .query_row(
            "SELECT revision FROM tombstones WHERE kind = 'tab' AND id = ?1",
            [a.get().to_be_bytes()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(first_deleted, 8);
    drop(store);
    assert!(
        ProfileStore::open(&dir, profile())
            .unwrap()
            .load(profile())
            .unwrap()
            .graph
            .snapshot()
            == graph.snapshot()
    );
}
