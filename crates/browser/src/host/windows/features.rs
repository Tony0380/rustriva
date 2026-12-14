//! Only the trusted toolbar can open regular desktop surfaces. Website data
//! reaches the toolbar as bounded text and can never become markup or IPC.
use super::*;
use crate::desktop_features::{Command, Scope};
use rustriva_core::identity::ProfileId;
use rustriva_store::{
    StoreError,
    history::{History, Snapshot},
};

impl ProfileWindows {
    fn history(&mut self, profile: u8) -> std::result::Result<&mut History, StoreError> {
        if self.history.is_none() {
            let directory = self.directory.join("History");
            std::fs::create_dir_all(&directory).map_err(|_| StoreError::Unavailable)?;
            let profile = ProfileId::new(u128::from(profile)).ok_or(StoreError::InvalidId)?;
            self.history = Some(History::open(&directory, profile)?);
        }
        self.history.as_mut().ok_or(StoreError::Unavailable)
    }
}

impl Host {
    fn feature_result(&mut self, view: Value) -> Result {
        self.desktop_dialog = !view.is_null();
        self.activation.invalidate();
        self.layout();
        let _ = self.toolbar.focus();
        self.toolbar
            .evaluate_script(&format!("window.renderDesktopFeature?.({view})"))
            .map_err(|_| FAILED.into())
    }

    pub(super) fn close_desktop_feature(&mut self) -> Result {
        self.features.history_open = false;
        self.features.reader.close();
        self.feature_result(Value::Null)
    }

    fn open_reader(&mut self) -> Result {
        let scope = Scope::current(&self.session);
        let view = self.shortcuts.get(&scope.tab).ok_or(FAILED)?.clone();
        let document = view.current();
        let capture = self.features.reader.begin(scope).ok_or(FAILED)?;
        let route = self.proxy.clone();
        let native = self.views.get(&scope.tab).ok_or(FAILED)?;
        let result =
            native.evaluate_script_with_callback(include_str!("reader.js"), move |payload| {
                let payload = if payload.len() <= 160_000 {
                    payload
                } else {
                    String::new()
                };
                let _ = route.send_event(Message::ReaderResult {
                    id: scope.tab,
                    view: view.clone(),
                    document,
                    capture,
                    payload,
                });
            });
        if result.is_err() {
            self.features.reader.close();
            return self.feature_result(json!({"kind":"reader","error":"unavailable"}));
        }
        self.feature_result(json!({"kind":"reader","loading":true}))
    }

    pub(super) fn reader_result(
        &mut self,
        id: u32,
        view: &Arc<Activation>,
        document: u64,
        capture: u64,
        payload: &str,
    ) -> Result {
        if !self.desktop_dialog || self.features.history_open || self.persistence != "applied" {
            return Ok(());
        }
        let scope = Scope::current(&self.session);
        if !self.features.reader.awaiting(scope, capture) {
            return Ok(());
        }
        if scope.tab != id
            || !view.allows(document)
            || !self
                .shortcuts
                .get(&id)
                .is_some_and(|current| Arc::ptr_eq(current, view))
        {
            return self.close_desktop_feature();
        }
        let value: Value = serde_json::from_str(payload).unwrap_or_default();
        let title = value["title"].as_str().unwrap_or_default();
        let text = value["text"].as_str().unwrap_or_default();
        let truncated = value["truncated"].as_bool().unwrap_or(false);
        let reader = &mut self.features.reader;
        let result = if reader.accept(scope, capture, title, text) {
            let Some(document) = reader.document() else {
                return Ok(());
            };
            let paragraphs = document.text.split("\n\n").collect::<Vec<_>>();
            json!({"kind":"reader","title":document.title,"paragraphs":paragraphs,"truncated":truncated})
        } else {
            json!({"kind":"reader","paragraphs":[]})
        };
        self.feature_result(result)
    }
}

