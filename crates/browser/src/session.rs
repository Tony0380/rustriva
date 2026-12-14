//! Workspace and tab IDs survive explicit saves. Native handles and titles do not.
pub use crate::saved::Group;
use crate::saved::{
    Book, Layout, MAX_TABS, MAX_WORKSPACES, SavedTab, valid_color, valid_name, valid_order,
};
use serde::Serialize;
use std::collections::HashMap;

#[derive(Serialize)]
pub struct Tab {
    pub id: u32,
    pub title: String,
    pub address: Option<String>,
    pub pinned: bool,
    pub group: Option<u32>,
}

#[derive(Serialize)]
pub struct Workspace {
    pub id: u32,
    pub name: String,
    pub selected: usize,
    pub tabs: Vec<Tab>,
    pub groups: Vec<Group>,
}

pub struct Session {
    pub language: String,
    pub compact: bool,
    pub spaces: Vec<Workspace>,
    pub current: usize,
    next: u32,
}

impl Workspace {
    fn select(&mut self, index: usize) {
        self.selected = index;
        if let Some(id) = self.tabs[index].group
            && let Some(group) = self.groups.iter_mut().find(|g| g.id == id)
        {
            group.collapsed = false;
        }
    }

    fn visible_neighbor(&self, index: usize, hiding: Option<u32>) -> Option<usize> {
        (index + 1..self.tabs.len())
            .chain((0..index).rev())
            .find(|&i| {
                self.tabs[i].group.is_none_or(|id| {
                    hiding != Some(id) && !self.groups.iter().any(|g| g.id == id && g.collapsed)
                })
            })
    }

    fn prune_groups(&mut self) {
        self.groups
            .retain(|g| self.tabs.iter().any(|t| t.group == Some(g.id)));
    }

    /// Both indices are absolute positions in the full strip, including
    /// collapsed runs. Selection follows the same tab, even for equal URLs.
    fn relocate(&mut self, from: usize, to: usize) {
        if from == to {
            return;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        if from == self.selected {
            self.selected = to;
        } else if from < self.selected && to >= self.selected {
            self.selected -= 1;
        } else if from > self.selected && to <= self.selected {
            self.selected += 1;
        }
    }

    fn regroup(&mut self, index: usize, group: Option<u32>) {
        let old = self.tabs[index].group;
        if old == group {
            return;
        }
        // Join at the end of the destination run. When detaching from
        // the middle, move beyond the original run to keep it intact.
        let end = group.and_then(|id| self.tabs.iter().rposition(|t| t.group == Some(id)));
        let to = if let Some(last) = end {
            last + usize::from(last < index)
        } else if old.is_some() && index > 0 && self.tabs[index - 1].group == old {
            self.tabs
                .iter()
                .rposition(|t| t.group == old)
                .unwrap_or(index)
        } else {
            index
        };
        self.tabs[index].group = group;
        self.relocate(index, to);
        self.prune_groups();
        if self.selected == to {
            self.select(to);
        }
    }
}

impl Session {
    /// Restore a validated book without creating a WebView or navigating.
    pub fn from_book(book: Book) -> Self {
        let spaces = book
            .layouts
            .into_iter()
            .map(|layout| Workspace {
                id: layout.id,
                name: layout.name,
                selected: layout.selected,
                groups: layout.groups,
                tabs: layout
                    .tabs
                    .into_iter()
                    .map(|tab| Tab {
                        id: tab.id,
                        address: tab.address,
                        title: String::new(),
                        pinned: tab.pinned,
                        group: tab.group,
                    })
                    .collect(),
            })
            .collect();
        Self {
            language: book.language,
            compact: book.compact,
            current: book.active,
            spaces,
            next: book.issued,
        }
    }

    pub fn book(&self) -> Book {
        Book {
            issued: self.next,
            language: self.language.clone(),
            compact: self.compact,
            active: self.current,
            layouts: self
                .spaces
                .iter()
                .map(|space| Layout {
                    id: space.id,
                    name: space.name.clone(),
                    selected: space.selected,
                    groups: space.groups.clone(),
                    tabs: space
                        .tabs
                        .iter()
                        .map(|tab| SavedTab {
                            id: tab.id,
                            address: tab.address.clone(),
                            pinned: tab.pinned,
                            group: tab.group,
                        })
                        .collect(),
                })
                .collect(),
        }
    }

