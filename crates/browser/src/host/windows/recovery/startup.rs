//! Reopen the same synthetic profile in five native processes per language.
use super::*;
use crate::options::{StartupLanguage, StartupStage};
use rustriva_store::{
    Desktop as SavedDesktop, Group, Layout, SavedTab, daily_preferences::Startup,
};
use std::net::TcpListener;

const PREFIX: &str = "rustriva-startup-";
const PROFILE: &str = "profile";
const OWNER: u128 = 1;

pub(super) fn run() -> Result {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .and_then(|socket| {
            socket.set_nonblocking(true)?;
            Ok(socket)
        })
        .map_err(|_| "Cannot bind the startup fixture.")?;
    let port = listener.local_addr().map_err(|_| FAILED)?.port();
    for language in StartupLanguage::ALL {
        let scratch = tempfile::Builder::new()
            .prefix(PREFIX)
            .tempdir()
            .map_err(|_| FAILED)?;
        let result = roundtrip(scratch.path(), &listener, port, language);
        privacy::remove(scratch.path())?;
        result?;
        println!(
            "PASS: startup {} first run, Not now, restore, new tab, repeat, zero fixture connections",
            language.as_str()
        );
    }
    Ok(())
}

fn roundtrip(dir: &Path, listener: &TcpListener, port: u16, language: StartupLanguage) -> Result {
    let base = dir.join(PROFILE);
    for stage in StartupStage::ALL {
        let result = (|| {
            if stage == StartupStage::Restore {
                seed(&base, port, language)?;
            }
            run_child(dir, listener, port, language, stage)?;
            readback(
                &base,
                &expected_graph(port, language, stage),
                preferences(stage),
            )
        })();
        result.map_err(|error| {
            format!("Startup {} {}: {error}", language.as_str(), stage.as_str())
        })?;
    }
    Ok(())
}

