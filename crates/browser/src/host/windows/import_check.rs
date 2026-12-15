//! Hidden native Setup and Settings import checks on a disposable regular profile.
use super::{Browser, Message, Policy, Result, Role, Scenario, import, privacy, run_desktop};
use rustriva_core::transfer::ImportGraph;
use rustriva_store::import::ImportStore;
use std::{collections::HashSet, path::Path};

const PROFILE: u8 = 1;
const OPEN_SETTINGS: &str = "daily-settings";
const CLOSE_SETTINGS: &str = "daily-settings-close";
const PREVIEW: &[&str] = &[OPEN_SETTINGS, CLOSE_SETTINGS, "preview"];

struct Step {
    name: &'static str,
    commands: &'static [&'static str],
    language: &'static str,
    revision: u64,
    modal: bool,
}

const STEPS: &[Step] = &[
    step("launch", &[], "en", 0, false),
    step("setup-en-preview", PREVIEW, "en", 0, true),
    step("setup-en-cancel", &["cancel"], "en", 0, false),
    step("settings-en-preview", PREVIEW, "en", 0, true),
    step("settings-en-applied", &["apply"], "en", 1, true),
    step(
        "settings-it-preview",
        &[
            "cancel",
            "language",
            OPEN_SETTINGS,
            CLOSE_SETTINGS,
            "preview",
        ],
        "it",
        1,
        true,
    ),
    step("settings-it-cancel", &["cancel"], "it", 1, false),
    step("setup-it-preview", PREVIEW, "it", 1, true),
    step("setup-it-applied", &["copy"], "it", 2, true),
    step(
        "settings-it-keep",
        &["cancel", OPEN_SETTINGS, CLOSE_SETTINGS, "history"],
        "it",
        2,
        true,
    ),
    step("settings-it-undone", &["undo"], "it", 3, true),
    step(
        "setup-en-keep",
        &[
            "history",
            "cancel",
            "language",
            OPEN_SETTINGS,
            CLOSE_SETTINGS,
            "history",
        ],
        "en",
        3,
        true,
    ),
    step("setup-en-undone", &["undo"], "en", 4, true),
    step("complete", &["history", "cancel"], "en", 4, false),
];

const fn step(
    name: &'static str,
    commands: &'static [&'static str],
    language: &'static str,
    revision: u64,
    modal: bool,
) -> Step {
    Step {
        name,
        commands,
        language,
        revision,
        modal,
    }
}

pub(super) fn run(port: u16, policy: Policy) -> Result {
    let dir = tempfile::Builder::new()
        .prefix("rustriva-import-routes-")
        .tempdir()
        .map_err(|_| "Cannot create isolated import profile.")?;
    let mut probe = Probe {
        port,
        ready: false,
        step: 0,
        command: 0,
        desktop_revision: None,
        language_changes: 0,
        first: None,
        second: None,
    };
    let result = run_desktop(
        dir.path().to_owned(),
        PROFILE,
        &mut Scenario::Regular {
            policy,
            external: None,
        },
        Some(&mut probe),
    );
    privacy::remove(dir.path()).map_err(|_| "Cannot remove isolated import profile.")?;
    result?;
    if probe.step != STEPS.len() {
        return Err(probe.error("closed"));
    }
    println!("PASS: native Setup and Settings imports en/it, two copies and two undos");
    Ok(())
}

pub(super) struct Probe {
    pub(super) port: u16,
    ready: bool,
    step: usize,
    command: usize,
    desktop_revision: Option<u64>,
    language_changes: u64,
    first: Option<ImportGraph>,
    second: Option<ImportGraph>,
}

impl Probe {
    pub(super) fn error(&self, cause: &str) -> String {
        let stage = STEPS.get(self.step).map_or("complete", |step| step.name);
        format!("Import routes failed. stage={stage} cause={cause}")
    }