    pub fn space(&self) -> &Workspace {
        &self.spaces[self.current]
    }

    pub fn tab(&self) -> &Tab {
        &self.space().tabs[self.space().selected]
    }

    pub fn get_mut(&mut self, id: u32) -> Option<&mut Tab> {
        self.spaces
            .iter_mut()
            .flat_map(|w| &mut w.tabs)
            .find(|tab| tab.id == id)
    }

    fn count(&self) -> usize {
        self.spaces.iter().map(|w| w.tabs.len()).sum()
    }

    fn issue(&mut self) -> Result<u32, String> {
        self.next = self
            .next
            .checked_add(1)
            .ok_or("Session ID limit reached.")?;
        Ok(self.next)
    }

    fn blank(&mut self) -> Result<Tab, String> {
        Ok(Tab {
            id: self.issue()?,
            title: String::new(),
            address: None,
            pinned: false,
            group: None,
        })
    }

    pub fn create(&mut self, name: String) -> Result<(), String> {
        let name = name.trim();
        if self.spaces.len() >= MAX_WORKSPACES || self.count() >= MAX_TABS || !valid_name(name) {
            return Err("Workspace limit or invalid name.".into());
        }
        self.next
            .checked_add(2)
            .ok_or("Session ID limit reached.")?;
        let tab = self.blank()?;
        let id = self.issue()?;
        self.current = self.spaces.len();
        self.spaces.push(Workspace {
            id,
            name: name.into(),
            selected: 0,
            tabs: vec![tab],
            groups: Vec::new(),
        });
        Ok(())
    }

    fn workspace_index(&self, id: u32) -> Result<usize, String> {
        self.spaces
            .iter()
            .position(|w| w.id == id)
            .ok_or_else(|| "Unknown workspace.".into())
    }

    pub fn switch(&mut self, id: u32) -> Result<(), String> {
        self.current = self.workspace_index(id)?;
        Ok(())
    }

    pub fn rename_workspace(&mut self, id: u32, name: String) -> Result<(), String> {
        let index = self.workspace_index(id)?;
        let name = name.trim();
        if !valid_name(name) {
            return Err("Invalid workspace name.".into());
        }
        self.spaces[index].name = name.into();
        Ok(())
    }

    fn take_workspace(&mut self, id: u32) -> Result<Workspace, String> {
        let index = self.workspace_index(id)?;
        if self.spaces.len() == 1 {
            return Err("Keep at least one workspace.".into());
        }
        let removed = self.spaces.remove(index);
        if index < self.current || self.current == self.spaces.len() {
            self.current -= 1;
        }
        Ok(removed)
    }

    pub fn delete_workspace(&mut self, id: u32) -> Result<Vec<u32>, String> {
        let space = self.take_workspace(id)?;
        Ok(space.tabs.into_iter().map(|t| t.id).collect())
    }

    /// Only for two detached, validated Books. Moving an unloaded workspace
    /// preserves its order and selection, while every ID changes ownership.
    pub fn move_workspace_to(&mut self, target: &mut Self, id: u32) -> Result<(), String> {
        let space = self.space();
        if space.id != id {
            return Err("Workspace changed. Select it again.".into());
        }
        if target.spaces.len() >= MAX_WORKSPACES || target.count() + space.tabs.len() > MAX_TABS {
            return Err("Destination workspace or tab limit reached.".into());
        }
        // Reserve enough IDs before removing anything. Build the map once
        // because a new group ID can equal a different group's old ID.
        let needed = 1 + space.groups.len() + space.tabs.len();
        target
            .next
            .checked_add(needed as u32)
            .ok_or("Session ID limit reached.")?;
        let mut space = self.take_workspace(id)?;
        space.id = target.issue()?;
        let mut groups = HashMap::new();
        for group in &mut space.groups {
            let new = target.issue()?;
            groups.insert(group.id, new);
            group.id = new;
        }
        for tab in &mut space.tabs {
            tab.id = target.issue()?;
            if let Some(old) = tab.group {
                tab.group = Some(*groups.get(&old).ok_or("Unknown workspace group.")?);
            }
        }
        target.current = target.spaces.len();
        target.spaces.push(space);
        Ok(())
    }

