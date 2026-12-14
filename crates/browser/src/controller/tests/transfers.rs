use super::*;
use crate::saved::{Layout, MAX_TABS, MAX_WORKSPACES};

const DUPLICATE: &str = "https://example.test/duplicate";

fn projects() -> Book {
    let mut s = Session::from_book(Book::default());
    s.create("Project".into()).unwrap();
    s.set_pinned(3, true).unwrap();
    for _ in 0..3 {
        s.add_address(Some(DUPLICATE.into())).unwrap();
    }
    s.group_tab(5, "Papers".into(), "green".into()).unwrap();
    s.assign_group(6, Some(8)).unwrap();
    s.assign_group(7, Some(8)).unwrap();
    s.add_address(Some("https://example.test/notes".into()))
        .unwrap();
    s.group_tab(9, "Papers".into(), "blue".into()).unwrap();
    s.select(6).unwrap();
    s.collapse_group(10, true).unwrap();
    s.create("Later".into()).unwrap();
    s.switch(4).unwrap();
    s.book()
}

fn windows(dir: &Path) -> Controller {
    let mut c = Controller::open(dir, 1, projects()).unwrap();
    c.create().unwrap();
    // Same name, same group number, and gaps left by retired IDs.
    let mut target = Session::from_book(Book {
        language: "it".into(),
        compact: true,
        issued: 7,
        ..Book::default()
    });
    target.rename_workspace(1, "Project".into()).unwrap();
    target
        .group_tab(2, "Papers".into(), "green".into())
        .unwrap();
    let mut books = c.windows().to_vec();
    books[1].1 = target.book();
    c.commit(c.revision(), books, 1).unwrap();
    c
}

fn ids(layout: &Layout) -> Vec<u32> {
    layout.tabs.iter().map(|t| t.id).collect()
}

#[test]
fn moving_a_middle_duplicate_keeps_the_source_run_and_never_joins_a_namesake() {
    let dir = tempdir().unwrap();
    let mut c = windows(dir.path());
    c.transfer(1, 2, 6).unwrap();
    let expected = c.desktop.clone();
    drop(c);
    let mut c = open(dir.path());
    assert!(c.desktop == expected);
    assert_eq!((c.active(), c.revision()), (2, 4));
    let a = &c.windows()[0].1.layouts[1];
    let b = &c.windows()[1].1.layouts[0];
    assert_eq!(ids(a), [3, 5, 7, 9]);
    assert_eq!(a.tabs[a.selected].id, 7);
    assert!(a.tabs[0].pinned && a.groups[1].collapsed);
    for t in &a.tabs[1..3] {
        assert_eq!((t.group, t.address.as_deref()), (Some(8), Some(DUPLICATE)));
    }
    assert_eq!(ids(b), [2, 9]);
    assert_eq!(
        (b.selected, b.tabs[0].group, b.tabs[1].group),
        (1, Some(8), Some(10))
    );
    assert_eq!(b.tabs[1].address.as_deref(), Some(DUPLICATE));
    let mut group = a.groups[0].clone();
    group.id = 10;
    assert!(b.groups[1] == group);

    c.transfer(1, 2, 7).unwrap();
    c.transfer(1, 2, 5).unwrap();
    let a = &c.windows()[0].1.layouts[1];
    assert_eq!(ids(a), [3, 9]);
    assert_eq!((a.selected, a.groups.len(), a.groups[0].id), (0, 1, 10));
    assert!(a.groups[0].collapsed);
    let b = &c.windows()[1].1.layouts[0];
    assert_eq!(ids(b), [2, 9, 11, 13]);
    assert_eq!((b.selected, b.groups.len()), (3, 4));
}

