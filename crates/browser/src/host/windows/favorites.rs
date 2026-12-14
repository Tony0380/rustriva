//! Only the trusted toolbar can act on its current regular profile. Addresses
//! come from the selected tab or a fresh SQLite snapshot, never from IPC.
use super::*;
use rustriva_store::{
    StoreError,
    favorites::{Favorites, MAX_ENTRIES, Snapshot, valid_title},
};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    favorite: EditFavorite,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, tag = "operation", rename_all = "snake_case")]
enum EditFavorite {
    Add {
        revision: String,
    },
    Rename {
        revision: String,
        id: String,
        title: String,
    },
    Remove {
        revision: String,
        id: String,
    },
    Open {
        revision: String,
        id: String,
    },
}

impl Host {
    fn bookmark_target(&self) -> Option<(String, String)> {
        let tab = self.session.tab();
        let url = address(tab.address.as_deref()?)?;
        // Same-document history changes can precede Wry notifications.
        if let Some(view) = self.views.get(&tab.id)
            && address(&view.url().ok()?)? != url
        {
            return None;
        }
        let title = tab.title.trim();
        let label = if !valid_title(title) {
            url::Url::parse(&url).ok()?.host_str()?.to_owned()
        } else {
            title.to_owned()
        };
        Some((label, url))
    }

    pub(super) fn favorite_result(&mut self, view: Value) -> Result {
        self.activation.invalidate();
        self.favorites_dialog = !view.is_null();
        if !self.favorites_dialog {
            self.bookmark = None;
        }
        if let Some(view) = self.visible.and_then(|id| self.views.get(&id)) {
            view.set_visible(!self.dialog()).map_err(|_| FAILED)?;
        }
        self.layout();
        let _ = self.toolbar.focus();
        self.toolbar
            .evaluate_script(&format!("window.renderFavorites({view})"))
            .map_err(|_| FAILED.into())
    }
}

impl ProfileWindows {
    fn collection(&mut self, p: u8) -> std::result::Result<&mut Favorites, StoreError> {
        if self.favorites.is_none() {
            let path = self.directory.join("Favorites");
            let owner = u128::from(p);
            let store = if let Some(identity) = self.favorites_identity {
                Favorites::reopen(&path, owner, identity)?
            } else {
                std::fs::create_dir_all(&path).map_err(|_| StoreError::Unavailable)?;
                Favorites::open(&path, owner)?
            };
            self.favorites_identity = Some(store.identity());
            self.favorites = Some(store);
        }
        self.favorites.as_mut().ok_or(StoreError::Unavailable)
    }
}

impl Browser {
    /// The caller has either validated a command-line activation or resolved
    /// a favorite in this same profile. Persist first, then load one new tab.
    pub(super) fn launch(&mut self, target: &Target, p: u8, url: &str) -> Result {
        let (window, id) = self.control(p)?.external(url)?;
        self.project(target, p, true)?;
        let key = self.key(p, window).ok_or(FAILED)?;
        let h = self.host_mut(key)?;
        if h.session.tab().id != id
            || h.views.contains_key(&id)
            || h.session.tab().address.as_deref() != Some(url)
        {
            return Err(FAILED.into());
        }
        h.navigate(url)?;
        h.send_state()
    }

    pub(super) fn favorite_command(
        &mut self,
        target: &Target,
        key: u64,
        p: u8,
        raw: &str,
    ) -> Result {
        let h = self.host_mut(key)?;
        if raw == "favorites-close" {
            return h.favorite_result(Value::Null);
        }
        if h.import_dialog
            || !h.policy.favorites()
            || h.role != Role::Regular(p)
            || h.persistence != "applied"
        {
            h.notice("policyDenied");
            if !h.import_dialog {
                h.favorite_result(Value::Null)?;
            }
            return Ok(());
        }
        if raw == "favorites" {
            h.bookmark = h.bookmark_target();
        } else if !h.favorites_dialog {
            return Err(FAILED.into());
        }
        let bookmark = h.bookmark.clone().filter(|(_, url)| {
            h.bookmark_target()
                .is_some_and(|(_, current)| &current == url)
        });
        let profile = self.profiles.get_mut(&p).ok_or(FAILED)?;
        if profile.control.state() != "applied" {
            return Err(FAILED.into());
        }
        let mut open = None;
        let mut error = None;
        let snapshot = match profile.collection(p).and_then(|store| {
            let state = store.snapshot()?;
            if raw == "favorites" {
                return Ok(state);
            }
            let request: Request =
                serde_json::from_str(raw).map_err(|_| StoreError::InvalidChange)?;
            let index = |id: String| id.parse::<u64>().map_err(|_| StoreError::InvalidId);
            let revision = state.revision;
            let check = |s: String| {
                if s == revision.to_string() {
                    Ok(())
                } else {
                    Err(StoreError::Conflict(revision))
                }
            };
            match request.favorite {
                EditFavorite::Add { revision: r } => {
                    check(r)?;
                    if state.entries.len() >= MAX_ENTRIES {
                        error = Some("full");
                        return Ok(state);
                    }
                    let (title, url) = bookmark.as_ref().ok_or(StoreError::InvalidChange)?;
                    store.add(revision, title, url)
                }
                EditFavorite::Remove { revision: r, id } => {
                    check(r)?;
                    store.remove(revision, index(id)?)
                }
                EditFavorite::Rename {
                    revision: r,
                    id,
                    title,
                } => {
                    check(r)?;
                    store.rename(revision, index(id)?, &title)
                }
                EditFavorite::Open { revision: r, id } => {
                    check(r)?;
                    let id = index(id)?;
                    let entry = state
                        .entries
                        .iter()
                        .find(|e| e.id == id)
                        .ok_or(StoreError::InvalidId)?;
                    open = Some(entry.url.clone());
                    Ok(state)
                }
            }
        }) {
            Ok(state) => Some(state),
            Err(e) => {
                error = Some(match e {
                    StoreError::Conflict(_) | StoreError::InvalidId => "stale",
                    StoreError::InvalidChange => "invalid",
                    _ => "unavailable",
                });
                if matches!(e, StoreError::OutcomeUnknown) {
                    // Reopen for authoritative readback. Never resubmit a write.
                    profile.favorites = None;
                }
                profile.collection(p).and_then(|s| s.snapshot()).ok()
            }
        };
        let active = profile.control.active();
        let h = self.host_mut(key)?;
        if let Some(url) = open {
            if h.window_id != active || !h.access.allows(&url) {
                h.notice(if h.window_id != active {
                    "staleAction"
                } else {
                    "policyDenied"
                });
                return h.favorite_result(Value::Null);
            }
            h.favorite_result(Value::Null)?;
            return self.launch(target, p, &url);
        }
        let can_add = bookmark.is_some()
            && snapshot
                .as_ref()
                .is_some_and(|s| s.entries.len() < MAX_ENTRIES);
        let Snapshot { revision, entries } = snapshot.unwrap_or(Snapshot {
            revision: 0,
            entries: vec![],
        });
        if error.is_none() && raw == "favorites" && entries.len() >= MAX_ENTRIES {
            error = Some("full");
        }
        let rows: Vec<_> = entries
            .iter()
            .map(|e| json!({"id":e.id.to_string(),"title":e.title,"url":e.url}))
            .collect();
        let mut view = json!({"revision":revision.to_string(),"entries":rows,"canAdd":can_add});
        if let Some(code) = error {
            view["error"] = json!(code);
        }
        h.favorite_result(view)
    }
}
