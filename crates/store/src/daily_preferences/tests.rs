use super::*;
use crate::{Book, Desktop, DesktopStore, Group, Layout, SavedTab};
use std::{env, process};
use tempfile::tempdir;

const PROFILE: u128 = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Cut {
    BeforePublish = 60,
    AfterPublish = 61,
}

fn choice(revision: u64) -> DailyPreferences {
    DailyPreferences {
        startup: Startup::NewTab,
        zoom: 125,
        contrast: true,
        search: Search::DuckDuckGo,
        completed: true,
        revision,
    }
}

#[test]
fn defaults_and_rejected_first_saves_leave_no_files() {
    let home = tempdir().unwrap();
    let base = home.path().join("Profile");
    let defaults = DailyPreferences::default();
    assert_eq!(defaults.startup, Startup::Restore);
    assert_eq!(defaults.zoom, 100);
    assert_eq!(defaults.search, Search::Off);
    assert!(!defaults.contrast && !defaults.completed);
    assert_eq!(defaults.revision, 0);
    assert_eq!(DailyPreferences::load(&base, PROFILE), Ok(defaults));
    assert!(!base.exists());
    fs::create_dir(&base).unwrap();
    assert_eq!(DailyPreferences::load(&base, PROFILE), Ok(defaults));
    assert_eq!(DailyPreferences::load(&base, 0), Err(InvalidId));
    assert_eq!(defaults.save(&base, 0), Err(InvalidId));
    assert_eq!(choice(1).save(&base, PROFILE), Err(Conflict(0)));
    assert_eq!(choice(u64::MAX).save(&base, PROFILE), Err(InvalidChange));
    assert_eq!(
        DailyPreferences {
            zoom: 99,
            ..defaults
        }
        .save(&base, PROFILE),
        Err(InvalidChange)
    );
    assert_eq!(fs::read_dir(&base).unwrap().count(), 0);
}

#[test]
fn exact_revisions_and_profile_binding_survive_reopen() {
    let first = tempdir().unwrap();
    let second = tempdir().unwrap();
    assert_eq!(choice(0).save(&first, PROFILE), Ok(choice(1)));
    assert_eq!(DailyPreferences::load(&first, PROFILE), Ok(choice(1)));
    assert_eq!(DailyPreferences::load(&first, 1), Err(ProfileMismatch));
    assert_eq!(choice(1).save(&first, 1), Err(ProfileMismatch));
    assert_eq!(choice(0).save(&first, PROFILE), Err(Conflict(1)));
    assert_eq!(choice(2).save(&first, PROFILE), Err(Conflict(1)));
    let mut current = choice(1);
    for zoom in [80, 90, 100, 110, 125, 150] {
        current.zoom = zoom;
        current.startup = Startup::Restore;
        current.search = Search::Bing;
        let next = current.save(&first, PROFILE).unwrap();
        current.revision += 1;
        assert_eq!(next, current);
        assert_eq!(DailyPreferences::load(&first, PROFILE), Ok(current));
    }
    assert_eq!(
        DailyPreferences::load(&second, 1),
        Ok(DailyPreferences::default())
    );
    let other = DailyPreferences::default().save(&second, 1).unwrap();
    assert_eq!(DailyPreferences::load(&second, 1), Ok(other));
    assert_eq!(DailyPreferences::load(&first, PROFILE), Ok(current));
    assert_eq!(fs::read_dir(first.path()).unwrap().count(), 2);
}

