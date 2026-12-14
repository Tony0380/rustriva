use super::*;
use std::{env, process};
use tempfile::tempdir;

pub(super) enum Fault {
    Full,
    BeforeCommit,
    LostResponse,
}

pub(super) fn interrupt(
    fault: Option<Fault>,
    commit: impl FnOnce() -> Result<Commit, StoreError>,
) -> Result<Commit, StoreError> {
    match fault {
        Some(Fault::Full) => Err(StoreError::DiskFull),
        Some(Fault::BeforeCommit) => Err(StoreError::OutcomeUnknown),
        Some(Fault::LostResponse) => {
            commit()?;
            Err(StoreError::OutcomeUnknown)
        }
        None => commit(),
    }
}

fn open(dir: &Path) -> Controller {
    Controller::open(dir, 1, Book::default()).unwrap()
}

#[test]
fn failed_initial_seed_is_retried_until_first_save_and_never_used_again() {
    let dir = tempdir().unwrap();
    assert!(Controller::open_with_seed(dir.path(), 1, || Err("Unavailable.".into())).is_err());
    let c = Controller::open_with_seed(dir.path(), 1, || {
        Ok(Book {
            language: "it".into(),
            ..Book::default()
        })
    })
    .unwrap();
    drop(c);
    let c = Controller::open_with_seed(dir.path(), 1, || panic!("Unexpected seed")).unwrap();
    assert_eq!(c.windows()[0].1.language, "it");
    assert_eq!(c.revision(), 1);
}

#[test]
fn failed_readback_freezes_edits_until_a_verified_reopen() {
    let dir = tempdir().unwrap();
    let mut c = two_windows(dir.path());
    c.applied(c.revision()).unwrap();
    drop(c.store.take());
    assert!(c.repair().is_err());
    assert_eq!(c.state(), "uncertain");
    assert!(c.create().is_err() && c.rollback().is_err());
    c.repair().unwrap();
    assert_eq!((c.revision(), c.state()), (4, "saved"));
}

#[test]
fn repair_rejects_another_desktop_with_the_same_profile_and_revision() {
    let dir = tempdir().unwrap();
    let replacement = tempdir().unwrap();
    let mut c = two_windows(dir.path());
    drop(two_windows(replacement.path()));
    c.fault = Some(Fault::BeforeCommit);
    assert!(c.transfer(1, 2, 3).is_err());
    c.directory = replacement.path().to_owned();
    assert!(c.repair().is_err());
    assert_eq!(c.state(), "uncertain");
    assert_eq!(open(replacement.path()).revision(), 4);
    c.directory = dir.path().to_owned();
    c.repair().unwrap();
    assert_eq!(c.revision(), 5);
}

fn two_windows(dir: &Path) -> Controller {
    let mut source = Session::from_book(Book::default());
    source.add().unwrap();
    for tab in [2, 3] {
        source.get_mut(tab).unwrap().address = Some("https://example.test/".into());
    }
    source.set_pinned(3, true).unwrap();
    let mut c = Controller::open(dir, 1, source.book()).unwrap();
    c.create().unwrap();
    let mut windows = c.windows().to_vec();
    windows[1].1.language = "it".into();
    windows[1].1.compact = true;
    c.commit(c.revision(), windows, 2).unwrap();
    c.commit(c.revision(), c.windows().to_vec(), 1).unwrap();
    assert_eq!(c.revision(), 4);
    c
}

#[test]
fn move_preserves_pins_selection_and_duplicate_addresses_across_restart() {
    let dir = tempdir().unwrap();
    let mut c = two_windows(dir.path());
    c.applied(c.revision()).unwrap();
    assert_eq!(c.state(), "applied");
    c.transfer(1, 2, 3).unwrap();
    assert_eq!((c.revision(), c.active(), c.state()), (5, 2, "saved"));
    let expected = c.desktop.clone();
    drop(c);
    let c = open(dir.path());
    assert!(c.desktop == expected);
    let a = &c.windows()[0].1.layouts[0];
    let b = &c.windows()[1].1.layouts[0];
    assert_eq!((a.tabs.len(), a.selected, a.tabs[0].id), (1, 0, 2));
    assert_eq!((b.tabs.len(), b.selected, b.tabs[1].id), (2, 0, 2));
    assert!(b.tabs[0].pinned && b.tabs[0].id == 3);
    assert!(a.tabs[0].address == b.tabs[0].address && a.tabs[0].address.is_some());
    assert_eq!(c.windows()[1].1.language, "it");
}

