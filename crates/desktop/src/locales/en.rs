use crate::Command::{self, *};
use crate::settings::Problem;

pub(super) fn message(problem: Problem) -> String {
    match problem {
        Problem::Invalid => "This setting or action is unavailable.",
        Problem::Managed => "Your organization manages this setting.",
        Problem::Stale => "The selection has changed. Check it and try again.",
        Problem::SaveFailed => "The setting could not be saved.",
        Problem::ApplyFailed => "The setting could not be applied.",
        Problem::DuplicateLanguages(1) => "Remove one duplicate language.",
        Problem::DuplicateLanguages(n) => return format!("Remove {n} duplicate languages."),
    }
    .into()
}

// Keep the fallback exhaustive so a new command cannot ship without a name.
pub(super) fn name(command: Command) -> &'static str {
    match command {
        FocusAddressBar => "Focus address bar",
        SubmitAddress => "Go to address",
        Back => "Go back",
        Forward => "Go forward",
        Reload => "Reload page",
        FindInPage => "Find on page",
        OpenFavorites => "Open favorites",
        MoveWorkspace => "Move workspace to another window",
        ReopenWindow => "Reopen window",
        AddFavorite => "Add to favorites",
        OpenDownloads => "Open downloads",
        NewPrivateWindow => "Open a private window",
        NewTab => "Open a new tab",
        CloseTab => "Close tab",
        ReopenClosedTab => "Reopen closed tab",
        NextTab => "Switch to next tab",
        PreviousTab => "Switch to previous tab",
        SelectTab => "Select tab",
        PinTab => "Pin tab",
        UnpinTab => "Unpin tab",
        CollapseGroup => "Collapse tab group",
        ExpandGroup => "Expand tab group",
        OpenWorkspaceMenu => "Open workspace menu",
        CreateBlankWorkspace => "Create an empty workspace",
        CreateWorkspaceFromWindow => "Create a workspace from this window",
        OpenWorkspace => "Open workspace",
        OpenWorkspaceInNewWindow => "Open workspace in a new window",
        ReturnToDefault => "Return to default workspace",
        EditWorkspace => "Edit workspace",
        CloseWorkspace => "Close workspace",
        RequestWorkspaceDeletion => "Delete workspace…",
    }
}