#[test]
fn workspace_round_trip_rekeys_once_and_rejects_a_b_a_replays() {
    let dir = tempdir().unwrap();
    let mut c = windows(dir.path());
    let before = c.desktop.clone();
    c.transfer_workspace(1, 2, 4).unwrap();
    let expected = c.desktop.clone();
    drop(c);
    let mut c = open(dir.path());
    assert!(c.desktop == expected);
    let a = &c.windows()[0].1;
    let b = &c.windows()[1].1;
    assert_eq!((c.active(), a.active, b.active), (2, 1, 1));
    let mut remaining = before.windows[0].1.clone();
    let mut moved = remaining.layouts.remove(1);
    assert!(*a == remaining);
    // Old group 8 becomes 10, which is also the old ID of the second
    // group. Remapping references in place twice would merge their runs.
    moved.id = 9;
    moved.groups[0].id = 10;
    moved.groups[1].id = 11;
    for (n, t) in moved.tabs.iter_mut().enumerate() {
        t.id = 12 + n as u32;
        t.group = [None, Some(10), Some(10), Some(10), Some(11)][n];
    }
    let mut destination = before.windows[1].1.clone();
    destination.active = 1;
    destination.issued = 16;
    destination.layouts.push(moved);
    assert!(*b == destination);
    assert_eq!(b.layouts[1].tabs[b.layouts[1].selected].id, 14);

    c.transfer_workspace(2, 1, 9).unwrap();
    let returned = c.desktop.clone();
    let a = &c.windows()[0].1;
    assert_eq!((c.active(), a.active, c.windows()[1].1.active), (1, 2, 0));
    assert!(a.layouts[2].id > before.windows[0].1.issued);
    assert_eq!(ids(&a.layouts[2]), [16, 17, 18, 19, 20]);
    assert!(c.transfer_workspace(1, 2, 4).is_err());
    assert!(c.transfer(1, 2, 6).is_err());
    assert!(
        c.commit(before.revision, before.windows.clone(), 1)
            .is_err()
    );
    // Even a stale host that attaches the current revision and counters
    // cannot resurrect the IDs retired by the two completed moves.
    let mut stale = before.windows;
    for ((_, old), (_, current)) in stale.iter_mut().zip(c.windows()) {
        old.issued = current.issued;
    }
    assert!(c.commit(c.revision(), stale, 1).is_err());
    assert!(c.applied(expected.revision).is_err());
    assert!(c.desktop == returned);
    drop(c);
    assert!(open(dir.path()).desktop == returned);
}

#[test]
fn rejected_group_move_can_cancel_without_an_orphan_or_retry_without_a_duplicate() {
    let dir = tempdir().unwrap();
    let mut c = windows(dir.path());
    let original = c.desktop.clone();
    c.fault = Some(Fault::Full);
    assert!(c.transfer(1, 2, 9).is_err());
    c.rollback().unwrap();
    assert!(c.desktop == original);
    c.fault = Some(Fault::LostResponse);
    assert!(c.transfer(1, 2, 9).is_err());
    assert!(c.rollback().is_err());
    c.repair().unwrap();
    c.repair().unwrap();
    let a = &c.windows()[0].1.layouts[1];
    let b = &c.windows()[1].1.layouts[0];
    assert_eq!((a.tabs[a.selected].id, a.groups.len()), (6, 1));
    assert_eq!((c.revision(), b.tabs.len(), b.groups.len()), (4, 2, 2));
    assert_eq!((b.tabs[b.selected].group, b.groups[1].id), (Some(10), 10));
    assert_eq!(b.groups[1].color, "blue");
    assert!(!b.groups[1].collapsed);
}

#[test]
fn inactive_missing_last_and_oversized_moves_preserve_both_books() {
    let dir = tempdir().unwrap();
    let mut c = windows(dir.path());
    let original = c.desktop.clone();
    for (from, to, space) in [
        (1, 2, 1),
        (1, 2, 12),
        (1, 2, 99),
        (1, 1, 4),
        (1, 3, 4),
        (2, 1, 1),
    ] {
        assert!(c.transfer_workspace(from, to, space).is_err());
    }
    assert!(c.desktop == original);
    for (spaces, tabs, exhausted) in [
        (MAX_WORKSPACES, 0, false),
        (1, MAX_TABS, false),
        (1, 1, true),
    ] {
        let mut s = Session::from_book(Book {
            issued: c.windows()[1].1.issued,
            ..Book::default()
        });
        for _ in 1..spaces {
            s.create("Other".into()).unwrap();
        }
        for _ in spaces..tabs {
            s.add().unwrap();
        }
        let mut books = c.windows().to_vec();
        books[1].1 = s.book();
        if exhausted {
            books[1].1.issued = u32::MAX - 1;
        }
        c.commit(c.revision(), books, 2).unwrap();
        let before = c.desktop.clone();
        assert!(c.transfer_workspace(1, 2, 4).is_err());
        if tabs == MAX_TABS || exhausted {
            assert!(c.transfer(1, 2, 6).is_err());
        }
        if tabs == MAX_TABS {
            assert!(c.external(DUPLICATE).is_err());
        }
        assert!(c.desktop == before);
    }
    let expected = c.desktop.clone();
    drop(c);
    assert!(open(dir.path()).desktop == expected);
}

