//! Single-window preview only. IDs are local to the running process.
//! The active selection represents a single window returning to its default view.
use crate::{TabLayout, WorkspaceLabel};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Copy, Clone, PartialEq, Eq)]
pub struct WorkspaceId(u64);

impl std::fmt::Debug for WorkspaceId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WorkspaceId(..)")
    }
}

/// Capture when installing a callback, never when delivering it.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct SaveToken {
    id: WorkspaceId,
    generation: u64,
}

pub struct Workspace {
    pub id: WorkspaceId,
    pub label: WorkspaceLabel,
    pub layout: Option<TabLayout>,
}

#[derive(Default)]
pub struct Catalog {
    recent: Vec<Workspace>,
    active: Option<WorkspaceId>,
    generation: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum WorkspaceError {
    EmptyLabel,
    UnknownId,
    NoActiveWorkspace,
    StaleSave,
    Exhausted,
}

fn validate(label: &WorkspaceLabel) -> Result<(), WorkspaceError> {
    if label.name.trim().is_empty() || label.color.trim().is_empty() {
        return Err(WorkspaceError::EmptyLabel);
    }
    Ok(())
}

impl Catalog {
    pub fn recent(&self) -> &[Workspace] {
        &self.recent
    }

    pub fn active(&self) -> Option<WorkspaceId> {
        self.active
    }

    pub fn save_token(&self) -> Option<SaveToken> {
        Some(SaveToken {
            id: self.active?,
            generation: self.generation,
        })
    }

    fn activate(&mut self, id: WorkspaceId) -> Result<(), WorkspaceError> {
        if self.active != Some(id) {
            self.generation = self
                .generation
                .checked_add(1)
                .ok_or(WorkspaceError::Exhausted)?;
            self.active = Some(id);
        }
        Ok(())
    }

    fn index(&self, id: WorkspaceId) -> Result<usize, WorkspaceError> {
        self.recent
            .iter()
            .position(|w| w.id == id)
            .ok_or(WorkspaceError::UnknownId)
    }

    pub fn create(
        &mut self,
        label: WorkspaceLabel,
        layout: Option<TabLayout>,
    ) -> Result<WorkspaceId, WorkspaceError> {
        validate(&label)?;
        let next = NEXT_ID
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| WorkspaceError::Exhausted)?;
        let id = WorkspaceId(next);
        self.activate(id)?;
        self.recent.insert(0, Workspace { id, label, layout });
        Ok(id)
    }

    pub fn open(&mut self, id: WorkspaceId) -> Result<&Workspace, WorkspaceError> {
        let index = self.index(id)?;
        self.activate(id)?;
        self.recent[..=index].rotate_right(1);
        Ok(&self.recent[0])
    }

    pub fn edit(&mut self, id: WorkspaceId, label: WorkspaceLabel) -> Result<(), WorkspaceError> {
        validate(&label)?;
        let index = self.index(id)?;
        self.recent[index].label = label;
        Ok(())
    }

    /// Reject a late update for a previously selected workspace.
    pub fn save_active(
        &mut self,
        token: SaveToken,
        layout: TabLayout,
    ) -> Result<(), WorkspaceError> {
        if self.save_token().ok_or(WorkspaceError::NoActiveWorkspace)? != token {
            return Err(WorkspaceError::StaleSave);
        }
        self.recent[0].layout = Some(layout);
        Ok(())
    }

    pub fn close(&mut self) {
        self.active = None;
    }

    pub fn delete(&mut self, id: WorkspaceId) -> Result<Workspace, WorkspaceError> {
        let index = self.index(id)?;
        if self.active == Some(id) {
            self.close();
        }
        Ok(self.recent.remove(index))
    }
}
