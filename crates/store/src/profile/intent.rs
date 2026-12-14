use super::{ProfileIntent, StoreError, StoreError::InvalidChange};
use rustriva_core::{
    identity::{GroupId, LayoutRef, Scope, SlotId, TabId, WorkspaceId},
    intents::{Admission, GroupAction, MoveRequest, ProfileEndpoint},
    reducer::{Action, Deletion, Graph, Layout, Tab, Workspace},
};
use serde::Serialize;
use sha2::{Digest, Sha256};

/// A command can be looked up before admitting a move or obtaining a live
/// deletion review. Only the authenticated controller can issue these commands.
#[derive(Clone)]
pub enum Command {
    Create(Workspace),
    Rename(Workspace),
    OpenWindow(SlotId, Layout),
    Show(SlotId, LayoutRef),
    NewTab(LayoutRef, Tab),
    Select(LayoutRef, TabId),
    Pin(LayoutRef, TabId, bool),
    Move {
        source: LayoutRef,
        destination: LayoutRef,
        tabs: Vec<TabId>,
        before: Option<TabId>,
        group_action: GroupAction,
        activate: bool,
    },
    CloseTab(LayoutRef, TabId),
    CloseWindow(SlotId),
    CloseWorkspace(WorkspaceId),
    DeleteWorkspace(WorkspaceId),
}

impl From<MoveRequest> for ProfileIntent {
    fn from(req: MoveRequest) -> Self {
        Self {
            key: req.key,
            expected_revision: req.expected_revision,
            command: Command::Move {
                source: req.source,
                destination: req.destination,
                tabs: req.tabs,
                before: req.before,
                group_action: req.group_action,
                activate: req.activate,
            },
        }
    }
}

fn tab(t: &Tab) -> (u128, &str, Option<&str>, bool, Option<u128>) {
    (
        t.id.get(),
        &t.title,
        t.address.as_ref().map(|a| a.as_str()),
        t.pinned,
        t.group.map(GroupId::get),
    )
}

pub(super) struct Fingerprint {
    pub kind: &'static str,
    pub digest: [u8; 32],
}

impl ProfileIntent {
    // Stable tuple order and discriminants, no struct Debug output, maps or
    // platform-width fields. A receipt stores no cleartext page metadata.
    fn encode(&self, kind: &'static str, args: impl Serialize) -> Result<Fingerprint, StoreError> {
        let bytes = serde_json::to_vec(&(
            "rustriva/intent/1",
            self.key.profile.get(),
            self.key.id.get(),
            self.expected_revision,
            kind,
            args,
        ))
        .map_err(|_| InvalidChange)?;
        Ok(Fingerprint {
            kind,
            digest: Sha256::digest(bytes).into(),
        })
    }

    pub(super) fn fingerprint(&self) -> Result<Fingerprint, StoreError> {
        let target = |r: &LayoutRef| {
            if r.scope != Scope::Profile(self.key.profile) {
                return Err(StoreError::ProfileMismatch);
            }
            Ok((r.workspace.map(WorkspaceId::get), r.layout.get()))
        };
        match &self.command {
            Command::Create(w) => {
                self.encode("create", (w.id.get(), &w.label.name, &w.label.color))
            }
            Command::Rename(w) => {
                self.encode("rename", (w.id.get(), &w.label.name, &w.label.color))
            }
            Command::OpenWindow(s, l) => self.encode(
                "open",
                (
                    s.get(),
                    target(&l.target)?,
                    l.selected.map(TabId::get),
                    l.tabs.iter().map(tab).collect::<Vec<_>>(),
                    l.groups
                        .iter()
                        .map(|g| (g.id.get(), &g.title, &g.color, g.collapsed))
                        .collect::<Vec<_>>(),
                ),
            ),
            Command::Show(s, l) => self.encode("show", (s.get(), target(l)?)),
            Command::NewTab(l, t) => self.encode("new_tab", (target(l)?, tab(t))),
            Command::Select(l, t) => self.encode("select", (target(l)?, t.get())),
            Command::Pin(l, t, pin) => self.encode("pin", (target(l)?, t.get(), pin)),
            Command::Move {
                source,
                destination,
                tabs,
                before,
                group_action,
                activate,
            } => {
                let mode = match group_action {
                    GroupAction::Preserve => ("preserve", None),
                    GroupAction::Detach => ("detach", None),
                    GroupAction::Join(group) => ("join", Some(group.get())),
                };
                self.encode(
                    "move",
                    (
                        target(source)?,
                        target(destination)?,
                        tabs.iter().map(|t| t.get()).collect::<Vec<_>>(),
                        before.map(TabId::get),
                        mode,
                        activate,
                    ),
                )
            }
            Command::CloseTab(l, t) => self.encode("close_tab", (target(l)?, t.get())),
            Command::CloseWindow(s) => self.encode("close_window", s.get()),
            Command::CloseWorkspace(w) => self.encode("close_workspace", w.get()),
            Command::DeleteWorkspace(w) => self.encode("delete", w.get()),
        }
    }

    // Only reached on a confirmed ledger miss, with both revisions checked.
    pub(super) fn reduce(
        &self,
        live: &Graph,
        review: Option<&Deletion>,
        legacy_issued: u32,
    ) -> Result<Graph, StoreError> {
        let fresh = |id: u128| {
            if id <= u128::from(legacy_issued) {
                Err(InvalidChange)
            } else {
                Ok(())
            }
        };
        let action = match &self.command {
            Command::Create(w) => {
                fresh(w.id.get())?;
                Action::Create(w.clone())
            }
            Command::Rename(w) => Action::Rename(w.clone()),
            Command::OpenWindow(s, l) => {
                fresh(l.target.layout.get())?;
                for t in &l.tabs {
                    fresh(t.id.get())?;
                }
                for g in &l.groups {
                    fresh(g.id.get())?;
                }
                Action::OpenWindow(*s, l.clone())
            }
            Command::Show(s, l) => Action::Show(*s, *l),
            Command::NewTab(l, t) => {
                fresh(t.id.get())?;
                Action::NewTab(*l, t.clone())
            }
            Command::Select(l, t) => Action::Select(*l, *t),
            Command::Pin(l, t, pin) => Action::Pin(*l, *t, *pin),
            Command::Move {
                source,
                destination,
                tabs,
                before,
                group_action,
                activate,
            } => {
                let endpoint = ProfileEndpoint::new(live.membership(), self.expected_revision)
                    .map_err(|_| InvalidChange)?;
                let movement = MoveRequest {
                    key: self.key,
                    expected_revision: self.expected_revision,
                    source: *source,
                    destination: *destination,
                    tabs: tabs.clone(),
                    before: *before,
                    group_action: *group_action,
                    activate: *activate,
                };
                let Admission::Fresh(approved) = endpoint
                    .admit(movement, |_| Ok(None))
                    .map_err(|_| InvalidChange)?
                else {
                    return Err(InvalidChange);
                };
                Action::Move(approved)
            }
            Command::CloseTab(l, t) => Action::CloseTab(*l, *t),
            Command::CloseWindow(s) => Action::CloseWindow(*s),
            Command::CloseWorkspace(w) => Action::CloseWorkspace(*w),
            Command::DeleteWorkspace(w) => {
                let deletion = live.review_delete(*w).map_err(|_| InvalidChange)?;
                if review != Some(&deletion) {
                    return Err(InvalidChange);
                }
                Action::DeleteWorkspace(deletion)
            }
        };
        live.reduce(self.key.profile, self.expected_revision, &action)
            .map_err(|_| InvalidChange)
    }
}