#[test]
fn future_or_corrupt_state_keeps_its_bytes() {
    for sql in [
        "PRAGMA user_version=2; CREATE TABLE opaque(payload BLOB); INSERT INTO opaque VALUES(x'ABCD');",
        "ALTER TABLE preferences ADD opaque BLOB; UPDATE preferences SET opaque=x'ABCD';",
        "PRAGMA ignore_check_constraints=ON; UPDATE preferences SET zoom=123;",
        "PRAGMA ignore_check_constraints=ON; UPDATE preferences SET completed=2;",
        "PRAGMA ignore_check_constraints=ON; UPDATE preferences SET revision=0;",
        "PRAGMA ignore_check_constraints=ON; INSERT INTO preferences SELECT 2,profile,revision,startup,zoom,contrast,search,completed FROM preferences;",
        "DELETE FROM preferences;",
    ] {
        let base = tempdir().unwrap();
        choice(0).save(&base, PROFILE).unwrap();
        let path = base.path().join(DB);
        let db = Connection::open(&path).unwrap();
        db.execute_batch(sql).unwrap();
        drop(db);
        let before = fs::read(&path).unwrap();
        assert_eq!(
            DailyPreferences::load(&base, PROFILE),
            Err(RecoveryRequired),
            "{sql}"
        );
        assert_eq!(choice(1).save(&base, PROFILE), Err(RecoveryRequired));
        assert_eq!(fs::read(path).unwrap(), before);
        assert_eq!(fs::read_dir(base.path()).unwrap().count(), 2);
    }
}

