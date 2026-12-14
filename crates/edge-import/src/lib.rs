//! Preview explicit, local exports. Nothing here opens a profile, a URL or a database.
mod favorites;
mod inventory;
mod preview;
mod session;

pub use favorites::{FavoritesPlan, read_favorites};
pub use inventory::{
    Coverage, Exclusion, Exclusions, FavoriteKind, FavoriteOccurrence, GroupOccurrence, Inventory,
    TabOccurrence, UnavailableReason, read_inventory,
};
pub use preview::{
    MAX_PREVIEW_FIELD_BYTES, MAX_PREVIEW_NODES, Preview, bounded_inventory, preview,
};
pub use session::read_session;

pub const MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum ImportError {
    MissingInput,
    PreviewLimit,
    TooLarge,
    InvalidFavorites,
    InvalidSession,
    UnsupportedVersion,
    PrivateWindow,
    UnsafeAddress,
    InvalidGroup,
    InvalidSelection,
    InvalidPins,
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::MissingInput => "Choose a favorites export or a Rustriva session.",
            Self::PreviewLimit => "The export exceeds a preview item or field limit.",
            Self::TooLarge => "The file exceeds the 16 MiB limit.",
            Self::InvalidFavorites => "Expected a Netscape HTML favorites export.",
            Self::InvalidSession => "Expected a valid Rustriva session file.",
            Self::UnsupportedVersion => "Only Rustriva session format v1 is supported.",
            Self::PrivateWindow => "The session contains a private window.",
            Self::UnsafeAddress => "Tabs require HTTP or HTTPS addresses without credentials.",
            Self::InvalidGroup => {
                "Each group must identify one consecutive set of tabs in its window."
            }
            Self::InvalidSelection => "Each window must have exactly one active tab.",
            Self::InvalidPins => "Pinned tabs must come first and cannot belong to a group.",
        })
    }
}

impl std::error::Error for ImportError {}