#[test]
fn rejects_unknown_window_invalid_books_grouped_tabs_and_singletons_atomically() {
    let dir = tempdir().unwrap();
    let mut c = two_windows(dir.path());
    let mut windows = c.windows().to_vec();
    let mut session = Session::from_book(windows[0].1.clone());
    session.group_tab(2, "Notes".into(), "red".into()).unwrap();
    windows[0].1 = session.book();
    c.commit(c.revision(), windows, 1).unwrap();
    let before = c.desktop.clone();
    for (from, to, tab) in [(1, 2, 2), (2, 1, 2), (1, 1, 3), (3, 1, 3), (1, 2, 99)] {
        assert!(c.transfer(from, to, tab).is_err());
    }
    assert!(c.commit(c.revision(), c.windows().to_vec(), 99).is_err());
    let mut invalid = c.windows().to_vec();
    invalid[1].1.active = 99;
    assert!(c.commit(c.revision(), invalid, 1).is_err());
    assert!(
        c.commit(c.revision(), vec![c.windows()[0].clone()], 1)
            .is_err()
    );
    assert!(c.desktop == before);
    drop(c);
    assert!(open(dir.path()).desktop == before);
}

#[test]
fn window_and_tab_ids_are_scoped_and_never_reissued_after_removal() {
    let dir = tempdir().unwrap();
    let mut c = two_windows(dir.path());
    assert!(Controller::open(dir.path(), 1, Book::default()).is_err());
    c.transfer(1, 2, 3).unwrap();
    c.transfer(2, 1, 3).unwrap();
    assert_eq!(c.windows()[0].1.layouts[0].tabs[0].id, 4);
    c.remove(2).unwrap();
    assert!(c.remove(1).is_err());
    drop(c);
    assert!(Controller::open(dir.path(), 2, Book::default()).is_err());
    let mut c = open(dir.path());
    for expected in 3..=9 {
        assert_eq!(c.create().unwrap(), expected);
    }
    assert!(c.create().is_err());
    c.remove(9).unwrap();
    assert_eq!(c.active(), 8);
}

#[test]
fn new_window_inherits_only_active_language_and_density() {
    let dir = tempdir().unwrap();
    let mut c = two_windows(dir.path());
    c.transfer(1, 2, 3).unwrap();
    c.create().unwrap();
    let new = &c.windows()[2].1;
    assert_eq!(new.language, "it");
    assert!(new.compact && new.layouts == Book::default().layouts);
}

#[test]
fn known_failure_keeps_prior_snapshot_until_retry_or_explicit_cancellation() {
    let dir = tempdir().unwrap();
    let mut c = two_windows(dir.path());
    let before = c.desktop.clone();
    for cancel in [true, false] {
        c.fault = Some(Fault::Full);
        assert!(c.transfer(1, 2, 3).is_err());
        assert!(c.applied(c.revision()).is_err());
        assert_eq!(c.state(), "dirty");
        assert!(c.desktop == before);
        assert!(c.create().is_err());
        if cancel {
            c.rollback().unwrap();
            assert_eq!(c.state(), "saved");
            assert!(c.desktop == before);
        } else {
            c.repair().unwrap();
            assert_eq!((c.revision(), c.active(), c.state()), (5, 2, "saved"));
        }
    }
}

#[test]
fn failed_readback_after_rejection_freezes_rollback_and_keeps_the_same_intent() {
    let dir = tempdir().unwrap();
    let mut c = two_windows(dir.path());
    let candidate = c.move_candidate(1, 2, 3).unwrap();
    c.fault = Some(Fault::Full);
    assert!(
        c.write(Write {
            intent: 88,
            candidate: candidate.clone()
        })
        .is_err()
    );
    assert_eq!(c.state(), "dirty");
    drop(c.store.take());
    assert!(c.repair().is_err());
    assert_eq!((c.revision(), c.state()), (4, "uncertain"));
    assert!(c.rollback().is_err() && c.create().is_err());
    c.repair().unwrap();
    assert_eq!((c.revision(), c.state()), (5, "saved"));
    assert!(c.windows() == candidate.windows);
    assert_eq!(
        c.store.as_ref().unwrap().lookup(88, &candidate).unwrap(),
        Some(Receipt { revision: 5 })
    );
}

