//! One in-memory catalog per profile. IDs are local to the running process.
//! The active selection represents a single window returning to its default view.
use crate::{TabLayout, WorkspaceLabel};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct WorkspaceId(u64);

pub struct Workspace {
    pub id: WorkspaceId,
    pub label: WorkspaceLabel,
    pub layout: Option<TabLayout>,
}

#[derive(Default)]
pub struct Catalog {
    recent: Vec<Workspace>,
    active: Option<WorkspaceId>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum WorkspaceError {
    EmptyLabel,
    UnknownId,
    NoActiveWorkspace,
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
        let id = WorkspaceId(NEXT_ID.fetch_add(1, Ordering::Relaxed));
        self.recent.insert(0, Workspace { id, label, layout });
        self.active = Some(id);
        Ok(id)
    }

    pub fn open(&mut self, id: WorkspaceId) -> Result<&Workspace, WorkspaceError> {
        let index = self.index(id)?;
        self.recent[..=index].rotate_right(1);
        self.active = Some(id);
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
        id: WorkspaceId,
        layout: TabLayout,
    ) -> Result<(), WorkspaceError> {
        if self.active != Some(id) {
            return Err(WorkspaceError::NoActiveWorkspace);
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
