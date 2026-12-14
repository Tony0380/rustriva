use crate::{ImportError, MAX_BYTES};
use rustriva_core::{Group, Tab, WebAddress, Window, WorkspaceLabel};
use serde::Deserialize;
use std::collections::HashSet;

// Input objects are intentionally distinct from the browser's in-memory model.
// No raw window, profile, extension or authentication objects cross this boundary.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    version: u32,
    windows: Vec<WindowData>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WindowData {
    incognito: bool,
    workspace: Option<Label>,
    groups: Vec<GroupData>,
    tabs: Vec<TabData>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Label {
    name: String,
    color: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GroupData {
    id: u32,
    title: String,
    color: String,
    collapsed: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TabData {
    title: String,
    url: String,
    pinned: bool,
    active: bool,
    group: Option<u32>,
}

/// Validate the entire session before returning a plan. Filtering an invalid
/// tab here would silently change selection, ordering and group membership.
pub fn read_session(input: &str) -> Result<Vec<Window>, ImportError> {
    if input.len() > MAX_BYTES {
        return Err(ImportError::TooLarge);
    }
    let snapshot: Snapshot =
        serde_json::from_str(input).map_err(|_| ImportError::InvalidSession)?;
    if snapshot.version != 1 {
        return Err(ImportError::UnsupportedVersion);
    }
    if snapshot.windows.is_empty() {
        return Err(ImportError::InvalidSession);
    }
    snapshot.windows.into_iter().map(window_plan).collect()
}

fn window_plan(raw: WindowData) -> Result<Window, ImportError> {
    if raw.incognito {
        return Err(ImportError::PrivateWindow);
    }
    let workspace = match raw.workspace {
        Some(label) if label.name.trim().is_empty() || label.color.trim().is_empty() => {
            return Err(ImportError::InvalidSession);
        }
        Some(Label { name, color }) => Some(WorkspaceLabel { name, color }),
        None => None,
    };
    let mut unused = HashSet::new();
    let mut groups = Vec::new();
    for GroupData {
        id,
        title,
        color,
        collapsed,
    } in raw.groups
    {
        if !unused.insert(id) {
            return Err(ImportError::InvalidGroup);
        }
        groups.push(Group {
            id,
            title,
            color,
            collapsed,
        });
    }
    let mut active = None;
    let mut previous_group = None;
    let mut unpinned = false;
    let mut tabs = Vec::new();
    for (index, tab) in raw.tabs.into_iter().enumerate() {
        if tab.pinned && (unpinned || tab.group.is_some()) {
            return Err(ImportError::InvalidPins);
        }
        unpinned |= !tab.pinned;
        if tab.active && active.replace(index).is_some() {
            return Err(ImportError::InvalidSelection);
        }
        // Every group must describe one contiguous, non-empty run per window.
        if let Some(id) = tab.group
            && previous_group != Some(id)
            && !unused.remove(&id)
        {
            return Err(ImportError::InvalidGroup);
        }
        previous_group = tab.group;
        tabs.push(Tab {
            title: tab.title,
            address: WebAddress::parse(&tab.url).ok_or(ImportError::UnsafeAddress)?,
            group: tab.group,
            pinned: tab.pinned,
        });
    }
    if !unused.is_empty() {
        return Err(ImportError::InvalidGroup);
    }
    Ok(Window {
        workspace,
        layout: rustriva_core::TabLayout {
            groups,
            tabs,
            active_index: active.ok_or(ImportError::InvalidSelection)?,
        },
    })
}
