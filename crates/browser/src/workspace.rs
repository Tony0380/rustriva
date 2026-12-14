//! Commands accepted only from the bundled toolbar. They do not extend MCP.
use crate::session::Session;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Edit {
    RenameWorkspace {
        id: u32,
        name: String,
    },
    DeleteWorkspace {
        id: u32,
    },
    SetPinned {
        id: u32,
        pinned: bool,
    },
    MoveTab {
        id: u32,
        index: usize,
    },
    GroupTab {
        id: u32,
        name: String,
        color: String,
    },
    AssignGroup {
        id: u32,
        #[serde(deserialize_with = "Option::deserialize")]
        group: Option<u32>,
    },
    #[serde(rename = "edit_group")]
    UpdateGroup {
        id: u32,
        name: String,
        color: String,
    },
    CollapseGroup {
        id: u32,
        collapsed: bool,
    },
    Compact {
        enabled: bool,
    },
}

impl Edit {
    /// Return the native views that must be retired on the UI thread.
    pub fn apply(self, session: &mut Session) -> Result<Vec<u32>, String> {
        match self {
            Self::RenameWorkspace { id, .. } | Self::DeleteWorkspace { id }
                if id != session.space().id =>
            {
                return Err("Workspace changed. Select it again.".into());
            }
            Self::RenameWorkspace { id, name } => session.rename_workspace(id, name)?,
            Self::DeleteWorkspace { id } => return session.delete_workspace(id),
            Self::SetPinned { id, pinned } => session.set_pinned(id, pinned)?,
            Self::MoveTab { id, index } => session.move_tab(id, index)?,
            Self::GroupTab { id, name, color } => session.group_tab(id, name, color)?,
            Self::AssignGroup { id, group } => session.assign_group(id, group)?,
            Self::UpdateGroup { id, name, color } => session.edit_group(id, name, color)?,
            Self::CollapseGroup { id, collapsed } => session.collapse_group(id, collapsed)?,
            Self::Compact { enabled } => session.compact = enabled,
        }
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saved::Book;

    #[test]
    fn a_delayed_workspace_edit_cannot_destroy_or_rename_the_previous_workspace() {
        let mut session = Session::from_book(Book::default());
        let id = session.space().id;
        session.create("Study".into()).unwrap();
        let original = session.book();
        assert!(Edit::DeleteWorkspace { id }.apply(&mut session).is_err());
        assert!(
            Edit::RenameWorkspace {
                id,
                name: "Changed".into()
            }
            .apply(&mut session)
            .is_err()
        );
        assert!(session.book() == original);
    }

    #[test]
    fn toolbar_commands_require_their_full_shape_and_stay_out_of_mcp() {
        for bad in [
            r#"{"assign_group":{"id":2}}"#,
            r#"{"delete_workspace":{"id":1,"extra":true}}"#,
            r#"{"move_tab":{"id":2,"index":-1}}"#,
            r#"{"preview_import":{"path":"any"}}"#,
        ] {
            assert!(serde_json::from_str::<Edit>(bad).is_err());
        }
        let raw = r#"{"assign_group":{"id":2,"group":null}}"#;
        assert!(serde_json::from_str::<Edit>(raw).is_ok());
        assert!(serde_json::from_str::<rustriva_mcp::Action>(raw).is_err());
    }
}
