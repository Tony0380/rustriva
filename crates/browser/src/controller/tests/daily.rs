use super::*;
use crate::saved::MAX_TABS;

const DUPLICATE: &str = "https://example.test/duplicate";

fn current(c: &Controller, window: u32) -> &rustriva_store::Layout {
    let book = &c.windows()[c.index(window).unwrap()].1;
    &book.layouts[book.active]
}

fn run(c: &mut Controller, window: u32, command: TabCommand) -> Result<(), String> {
    c.tab_command(c.revision(), window, current(c, window).id, command)
}

fn duplicate_fixture() -> Session {
    let mut s = Session::from_book(Book::default());
    s.get_mut(2).unwrap().address = Some(DUPLICATE.into());
    s.set_pinned(2, true).unwrap();
    let a = s.add_address(Some(DUPLICATE.into())).unwrap();
    let b = s.add_address(Some(DUPLICATE.into())).unwrap();
    let blank = s.add_address(None).unwrap();
    s.group_tab(a, "Synthetic".into(), "red".into()).unwrap();
    s.assign_group(b, Some(s.space().groups[0].id)).unwrap();
    assert_eq!(s.tab().id, blank);
    s
}

#[test]
fn daily_tab_edits_use_ids_and_preserve_runs_on_reopen_and_restart() {
    let dir = tempdir().unwrap();
    let s = duplicate_fixture();
    let group = s.space().groups[0].id;
    let mut c = Controller::open(dir.path(), 1, s.book()).unwrap();
    let order = |c: &Controller| current(c, 1).tabs.iter().map(|t| t.id).collect::<Vec<_>>();
    let selected = |c: &Controller| {
        let w = current(c, 1);
        w.tabs[w.selected].id
    };
    run(&mut c, 1, TabCommand::Duplicate { tab: 3 }).unwrap();
    assert_eq!(order(&c), [2, 3, 7, 4, 5]);
    assert_eq!(selected(&c), 7);
    let w = current(&c, 1);
    assert!(w.tabs[0].pinned);
    assert!(w.tabs[1..4].iter().all(|t| t.group == Some(group)));
    assert!(
        w.tabs[..4]
            .iter()
            .all(|t| t.address.as_deref() == Some(DUPLICATE))
    );

    run(&mut c, 1, TabCommand::Close { tab: 3 }).unwrap();
    assert_eq!(selected(&c), 7);
    assert_eq!(order(&c), [2, 7, 4, 5]);
    run(&mut c, 1, TabCommand::ReopenClosed).unwrap();
    assert_eq!(order(&c), [2, 8, 7, 4, 5]);
    assert_eq!(selected(&c), 8);
    assert_eq!(current(&c, 1).tabs[1].group, Some(group));
    assert!(!c.can_reopen_tab(1, 1));

    for tab in [8, 7, 4] {
        run(&mut c, 1, TabCommand::Close { tab }).unwrap();
    }
    assert!(current(&c, 1).groups.is_empty());
    run(&mut c, 1, TabCommand::ReopenClosed).unwrap();
    run(&mut c, 1, TabCommand::ReopenClosed).unwrap();
    assert_eq!(order(&c), [2, 11, 9, 5]);
    let w = current(&c, 1);
    assert_eq!(w.groups.len(), 1);
    assert_eq!(w.groups[0].name, "Synthetic");
    assert!(w.groups[0].id > group);
    assert!(w.tabs[1..3].iter().all(|t| t.group == Some(w.groups[0].id)));
    assert!(
        w.tabs[..3]
            .iter()
            .all(|t| t.address.as_deref() == Some(DUPLICATE))
    );

    let snapshot = c.desktop.clone();
    drop(c);
    let mut c = open(dir.path());
    assert!(c.desktop == snapshot);
    assert!(!c.can_reopen_tab(1, 1));
    run(&mut c, 1, TabCommand::Duplicate { tab: 2 }).unwrap();
    assert_eq!(order(&c), [2, 12, 11, 9, 5]);
    assert!(current(&c, 1).tabs[1].pinned);
}

#[test]
fn cycles_skip_collapsed_runs_and_refuse_stale_workspace_or_revision() {
    let dir = tempdir().unwrap();
    let mut s = duplicate_fixture();
    s.collapse_group(s.space().groups[0].id, true).unwrap();
    let mut c = Controller::open(dir.path(), 1, s.book()).unwrap();
    let initial = c.desktop.clone();

    run(&mut c, 1, TabCommand::Next).unwrap();
    assert_eq!(current(&c, 1).selected, 0);
    assert!(current(&c, 1).groups[0].collapsed);
    assert!(
        c.tab_command(initial.revision, 1, 1, TabCommand::Previous)
            .is_err()
    );
    let base = c.revision();
    assert!(c.tab_command(base, 1, 99, TabCommand::Next).is_err());
    assert!(c.tab_command(base, 2, 1, TabCommand::Next).is_err());
    assert_eq!(c.revision(), base);
    run(&mut c, 1, TabCommand::Previous).unwrap();
    assert!(c.windows() == initial.windows);
    assert_eq!(c.revision(), base + 1);
}

