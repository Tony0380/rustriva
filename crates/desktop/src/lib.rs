//! Commands for a trusted desktop shell. Resolve input before binding a command
//! to the current profile, snapshot and target IDs. No command executes here.

mod locales;
pub mod settings;
pub mod snapshot;

/// Stable resource keys shared by keyboard, menu and accessibility actions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Command {
    FocusAddressBar,
    SubmitAddress,
    Back,
    Forward,
    Reload,
    FindInPage,
    AddFavorite,
    OpenFavorites,
    MoveWorkspace,
    ReopenWindow,
    OpenDownloads,
    NewPrivateWindow,
    NewTab,
    CloseTab,
    ReopenClosedTab,
    NextTab,
    PreviousTab,
    SelectTab,
    PinTab,
    UnpinTab,
    CollapseGroup,
    ExpandGroup,
    OpenWorkspaceMenu,
    CreateBlankWorkspace,
    CreateWorkspaceFromWindow,
    OpenWorkspace,
    OpenWorkspaceInNewWindow,
    ReturnToDefault,
    EditWorkspace,
    CloseWorkspace,
    RequestWorkspaceDeletion,
}

impl Command {
    /// A complete label for both the visible action and its accessible name.
    pub fn accessible_name(self, locale: &str) -> &'static str {
        locales::name(self, locale)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Platform {
    Windows,
    MacOS,
}

/// Logical keys after keyboard layout translation. Shift is always explicit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Key {
    Character(char),
    F6,
    ArrowLeft,
    ArrowRight,
    Tab,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Modifiers {
    pub control: bool,
    pub command: bool,
    /// Option on macOS.
    pub alt: bool,
    pub shift: bool,
}

impl Modifiers {
    pub const NONE: Self = Self {
        control: false,
        command: false,
        alt: false,
        shift: false,
    };
    pub const CONTROL: Self = Self {
        control: true,
        ..Self::NONE
    };
    pub const COMMAND: Self = Self {
        command: true,
        ..Self::NONE
    };
    pub const ALT: Self = Self {
        alt: true,
        ..Self::NONE
    };
}

impl Platform {
    pub fn primary_modifier(self) -> Modifiers {
        match self {
            Self::Windows => Modifiers::CONTROL,
            Self::MacOS => Modifiers::COMMAND,
        }
    }

    /// Resolve one trusted key press. Leave unrecognized combinations to the
    /// caller. Do not feed composition events or OS auto-repeat into this path.
    pub fn shortcut(self, key: Key, modifiers: Modifiers) -> Option<Command> {
        use Command::*;

        const CONTROL_SHIFT: Modifiers = Modifiers {
            shift: true,
            ..Modifiers::CONTROL
        };
        const COMMAND_OPTION: Modifiers = Modifiers {
            alt: true,
            ..Modifiers::COMMAND
        };
        let primary = self.primary_modifier();
        let primary_shift = Modifiers {
            shift: true,
            ..primary
        };

        match (self, key, modifiers) {
            (_, Key::F6, Modifiers::NONE) => Some(FocusAddressBar),
            (_, Key::Tab, Modifiers::CONTROL) => Some(NextTab),
            (_, Key::Tab, CONTROL_SHIFT) => Some(PreviousTab),
            (Self::Windows, Key::ArrowLeft, Modifiers::ALT) => Some(Back),
            (Self::Windows, Key::ArrowRight, Modifiers::ALT) => Some(Forward),
            (Self::MacOS, Key::Character('l' | 'L'), COMMAND_OPTION) => Some(OpenDownloads),
            (_, Key::Character(c), m) if m == primary => match c.to_ascii_lowercase() {
                'l' => Some(FocusAddressBar),
                'f' => Some(FindInPage),
                'd' => Some(AddFavorite),
                'r' => Some(Reload),
                't' => Some(NewTab),
                'w' => Some(CloseTab),
                'j' if self == Self::Windows => Some(OpenDownloads),
                '[' if self == Self::MacOS => Some(Back),
                ']' if self == Self::MacOS => Some(Forward),
                _ => None,
            },
            (_, Key::Character(c), m) if m == primary_shift => match c.to_ascii_lowercase() {
                'o' => Some(OpenFavorites),
                't' => Some(ReopenClosedTab),
                'n' => Some(NewPrivateWindow),
                _ => None,
            },
            _ => None,
        }
    }

    /// An ordinary selection leaves window placement to the active experience.
    /// The explicit new-window menu item uses the same command as modified clicks.
    pub fn workspace_selection(self, modifiers: Modifiers) -> Option<Command> {
        if modifiers == self.primary_modifier() {
            Some(Command::OpenWorkspaceInNewWindow)
        } else if modifiers == Modifiers::NONE {
            Some(Command::OpenWorkspace)
        } else {
            None
        }
    }
}
