//! Browsing reads one bounded page from an active batch. Only a separate
//! confirmation in the trusted worker can release one address to the host.
use super::{Action, Batch, Flow, Policy, Result, Review, error, token};
use crate::options;
use rustriva_core::transfer::{ImportGraph, ImportedFavorite, ImportedTab};
use serde_json::{Value, json};

#[cfg(test)]
mod tests;

const PAGE_SIZE: usize = 100;
const TITLE_LIMIT: usize = 160;

pub(super) struct Page {
    batch: Batch,
    review: Review,
    offset: usize,
}

pub(super) struct Grant {
    batch: Batch,
    review: Review,
    item: Item,
}

// Keep the full reviewed row in the worker, including fields omitted or
// shortened for display. Equal addresses never identify an occurrence.
#[derive(PartialEq)]
enum Item {
    Favorite(ImportedFavorite),
    Tab(ImportedTab),
}

fn entries(graph: ImportGraph) -> impl Iterator<Item = Item> {
    graph
        .favorites
        .into_iter()
        .filter(|row| row.url.is_some())
        .map(Item::Favorite)
        .chain(graph.tabs.into_iter().map(Item::Tab))
}

fn label(raw: &str) -> String {
    // Keep multi-language text but remove line breaks and directional
    // overrides. A missing page title often defaults to the full URL.
    if raw.contains("://") {
        return String::new();
    }
    let mut chars = raw.chars().map(|c| match c {
        '\u{061c}'
        | '\u{200b}'
        | '\u{200e}'
        | '\u{200f}'
        | '\u{2028}'..='\u{202e}'
        | '\u{2066}'..='\u{2069}'
        | '\u{feff}' => ' ',
        _ if c.is_control() => ' ',
        _ => c,
    });
    let mut text = chars.by_ref().take(TITLE_LIMIT).collect::<String>();
    if chars.next().is_some() {
        text.pop();
        text.push('…');
    }
    text.trim().to_owned()
}

impl Item {
    fn id(&self) -> u128 {
        match self {
            Self::Favorite(row) => row.id,
            Self::Tab(row) => row.id,
        }
    }

    fn address(&self) -> Result<&str> {
        match self {
            Self::Favorite(row) => row.url.as_deref().ok_or("recovery"),
            Self::Tab(row) => Ok(&row.url),
        }
    }

    fn view(&self, handle: &str, origin: &str) -> Value {
        let (kind, title) = match self {
            Self::Favorite(row) => ("favorite", &row.title),
            Self::Tab(row) => ("tab", &row.title),
        };
        json!({"token":handle,"kind":kind,"title":label(title),"origin":origin})
    }
}

impl Batch {
    fn browse_action(&self) -> Action {
        Action::BrowseImport {
            batch: self.receipt.batch,
            revision: self.revision,
        }
    }

    fn open_action(&self, item: u128) -> Action {
        Action::OpenImport {
            batch: self.receipt.batch,
            revision: self.revision,
            item,
        }
    }
}

impl Flow {
    pub(super) fn browse(&mut self, handle: &str) -> Result<Value> {
        let grant = self.batches.remove(handle).ok_or("stale")?;
        self.show_page(grant.batch, grant.browse, 0)
    }

    pub(super) fn page(&mut self, handle: &str) -> Result<Value> {
        let page = self.pages.remove(handle).ok_or("stale")?;
        self.show_page(page.batch, page.review, page.offset)
    }

    fn page_handle(&mut self, batch: Batch, offset: usize) -> Result<String> {
        let handle = token()?;
        let page = Page {
            batch,
            review: self.owner.review(batch.browse_action()),
            offset,
        };
        if self.pages.insert(handle.clone(), page).is_some() {
            return Err("busy");
        }
        Ok(handle)
    }

    fn show_page(&mut self, batch: Batch, review: Review, offset: usize) -> Result<Value> {
        let (destination, number) = batch.reopen(self)?;
        batch.fresh()?;
        self.owner
            .authorize(
                review,
                self.profile,
                Policy::default().epoch,
                batch.browse_action(),
            )
            .map_err(|_| "policy")?;
        let graph = destination
            .read(batch.receipt.batch)
            .map_err(error)?
            .ok_or("stale")?;
        self.reset();
        let batch = Batch::new(batch.receipt, batch.revision);
        let mut items = Vec::new();
        let mut total = 0;
        let mut unavailable = 0;
        for item in entries(graph) {
            // The desktop address limit is narrower than the import limit.
            // Keep those rows in SQLite and account for them separately.
            let Some(origin) = options::origin(item.address()?) else {
                unavailable += 1;
                continue;
            };
            total += 1;
            if total <= offset || total > offset + PAGE_SIZE {
                continue;
            }
            let handle = token()?;
            items.push(item.view(&handle, &origin));
            let grant = Grant {
                batch,
                review: self.owner.review(batch.open_action(item.id())),
                item,
            };
            if self.items.insert(handle, grant).is_some() {
                return Err("busy");
            }
        }
        let start = if total == 0 { 0 } else { offset + 1 };
        let previous = offset
            .checked_sub(PAGE_SIZE)
            .map(|n| self.page_handle(batch, n))
            .transpose()?;
        let next = (offset + PAGE_SIZE < total)
            .then(|| self.page_handle(batch, offset + PAGE_SIZE))
            .transpose()?;
        Ok(json!({"kind":"items","number":number,"items":items,
            "previous":previous,"next":next,"start":start,"total":total,"unavailable":unavailable}))
    }

    /// Host-only result. Never serialize the address into a toolbar reply.
    /// Every attempt retires the whole page, including sibling handles.
    pub fn open_item(&mut self, handle: &str) -> Result<String> {
        let result = self.confirm_item(handle);
        self.reset();
        result
    }

    fn confirm_item(&mut self, handle: &str) -> Result<String> {
        let Grant {
            batch,
            review,
            item,
        } = self.items.remove(handle).ok_or("stale")?;
        let (destination, _) = batch.reopen(self)?;
        let graph = destination
            .read(batch.receipt.batch)
            .map_err(error)?
            .ok_or("stale")?;
        let current = entries(graph).find(|row| row == &item).ok_or("stale")?;
        batch.fresh()?;
        self.owner
            .authorize(
                review,
                self.profile,
                Policy::default().epoch,
                batch.open_action(current.id()),
            )
            .map_err(|_| "policy")?;
        let address = current.address()?;
        options::address(address)
            .filter(|url| url == address)
            .ok_or("unsafe")
    }
}
