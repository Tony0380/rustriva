//! One regular desktop, one writer, one ordered projection. The event loop
//! serializes native readiness checks, durable edits and projection readback.
use crate::{
    options::address,
    saved::Book,
    session::{ClosedTab, Session},
};
use rustriva_desktop::settings::StartupMode;
use rustriva_store::{Commit, Desktop, DesktopStore, MAX_WINDOWS, Receipt, StoreError};
use std::path::{Path, PathBuf};

#[path = "daily_commands.rs"]
mod daily_commands;
pub use daily_commands::submitted_address;

const INVALID: &str = "Invalid saved desktop.";
const PENDING: &str = "Resolve the previous desktop save first.";
const UNKNOWN: &str = "Unknown desktop window.";
const CLOSED_LIMIT: usize = 32;

pub enum TabCommand {
    Duplicate { tab: u32 },
    Close { tab: u32 },
    ReopenClosed,
    Next,
    Previous,
}

struct ClosedEntry {
    window: u32,
    workspace: u32,
    tab: ClosedTab,
}

enum ClosedChange {
    Record(ClosedEntry),
    Reopen {
        index: usize,
        group: Option<(u32, u32)>,
    },
}

struct Write {
    intent: u128,
    // Revision is the expected predecessor until the write succeeds.
    candidate: Desktop,
    closed: Option<ClosedChange>,
}

enum State {
    Saved,
    Applied,
    Dirty(Write),
    // Keep any pending write through failed readback. Block edits and rollback.
    Uncertain(Option<Write>),
}

pub struct Controller {
    directory: PathBuf,
    profile: u128,
    identity: u128,
    // Empty only while recovering an indeterminate write.
    store: Option<DesktopStore>,
    desktop: Desktop,
    state: State,
    closed: Vec<ClosedEntry>,
    #[cfg(test)]
    fault: Option<tests::Fault>,
}

fn intent() -> Result<u128, String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| "Cannot allocate a desktop save identifier.")?;
    Ok(u128::from_be_bytes(bytes))
}

impl Controller {
    #[cfg(test)]
    pub fn open(dir: &Path, profile: u128, seed: Book) -> Result<Self, String> {
        Self::open_with_seed(dir, profile, || Ok(seed))
    }

    #[cfg(test)]
    pub fn open_with_seed(
        dir: &Path,
        profile: u128,
        seed: impl FnOnce() -> Result<Book, String>,
    ) -> Result<Self, String> {
        let store = DesktopStore::open(dir, profile).map_err(problem)?;
        Self::from_store(dir, profile, store, seed)
    }

    pub fn from_store(
        dir: &Path,
        profile: u128,
        mut store: DesktopStore,
        seed: impl FnOnce() -> Result<Book, String>,
    ) -> Result<Self, String> {
        let desktop = match store.load().map_err(problem)? {
            Some(desktop) => {
                desktop.validate().map_err(problem)?;
                desktop
            }
            None => {
                let mut desktop = Desktop {
                    revision: 0,
                    active: 1,
                    high_water: 1,
                    windows: vec![(1, seed()?)],
                };
                desktop.validate().map_err(problem)?;
                desktop.revision = store
                    .commit(intent()?, &desktop)
                    .map_err(problem)?
                    .receipt()
                    .revision;
                desktop
            }
        };
        Ok(Self {
            directory: dir.to_owned(),
            profile,
            identity: store.identity(),
            store: Some(store),
            desktop,
            state: State::Saved,
            closed: Vec::new(),
            #[cfg(test)]
            fault: None,
        })
    }

    pub fn windows(&self) -> &[(u32, Book)] {
        &self.desktop.windows
    }

    pub fn active(&self) -> u32 {
        self.desktop.active
    }

    pub fn revision(&self) -> u64 {
        self.desktop.revision
    }

