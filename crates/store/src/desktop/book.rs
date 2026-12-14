//! The desktop Book v3 model shared by the standalone and multi-window readers.
//! IDs span workspaces, tabs and groups within a window.

use rustriva_core::WebAddress;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

const INVALID: &str = "Invalid or unsupported saved workspace data.";
pub(super) const MAX_BYTES: usize = 1024 * 1024;
pub const MAX_WORKSPACES: usize = 16;
pub const MAX_TABS: usize = 128;

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.trim() == name
        && !name.chars().any(char::is_control)
        && name.chars().count() <= 40
}

pub fn valid_color(color: &str) -> bool {
    matches!(
        color,
        "blue" | "red" | "green" | "yellow" | "purple" | "orange" | "grey"
    )
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub id: u32,
    pub name: String,
    pub color: String,
    pub collapsed: bool,
}

/// Each group must own one unbroken run after the pinned prefix.
pub fn valid_order(groups: &[Group], tabs: impl Iterator<Item = (bool, Option<u32>)>) -> bool {
    let mut unused: HashSet<_> = groups.iter().map(|g| g.id).collect();
    let mut unpinned = false;
    let mut previous = None;
    for (pinned, group) in tabs {
        if pinned && (unpinned || group.is_some()) {
            return false;
        }
        unpinned |= !pinned;
        if let Some(id) = group
            && group != previous
            && !unused.remove(&id)
        {
            return false;
        }
        previous = group;
    }
    unused.is_empty()
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SavedTab {
    pub id: u32,
    #[serde(deserialize_with = "Option::deserialize")]
    pub address: Option<String>,
    pub pinned: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    pub group: Option<u32>,
}

impl SavedTab {
    pub fn plain(id: u32, address: Option<String>) -> Self {
        Self {
            id,
            address,
            pinned: false,
            group: None,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    pub id: u32,
    pub name: String,
    pub selected: usize,
    pub tabs: Vec<SavedTab>,
    pub groups: Vec<Group>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Book {
    pub issued: u32,
    pub language: String,
    pub compact: bool,
    pub active: usize,
    pub layouts: Vec<Layout>,
}

impl Default for Book {
    fn default() -> Self {
        Self {
            issued: 2,
            language: "en".into(),
            compact: false,
            active: 0,
            layouts: vec![Layout {
                id: 1,
                name: "Personal".into(),
                selected: 0,
                tabs: vec![SavedTab::plain(2, None)],
                groups: Vec::new(),
            }],
        }
    }
}

impl Book {
    pub fn validate(&self) -> Result<(), String> {
        if !matches!(self.language.as_str(), "en" | "it")
            || self.layouts.len() > MAX_WORKSPACES
            || self.active >= self.layouts.len()
        {
            return Err(INVALID.into());
        }
        let mut seen = HashSet::new();
        let mut fresh = |id| id > 0 && id <= self.issued && seen.insert(id);
        let mut remaining = MAX_TABS;
        for layout in &self.layouts {
            if !fresh(layout.id)
                || !valid_name(&layout.name)
                || layout.tabs.len() > remaining
                || layout.selected >= layout.tabs.len()
                || layout.groups.len() > layout.tabs.len()
                || !valid_order(
                    &layout.groups,
                    layout.tabs.iter().map(|t| (t.pinned, t.group)),
                )
            {
                return Err(INVALID.into());
            }
            remaining -= layout.tabs.len();
            for group in &layout.groups {
                if !fresh(group.id)
                    || !valid_name(&group.name)
                    || !valid_color(&group.color)
                    || (group.collapsed && layout.tabs[layout.selected].group == Some(group.id))
                {
                    return Err(INVALID.into());
                }
            }
            for tab in &layout.tabs {
                if !fresh(tab.id) {
                    return Err(INVALID.into());
                }
                let Some(raw) = &tab.address else { continue };
                if raw.len() > 4096 || WebAddress::parse(raw).is_none_or(|url| url.as_str() != raw)
                {
                    return Err(INVALID.into());
                }
            }
        }
        Ok(())
    }
}
