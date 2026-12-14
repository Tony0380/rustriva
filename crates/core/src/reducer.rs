//! Pure C02 transitions for one regular profile. The controller supplies fresh
//! IDs, checks receipts and resolves live close decisions before reduction.
//! Publish the candidate only after its revision commits. Native observations
//! still require generation checks in the host's binding registry.

use crate::{
    WebAddress, WorkspaceLabel,
    identity::{
        GroupId, LayoutId, LayoutRef, Membership, MembershipError, ProfileId, Scope, SlotId, TabId,
        WorkspaceId,
    },
    intents::{GroupAction, MoveFingerprint, MoveRequest},
};
use std::collections::{HashMap, HashSet};

#[derive(Clone, PartialEq, Eq)]
pub struct Tab {
    pub id: TabId,
    pub address: Option<WebAddress>,
    pub title: String,
    pub pinned: bool,
    pub group: Option<GroupId>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Group {
    pub id: GroupId,
    pub title: String,
    pub color: String,
    pub collapsed: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Layout {
    pub target: LayoutRef,
    pub tabs: Vec<Tab>,
    pub selected: Option<TabId>,
    pub groups: Vec<Group>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Workspace {
    pub id: WorkspaceId,
    pub label: WorkspaceLabel,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Retired {
    pub workspaces: HashSet<WorkspaceId>,
    pub layouts: HashSet<LayoutId>,
    pub tabs: HashSet<TabId>,
    pub groups: HashSet<GroupId>,
}

/// Storage input and read-only projection. Slots never survive a restart.
#[derive(Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub profile: ProfileId,
    pub revision: u64,
    pub recent: Vec<Workspace>,
    pub layouts: Vec<Layout>,
    pub retired: Retired,
}

#[derive(PartialEq, Eq)]
pub struct Graph {
    data: Snapshot,
    members: Membership,
    slots: HashMap<SlotId, LayoutRef>,
}

/// Bind a reviewed deletion to the exact saved and live owners. Dropping
/// this value cancels the proposed change without mutating the graph.
#[derive(Clone, PartialEq, Eq)]
pub struct Deletion {
    profile: ProfileId,
    revision: u64,
    workspace: WorkspaceId,
    layouts: Vec<ReviewedLayout>,
    slots: HashMap<SlotId, LayoutRef>,
}

// Preserve ownership at each level without copying page content into the review.
#[derive(Clone, PartialEq, Eq)]
struct ReviewedLayout {
    id: LayoutId,
    tabs: Vec<(TabId, Option<GroupId>)>,
    groups: Vec<GroupId>,
}

#[derive(Clone)]
pub enum Action {
    Create(Workspace),
    Rename(Workspace),
    OpenWindow(SlotId, Layout),
    Show(SlotId, LayoutRef),
    NewTab(LayoutRef, Tab),
    Select(LayoutRef, TabId),
    Pin(LayoutRef, TabId, bool),
    /// Supply a fresh admission from ProfileEndpoint and retain a copy
    /// for the receipt. A replay must return the original receipt instead.
    Move(MoveFingerprint),
    CloseTab(LayoutRef, TabId),
    CloseWindow(SlotId),
    CloseWorkspace(WorkspaceId),
    DeleteWorkspace(Deletion),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    WrongProfile,
    Conflict(u64),
    Exhausted,
    Membership(MembershipError),
    InvalidWorkspace,
    InvalidSelection,
    InvalidPins,
    InvalidGroup,
    InvalidMove,
    RetiredId,
    UnknownSlot,
    OccupiedSlot,
    StaleConfirmation,
}

impl From<MembershipError> for Error {
    fn from(error: MembershipError) -> Self {
        Self::Membership(error)
    }
}

impl Snapshot {
    fn validate(&self) -> Result<Membership, Error> {
        let mut workspaces = HashSet::new();
        for w in &self.recent {
            if self.retired.workspaces.contains(&w.id) {
                return Err(Error::RetiredId);
            }
            if !workspaces.insert(w.id)
                || w.label.name.trim().is_empty()
                || w.label.color.trim().is_empty()
            {
                return Err(Error::InvalidWorkspace);
            }
        }
        let members = Membership::new(
            Scope::Profile(self.profile),
            self.layouts
                .iter()
                .map(|l| (l.target, l.tabs.iter().map(|t| t.id).collect())),
        )?;
        let mut groups = HashSet::new();
        for layout in &self.layouts {
            if layout
                .target
                .workspace
                .is_some_and(|id| !workspaces.contains(&id))
            {
                return Err(Error::InvalidWorkspace);
            }
            if self.retired.layouts.contains(&layout.target.layout) {
                return Err(Error::RetiredId);
            }
            match layout.selected {
                None if layout.tabs.is_empty() => {}
                Some(id) if members.position(layout.target, id).is_ok() => {}
                _ => return Err(Error::InvalidSelection),
            }
            let mut unused = HashSet::new();
            for group in &layout.groups {
                if self.retired.groups.contains(&group.id) {
                    return Err(Error::RetiredId);
                }
                if !groups.insert(group.id) {
                    return Err(Error::InvalidGroup);
                }
                unused.insert(group.id);
            }
            let mut unpinned = false;
            let mut previous = None;
            for tab in &layout.tabs {
                if self.retired.tabs.contains(&tab.id) {
                    return Err(Error::RetiredId);
                }
                if tab.pinned && (unpinned || tab.group.is_some()) {
                    return Err(Error::InvalidPins);
                }
                unpinned |= !tab.pinned;
                if let Some(id) = tab.group
                    && previous != Some(id)
                    && !unused.remove(&id)
                {
                    return Err(Error::InvalidGroup);
                }
                previous = tab.group;
            }
            if !unused.is_empty() {
                return Err(Error::InvalidGroup);
            }
        }
        Ok(members)
    }

    fn workspace(&self, id: WorkspaceId) -> Result<usize, Error> {
        self.recent
            .iter()
            .position(|w| w.id == id)
            .ok_or(Error::InvalidWorkspace)
    }

    fn activate(&mut self, target: LayoutRef) -> Result<(), Error> {
        if let Some(id) = target.workspace {
            let i = self.workspace(id)?;
            self.recent[..=i].rotate_right(1);
        }
        Ok(())
    }

    fn index(&self, target: LayoutRef) -> Result<usize, Error> {
        self.layouts
            .iter()
            .position(|l| l.target == target)
            .ok_or(Error::Membership(MembershipError::WrongLayout))
    }

    fn layout_mut(&mut self, target: LayoutRef) -> Result<&mut Layout, Error> {
        let index = self.index(target)?;
        Ok(&mut self.layouts[index])
    }

    fn prune_groups(&mut self, source: usize) {
        let layout = &mut self.layouts[source];
        let used: HashSet<_> = layout.tabs.iter().filter_map(|tab| tab.group).collect();
        layout.groups.retain(|group| {
            if used.contains(&group.id) {
                return true;
            }
            self.retired.groups.insert(group.id);
            false
        });
    }

    fn move_tabs(&mut self, req: &MoveRequest) -> Result<(), Error> {
        let src = self.index(req.source)?;
        let dst = self.index(req.destination)?;
        let requested: HashSet<_> = req.tabs.iter().copied().collect();
        let source = &mut self.layouts[src];
        let previous = source.selected;
        let mut removed = source.take(&requested);
        // A fingerprint cannot authorize another candidate with the same
        // revision but different membership or source ordering.
        if removed.is_empty() || removed.iter().map(|t| t.id).ne(req.tabs.iter().copied()) {
            return Err(Error::InvalidMove);
        }
        match req.group_action {
            GroupAction::Preserve if src != dst => {
                let carried: HashSet<_> = removed.iter().filter_map(|t| t.group).collect();
                if source
                    .tabs
                    .iter()
                    .filter_map(|t| t.group)
                    .any(|g| carried.contains(&g))
                {
                    return Err(Error::InvalidGroup);
                }
                let (transfer, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut source.groups)
                    .into_iter()
                    .partition(|g| carried.contains(&g.id));
                source.groups = rest;
                self.layouts[dst].groups.extend(transfer);
            }
            GroupAction::Preserve => {}
            GroupAction::Detach => removed.iter_mut().for_each(|t| t.group = None),
            GroupAction::Join(group) => {
                if !self.layouts[dst].groups.iter().any(|g| g.id == group) {
                    return Err(Error::InvalidGroup);
                }
                for tab in &mut removed {
                    tab.group = Some(group);
                }
            }
        }
        let destination = &mut self.layouts[dst];
        let anchor = match req.before {
            Some(id) => destination
                .tabs
                .iter()
                .position(|t| t.id == id)
                .ok_or(Error::InvalidMove)?,
            None => destination.tabs.len(),
        };
        if src == dst {
            destination.selected = previous;
        } else if req.activate || destination.tabs.is_empty() {
            destination.selected = Some(removed[0].id);
        }
        destination.tabs.splice(anchor..anchor, removed);
        self.prune_groups(src);
        Ok(())
    }
}

impl Layout {
    fn open_tab(&mut self, tab: &Tab) -> Result<(), Error> {
        let index = match (tab.pinned, tab.group) {
            (true, Some(_)) => return Err(Error::InvalidPins),
            (true, None) => self.tabs.partition_point(|t| t.pinned),
            (false, Some(group)) => self
                .tabs
                .iter()
                .rposition(|t| t.group == Some(group))
                .map(|last| last + 1)
                .ok_or(Error::InvalidGroup)?,
            (false, None) => self.tabs.len(),
        };
        self.tabs.insert(index, tab.clone());
        self.selected = Some(tab.id);
        Ok(())
    }

    /// Select a surviving neighbor in the original order, before removal.
    fn take(&mut self, ids: &HashSet<TabId>) -> Vec<Tab> {
        if let Some(index) = self
            .tabs
            .iter()
            .position(|t| Some(t.id) == self.selected && ids.contains(&t.id))
        {
            self.selected = self.tabs[index + 1..]
                .iter()
                .chain(self.tabs[..index].iter().rev())
                .find(|t| !ids.contains(&t.id))
                .map(|t| t.id);
        }
        let (taken, kept) = std::mem::take(&mut self.tabs)
            .into_iter()
            .partition(|t| ids.contains(&t.id));
        self.tabs = kept;
        taken
    }
}

impl Graph {
    pub fn restore(data: Snapshot) -> Result<Self, Error> {
        let members = data.validate()?;
        Ok(Self {
            data,
            members,
            slots: HashMap::new(),
        })
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.data
    }

    pub fn membership(&self) -> &Membership {
        &self.members
    }

    pub fn shown(&self, slot: SlotId) -> Option<LayoutRef> {
        self.slots.get(&slot).copied()
    }

    pub fn owner(&self, target: LayoutRef) -> Option<SlotId> {
        self.slots
            .iter()
            .find_map(|(&slot, &shown)| (shown == target).then_some(slot))
    }

    pub fn review_delete(&self, id: WorkspaceId) -> Result<Deletion, Error> {
        self.data.workspace(id)?;
        Ok(Deletion {
            profile: self.data.profile,
            revision: self.data.revision,
            workspace: id,
            layouts: self
                .data
                .layouts
                .iter()
                .filter(|l| l.target.workspace == Some(id))
                .map(|l| ReviewedLayout {
                    id: l.target.layout,
                    tabs: l.tabs.iter().map(|t| (t.id, t.group)).collect(),
                    groups: l.groups.iter().map(|g| g.id).collect(),
                })
                .collect(),
            slots: self
                .slots
                .iter()
                .filter(|(_, l)| l.workspace == Some(id))
                .map(|(&slot, &target)| (slot, target))
                .collect(),
        })
    }

    /// The caller authenticates the profile and uses the revision captured
    /// when the command was issued. A rejected candidate cannot affect self.
    pub fn reduce(&self, profile: ProfileId, base: u64, action: &Action) -> Result<Self, Error> {
        if profile != self.data.profile {
            return Err(Error::WrongProfile);
        }
        if base != self.data.revision {
            return Err(Error::Conflict(self.data.revision));
        }
        let next = base.checked_add(1).ok_or(Error::Exhausted)?;
        let mut data = self.data.clone();
        let mut slots = self.slots.clone();
        match action {
            Action::Create(w) => data.recent.insert(0, w.clone()),
            Action::Rename(w) => {
                let index = data.workspace(w.id)?;
                data.recent[index].label = w.label.clone();
            }
            Action::Show(slot, target) => {
                self.members.check(*target)?;
                if self.owner(*target).is_none() {
                    slots.insert(*slot, *target);
                }
                data.activate(*target)?;
            }
            Action::OpenWindow(slot, layout) => {
                if layout.target.scope != self.members.scope() {
                    return Err(Error::Membership(MembershipError::WrongScope));
                }
                if slots.insert(*slot, layout.target).is_some() {
                    return Err(Error::OccupiedSlot);
                }
                data.activate(layout.target)?;
                data.layouts.push(layout.clone());
            }
            Action::NewTab(target, tab) => {
                self.members.check(*target)?;
                data.layout_mut(*target)?.open_tab(tab)?;
            }
            Action::Select(target, id) => {
                self.members.position(*target, *id)?;
                data.layout_mut(*target)?.selected = Some(*id);
            }
            Action::Pin(target, id, flag) => {
                let index = self.members.position(*target, *id)?;
                let layout = data.layout_mut(*target)?;
                if layout.tabs[index].pinned != *flag {
                    let mut tab = layout.tabs.remove(index);
                    tab.pinned = *flag;
                    let prefix = layout.tabs.partition_point(|t| t.pinned);
                    layout.tabs.insert(prefix, tab);
                }
            }
            Action::Move(approved) => {
                let req = approved.request();
                if req.key.profile != profile || req.expected_revision != base {
                    return Err(Error::InvalidMove);
                }
                data.move_tabs(req)?;
            }
            Action::CloseTab(target, id) => {
                self.members.position(*target, *id)?;
                let index = data.index(*target)?;
                data.layouts[index].take(&HashSet::from([*id]));
                data.retired.tabs.insert(*id);
                data.prune_groups(index);
            }
            Action::CloseWindow(slot) => {
                slots.remove(slot).ok_or(Error::UnknownSlot)?;
            }
            Action::CloseWorkspace(id) => {
                data.workspace(*id)?;
                slots.retain(|_, l| l.workspace != Some(*id));
            }
            Action::DeleteWorkspace(review) => {
                if review.profile != profile
                    || review.revision != base
                    || self.review_delete(review.workspace).as_ref() != Ok(review)
                {
                    return Err(Error::StaleConfirmation);
                }
                let id = review.workspace;
                slots.retain(|_, l| l.workspace != Some(id));
                data.recent.retain(|w| w.id != id);
                data.layouts.retain(|l| l.target.workspace != Some(id));
                data.retired.workspaces.insert(id);
                for layout in &review.layouts {
                    data.retired.layouts.insert(layout.id);
                    data.retired
                        .tabs
                        .extend(layout.tabs.iter().map(|(id, _)| id));
                    data.retired.groups.extend(&layout.groups);
                }
            }
        }
        data.revision = next;
        let members = data.validate()?;
        Ok(Self {
            data,
            members,
            slots,
        })
    }
}