#[test]
fn repair_after_interruption_applies_at_most_one_whole_workspace() {
    for fault in [Fault::Full, Fault::BeforeCommit, Fault::LostResponse] {
        let dir = tempdir().unwrap();
        let mut c = windows(dir.path());
        let before = c.desktop.clone();
        c.fault = Some(fault);
        assert!(c.transfer_workspace(1, 2, 4).is_err());
        assert!(c.transfer(1, 2, 6).is_err());
        assert!(c.external(DUPLICATE).is_err());
        assert!(c.desktop == before);
        c.repair().unwrap();
        c.repair().unwrap();
        assert_eq!((c.revision(), c.active()), (4, 2));
        assert_eq!(c.windows()[0].1.layouts.len(), 2);
        assert_eq!(c.windows()[1].1.layouts.len(), 2);
        let after = c.desktop.clone();
        drop(c);
        assert!(open(dir.path()).desktop == after);
    }
}

#[test]
fn external_is_a_new_unloaded_occurrence_in_only_the_active_window_and_workspace() {
    let dir = tempdir().unwrap();
    let mut c = windows(dir.path());
    let previous = c.desktop.clone();
    for raw in [
        "https://private@example.test/",
        "http:example.test",
        "file:///private",
        "data:,private",
    ] {
        let error = c.external(raw).unwrap_err();
        assert!(!error.contains("private") && !error.contains(raw));
    }
    assert!(c.desktop == previous);
    assert_eq!(
        c.external("https://EXAMPLE.test:443/duplicate").unwrap(),
        (1, 13)
    );
    assert_eq!(c.external(DUPLICATE).unwrap(), (1, 14));
    let mut expected = previous.windows;
    let source = &mut expected[0].1;
    source.issued = 14;
    let space = &mut source.layouts[1];
    for id in [13, 14] {
        space
            .tabs
            .push(crate::saved::SavedTab::plain(id, Some(DUPLICATE.into())));
    }
    space.selected = 6;
    assert!(c.windows() == expected);
    c.commit(c.revision(), expected.clone(), 2).unwrap();
    c.fault = Some(Fault::LostResponse);
    assert!(c.external(DUPLICATE).is_err());
    assert!(c.windows() == expected);
    assert!(c.external(DUPLICATE).is_err());
    c.repair().unwrap();
    c.repair().unwrap();
    drop(c);
    let c = open(dir.path());
    assert_eq!((c.active(), c.revision()), (2, 7));
    assert!(c.windows()[0] == expected[0]);
    let restored = Session::from_book(c.windows()[1].1.clone());
    assert_eq!((restored.space().tabs.len(), restored.tab().id), (2, 9));
    assert_eq!(restored.tab().address.as_deref(), Some(DUPLICATE));
    assert!(restored.tab().title.is_empty());
}

#[test]
fn interrupted_first_open_retries_only_an_uncommitted_seed() {
    const CUT: &str = "RUSTRIVA_TEST_DESKTOP_SEED_CUT";
    if let Ok(cut) = env::var(CUT) {
        assert!(Path::new(".").read_dir().unwrap().next().is_none());
        let _controller = Controller::open_with_seed(Path::new("."), 1, || {
            let seed = projects();
            if cut == "before" {
                process::exit(74);
            }
            Ok(seed)
        })
        .unwrap();
        process::exit(75);
    }
    for (cut, status) in [("before", 74), ("after", 75)] {
        let dir = tempdir().unwrap();
        let child = process::Command::new(env::current_exe().unwrap())
            .args(["--exact", "controller::tests::transfers::interrupted_first_open_retries_only_an_uncommitted_seed"])
            .current_dir(dir.path())
            .env(CUT, cut)
            .output()
            .unwrap();
        assert_eq!(child.status.code(), Some(status));
        let mut retried = false;
        let c = Controller::open_with_seed(dir.path(), 1, || {
            retried = true;
            Ok(projects())
        })
        .unwrap();
        assert_eq!(retried, cut == "before");
        assert_eq!((c.revision(), c.active()), (1, 1));
        assert!(c.windows() == [(1, projects())]);
    }
}