#[test]
fn uncertain_blocks_mutations_until_fresh_lookup_and_verified_reload() {
    for fault in [Fault::BeforeCommit, Fault::LostResponse] {
        let dir = tempdir().unwrap();
        let mut c = two_windows(dir.path());
        c.fault = Some(fault);
        assert!(c.transfer(1, 2, 3).is_err());
        assert!(c.applied(c.revision()).is_err());
        assert_eq!((c.revision(), c.state()), (4, "uncertain"));
        assert!(c.remove(1).is_err() && c.rollback().is_err());
        drop(c.store.take());
        let other_writer = open(dir.path());
        assert!(c.repair().is_err());
        assert_eq!(c.state(), "uncertain");
        drop(other_writer);
        c.repair().unwrap();
        c.repair().unwrap();
        assert_eq!((c.revision(), c.active(), c.state()), (5, 2, "saved"));
        assert_eq!(c.windows()[1].1.layouts[0].tabs.len(), 2);
    }
}

#[test]
fn later_edit_wins_during_repair_whether_or_not_the_original_was_committed() {
    for (fault, committed) in [(Fault::BeforeCommit, false), (Fault::LostResponse, true)] {
        let dir = tempdir().unwrap();
        let mut c = two_windows(dir.path());
        c.fault = Some(fault);
        assert!(c.transfer(1, 2, 3).is_err());
        drop(c.store.take());
        let mut other = open(dir.path());
        other.create().unwrap();
        let latest = other.desktop.clone();
        drop(other);
        assert_eq!(c.repair().is_ok(), committed);
        assert!(c.desktop == latest);
        assert_eq!(c.state(), "saved");
    }
}

#[test]
fn a_b_a_cannot_revive_a_stale_revision_or_read_from_another_window() {
    let dir = tempdir().unwrap();
    let mut c = two_windows(dir.path());
    let mut engine = crate::engine::Controller::default();
    let old = engine.read_title(2);
    let stale = c.move_candidate(1, 2, 3).unwrap();
    for id in [2, 1] {
        c.commit(c.revision(), c.windows().to_vec(), id).unwrap();
        engine.invalidate();
        engine.read_title(2);
    }
    assert!(!engine.accept_title(2, &old));
    assert!(!crate::engine::Controller::default().accept_title(2, &old));
    assert!(c.commit(stale.revision, c.windows().to_vec(), 1).is_err());
    assert!(c.applied(stale.revision).is_err());
    assert_eq!(c.state(), "saved");
    c.applied(c.revision()).unwrap();
    assert!(
        c.write(Write {
            intent: 77,
            candidate: stale
        })
        .is_err()
    );
    assert_eq!((c.revision(), c.active(), c.state()), (6, 1, "applied"));
}

#[test]
fn process_loss_and_exact_retry_after_later_edit() {
    const CUT: &str = "RUSTRIVA_TEST_DESKTOP_CUT";
    if let Ok(cut) = env::var(CUT) {
        assert!(Path::new("profile.sqlite").is_file());
        let mut c = open(Path::new("."));
        assert_eq!(c.revision(), 4);
        let candidate = c.move_candidate(1, 2, 3).unwrap();
        match cut.as_str() {
            "before" => c.fault = Some(Fault::BeforeCommit),
            "reply" => c.fault = Some(Fault::LostResponse),
            "projection" => {}
            _ => panic!("Unknown interruption point"),
        }
        let result = c.write(Write {
            intent: 55,
            candidate,
        });
        if cut == "projection" {
            result.unwrap();
            let first = Session::from_book(c.windows()[0].1.clone());
            assert_eq!(first.space().tabs.len(), 1);
        } else {
            assert!(result.is_err());
        }
        process::exit(73);
    }
    for cut in ["before", "reply", "projection"] {
        let dir = tempdir().unwrap();
        let c = two_windows(dir.path());
        let candidate = c.move_candidate(1, 2, 3).unwrap();
        drop(c);
        let child = process::Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "controller::tests::process_loss_and_exact_retry_after_later_edit",
            ])
            .current_dir(dir.path())
            .env(CUT, cut)
            .output()
            .unwrap();
        assert_eq!(child.status.code(), Some(73));
        let mut c = open(dir.path());
        assert_eq!(c.revision(), if cut == "before" { 4 } else { 5 });
        let retry = || Write {
            intent: 55,
            candidate: candidate.clone(),
        };
        assert_eq!(c.write(retry()).unwrap().revision, 5);
        assert_eq!(c.revision(), 5);
        assert!(c.windows() == candidate.windows);
        c.create().unwrap();
        let later = c.desktop.clone();
        assert_eq!(c.write(retry()).unwrap().revision, 5);
        let mut changed = retry();
        changed.candidate.active = 1;
        assert!(c.write(changed).is_err());
        assert!(c.desktop == later && c.revision() == 6);
        drop(c);
        assert!(open(dir.path()).desktop == later);
    }
}