impl Browser {
    pub(super) fn visited(
        &mut self,
        key: u64,
        id: u32,
        view: &Arc<Activation>,
        url: &str,
    ) -> Result {
        let h = self.host_mut(key)?;
        let Role::Regular(profile) = h.role else {
            return Ok(());
        };
        if h.persistence != "applied"
            || !h.access.allows(url)
            || !h
                .shortcuts
                .get(&id)
                .is_some_and(|current| Arc::ptr_eq(current, view))
            || h.views
                .get(&id)
                .and_then(|native| native.url().ok())
                .as_deref()
                != Some(url)
        {
            return Ok(());
        }
        let group = self.profiles.get_mut(&profile).ok_or(FAILED)?;
        if group.control.state() == "applied" {
            // History storage cannot prevent a successful page from opening.
            let _ = group
                .history(profile)
                .and_then(|history| history.record_success(url));
        }
        Ok(())
    }

    pub(super) fn desktop_feature(
        &mut self,
        target: &Target,
        key: u64,
        profile: u8,
        command: Command,
    ) -> Result {
        let h = self.host_mut(key)?;
        if h.role != Role::Regular(profile) || h.import_dialog || h.favorites_dialog {
            return Ok(());
        }
        if h.persistence != "applied" {
            return h.close_desktop_feature();
        }
        match command {
            Command::HistoryClose {} | Command::ReaderClose {} => return h.close_desktop_feature(),
            Command::Vertical { enabled } if !h.desktop_dialog => {
                h.features.vertical = enabled;
                h.layout();
                return h.send_state();
            }
            Command::Split { tab } if !h.desktop_dialog => {
                if h.views.contains_key(&h.session.tab().id) && h.views.contains_key(&tab) {
                    h.features.split(&h.session, tab);
                }
                return h.send_state();
            }
            Command::Unsplit {} if !h.desktop_dialog => {
                h.features.unsplit();
                return h.send_state();
            }
            Command::Reader {} if !h.desktop_dialog => {
                return if h.views.contains_key(&h.session.tab().id) {
                    h.open_reader()
                } else {
                    h.feature_result(json!({"kind":"reader","error":"unavailable"}))
                };
            }
            Command::History {} if !h.desktop_dialog => h.features.history_open = true,
            Command::HistoryOpen { .. } | Command::HistoryClear { .. }
                if h.features.history_open => {}
            _ => return Ok(()),
        }
        let id = h.window_id;
        let group = self.profiles.get_mut(&profile).ok_or(FAILED)?;
        if group.control.active() != id || group.control.state() != "applied" {
            return self.host_mut(key)?.close_desktop_feature();
        }
        let mut open = None;
        let mut error = None;
        let snapshot = group.history(profile).and_then(|history| {
            let snapshot = history.snapshot()?;
            match command {
                Command::HistoryClear { revision } if revision == snapshot.revision => {
                    return history.clear(snapshot.confirmation());
                }
                Command::HistoryClear { .. } => error = Some("stale"),
                Command::HistoryOpen { entry } => {
                    open = snapshot
                        .entries
                        .iter()
                        .find(|visit| visit.id == entry)
                        .map(|visit| visit.url.clone());
                    if open.is_none() {
                        error = Some("stale");
                    }
                }
                _ => {}
            }
            Ok(snapshot)
        });
        if let Some(url) = open {
            let h = self.host_mut(key)?;
            if h.access.allows(&url) {
                h.close_desktop_feature()?;
                return self.launch(target, profile, &url);
            }
            error = Some("unavailable");
        }
        self.host_mut(key)?
            .feature_result(history_view(snapshot, error))
    }
}

fn history_view(snapshot: std::result::Result<Snapshot, StoreError>, error: Option<&str>) -> Value {
    match snapshot {
        Ok(snapshot) => {
            let entries: Vec<_> = snapshot
                .entries
                .into_iter()
                .rev()
                .map(|visit| json!({"id":visit.id.to_string(),"address":visit.url}))
                .collect();
            json!({"kind":"history","revision":snapshot.revision.to_string(),"entries":entries,"error":error})
        }
        Err(_) => json!({"kind":"history","error":"unavailable","entries":[]}),
    }
}