    pub fn state(&self) -> &'static str {
        match self.state {
            State::Saved => "saved",
            State::Applied => "applied",
            State::Dirty(_) => "dirty",
            State::Uncertain(_) => "uncertain",
        }
    }

    /// Only after synchronous readback of this exact revision, on the same
    /// event loop. A late readback can never clear an outstanding save.
    pub fn applied(&mut self, base: u64) -> Result<(), String> {
        self.ready(base)?;
        self.state = State::Applied;
        Ok(())
    }

    fn ready(&self, base: u64) -> Result<(), String> {
        if matches!(self.state, State::Dirty(_) | State::Uncertain(_)) {
            return Err(PENDING.into());
        }
        if base != self.revision() {
            return Err("The desktop changed. Refresh the window list.".into());
        }
        Ok(())
    }

    fn save(&mut self, candidate: Desktop) -> Result<(), String> {
        self.save_with_closed(candidate, None)
    }

    fn save_with_closed(
        &mut self,
        candidate: Desktop,
        closed: Option<ClosedChange>,
    ) -> Result<(), String> {
        candidate.validate().map_err(problem)?;
        self.write(Write {
            intent: intent()?,
            candidate,
            closed,
        })
        .map(|_| ())
    }

    fn finish_closed(&mut self, change: Option<ClosedChange>) {
        match change {
            Some(ClosedChange::Record(entry)) => {
                if self.closed.len() == CLOSED_LIMIT {
                    self.closed.remove(0);
                }
                self.closed.push(entry);
            }
            Some(ClosedChange::Reopen { index, group }) => {
                let entry = self.closed.remove(index);
                if let Some((from, to)) = group {
                    for other in &mut self.closed {
                        if other.window == entry.window && other.workspace == entry.workspace {
                            other.tab.remap_group(from, to);
                        }
                    }
                }
            }
            None => {}
        }
        self.closed.retain(|entry| {
            self.desktop.windows.iter().any(|(window, book)| {
                *window == entry.window
                    && book
                        .layouts
                        .iter()
                        .any(|layout| layout.id == entry.workspace)
            })
        });
    }

    fn write(&mut self, write: Write) -> Result<Receipt, String> {
        if matches!(self.state, State::Dirty(_) | State::Uncertain(_)) {
            return Err(PENDING.into());
        }
        let store = self.store.as_mut().ok_or(PENDING)?;
        #[cfg(not(test))]
        let outcome = store.commit(write.intent, &write.candidate);
        #[cfg(test)]
        let outcome = tests::interrupt(self.fault.take(), || {
            store.commit(write.intent, &write.candidate)
        });
        match outcome {
            Ok(Commit::Committed(receipt)) => {
                self.desktop = write.candidate;
                self.desktop.revision = receipt.revision;
                self.state = State::Saved;
                self.finish_closed(write.closed);
                Ok(receipt)
            }
            // A retry can have a much older revision than the current graph.
            Ok(Commit::AlreadyCommitted(receipt)) => Ok(receipt),
            Err(error) => {
                self.state = match error {
                    StoreError::OutcomeUnknown => State::Uncertain(Some(write)),
                    StoreError::RecoveryRequired | StoreError::ProfileMismatch => {
                        State::Uncertain(None)
                    }
                    StoreError::DiskFull | StoreError::Unavailable => State::Dirty(write),
                    _ => return Err(problem(error)),
                };
                Err(problem(error))
            }
        }
    }

    /// Resolve a lost response before accepting another decision. A fresh
    /// connection may see later edits. Never publish an old receipt's graph.
    pub fn repair(&mut self) -> Result<(), String> {
        if matches!(self.state, State::Uncertain(_)) {
            drop(self.store.take());
            self.store = Some(
                DesktopStore::reopen(&self.directory, self.profile, self.identity)
                    .map_err(problem)?,
            );
        } else {
            // Until the receipt and snapshot are verified, even a previously
            // rejected write cannot safely be discarded.
            let previous = std::mem::replace(&mut self.state, State::Uncertain(None));
            if let State::Dirty(write) = previous {
                self.state = State::Uncertain(Some(write));
            }
        }
        let store = self.store.as_ref().ok_or(PENDING)?;
        let pending = match &self.state {
            State::Uncertain(Some(write)) => Some(write),
            _ => None,
        };
        let receipt = match pending {
            Some(write) => store
                .lookup(write.intent, &write.candidate)
                .map_err(problem)?,
            None => None,
        };
        let latest = store.load().map_err(problem)?.ok_or(INVALID)?;
        latest.validate().map_err(problem)?;
        if latest.revision < self.revision()
            || (latest.revision == self.revision() && latest != self.desktop)
        {
            return Err(INVALID.into());
        }
        if let (Some(write), Some(receipt)) = (pending, receipt)
            && (Some(receipt.revision) != write.candidate.revision.checked_add(1)
                || receipt.revision > latest.revision
                || (receipt.revision == latest.revision
                    && (latest.windows != write.candidate.windows
                        || latest.active != write.candidate.active
                        || latest.high_water != write.candidate.high_water)))
        {
            return Err(INVALID.into());
        }
        self.desktop = latest;
        let previous = std::mem::replace(&mut self.state, State::Saved);
        if let State::Uncertain(Some(write)) = previous {
            match receipt {
                Some(_) => {
                    self.finish_closed(write.closed);
                    return Ok(());
                }
                None if write.candidate.revision == self.revision() => {
                    return self.write(write).map(|_| ());
                }
                None => {
                    self.finish_closed(None);
                    return Err("The desktop changed. Review it before trying again.".into());
                }
            }
        }
        self.finish_closed(None);
        Ok(())
    }

    /// Cancel only a known rejection. No database or host changes here.
    pub fn rollback(&mut self) -> Result<(), String> {
        if !matches!(self.state, State::Dirty(_)) {
            return Err(PENDING.into());
        }
        self.state = State::Saved;
        Ok(())
    }

    /// Save a projection captured by the trusted shell. Only create/remove
    /// can change the set of windows. Native handles never become model IDs.
    pub fn commit(
        &mut self,
        base: u64,
        windows: Vec<(u32, Book)>,
        active: u32,
    ) -> Result<(), String> {
        self.ready(base)?;
        if windows
            .iter()
            .map(|w| w.0)
            .ne(self.windows().iter().map(|w| w.0))
        {
            return Err(UNKNOWN.into());
        }
        self.save(Desktop {
            revision: base,
            active,
            high_water: self.desktop.high_water,
            windows,
        })
    }

    /// Run once before projecting a regular profile. The saved graph contains
    /// unloaded placeholders in either startup mode.
    pub fn startup(&mut self, base: u64, mode: StartupMode) -> Result<(), String> {
        self.ready(base)?;
        if mode == StartupMode::RestorePlaceholders {
            return Ok(());
        }
        let window = self.index(self.active())?;
        let book = &self.windows()[window].1;
        let mut session = Session::from_book(book.clone());
        session.start_on_blank()?;
        let updated = session.book();
        if updated == *book {
            return Ok(());
        }
        let mut next = self.desktop.clone();
        next.windows[window].1 = updated;
        self.save(next)
    }

    fn last_closed(&self, window: u32, workspace: u32) -> Option<usize> {
        self.closed
            .iter()
            .rposition(|entry| entry.window == window && entry.workspace == workspace)
    }

    pub fn can_reopen_tab(&self, window: u32, workspace: u32) -> bool {
        let Ok(index) = self.index(window) else {
            return false;
        };
        let book = &self.windows()[index].1;
        self.ready(self.revision()).is_ok()
            && book.layouts[book.active].id == workspace
            && self.last_closed(window, workspace).is_some()
    }

    /// Bind one decision to a revision, window and currently selected
    /// workspace. Publish the book and its closure record together.
    pub fn tab_command(
        &mut self,
        base: u64,
        window: u32,
        workspace: u32,
        command: TabCommand,
    ) -> Result<(), String> {
        self.ready(base)?;
        let index = self.index(window)?;
        let book = &self.windows()[index].1;
        let mut session = Session::from_book(book.clone());
        if session.space().id != workspace {
            return Err("Workspace changed. Select it again.".into());
        }
        let closed = match command {
            TabCommand::Duplicate { tab } => {
                session.duplicate_tab(tab)?;
                None
            }
            TabCommand::Close { tab } => Some(ClosedChange::Record(ClosedEntry {
                window,
                workspace,
                tab: session.close_for_reopen(tab)?,
            })),
            TabCommand::ReopenClosed => {
                let index = self
                    .last_closed(window, workspace)
                    .ok_or("No recently closed tab in this workspace.")?;
                let group = session.reopen_tab(&self.closed[index].tab)?;
                Some(ClosedChange::Reopen { index, group })
            }
            TabCommand::Next | TabCommand::Previous => {
                session.cycle_tab(matches!(command, TabCommand::Next));
                None
            }
        };
        let updated = session.book();
        if updated == *book {
            return Ok(());
        }
        let mut next = self.desktop.clone();
        next.windows[index].1 = updated;
        next.active = window;
        self.save_with_closed(next, closed)
    }

    pub fn create(&mut self) -> Result<u32, String> {
        if self.windows().len() >= MAX_WINDOWS {
            return Err("Window limit reached.".into());
        }
        let mut next = self.desktop.clone();
        let id = next
            .high_water
            .checked_add(1)
            .ok_or("Window ID limit reached.")?;
        next.high_water = id;
        let current = &self.windows()[self.index(self.active())?].1;
        next.windows.push((
            id,
            Book {
                language: current.language.clone(),
                compact: current.compact,
                ..Book::default()
            },
        ));
        next.active = id;
        self.save(next)?;
        Ok(id)
    }

    fn index(&self, id: u32) -> Result<usize, String> {
        self.windows()
            .iter()
            .position(|(w, _)| *w == id)
            .ok_or_else(|| UNKNOWN.into())
    }

    /// Explicit forget only. A native close does not delete a saved window.
    pub fn remove(&mut self, id: u32) -> Result<(), String> {
        let index = self.index(id)?;
        if self.windows().len() == 1 {
            return Err("Keep at least one window.".into());
        }
        let mut next = self.desktop.clone();
        next.windows.remove(index);
        if id == next.active {
            next.active = next.windows[index.min(next.windows.len() - 1)].0;
        }
        self.save(next)
    }

    /// The host must exclude live views immediately before this call. Books
    /// contain unloaded records only. Scope both ends to the active layouts.
    pub fn transfer(&mut self, from: u32, to: u32, tab: u32) -> Result<(), String> {
        self.save(self.move_candidate(from, to, tab)?)
    }

    fn move_candidate(&self, from: u32, to: u32, tab: u32) -> Result<Desktop, String> {
        self.transfer_candidate(from, to, |source, target| {
            if source.space().tabs.len() == 1 {
                return Err("Keep at least one tab in the source workspace.".into());
            }
            let record = source
                .space()
                .tabs
                .iter()
                .find(|t| t.id == tab)
                .ok_or("Unknown source tab.")?;
            let id = target.add_address(record.address.clone())?;
            target.set_pinned(id, record.pinned)?;
            if let Some(group) = record.group {
                let metadata = source
                    .space()
                    .groups
                    .iter()
                    .find(|g| g.id == group)
                    .ok_or(INVALID)?;
                // Equal names do not identify a group. The selected arrival
                // needs its own expanded run even if the source was collapsed.
                target.group_tab(id, metadata.name.clone(), metadata.color.clone())?;
            }
            source.close(tab)
        })
    }

    /// The host must exclude live views for every tab in the active workspace.
    pub fn transfer_workspace(&mut self, from: u32, to: u32, space: u32) -> Result<(), String> {
        let next = self.transfer_candidate(from, to, |source, target| {
            source.move_workspace_to(target, space)
        })?;
        self.save(next)
    }

    fn transfer_candidate(
        &self,
        from: u32,
        to: u32,
        edit: impl FnOnce(&mut Session, &mut Session) -> Result<(), String>,
    ) -> Result<Desktop, String> {
        self.ready(self.revision())?;
        let (src, dst) = (self.index(from)?, self.index(to)?);
        if src == dst {
            return Err("Select another window.".into());
        }
        let mut next = self.desktop.clone();
        let mut source = Session::from_book(std::mem::take(&mut next.windows[src].1));
        let mut target = Session::from_book(std::mem::take(&mut next.windows[dst].1));
        edit(&mut source, &mut target)?;
        next.windows[src].1 = source.book();
        next.windows[dst].1 = target.book();
        next.active = to;
        Ok(next)
    }

    /// Reserve one fresh unloaded tab for an explicit external request.
    /// Navigation is a separate host action after successful projection.
    pub fn external(&mut self, url: &str) -> Result<(u32, u32), String> {
        self.ready(self.revision())?;
        let url = address(url).ok_or("Invalid external address.")?;
        let window = self.active();
        let mut next = self.desktop.clone();
        let book = &mut next.windows[self.index(window)?].1;
        let mut session = Session::from_book(std::mem::take(book));
        let tab = session.add_address(Some(url))?;
        *book = session.book();
        self.save(next)?;
        Ok((window, tab))
    }
}

pub(crate) fn problem(error: StoreError) -> String {
    match error {
        StoreError::ProfileInUse => "The desktop profile is already in use.",
        StoreError::OutcomeUnknown => "Desktop save outcome unknown. Check the saved desktop.",
        StoreError::DiskFull => "Storage is full.",
        StoreError::IntentMismatch | StoreError::RecoveryRequired | StoreError::InvalidChange => {
            INVALID
        }
        _ => "The desktop profile is unavailable.",
    }
    .into()
}

#[cfg(test)]
mod tests;