    pub(super) fn observe(
        &mut self,
        browser: &mut Browser,
        key: u64,
        event: &Message,
    ) -> Result<Option<bool>> {
        let host = &browser.hosts[&key];
        if host.role != Role::Regular(PROFILE)
            || !host.disposable
            || host.window.is_visible()
            || !host.views.is_empty()
            || browser.hosts.len() != 1
            || matches!(
                event,
                Message::OpenImport(_) | Message::Visited(..) | Message::Title(..)
            )
        {
            return Err(self.error("isolation"));
        }
        let Message::Shell(raw) = event else {
            return Ok(None);
        };
        if raw == "ready" && !self.ready {
            self.ready = true;
            let host = browser.host_mut(key).map_err(|_| self.error("toolbar"))?;
            host.send_state().map_err(|_| self.error("toolbar"))?;
            host.toolbar
                .evaluate_script(include_str!("../../check-import-routes.js"))
                .map_err(|_| self.error("toolbar"))?;
            return Ok(Some(false));
        }
        let step = &STEPS[self.step];
        if let Some(marker) = raw.strip_prefix("import-routes:") {
            if let Some(cause) = marker.strip_prefix("failed:") {
                let cause = match cause {
                    "await-initial" | "await-checkpoint" | "await-settings"
                    | "await-import-view" | "await-close" | "await-close-focus"
                    | "await-language" | "control" | "label" | "dialog-state" | "focus"
                    | "accessibility" | "content" | "preview-counts" | "duplicate-consent"
                    | "busy-controls" | "history" | "desktop-state" => cause,
                    _ => "toolbar",
                };
                return Err(self.error(cause));
            }
            if marker != step.name || self.command != step.commands.len() {
                return Err(self.error("checkpoint"));
            }
            let control = &browser.profiles[&PROFILE].control;
            let baseline = *self.desktop_revision.get_or_insert(control.revision());
            let mut book = host.session.book();
            if !(book.language == step.language
                && control.windows() == [(control.active(), book.clone())]
                && control.revision() == baseline + self.language_changes
                && host.import_dialog == step.modal
                && !host.daily_open
                && host.imports.as_ref().is_none_or(|worker| !worker.busy))
            {
                return Err(self.error("desktop"));
            }
            book.language = "en".into();
            if book != crate::saved::Book::default()
                || (step.name == "launch" && host.imports.is_some())
            {
                return Err(self.error("desktop"));
            }
            self.readback(&host.import_path, step.revision)
                .map_err(|()| self.error("sqlite"))?;
            self.step += 1;
            self.command = 0;
            if self.step == STEPS.len() {
                return Ok(Some(true));
            }
            host.toolbar
                .evaluate_script(&format!(
                    "window.acknowledgeImportCheck({})",
                    serde_json::json!(marker)
                ))
                .map_err(|_| self.error("toolbar"))?;
            return Ok(Some(false));
        }

        // Audit shell requests without consuming or calculating their responses.
        // Browser::received handles every accepted command using regular policy.
        let prefix = format!("{}:{}:", host.intent, host.session.tab().id);
        let command = match serde_json::from_str::<import::Request>(raw) {
            Ok(import::Request::PreviewImport {}) if !host.daily_open => "preview",
            Ok(import::Request::ImportHistory {}) if !host.daily_open => "history",
            Ok(import::Request::CancelImport {}) => "cancel",
            Ok(import::Request::ApplyImport {
                duplicate: false, ..
            }) => "apply",
            Ok(import::Request::ApplyImport {
                duplicate: true, ..
            }) => "copy",
            Ok(import::Request::UndoImport { .. }) => "undo",
            Ok(_) => return Err(self.error("unexpected-command")),
            Err(_) => raw
                .strip_prefix(&prefix)
                .ok_or_else(|| self.error("intent"))?,
        };
        if step.commands.get(self.command).copied() != Some(command) {
            return Err(self.error("unexpected-command"));
        }
        if command == "language" {
            self.language_changes += 1;
        }
        self.command += 1;
        Ok(None)
    }