#[test]
fn pending_close_and_reopen_change_the_ledger_only_after_verified_save() {
    for fault in [Fault::Full, Fault::BeforeCommit, Fault::LostResponse] {
        let dir = tempdir().unwrap();
        let mut s = Session::from_book(Book::default());
        s.get_mut(2).unwrap().address = Some(DUPLICATE.into());
        let mut c = Controller::open(dir.path(), 1, s.book()).unwrap();
        let before = c.desktop.clone();
        c.fault = Some(fault);
        assert!(run(&mut c, 1, TabCommand::Close { tab: 2 }).is_err());
        assert!(c.desktop == before);
        assert!(c.closed.is_empty());
        assert!(run(&mut c, 1, TabCommand::ReopenClosed).is_err());
        c.repair().unwrap();
        assert!(c.can_reopen_tab(1, 1));
        let replacement = current(&c, 1).tabs[0].id;
        assert_eq!(replacement, 3);

        c.fault = Some(Fault::Full);
        assert!(run(&mut c, 1, TabCommand::ReopenClosed).is_err());
        assert_eq!(c.closed.len(), 1);
        c.rollback().unwrap();
        assert!(c.can_reopen_tab(1, 1));
        assert_eq!(current(&c, 1).tabs[0].id, replacement);

        c.fault = Some(Fault::LostResponse);
        assert!(run(&mut c, 1, TabCommand::ReopenClosed).is_err());
        assert_eq!(c.closed.len(), 1);
        c.repair().unwrap();
        c.repair().unwrap();
        assert!(c.closed.is_empty());
        let reopened = &current(&c, 1).tabs[0];
        assert_eq!(current(&c, 1).tabs.len(), 1);
        assert_eq!(reopened.id, 4);
        assert_eq!(reopened.address.as_deref(), Some(DUPLICATE));
        drop(c);
        assert_eq!(current(&open(dir.path()), 1).tabs[0].id, 4);
    }
}

#[test]
fn reopened_record_is_consumed_even_when_repair_reads_a_newer_graph() {
    let dir = tempdir().unwrap();
    let mut c = open(dir.path());
    run(&mut c, 1, TabCommand::Close { tab: 2 }).unwrap();
    c.fault = Some(Fault::LostResponse);
    assert!(run(&mut c, 1, TabCommand::ReopenClosed).is_err());
    drop(c.store.take());

    let mut later = open(dir.path());
    later.create().unwrap();
    let latest = later.desktop.clone();
    drop(later);
    c.repair().unwrap();
    assert!(c.desktop == latest);
    assert!(c.closed.is_empty());
}

#[test]
fn closure_history_is_bounded_and_scoped_to_the_live_window_and_workspace() {
    let dir = tempdir().unwrap();
    let mut c = open(dir.path());
    for tab in (2..).take(CLOSED_LIMIT + 1) {
        run(&mut c, 1, TabCommand::Close { tab }).unwrap();
    }
    assert_eq!(c.closed.len(), CLOSED_LIMIT);
    let second = c.create().unwrap();
    assert!(run(&mut c, second, TabCommand::ReopenClosed).is_err());
    let mut windows = c.windows().to_vec();
    let mut s = Session::from_book(windows[0].1.clone());
    s.create("Other".into()).unwrap();
    windows[0].1 = s.book();
    c.commit(c.revision(), windows, 1).unwrap();
    assert!(run(&mut c, 1, TabCommand::ReopenClosed).is_err());
    assert_eq!(c.closed.len(), CLOSED_LIMIT);
    c.remove(1).unwrap();
    assert!(c.closed.is_empty());
}

#[test]
fn startup_restore_is_read_only_and_new_tab_changes_only_the_active_book() {
    let dir = tempdir().unwrap();
    let mut s = duplicate_fixture();
    s.get_mut(5).unwrap().address = Some(DUPLICATE.into());
    s.collapse_group(s.space().groups[0].id, true).unwrap();
    for _ in 4..50 {
        s.add_address(Some(DUPLICATE.into())).unwrap();
    }
    let mut c = Controller::open(dir.path(), 1, s.book()).unwrap();
    c.create().unwrap();
    let base = c.revision();
    c.commit(base, c.windows().to_vec(), 1).unwrap();
    let original = c.desktop.clone();
    drop(c);

    for _ in 0..3 {
        let mut c = open(dir.path());
        c.startup(c.revision(), StartupMode::default()).unwrap();
        assert!(c.desktop == original);
    }
    let mut c = open(dir.path());
    assert!(c.startup(base, StartupMode::NewTab).is_err());
    c.fault = Some(Fault::Full);
    assert!(c.startup(c.revision(), StartupMode::NewTab).is_err());
    assert!(c.desktop == original);
    c.repair().unwrap();
    let mut expected = original.clone();
    expected.revision += 1;
    let book = &mut expected.windows[0].1;
    book.issued += 1;
    let layout = &mut book.layouts[0];
    layout.selected = layout.tabs.len();
    layout
        .tabs
        .push(crate::saved::SavedTab::plain(book.issued, None));
    assert!(c.desktop == expected);
    drop(c);

    let mut c = open(dir.path());
    c.startup(c.revision(), StartupMode::NewTab).unwrap();
    assert!(c.desktop == expected);
    assert!(
        Session::from_book(c.windows()[0].1.clone())
            .space()
            .tabs
            .iter()
            .all(|t| t.title.is_empty())
    );
}

#[test]
fn full_nonblank_workspace_rejects_new_tab_startup_and_duplicate_atomically() {
    let dir = tempdir().unwrap();
    let mut s = Session::from_book(Book::default());
    s.get_mut(2).unwrap().address = Some(DUPLICATE.into());
    for _ in 1..MAX_TABS {
        s.add_address(Some(DUPLICATE.into())).unwrap();
    }
    let mut c = Controller::open(dir.path(), 1, s.book()).unwrap();
    let before = c.desktop.clone();
    assert!(c.startup(c.revision(), StartupMode::NewTab).is_err());
    assert!(run(&mut c, 1, TabCommand::Duplicate { tab: 2 }).is_err());
    assert!(c.desktop == before);
    drop(c);
    assert!(open(dir.path()).desktop == before);
}
