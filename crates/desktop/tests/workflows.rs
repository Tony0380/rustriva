use rustriva_desktop::{
    Command::{self, *},
    Key::{self, Character},
    Modifiers,
    Platform::{MacOS, Windows},
    settings::Problem,
    snapshot::TabSnapshot,
};
use std::num::NonZeroU128;

#[test]
fn keyboard_tab_actions_bind_to_the_exact_visible_snapshot() {
    let [profile, layout, a, b, c] = [1, 2, 3, 4, 5].map(|n| NonZeroU128::new(n).unwrap());
    let tabs = TabSnapshot {
        profile,
        workspace: None,
        layout,
        revision: 7,
        visible: &[a, b, c],
        selected: c,
    };
    for platform in [Windows, MacOS] {
        let next = platform.shortcut(Key::Tab, CTRL).unwrap();
        let previous = platform.shortcut(Key::Tab, shifted(CTRL)).unwrap();
        assert_eq!(tabs.bind(next).unwrap().resolve(tabs), Ok((NextTab, a)));
        assert_eq!(
            tabs.bind(previous).unwrap().resolve(tabs),
            Ok((PreviousTab, b))
        );
        let close = platform
            .shortcut(Character('w'), platform.primary_modifier())
            .unwrap();
        for stale in [
            TabSnapshot {
                profile: layout,
                ..tabs
            },
            TabSnapshot {
                layout: profile,
                ..tabs
            },
            TabSnapshot {
                workspace: Some(profile),
                ..tabs
            },
            TabSnapshot {
                revision: 8,
                ..tabs
            },
            TabSnapshot {
                selected: b,
                ..tabs
            },
            TabSnapshot {
                visible: &[a, c],
                ..tabs
            },
        ] {
            assert_eq!(
                tabs.bind(close).unwrap().resolve(stale),
                Err(Problem::Stale)
            );
        }
    }
    assert!(
        TabSnapshot {
            visible: &[a, a, c],
            ..tabs
        }
        .bind(CloseTab)
        .is_err()
    );
    assert!(
        TabSnapshot {
            visible: &[],
            ..tabs
        }
        .bind(NextTab)
        .is_err()
    );
    assert!(tabs.bind(RequestWorkspaceDeletion).is_err());
}

const CTRL: Modifiers = Modifiers::CONTROL;
const CMD: Modifiers = Modifiers::COMMAND;
const CMD_OPTION: Modifiers = Modifiers { alt: true, ..CMD };

fn shifted(modifiers: Modifiers) -> Modifiers {
    Modifiers {
        shift: true,
        ..modifiers
    }
}

#[test]
fn keyboard_journey_resolves_the_same_actions_on_both_platforms() {
    for (platform, primary, downloads) in [
        (Windows, CTRL, ('j', CTRL)),
        (MacOS, CMD, ('L', CMD_OPTION)),
    ] {
        let script = [
            ('l', primary),
            ('F', primary),
            ('d', primary),
            downloads,
            ('w', primary),
            ('T', shifted(primary)),
            ('n', shifted(primary)),
        ];
        let actions = script.map(|(key, modifiers)| platform.shortcut(Character(key), modifiers));
        assert_eq!(
            actions,
            [
                FocusAddressBar,
                FindInPage,
                AddFavorite,
                OpenDownloads,
                CloseTab,
                ReopenClosedTab,
                NewPrivateWindow,
            ]
            .map(Some)
        );
    }
}

#[test]
fn history_and_tab_navigation_use_exact_modifiers() {
    for (platform, primary, history, back, forward) in [
        (
            Windows,
            CTRL,
            Modifiers::ALT,
            Key::ArrowLeft,
            Key::ArrowRight,
        ),
        (MacOS, CMD, CMD, Character('['), Character(']')),
    ] {
        assert_eq!(platform.shortcut(Character('t'), primary), Some(NewTab));
        assert_eq!(platform.shortcut(Character('r'), primary), Some(Reload));
        assert_eq!(platform.shortcut(back, history), Some(Back));
        assert_eq!(platform.shortcut(forward, history), Some(Forward));
        assert_eq!(platform.shortcut(Key::Tab, CTRL), Some(NextTab));
        assert_eq!(
            platform.shortcut(Key::Tab, shifted(CTRL)),
            Some(PreviousTab)
        );
    }
}

#[test]
fn unrelated_chords_and_extra_modifiers_are_left_unhandled() {
    for (platform, wrong_primary) in [(Windows, CMD), (MacOS, CTRL)] {
        for modifiers in [
            Modifiers::NONE,
            wrong_primary,
            shifted(platform.primary_modifier()),
            Modifiers {
                command: true,
                ..CTRL
            },
            Modifiers { alt: true, ..CTRL },
            shifted(CMD_OPTION),
        ] {
            assert_eq!(platform.shortcut(Character('l'), modifiers), None);
        }
        assert_eq!(platform.shortcut(Key::Tab, CMD), None);
        assert_eq!(
            platform.shortcut(Character('x'), platform.primary_modifier()),
            None
        );
    }
    assert_eq!(MacOS.shortcut(Character('j'), CMD), None);
    assert_eq!(Windows.shortcut(Character('l'), CMD_OPTION), None);
    assert_eq!(MacOS.shortcut(Key::ArrowLeft, Modifiers::ALT), None);
}

#[test]
fn workspace_selection_keeps_the_target_separate_from_window_placement() {
    // Two distinct menu entries can have the same display name.
    let a = (11, "Atlas");
    let b = (12, "Atlas");
    for (platform, primary, other) in [(Windows, CTRL, CMD), (MacOS, CMD, CTRL)] {
        let clicks = [(a, Modifiers::NONE), (b, Modifiers::NONE), (a, primary)];
        let actions =
            clicks.map(|((id, _), modifiers)| (id, platform.workspace_selection(modifiers)));
        assert_eq!(
            actions,
            [
                (11, Some(OpenWorkspace)),
                (12, Some(OpenWorkspace)),
                (11, Some(OpenWorkspaceInNewWindow)),
            ]
        );
        assert_eq!(platform.workspace_selection(other), None);
        assert_eq!(platform.workspace_selection(shifted(primary)), None);
    }
}

#[test]
fn every_command_has_a_distinct_accessible_name_in_both_languages() {
    let commands = [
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
    ];
    let mut english = std::collections::HashSet::new();
    let mut italian = std::collections::HashSet::new();
    for command in commands {
        let en = command.accessible_name("en");
        let it = command.accessible_name("it");
        assert!(!en.trim().is_empty() && english.insert(en), "{command:?}");
        assert!(!it.trim().is_empty() && italian.insert(it), "{command:?}");
        assert_ne!(en, it, "{command:?}");
        for tag in ["IT-it", "it_CH"] {
            assert_eq!(command.accessible_name(tag), it);
        }
        for tag in ["", "en-GB", "other", "ita", "fr-IT"] {
            assert_eq!(command.accessible_name(tag), en);
        }
    }
    assert_eq!(Command::CloseTab.accessible_name("en"), "Close tab");
}

#[test]
fn regular_content_shortcuts_are_layout_aware() {
    for platform in [Windows, MacOS] {
        assert_eq!(
            platform.shortcut(Key::F6, Modifiers::NONE),
            Some(FocusAddressBar)
        );
        assert_eq!(platform.shortcut(Key::F6, Modifiers::ALT), None);
        assert_eq!(
            platform.shortcut(Character('O'), shifted(platform.primary_modifier())),
            Some(OpenFavorites)
        );
        assert_eq!(
            platform.shortcut(Character('o'), platform.primary_modifier()),
            None
        );
    }
}