#[test]
fn refuses_wal_headers_and_foreign_destinations_without_writing() {
    let base = tempdir().unwrap();
    choice(0).save(&base, PROFILE).unwrap();
    let path = base.path().join(DB);
    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "journal_mode", "WAL").unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    assert_eq!(
        DailyPreferences::load(&base, PROFILE),
        Err(RecoveryRequired)
    );
    assert_eq!(choice(1).save(&base, PROFILE), Err(RecoveryRequired));
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(fs::read_dir(base.path()).unwrap().count(), 2);

    let other = tempdir().unwrap();
    let foreign = other.path().join(DB);
    fs::create_dir(&foreign).unwrap();
    assert_eq!(
        DailyPreferences::load(&other, PROFILE),
        Err(RecoveryRequired)
    );
    assert_eq!(choice(0).save(&other, PROFILE), Err(RecoveryRequired));
    assert_eq!(fs::read_dir(other.path()).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn links_in_reserved_paths_cannot_redirect_a_save() {
    use std::os::unix::fs::symlink;

    let home = tempdir().unwrap();
    let base = home.path().join("Profile");
    fs::create_dir(&base).unwrap();
    let alias = home.path().join("Alias");
    symlink(&base, &alias).unwrap();
    assert_eq!(
        DailyPreferences::load(&alias, PROFILE),
        Err(RecoveryRequired)
    );
    assert_eq!(choice(0).save(&alias, PROFILE), Err(RecoveryRequired));

    let sentinel = home.path().join("sentinel");
    fs::write(&sentinel, b"unrelated contents").unwrap();
    for name in [DB, LOCK, PENDING, "daily-preferences.sqlite-wal"] {
        let link = base.join(name);
        symlink(&sentinel, &link).unwrap();
        assert_eq!(choice(0).save(&base, PROFILE), Err(RecoveryRequired));
        assert_eq!(fs::read(&sentinel).unwrap(), b"unrelated contents");
        assert!(link.is_symlink());
        fs::remove_file(link).unwrap();
    }
    assert_eq!(choice(0).save(&base, PROFILE), Ok(choice(1)));
}

#[test]
fn revision_exhaustion_and_writer_collision() {
    let base = tempdir().unwrap();
    choice(0).save(&base, PROFILE).unwrap();
    {
        let lock = File::options()
            .read(true)
            .write(true)
            .open(base.path().join(LOCK))
            .unwrap();
        lock.try_lock().unwrap();
        assert_eq!(choice(1).save(&base, PROFILE), Err(ProfileInUse));
        assert_eq!(DailyPreferences::load(&base, PROFILE), Ok(choice(1)));
    }
    let path = base.path().join(DB);
    let db = Connection::open(&path).unwrap();
    db.execute("UPDATE preferences SET revision=?1", [MAX_REVISION])
        .unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    assert_eq!(
        DailyPreferences::load(&base, PROFILE),
        Ok(choice(MAX_REVISION))
    );
    assert_eq!(
        choice(MAX_REVISION).save(&base, PROFILE),
        Err(RevisionExhausted)
    );
    assert_eq!(fs::read(path).unwrap(), before);
}

fn graph() -> Desktop {
    let mut main = Book {
        issued: 52,
        active: 1,
        ..Book::default()
    };
    let mut tabs: Vec<_> = (4..=51)
        .map(|id| SavedTab::plain(id, Some("https://example.test/duplicate".into())))
        .collect();
    tabs[0].pinned = true;
    tabs[1].group = Some(52);
    tabs[2].group = Some(52);
    main.layouts.push(Layout {
        id: 3,
        name: "Study".into(),
        selected: 31,
        tabs,
        groups: vec![Group {
            id: 52,
            name: "Read later".into(),
            color: "blue".into(),
            collapsed: true,
        }],
    });
    // Two windows with 50 total tabs; the second window is selected.
    Desktop {
        revision: 0,
        active: 7,
        high_water: 7,
        windows: vec![(3, main), (7, Book::default())],
    }
}

#[test]
fn process_loss_at_publish_boundaries_preserves_the_50_tab_saved_graph() {
    const MODE: &str = "RUSTRIVA_TEST_DAILY_WRITER";
    if let Ok(mode) = env::var(MODE) {
        let base = Path::new(".");
        let state = DailyPreferences::load(base, PROFILE).unwrap();
        let cut = match mode.as_str() {
            "before" => Cut::BeforePublish,
            "after" => Cut::AfterPublish,
            _ => panic!("unknown cut"),
        };
        choice(state.revision)
            .save_inner(base, PROFILE, Some(cut))
            .unwrap();
        panic!("publication cut did not fire");
    }

    let base = tempdir().unwrap();
    let graph_dir = base.path().join("Desktop-0.4");
    fs::create_dir(&graph_dir).unwrap();
    let mut graph = graph();
    assert_eq!(
        graph
            .windows
            .iter()
            .flat_map(|(_, book)| &book.layouts)
            .map(|layout| layout.tabs.len())
            .sum::<usize>(),
        50
    );
    let mut desktop = DesktopStore::open(&graph_dir, PROFILE).unwrap();
    graph.revision = desktop.commit(1, &graph).unwrap().receipt().revision;
    let identity = desktop.identity();
    drop(desktop);
    let graph_bytes = fs::read(graph_dir.join("profile.sqlite")).unwrap();
    let lock_bytes = fs::read(graph_dir.join("profile.lock")).unwrap();
    let interrupt = |mode: &str, code| {
        let result = process::Command::new(env::current_exe().unwrap())
            .current_dir(base.path())
            .args(["--exact", "daily_preferences::tests::process_loss_at_publish_boundaries_preserves_the_50_tab_saved_graph"])
            .env(MODE, mode)
            .output()
            .unwrap();
        assert_eq!(
            result.status.code(),
            Some(code),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    };
    let check_graph = || {
        assert_eq!(
            fs::read(graph_dir.join("profile.sqlite")).unwrap(),
            graph_bytes
        );
        assert_eq!(
            fs::read(graph_dir.join("profile.lock")).unwrap(),
            lock_bytes
        );
        let reopened = DesktopStore::open(&graph_dir, PROFILE).unwrap();
        assert!(reopened.load().unwrap().as_ref() == Some(&graph));
        assert_eq!(reopened.identity(), identity);
    };

    interrupt("before", 60);
    assert_eq!(
        DailyPreferences::load(&base, PROFILE),
        Ok(DailyPreferences::default())
    );
    assert!(!base.path().join(DB).exists());
    assert!(base.path().join(PENDING).is_file());
    check_graph();

    interrupt("after", 61);
    assert_eq!(DailyPreferences::load(&base, PROFILE), Ok(choice(1)));
    assert!(!base.path().join(PENDING).exists());
    check_graph();

    let preferences_bytes = fs::read(base.path().join(DB)).unwrap();
    interrupt("before", 60);
    assert_eq!(DailyPreferences::load(&base, PROFILE), Ok(choice(1)));
    assert_eq!(fs::read(base.path().join(DB)).unwrap(), preferences_bytes);
    check_graph();

    interrupt("after", 61);
    assert_eq!(DailyPreferences::load(&base, PROFILE), Ok(choice(2)));
    assert_eq!(choice(1).save(&base, PROFILE), Err(Conflict(2)));
    assert!(!base.path().join(PENDING).exists());
    check_graph();
}