    fn index(&self, id: u32) -> Result<usize, String> {
        self.space()
            .tabs
            .iter()
            .position(|tab| tab.id == id)
            .ok_or_else(|| "Unknown tab in this workspace.".into())
    }

    pub fn select(&mut self, id: u32) -> Result<(), String> {
        let index = self.index(id)?;
        self.spaces[self.current].select(index);
        Ok(())
    }

    pub fn add(&mut self) -> Result<(), String> {
        self.add_address(None).map(|_| ())
    }

    pub fn add_address(&mut self, address: Option<String>) -> Result<u32, String> {
        if self.count() >= MAX_TABS {
            return Err("Tab limit reached.".into());
        }
        let mut tab = self.blank()?;
        let id = tab.id;
        tab.address = address;
        let space = &mut self.spaces[self.current];
        space.selected = space.tabs.len();
        space.tabs.push(tab);
        Ok(id)
    }

    pub fn set_pinned(&mut self, id: u32, pinned: bool) -> Result<(), String> {
        let index = self.index(id)?;
        let space = &mut self.spaces[self.current];
        if space.tabs[index].pinned == pinned {
            return Ok(());
        }
        if space.tabs[index].group.is_some() {
            return Err("Ungroup this tab before pinning it.".into());
        }
        let prefix = space.tabs.partition_point(|t| t.pinned);
        space.tabs[index].pinned = pinned;
        space.relocate(index, if pinned { prefix } else { prefix - 1 });
        Ok(())
    }

    pub fn move_tab(&mut self, id: u32, index: usize) -> Result<(), String> {
        let from = self.index(id)?;
        let space = &mut self.spaces[self.current];
        if index >= space.tabs.len() {
            return Err("Invalid tab position.".into());
        }
        // Check a lightweight candidate before touching live tab state.
        let mut order: Vec<_> = space.tabs.iter().map(|t| (t.pinned, t.group)).collect();
        let tab = order.remove(from);
        order.insert(index, tab);
        if !valid_order(&space.groups, order.into_iter()) {
            return Err("A move cannot split a group or the pinned tabs.".into());
        }
        space.relocate(from, index);
        Ok(())
    }

    fn group_index(&self, id: u32) -> Result<usize, String> {
        self.space()
            .groups
            .iter()
            .position(|g| g.id == id)
            .ok_or_else(|| "Unknown group in this workspace.".into())
    }

    pub fn group_tab(&mut self, id: u32, name: String, color: String) -> Result<(), String> {
        let index = self.index(id)?;
        let name = name.trim();
        if self.space().tabs[index].pinned {
            return Err("Unpin this tab before grouping it.".into());
        }
        if !valid_name(name) || !valid_color(&color) {
            return Err("Invalid group name or color.".into());
        }
        let group = self.issue()?;
        let space = &mut self.spaces[self.current];
        space.groups.push(Group {
            id: group,
            name: name.into(),
            color,
            collapsed: false,
        });
        space.regroup(index, Some(group));
        Ok(())
    }

    pub fn assign_group(&mut self, id: u32, group: Option<u32>) -> Result<(), String> {
        let index = self.index(id)?;
        if let Some(target) = group {
            self.group_index(target)?;
            if self.space().tabs[index].pinned {
                return Err("Unpin this tab before grouping it.".into());
            }
        }
        self.spaces[self.current].regroup(index, group);
        Ok(())
    }

    pub fn edit_group(&mut self, id: u32, name: String, color: String) -> Result<(), String> {
        let index = self.group_index(id)?;
        let name = name.trim();
        if !valid_name(name) || !valid_color(&color) {
            return Err("Invalid group name or color.".into());
        }
        let group = &mut self.spaces[self.current].groups[index];
        group.name = name.into();
        group.color = color;
        Ok(())
    }