    fn readback(&mut self, path: &Path, revision: u64) -> std::result::Result<(), ()> {
        if revision == 0 {
            // Preview and cancel must leave even a fresh destination absent.
            return (!path.try_exists().map_err(|_| ())?)
                .then_some(())
                .ok_or(());
        }
        let store = ImportStore::inspect(path, u128::from(PROFILE))
            .map_err(|_| ())?
            .ok_or(())?;
        let history = store.history().map_err(|_| ())?;
        if store.revision().map_err(|_| ())? != revision
            || history.len() != if revision == 1 { 1 } else { 2 }
        {
            return Err(());
        }
        for (index, row) in history.iter().rev().enumerate() {
            let undone = match (index, revision) {
                (0, 4) => Some(4),
                (1, 3 | 4) => Some(3),
                _ => None,
            };
            if row.revision != (index as u64 + 1) || row.undone_at != undone {
                return Err(());
            }
            let graph = store.get(row.batch).map_err(|_| ())?;
            let expected = if index == 0 {
                &mut self.first
            } else {
                &mut self.second
            };
            match (graph, expected) {
                (Some(graph), Some(original))
                    if &graph == original
                        && undone.is_none()
                        && row.counts == original.counts() => {}
                (Some(graph), empty @ None)
                    if undone.is_none()
                        && row.counts == graph.counts()
                        && matches_fixture(&graph, self.port) =>
                {
                    *empty = Some(graph);
                }
                (None, Some(original))
                    if undone.is_some()
                        && row.batch == original.batch
                        && row.counts == original.counts() => {}
                _ => return Err(()),
            }
        }
        if let (Some(first), Some(second)) = (&self.first, &self.second)
            && !ids(first).is_disjoint(&ids(second))
        {
            return Err(());
        }
        Ok(())
    }
}

fn ids(graph: &ImportGraph) -> HashSet<u128> {
    [graph.batch]
        .into_iter()
        .chain(graph.favorites.iter().map(|row| row.id))
        .chain(graph.layouts.iter().map(|row| row.id))
        .chain(
            graph
                .layouts
                .iter()
                .filter_map(|row| row.workspace.as_ref().map(|w| w.id)),
        )
        .chain(graph.groups.iter().map(|row| row.id))
        .chain(graph.tabs.iter().map(|row| row.id))
        .collect()
}

fn matches_fixture(graph: &ImportGraph, port: u16) -> bool {
    let origin = format!("http://127.0.0.1:{port}");
    let favorites: &[(&str, &[usize], Option<&str>)] = &[
        ("Favorites bar", &[0], None),
        ("Home", &[0, 0], Some("/")),
        ("Research & teaching", &[0, 1], None),
        ("Cafés & museums", &[0, 1, 0], Some("/a?x=1&y=2")),
        ("Home", &[0, 1, 1], Some("/")),
        ("Empty folder", &[0, 2], None),
        ("Other favorites", &[1], Some("/")),
    ];
    let [first, second] = graph.layouts.as_slice() else {
        return false;
    };
    let [group] = graph.groups.as_slice() else {
        return false;
    };
    let [portal, lectures, exercises, other] = graph.tabs.as_slice() else {
        return false;
    };
    graph.validate().is_ok()
        && graph.skipped == [vec![0, 1, 2]]
        && graph.favorites.len() == favorites.len()
        && graph
            .favorites
            .iter()
            .zip(favorites)
            .all(|(item, &(title, path, url))| {
                item.title == title
                    && item.path == path
                    && item.url == url.map(|path| format!("{origin}{path}"))
            })
        && first
            .workspace
            .as_ref()
            .is_some_and(|w| w.name == "University" && w.color == "teal")
        && second.workspace.is_none()
        && group.layout == first.id
        && group.source_id == 7
        && group.title == "Databases"
        && group.color == "blue"
        && !group.collapsed
        && first.selected == lectures.id
        && second.selected == other.id
        && portal.pinned
        && !lectures.pinned
        && !exercises.pinned
        && !other.pinned
        && [portal, lectures, exercises, other]
            .into_iter()
            .zip([
                (first.id, "Portal", "/", None),
                (first.id, "Lectures", "/lectures", Some(group.id)),
                (first.id, "Exercises", "/exercises", Some(group.id)),
                (second.id, "Portal", "/", None),
            ])
            .all(|(tab, (layout, title, path, group))| {
                tab.layout == layout
                    && tab.title == title
                    && tab.url == format!("{origin}{path}")
                    && tab.group == group
            })
}
