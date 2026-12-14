//! Borrowed keyboard projection. Native handles, page content and labels
//! are deliberately absent. A new revision requires a fresh binding.
use crate::{Command, settings::Problem};
use std::{collections::HashSet, num::NonZeroU128 as Id};

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct TabSnapshot<'a> {
    pub profile: Id,
    pub workspace: Option<Id>,
    pub layout: Id,
    pub revision: u64,
    pub visible: &'a [Id],
    pub selected: Id,
}

pub struct BoundTab<'a> {
    snapshot: TabSnapshot<'a>,
    command: Command,
    target: Id,
}

impl<'a> TabSnapshot<'a> {
    /// Only actions targeting a visible tab may use this route.
    pub fn bind(self, command: Command) -> Result<BoundTab<'a>, Problem> {
        let mut seen = HashSet::new();
        if self.visible.iter().any(|id| !seen.insert(id)) {
            return Err(Problem::Invalid);
        }
        let index = self
            .visible
            .iter()
            .position(|&id| id == self.selected)
            .ok_or(Problem::Stale)?;
        let len = self.visible.len();
        let target = match command {
            Command::NextTab => self.visible[(index + 1) % len],
            Command::PreviousTab => self.visible[(index + len - 1) % len],
            Command::CloseTab | Command::PinTab | Command::UnpinTab => self.selected,
            _ => return Err(Problem::Invalid),
        };
        Ok(BoundTab {
            snapshot: self,
            command,
            target,
        })
    }
}

impl BoundTab<'_> {
    pub fn resolve(self, current: TabSnapshot<'_>) -> Result<(Command, Id), Problem> {
        if current != self.snapshot {
            return Err(Problem::Stale);
        }
        Ok((self.command, self.target))
    }
}
