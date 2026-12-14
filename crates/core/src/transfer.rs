//! C06. A batch contains only inert data. Source positions identify occurrences
//! inside an export. Destination IDs remain stable across retries of that batch.
//! Consent, source digests, policy and the transaction belong to MIG and DATA.
use crate::{Favorite, WebAddress, Window};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fmt;

#[cfg(test)]
mod tests;

const MAX_NODES: usize = 100_000;
const MAX_FIELD_BYTES: usize = 16 * 1024;
const MAX_GRAPH_BYTES: usize = 64 * 1024 * 1024;
const MAX_FOLDERS: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Counts {
    pub folders: usize,
    pub favorites: usize,
    pub skipped_links: usize,
    pub layouts: usize,
    pub groups: usize,
    pub tabs: usize,
    pub pinned: usize,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportedFavorite {
    pub id: u128,
    /// Zero-based sibling indices, including positions of excluded links.
    pub path: Vec<usize>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub parent: Option<u128>,
    pub title: String,
    /// A folder has no URL, including an empty folder.
    #[serde(deserialize_with = "Option::deserialize")]
    pub url: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportedWorkspace {
    pub id: u128,
    pub name: String,
    pub color: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportedLayout {
    pub id: u128,
    pub window: usize,
    #[serde(deserialize_with = "Option::deserialize")]
    pub workspace: Option<ImportedWorkspace>,
    pub selected: u128,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportedGroup {
    pub id: u128,
    pub layout: u128,
    pub window: usize,
    pub source_id: u32,
    pub title: String,
    pub color: String,
    pub collapsed: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportedTab {
    pub id: u128,
    pub layout: u128,
    pub window: usize,
    pub tab: usize,
    pub title: String,
    pub url: String,
    pub pinned: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    pub group: Option<u128>,
}

/// One destination batch, in original source order. The caller must pass a
/// fresh batch ID for a separately authorized second copy.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct ImportGraph {
    pub batch: u128,
    pub favorites: Vec<ImportedFavorite>,
    pub layouts: Vec<ImportedLayout>,
    pub groups: Vec<ImportedGroup>,
    pub tabs: Vec<ImportedTab>,
    pub skipped: Vec<Vec<usize>>,
}

impl fmt::Debug for ImportGraph {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImportGraph")
            .field("counts", &self.counts())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphError {
    MissingInput,
    Limit,
    Identity,
    Path,
    Layout,
    Group,
    Tab,
    Address,
    Rename,
}

impl fmt::Display for GraphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Invalid import graph ({self:?})")
    }
}

impl std::error::Error for GraphError {}

impl<'de> Deserialize<'de> for ImportGraph {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Rows {
            batch: u128,
            favorites: Vec<ImportedFavorite>,
            layouts: Vec<ImportedLayout>,
            groups: Vec<ImportedGroup>,
            tabs: Vec<ImportedTab>,
            skipped: Vec<Vec<usize>>,
        }
        let rows = Rows::deserialize(deserializer)?;
        let graph = Self {
            batch: rows.batch,
            favorites: rows.favorites,
            layouts: rows.layouts,
            groups: rows.groups,
            tabs: rows.tabs,
            skipped: rows.skipped,
        };
        graph.validate().map_err(serde::de::Error::custom)?;
        Ok(graph)
    }
}

// Bound the logical payload of the mapped rows independently of the input
// parsers. This does not measure allocator overhead or the complete process.
#[derive(Default)]
struct Budget {
    nodes: usize,
    bytes: usize,
}

impl Budget {
    fn row<T>(&mut self, depth: usize, fields: &[&str]) -> Result<(), GraphError> {
        if self.nodes >= MAX_NODES || depth > MAX_FOLDERS + 1 {
            return Err(GraphError::Limit);
        }
        self.nodes += 1;
        self.bytes += size_of::<T>() + depth * size_of::<usize>();
        for field in fields {
            if field.len() > MAX_FIELD_BYTES {
                return Err(GraphError::Limit);
            }
            self.bytes += field.len();
        }
        if self.bytes > MAX_GRAPH_BYTES {
            return Err(GraphError::Limit);
        }
        Ok(())
    }
}

// Do not hash titles, addresses or source group numbers into object identity.
// The batch distinguishes intentional copies. The row kind separates ID spaces.
fn row_id(batch: u128, kind: u8, ordinal: usize) -> u128 {
    let bytes = Sha256::new()
        .chain_update(b"rustriva/import/rows/v1")
        .chain_update(batch.to_be_bytes())
        .chain_update([kind])
        .chain_update((ordinal as u64).to_be_bytes())
        .finalize();
    u128::from_be_bytes(bytes[..16].try_into().expect("SHA-256 has 32 bytes"))
}

impl ImportGraph {
    /// Supply the skipped paths from the same inventory as the filtered tree,
    /// in preorder. No content from an excluded link enters a destination row.
    pub fn map(
        batch: u128,
        favorites: Option<&[Favorite]>,
        windows: Option<&[Window]>,
        skipped: Vec<Vec<usize>>,
    ) -> Result<Self, GraphError> {
        if favorites.is_none() && (windows.is_none() || !skipped.is_empty()) {
            return Err(GraphError::MissingInput);
        }
        if batch == 0 {
            return Err(GraphError::Identity);
        }
        if windows.is_some_and(<[Window]>::is_empty) {
            return Err(GraphError::Layout);
        }
        let mut graph = Self {
            batch,
            favorites: Vec::new(),
            layouts: Vec::new(),
            groups: Vec::new(),
            tabs: Vec::new(),
            skipped: Vec::new(),
        };
        let mut budget = Budget::default();
        for path in &skipped {
            budget.row::<Vec<usize>>(path.len(), &[])?;
        }
        let mut remaining = skipped.as_slice();
        graph.add_favorites(
            favorites.unwrap_or_default(),
            None,
            &mut Vec::new(),
            &mut remaining,
            &mut budget,
        )?;
        if !remaining.is_empty() {
            return Err(GraphError::Path);
        }
        graph.skipped = skipped;
        for window in windows.unwrap_or_default() {
            graph.add_layout(window, &mut budget)?;
        }
        graph.validate()?;
        Ok(graph)
    }

    fn add_favorites(
        &mut self,
        siblings: &[Favorite],
        parent: Option<u128>,
        path: &mut Vec<usize>,
        skipped: &mut &[Vec<usize>],
        budget: &mut Budget,
    ) -> Result<(), GraphError> {
        let depth = path.len();
        if depth > MAX_FOLDERS {
            return Err(GraphError::Limit);
        }
        path.push(0);
        let mut items = siblings.iter();
        loop {
            if skipped.first() == Some(path) {
                *skipped = &skipped[1..];
            } else if let Some(item) = items.next() {
                let (title, url) = match item {
                    Favorite::Folder { title, .. } => (title, None),
                    Favorite::Link { title, address } => (title, Some(address.as_str())),
                };
                budget.row::<ImportedFavorite>(path.len(), &[title, url.unwrap_or_default()])?;
                let id = row_id(self.batch, b'f', self.favorites.len());
                self.favorites.push(ImportedFavorite {
                    id,
                    path: path.clone(),
                    parent,
                    title: title.clone(),
                    url: url.map(String::from),
                });
                if let Favorite::Folder { children, .. } = item {
                    self.add_favorites(children, Some(id), path, skipped, budget)?;
                }
            } else {
                break;
            }
            path[depth] += 1;
        }
        path.pop();
        Ok(())
    }

    fn add_layout(&mut self, source: &Window, budget: &mut Budget) -> Result<(), GraphError> {
        let window = self.layouts.len();
        let layout = row_id(self.batch, b'l', window);
        budget.row::<ImportedLayout>(0, &[])?;
        let workspace = if let Some(label) = &source.workspace {
            budget.row::<ImportedWorkspace>(0, &[&label.name, &label.color])?;
            Some(ImportedWorkspace {
                id: row_id(self.batch, b'w', window),
                name: label.name.clone(),
                color: label.color.clone(),
            })
        } else {
            None
        };
        let mut local = HashMap::new();
        for group in &source.layout.groups {
            budget.row::<ImportedGroup>(0, &[&group.title, &group.color])?;
            let id = row_id(self.batch, b'g', self.groups.len());
            if local.insert(group.id, id).is_some() {
                return Err(GraphError::Group);
            }
            self.groups.push(ImportedGroup {
                id,
                layout,
                window,
                source_id: group.id,
                title: group.title.clone(),
                color: group.color.clone(),
                collapsed: group.collapsed,
            });
        }
        let mut selected = None;
        for (tab, item) in source.layout.tabs.iter().enumerate() {
            budget.row::<ImportedTab>(0, &[&item.title, item.address.as_str()])?;
            let id = row_id(self.batch, b't', self.tabs.len());
            if tab == source.layout.active_index {
                selected = Some(id);
            }
            self.tabs.push(ImportedTab {
                id,
                layout,
                window,
                tab,
                title: item.title.clone(),
                url: item.address.as_str().to_owned(),
                pinned: item.pinned,
                group: item
                    .group
                    .map(|key| local.get(&key).copied().ok_or(GraphError::Group))
                    .transpose()?,
            });
        }
        self.layouts.push(ImportedLayout {
            id: layout,
            window,
            workspace,
            selected: selected.ok_or(GraphError::Tab)?,
        });
        Ok(())
    }

    pub fn counts(&self) -> Counts {
        let folders = self
            .favorites
            .iter()
            .filter(|row| row.url.is_none())
            .count();
        Counts {
            folders,
            favorites: self.favorites.len() - folders,
            skipped_links: self.skipped.len(),
            layouts: self.layouts.len(),
            groups: self.groups.len(),
            tabs: self.tabs.len(),
            pinned: self.tabs.iter().filter(|t| t.pinned).count(),
        }
    }

    /// Validate again at the persistence boundary. Verify every relationship
    /// against its owning layout, including selection and source group scope.
    pub fn validate(&self) -> Result<(), GraphError> {
        if self.batch == 0 {
            return Err(GraphError::Identity);
        }
        let mut budget = Budget::default();
        let mut seen = HashSet::new();
        let mut check_id = |id, kind, ordinal| {
            if id == 0 || id != row_id(self.batch, kind, ordinal) || !seen.insert(id) {
                Err(GraphError::Identity)
            } else {
                Ok(())
            }
        };
        for (index, favorite) in self.favorites.iter().enumerate() {
            let url = favorite.url.as_deref();
            budget.row::<ImportedFavorite>(
                favorite.path.len(),
                &[&favorite.title, url.unwrap_or_default()],
            )?;
            check_id(favorite.id, b'f', index)?;
            if let Some(raw) = url {
                check_address(raw)?;
            }
        }
        for path in &self.skipped {
            budget.row::<Vec<usize>>(path.len(), &[])?;
        }
        self.validate_paths()?;
        let mut groups = self.groups.iter().enumerate().peekable();
        let mut tabs = self.tabs.iter().enumerate().peekable();
        for (window, layout) in self.layouts.iter().enumerate() {
            budget.row::<ImportedLayout>(0, &[])?;
            check_id(layout.id, b'l', window)?;
            if layout.window != window {
                return Err(GraphError::Layout);
            }
            if let Some(label) = &layout.workspace {
                budget.row::<ImportedWorkspace>(0, &[&label.name, &label.color])?;
                check_id(label.id, b'w', window)?;
                if label.name.trim().is_empty() || label.color.trim().is_empty() {
                    return Err(GraphError::Layout);
                }
            }
            let mut source_ids = HashSet::new();
            let mut unused = HashSet::new();
            while let Some((index, group)) = groups.next_if(|(_, g)| g.window == window) {
                budget.row::<ImportedGroup>(0, &[&group.title, &group.color])?;
                check_id(group.id, b'g', index)?;
                if group.layout != layout.id || !source_ids.insert(group.source_id) {
                    return Err(GraphError::Group);
                }
                unused.insert(group.id);
            }
            let mut selected = false;
            let mut unpinned = false;
            let mut previous = None;
            let mut ordinal = 0;
            while let Some((index, tab)) = tabs.next_if(|(_, t)| t.window == window) {
                budget.row::<ImportedTab>(0, &[&tab.title, &tab.url])?;
                check_id(tab.id, b't', index)?;
                check_address(&tab.url)?;
                if tab.layout != layout.id
                    || tab.tab != ordinal
                    || (tab.pinned && (unpinned || tab.group.is_some()))
                {
                    return Err(GraphError::Tab);
                }
                ordinal += 1;
                unpinned |= !tab.pinned;
                selected |= tab.id == layout.selected;
                if let Some(group) = tab.group
                    && previous != Some(group)
                    && !unused.remove(&group)
                {
                    return Err(GraphError::Group);
                }
                previous = tab.group;
            }
            if !selected {
                return Err(GraphError::Tab);
            }
            if !unused.is_empty() {
                return Err(GraphError::Group);
            }
        }
        if groups.next().is_some() || tabs.next().is_some() {
            return Err(GraphError::Layout);
        }
        Ok(())
    }

    // Merge the two preorder streams. Each depth holds the next source index
    // and parent ID. A skipped link occupies a slot but can never own children.
    fn validate_paths(&self) -> Result<(), GraphError> {
        let mut stack = vec![(0usize, None)];
        let mut skipped = self.skipped.iter().peekable();
        let mut items = self.favorites.iter().peekable();
        loop {
            let (path, row) = if let Some(row) =
                items.next_if(|row| skipped.peek().is_none_or(|path| row.path < **path))
            {
                (&row.path, Some(row))
            } else if let Some(path) = skipped.next() {
                (path, None)
            } else {
                break;
            };
            if path.is_empty() || path.len() > stack.len() {
                return Err(GraphError::Path);
            }
            stack.truncate(path.len());
            let (next, ancestors) = stack.split_last_mut().unwrap();
            if ancestors
                .iter()
                .zip(path)
                .any(|((n, _), i)| i.checked_add(1) != Some(*n))
                || path.last() != Some(&next.0)
            {
                return Err(GraphError::Path);
            }
            next.0 += 1;
            if let Some(row) = row {
                if row.parent != next.1 {
                    return Err(GraphError::Path);
                }
                if row.url.is_none() {
                    if path.len() > MAX_FOLDERS {
                        return Err(GraphError::Limit);
                    }
                    stack.push((0, Some(row.id)));
                }
            }
        }
        Ok(())
    }

    /// Edit one named object without changing identity, membership or order.
    /// Callers separately track the edit revision for conflict-aware undo.
    pub fn rename(&mut self, id: u128, title: String) -> Result<(), GraphError> {
        if title.trim().is_empty() || title.len() > MAX_FIELD_BYTES {
            return Err(GraphError::Rename);
        }
        let before = std::mem::replace(self.title_mut(id)?, title);
        if let Err(error) = self.validate() {
            *self.title_mut(id)? = before;
            return Err(error);
        }
        Ok(())
    }

    fn title_mut(&mut self, id: u128) -> Result<&mut String, GraphError> {
        let labels = self
            .layouts
            .iter_mut()
            .filter_map(|row| row.workspace.as_mut());
        self.favorites
            .iter_mut()
            .map(|f| (f.id, &mut f.title))
            .chain(labels.map(|w| (w.id, &mut w.name)))
            .chain(self.groups.iter_mut().map(|g| (g.id, &mut g.title)))
            .chain(self.tabs.iter_mut().map(|t| (t.id, &mut t.title)))
            .find_map(|(key, name)| (key == id).then_some(name))
            .ok_or(GraphError::Rename)
    }
}

fn check_address(raw: &str) -> Result<(), GraphError> {
    if WebAddress::parse(raw).is_some_and(|url| url.as_str() == raw) {
        Ok(())
    } else {
        Err(GraphError::Address)
    }
}
