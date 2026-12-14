//! Coverage of the supplied files only. Neither file enumerates an Edge profile.
use crate::favorites::{Event, parse_favorites};
use crate::{FavoritesPlan, ImportError, read_session};
use rustriva_core::Window;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exclusion {
    MissingHref,
    UnsupportedScheme,
    InvalidOrUnsafeAddress,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Exclusions {
    pub missing_href: usize,
    pub unsupported_scheme: usize,
    pub invalid_or_unsafe_address: usize,
}

impl Exclusions {
    pub fn total(self) -> usize {
        self.missing_href + self.unsupported_scheme + self.invalid_or_unsafe_address
    }

    fn record(&mut self, reason: Exclusion) {
        match reason {
            Exclusion::MissingHref => self.missing_href += 1,
            Exclusion::UnsupportedScheme => self.unsupported_scheme += 1,
            Exclusion::InvalidOrUnsafeAddress => self.invalid_or_unsafe_address += 1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnavailableReason {
    MissingInput,
    NotInFormat,
    UnmappedMetadata,
    NoWorkspaceIdentity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coverage {
    Unavailable(UnavailableReason),
    Observed {
        total: usize,
        eligible: usize,
        ambiguous: usize,
        excluded: Exclusions,
    },
}

impl Coverage {
    fn observed(eligible: usize, ambiguous: usize, excluded: Exclusions) -> Self {
        Self::Observed {
            total: eligible + ambiguous + excluded.total(),
            eligible,
            ambiguous,
            excluded,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FavoriteKind {
    Folder,
    Link,
    Excluded(Exclusion),
}

#[derive(Debug, PartialEq, Eq)]
pub struct FavoriteOccurrence {
    /// Zero-based sibling indices in the export, including skipped links.
    pub path: Vec<usize>,
    pub kind: FavoriteKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GroupOccurrence {
    pub window: usize,
    pub source_id: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabOccurrence {
    /// The zero-based pair (window, tab) identifies a tab within this input.
    pub window: usize,
    pub tab: usize,
    pub group: Option<GroupOccurrence>,
    pub pinned: bool,
    pub active: bool,
}

/// A validated preview. Keep titles and addresses in the local plans and out
/// of the report. Source positions have no meaning outside these inputs.
pub struct Inventory {
    favorites: Option<FavoritesPlan>,
    events: Vec<Event>,
    excluded: Exclusions,
    windows: Option<Vec<Window>>,
}

/// Read explicit exports without probing a profile. Omitted inputs remain
/// unavailable. Any invalid input rejects the entire preview.
pub fn read_inventory(
    favorites_html: Option<&str>,
    session_json: Option<&str>,
) -> Result<Inventory, ImportError> {
    let mut events = Vec::new();
    let mut excluded = Exclusions::default();
    let favorites = favorites_html
        .map(|html| {
            parse_favorites(html, |event| {
                if let Event::Item(FavoriteKind::Excluded(reason)) = event {
                    excluded.record(reason);
                }
                events.push(event);
            })
        })
        .transpose()?;
    let windows = session_json.map(read_session).transpose()?;
    Ok(Inventory {
        favorites,
        events,
        excluded,
        windows,
    })
}

impl Inventory {
    pub fn favorites(&self) -> Option<&FavoritesPlan> {
        self.favorites.as_ref()
    }

    pub fn windows(&self) -> Option<&[Window]> {
        self.windows.as_deref()
    }

    /// Preorder matches the favorites tree when exclusions are filtered out.
    /// Materialize only the current path, even for a deeply nested export.
    pub fn favorite_occurrences(&self) -> impl Iterator<Item = FavoriteOccurrence> {
        let mut path = vec![0];
        self.events.iter().filter_map(move |event| match *event {
            Event::Item(kind) => {
                let occurrence = FavoriteOccurrence {
                    path: path.clone(),
                    kind,
                };
                if kind == FavoriteKind::Folder {
                    path.push(0);
                } else {
                    *path.last_mut().unwrap() += 1;
                }
                Some(occurrence)
            }
            Event::EndFolder => {
                path.pop();
                *path.last_mut().unwrap() += 1;
                None
            }
        })
    }

    pub fn tab_occurrences(&self) -> impl Iterator<Item = TabOccurrence> {
        self.windows()
            .unwrap_or_default()
            .iter()
            .enumerate()
            .flat_map(|(window, w)| {
                w.layout
                    .tabs
                    .iter()
                    .enumerate()
                    .map(move |(tab, t)| TabOccurrence {
                        window,
                        tab,
                        group: t
                            .group
                            .map(|source_id| GroupOccurrence { window, source_id }),
                        pinned: t.pinned,
                        active: tab == w.layout.active_index,
                    })
            })
    }

    /// Stable, content-free keys and counts for the inspector. Window labels
    /// are assessed once per window. Missing labels leave the association
    /// ambiguous, even though the window itself is eligible as a regular layout.
    /// Labels cannot establish the number or identity of open workspaces.
    pub fn coverage(&self) -> impl Iterator<Item = (&'static str, Coverage)> {
        use Coverage::Unavailable;
        use UnavailableReason::*;
        let known = |n| Coverage::observed(n, 0, Exclusions::default());
        let missing = Unavailable(MissingInput);
        let [folders, links, metadata] = match self.favorites() {
            Some(plan) => [
                known(plan.folders),
                Coverage::observed(plan.links, 0, self.excluded),
                // Dates, icons and toolbar placement are not mapped by this reader.
                Unavailable(UnmappedMetadata),
            ],
            None => [missing; 3],
        };
        let [windows, labels, groups, tabs, pinned, open] = match self.windows() {
            Some(windows) => {
                let labeled = windows.iter().filter(|w| w.workspace.is_some()).count();
                [
                    known(windows.len()),
                    Coverage::observed(labeled, windows.len() - labeled, Exclusions::default()),
                    known(windows.iter().map(|w| w.layout.groups.len()).sum()),
                    known(windows.iter().map(|w| w.layout.tabs.len()).sum()),
                    known(self.tab_occurrences().filter(|t| t.pinned).count()),
                    Unavailable(NoWorkspaceIdentity),
                ]
            }
            None => [missing; 6],
        };
        [
            ("folders", folders),
            ("favorites", links),
            ("favorite_metadata", metadata),
            ("windows", windows),
            ("window_labels", labels),
            ("groups", groups),
            ("tabs", tabs),
            ("pinned_tabs", pinned),
            ("open_workspaces", open),
            ("closed_workspaces", Unavailable(NotInFormat)),
            ("saved_groups", Unavailable(NotInFormat)),
            ("remote_tabs", Unavailable(NotInFormat)),
            ("tab_history", Unavailable(NotInFormat)),
            ("legacy_workspaces", Unavailable(NotInFormat)),
            ("collection_links", Unavailable(NotInFormat)),
            ("collection_notes", Unavailable(NotInFormat)),
        ]
        .into_iter()
    }
}