    pub fn collapse_group(&mut self, id: u32, collapsed: bool) -> Result<(), String> {
        let index = self.group_index(id)?;
        let space = &mut self.spaces[self.current];
        if collapsed && space.tabs[space.selected].group == Some(id) {
            space.selected = space
                .visible_neighbor(space.selected, Some(id))
                .ok_or("Keep at least one tab visible.")?;
        }
        space.groups[index].collapsed = collapsed;
        Ok(())
    }

    pub fn close(&mut self, id: u32) -> Result<(), String> {
        let index = self.index(id)?;
        if self.space().tabs.len() == 1 {
            let blank = self.blank()?;
            let space = &mut self.spaces[self.current];
            space.tabs[0] = blank;
            space.groups.clear();
        } else {
            let space = &mut self.spaces[self.current];
            if space.selected == index {
                // Closing the only visible tab reveals a surviving neighbor.
                let next = space.visible_neighbor(index, None).unwrap_or_else(|| {
                    if index + 1 < space.tabs.len() {
                        index + 1
                    } else {
                        index - 1
                    }
                });
                space.select(next);
            }
            space.tabs.remove(index);
            if index < space.selected {
                space.selected -= 1;
            }
            space.prune_groups();
        }
        Ok(())
    }
}

#[cfg(test)]
mod preview_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_a_tab_does_not_recycle_its_host_or_cross_workspaces() {
        let mut session = Session::from_book(Book::default());
        let w = session.space().id;
        let t = session.tab().id;
        session.add().unwrap();
        let other = session.tab().id;
        session.close(t).unwrap();
        assert_eq!(session.tab().id, other);
        session.create("Personal".into()).unwrap();
        assert!(session.select(other).is_err());
        assert!(session.close(other).is_err());
        session.switch(w).unwrap();
        session.close(other).unwrap();
        assert!(session.get_mut(other).is_none());
        assert_ne!(session.tab().id, t);
    }

    #[test]
    fn restore_keeps_duplicate_addresses_and_selection_without_host_state() {
        let mut session = Session::from_book(Book::default());
        let addr = Some("https://example.test/".to_owned());
        let id = session.tab().id;
        session.get_mut(id).unwrap().address = addr.clone();
        session.add().unwrap();
        session.get_mut(session.tab().id).unwrap().address = addr.clone();
        session.select(id).unwrap();
        let restored = Session::from_book(session.book());
        assert_eq!(restored.space().selected, 0);
        assert_eq!(restored.space().tabs[1].address, addr);
        assert_ne!(restored.tab().id, restored.space().tabs[1].id);
    }

    #[test]
    fn restore_keeps_gaps_and_never_reissues_a_closed_tab() {
        let mut s = Session::from_book(Book::default());
        let first = s.tab().id;
        s.create("Study".into()).unwrap();
        let space = s.space().id;
        let tab = s.tab().id;
        s.add().unwrap();
        let closed = s.tab().id;
        s.close(closed).unwrap();
        let mut again = Session::from_book(s.book());
        assert_eq!((again.space().id, again.tab().id), (space, tab));
        assert_eq!(again.spaces[0].tabs[0].id, first);
        again.add().unwrap();
        assert!(again.tab().id > closed);
        again.next = u32::MAX - 1;
        assert!(again.create("Overflow".into()).is_err());
        assert_eq!(again.next, u32::MAX - 1);
    }

    #[test]
    fn limits_fail_before_mutation() {
        let mut s = Session::from_book(Book::default());
        assert!(s.create("  ".into()).is_err());
        for _ in 1..MAX_WORKSPACES {
            s.create("Study".into()).unwrap();
        }
        let before = s.book();
        assert!(s.create("More".into()).is_err());
        assert!(s.book() == before);
        s.delete_workspace(s.spaces[0].id).unwrap();
        for _ in s.count()..MAX_TABS {
            s.add().unwrap();
        }
        let before = s.book();
        assert!(s.add().is_err() && s.create("More".into()).is_err());
        assert!(s.book() == before);
    }
}
