//! Read-only parsing of explicitly supplied exports. The content-free
//! summary and the private inventory share the same validation budget.
use crate::{Exclusions, ImportError, Inventory, MAX_BYTES, inventory::read_with_budget};
use serde::de::{DeserializeSeed, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use std::fmt;

pub const MAX_PREVIEW_FIELD_BYTES: usize = 16 * 1024;
pub const MAX_PREVIEW_NODES: usize = 100_000;

/// A zero count is meaningful only when the corresponding input was present.
/// Use [Self::coverage] for typed exclusion, ambiguity and availability details.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preview {
    pub has_favorites: bool,
    pub has_session: bool,
    pub folders: usize,
    pub favorites: usize,
    pub skipped_links: usize,
    pub exclusions: Exclusions,
    pub windows: usize,
    pub tabs: usize,
    pub pinned: usize,
    pub groups: usize,
    pub labeled_windows: usize,
    pub ambiguous_windows: usize,
}

/// Validate both inputs as one request. The caller must bound file reads at
/// MAX_BYTES + 1 and pass only the bytes the user explicitly selected.
pub fn preview(favorites: Option<&[u8]>, session: Option<&[u8]>) -> Result<Preview, ImportError> {
    Ok(bounded_inventory(favorites, session)?.summary())
}

/// Keep the same validated occurrences for local mapping and review.
/// The returned inventory contains source data. Never log or send it to a UI.
pub fn bounded_inventory(
    favorites: Option<&[u8]>,
    session: Option<&[u8]>,
) -> Result<Inventory, ImportError> {
    if favorites.is_none() && session.is_none() {
        return Err(ImportError::MissingInput);
    }
    if [favorites, session]
        .into_iter()
        .flatten()
        .any(|b| b.len() > MAX_BYTES)
    {
        return Err(ImportError::TooLarge);
    }
    let html = favorites
        .map(str::from_utf8)
        .transpose()
        .map_err(|_| ImportError::InvalidFavorites)?;
    let json = session
        .map(str::from_utf8)
        .transpose()
        .map_err(|_| ImportError::InvalidSession)?;
    let mut budget = Budget {
        remaining: MAX_PREVIEW_NODES,
        field_limit: MAX_PREVIEW_FIELD_BYTES,
    };
    if let Some(text) = json {
        // Check the JSON stream before serde allocates the typed collections.
        // The existing v1 reader remains the authority on schema and semantics.
        budget.check_json(text)?;
    }
    read_with_budget(html, json, &mut budget)
}

pub(crate) struct Budget {
    remaining: usize,
    field_limit: usize,
}

impl Budget {
    /// Preserve the existing reader and CLI contracts outside desktop preview.
    pub(crate) fn reader() -> Self {
        Self {
            remaining: usize::MAX,
            field_limit: usize::MAX,
        }
    }

    pub(crate) fn node(&mut self) -> Result<(), ImportError> {
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or(ImportError::PreviewLimit)?;
        Ok(())
    }

    pub(crate) fn field(&self, bytes: usize) -> Result<(), ImportError> {
        if bytes > self.field_limit {
            return Err(ImportError::PreviewLimit);
        }
        Ok(())
    }

    fn check_json(&mut self, text: &str) -> Result<(), ImportError> {
        let mut stream = serde_json::Deserializer::from_str(text);
        let mut check = JsonCheck {
            budget: self,
            exceeded: false,
        };
        let result = (&mut check)
            .deserialize(&mut stream)
            .and_then(|_| stream.end());
        if check.exceeded {
            return Err(ImportError::PreviewLimit);
        }
        result.map_err(|_| ImportError::InvalidSession)
    }
}

// Count each JSON container once, including the root and workspace labels.
// serde decodes escapes before visit_str and enforces its normal depth limit.
struct JsonCheck<'a> {
    budget: &'a mut Budget,
    exceeded: bool,
}

impl JsonCheck<'_> {
    fn container<E: Error>(&mut self) -> Result<(), E> {
        self.budget.node().map_err(|e| {
            self.exceeded = true;
            E::custom(e)
        })
    }
}

impl<'de> DeserializeSeed<'de> for &mut JsonCheck<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for &mut JsonCheck<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a Rustriva session value")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<(), M::Error> {
        self.container()?;
        while map.next_key_seed(&mut *self)?.is_some() {
            map.next_value_seed(&mut *self)?;
        }
        Ok(())
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<(), S::Error> {
        self.container()?;
        while seq.next_element_seed(&mut *self)?.is_some() {}
        Ok(())
    }

    fn visit_str<E: Error>(self, value: &str) -> Result<(), E> {
        self.budget.field(value.len()).map_err(|e| {
            self.exceeded = true;
            E::custom(e)
        })
    }

    fn visit_bool<E: Error>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E: Error>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_unit<E: Error>(self) -> Result<(), E> {
        Ok(())
    }
}