fn run_child(
    dir: &Path,
    listener: &TcpListener,
    port: u16,
    language: StartupLanguage,
    stage: StartupStage,
) -> Result {
    let mut child = Command::new(std::env::current_exe().map_err(|_| FAILED)?)
        .args([
            "--check-startup-stage",
            &port.to_string(),
            language.as_str(),
            stage.as_str(),
        ])
        .current_dir(dir)
        .stdin(Stdio::null())
        .spawn()
        .map_err(|_| "Cannot start the native startup fixture.")?;
    let deadline = Instant::now() + Duration::from_secs(55);
    let result = (|| loop {
        no_connection(listener)?;
        if let Some(status) = child.try_wait().map_err(|_| FAILED)? {
            no_connection(listener)?;
            return if status.success() {
                Ok(())
            } else {
                Err("Native startup process failed.".into())
            };
        }
        if Instant::now() >= deadline {
            return Err("Native startup process timed out.".into());
        }
        std::thread::sleep(Duration::from_millis(25));
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

fn no_connection(listener: &TcpListener) -> Result {
    match listener.accept() {
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(()),
        Ok(_) => Err("A saved page contacted the startup fixture.".into()),
        Err(_) => Err("Cannot check the startup fixture listener.".into()),
    }
}

fn checked_profile(stage: StartupStage) -> Result<PathBuf> {
    let dir = std::env::current_dir().map_err(|_| FAILED)?;
    let temp = std::env::temp_dir().canonicalize().map_err(|_| FAILED)?;
    let root = dir.canonicalize().map_err(|_| FAILED)?;
    if root.parent() != Some(temp.as_path())
        || !root
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(PREFIX))
    {
        return Err("The startup stage requires its disposable fixture directory.".into());
    }
    let base = root.join(PROFILE);
    if stage == StartupStage::FirstRun {
        if root.read_dir().map_err(|_| FAILED)?.next().is_some() {
            return Err("The first startup requires an empty fixture directory.".into());
        }
    } else {
        for path in [&base, &base.join("Desktop-0.4"), &base.join("WebView")] {
            match path.canonicalize() {
                Ok(canonical) if canonical == *path => {}
                Err(error)
                    if error.kind() == io::ErrorKind::NotFound && path.ends_with("WebView") =>
                {
                    // The incognito engine need not create an on-disk context.
                    if path.symlink_metadata().is_ok() {
                        return Err(FAILED.into());
                    }
                }
                _ => return Err(FAILED.into()),
            }
        }
    }
    Ok(dir.join(PROFILE))
}

pub(super) fn run_stage(port: u16, language: StartupLanguage, stage: StartupStage) -> Result {
    let base = checked_profile(stage)?;
    let before = match stage {
        StartupStage::FirstRun => None,
        StartupStage::Dismissed => Some((StartupStage::FirstRun, StartupStage::FirstRun)),
        StartupStage::Restore => Some((StartupStage::Restore, StartupStage::Dismissed)),
        StartupStage::NewTab => Some((StartupStage::Restore, StartupStage::Restore)),
        StartupStage::ReopenNewTab => Some((StartupStage::NewTab, StartupStage::NewTab)),
    };
    if let Some((graph, settings)) = before {
        readback(
            &base,
            &expected_graph(port, language, graph),
            preferences(settings),
        )?;
    }
    let mut scenario = Scenario::Startup(Box::new(Probe {
        port,
        stage,
        expected: expected_graph(port, language, stage),
        started: HashSet::new(),
        seen: HashSet::new(),
        done: false,
    }));
    // Scenario::port keeps the native stores disposable and disables regular
    // profile integration while Browser::attach applies the saved startup mode.
    super::super::run(base, 1, &mut scenario)?;
    scenario.finish()
}

pub(in super::super) struct Probe {
    pub(super) port: u16,
    stage: StartupStage,
    expected: SavedDesktop,
    started: HashSet<u32>,
    seen: HashSet<u32>,
    done: bool,
}

impl Probe {
    pub(super) fn deadline_error(&self) -> String {
        format!(
            "Startup toolbar timed out. stage={} ready={} projected={}",
            self.stage.as_str(),
            self.started.len(),
            self.seen.len()
        )
    }

    pub(super) fn finish(self) -> Result {
        if self.done {
            Ok(())
        } else {
            Err("Startup closed before verification.".into())
        }
    }

    pub(super) fn intercept(
        &mut self,
        browser: &mut Browser,
        key: u64,
        text: &str,
    ) -> Result<Option<bool>> {
        let host = browser.host_mut(key)?;
        let id = host.window_id;
        match text {
            "ready" => {
                if self.started.insert(id) {
                    let (_, book) = self
                        .expected
                        .windows
                        .iter()
                        .find(|(window, _)| *window == id)
                        .ok_or("Unexpected startup window.")?;
                    let windows = self.expected.windows.iter().map(|(id, book)| {
                        json!({"id":id,"active":*id==self.expected.active,"closed":false,"workspace":book.layouts[book.active].id})
                    }).collect::<Vec<_>>();
                    host.window.set_visible(true);
                    host.send_state()?;
                    let expected = json!({"stage":self.stage.as_str(), "id":id, "book":book, "windows":windows});
                    host.toolbar
                        .evaluate_script(&format!("{}({expected})", include_str!("startup.js")))
                        .map_err(|_| FAILED)?;
                }
            }
            "startup-projected" if self.started.contains(&id) && self.seen.insert(id) => {
                if self.seen.len() == self.expected.windows.len() {
                    self.verify(browser)?;
                    if self.stage == StartupStage::Restore {
                        let active = browser.key(1, self.expected.active).ok_or(FAILED)?;
                        browser
                            .host_mut(active)?
                            .toolbar
                            .evaluate_script("window.selectStartupForCheck()")
                            .map_err(|_| FAILED)?;
                    } else {
                        self.done = true;
                    }
                }
            }
            "startup-selected"
                if self.stage == StartupStage::Restore
                    && id == self.expected.active
                    && self.seen.len() == self.expected.windows.len() =>
            {
                self.verify(browser)?;
                self.done = true;
            }
            _ => {
                if let Some(checkpoint) = text.strip_prefix("startup-error:")
                    && [
                        "welcome",
                        "dismiss",
                        "projection",
                        "settings",
                        "selection",
                        "close",
                    ]
                    .contains(&checkpoint)
                {
                    return Err(format!(
                        "Startup toolbar verification failed. checkpoint={checkpoint}"
                    ));
                }
                return Ok(None);
            }
        }
        Ok(Some(self.done))
    }

    fn verify(&self, browser: &Browser) -> Result {
        let control = &browser.profiles.get(&1).ok_or(FAILED)?.control;
        if control.windows() != self.expected.windows
            || control.active() != self.expected.active
            || control.revision() != self.expected.revision
            || control.state() != "applied"
            || browser.hosts.len() != self.expected.windows.len()
        {
            return Err("The startup controller changed the ordered fixture graph.".into());
        }
        for (id, book) in &self.expected.windows {
            let key = browser.key(1, *id).ok_or(FAILED)?;
            let host = &browser.hosts[&key];
            if !host.disposable
                || !host.views.is_empty()
                || host.visible.is_some()
                || host.secondary.is_some()
                || host.session.book() != *book
            {
                return Err("Startup did not project the exact unloaded workspaces.".into());
            }
        }
        Ok(())
    }
}

fn preferences(stage: StartupStage) -> DailyPreferences {
    let new_tab = !matches!(stage, StartupStage::FirstRun | StartupStage::Dismissed);
    DailyPreferences {
        startup: if new_tab {
            Startup::NewTab
        } else {
            Startup::Restore
        },
        completed: true,
        revision: if new_tab { 2 } else { 1 },
        ..DailyPreferences::default()
    }
}

fn readback(base: &Path, graph: &SavedDesktop, settings: DailyPreferences) -> Result {
    let store =
        DesktopStore::open(base.join("Desktop-0.4"), OWNER).map_err(crate::controller::problem)?;
    if store.load().map_err(crate::controller::problem)?.as_ref() != Some(graph) {
        return Err("The SQLite startup graph differed from the expected ordered graph.".into());
    }
    if DailyPreferences::load(base, OWNER).map_err(crate::controller::problem)? != settings {
        return Err("The SQLite daily preferences did not preserve the requested choices.".into());
    }
    Ok(())
}

fn seed(base: &Path, port: u16, language: StartupLanguage) -> Result {
    let mut graph = expected_graph(port, language, StartupStage::Restore);
    graph.revision -= 1;
    let mut store =
        DesktopStore::open(base.join("Desktop-0.4"), OWNER).map_err(crate::controller::problem)?;
    store
        .commit(1, &graph)
        .map_err(crate::controller::problem)?;
    Ok(())
}

fn expected_graph(port: u16, language: StartupLanguage, stage: StartupStage) -> SavedDesktop {
    let first = Book {
        language: language.as_str().into(),
        ..Book::default()
    };
    let fresh_revision = if language == StartupLanguage::Italian {
        2
    } else {
        1
    };
    if matches!(stage, StartupStage::FirstRun | StartupStage::Dismissed) {
        return SavedDesktop {
            revision: fresh_revision,
            active: 1,
            high_water: 1,
            windows: vec![(1, first)],
        };
    }
    let tab = |id, page| SavedTab::plain(id, Some(format!("http://127.0.0.1:{port}/{page}")));
    let pinned = |id| SavedTab {
        pinned: true,
        ..tab(id, "same")
    };
    let grouped = |id| SavedTab {
        group: Some(14),
        ..tab(id, "same")
    };
    let mut other = first;
    other.issued = 4;
    other.layouts[0].tabs = vec![pinned(2), tab(4, "other-window")];
    other.layouts[0].selected = 1;
    let mut active = Book {
        issued: 31,
        language: language.as_str().into(),
        compact: false,
        active: 1,
        layouts: vec![
            Layout {
                id: 20,
                name: "Archive".into(),
                selected: 1,
                tabs: vec![tab(22, "archive"), tab(21, "archive-selected")],
                groups: vec![],
            },
            Layout {
                id: 10,
                name: "Study".into(),
                selected: 3,
                tabs: vec![pinned(11), grouped(15), grouped(13), tab(12, "selected")],
                groups: vec![Group {
                    id: 14,
                    name: "Reading".into(),
                    color: "green".into(),
                    collapsed: true,
                }],
            },
        ],
    };
    let blank = matches!(stage, StartupStage::NewTab | StartupStage::ReopenNewTab);
    if blank {
        active.issued = 32;
        active.layouts[1].tabs.push(SavedTab::plain(32, None));
        active.layouts[1].selected = 4;
    }
    SavedDesktop {
        revision: fresh_revision + 1 + u64::from(blank),
        active: 7,
        high_water: 7,
        windows: vec![(7, active), (1, other)],
    }
}

#[cfg(test)]
#[test]
fn startup_fixture_matches_a_real_store_reopen() {
    for language in StartupLanguage::ALL {
        let scratch = tempfile::tempdir().unwrap();
        let base = scratch.path();
        let graph_dir = base.join("Desktop-0.4");
        std::fs::create_dir(&graph_dir).unwrap();
        let fresh = expected_graph(8123, language, StartupStage::FirstRun);
        let mut initial = Desktop::open(&graph_dir, OWNER, Book::default()).unwrap();
        if language == StartupLanguage::Italian {
            initial
                .commit(initial.revision(), fresh.windows.clone(), 1)
                .unwrap();
        }
        drop(initial);
        let dismissed = DailyPreferences {
            completed: true,
            ..DailyPreferences::default()
        };
        let dismissed = dismissed.save(base, OWNER).unwrap();
        readback(base, &fresh, dismissed).unwrap();
        seed(base, 8123, language).unwrap();
        for stage in [
            StartupStage::Restore,
            StartupStage::NewTab,
            StartupStage::ReopenNewTab,
        ] {
            let saved = DailyPreferences::load(base, OWNER).unwrap();
            let mut controller = Desktop::open(&graph_dir, OWNER, Book::default()).unwrap();
            controller
                .startup(
                    controller.revision(),
                    daily::startup(Policy::default(), &saved),
                )
                .unwrap();
            drop(controller);
            readback(base, &expected_graph(8123, language, stage), saved).unwrap();
            if stage == StartupStage::Restore {
                let saved = DailyPreferences {
                    startup: Startup::NewTab,
                    ..saved
                };
                assert_eq!(saved.save(base, OWNER).unwrap(), preferences(stage));
            }
        }
        scratch.close().unwrap();
    }
}
