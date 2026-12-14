use rustriva_core::Favorite::{Folder, Link};
use rustriva_edge_import::{ImportError, MAX_BYTES, read_favorites, read_session};
use serde_json::{Value, json};

const HTML: &str = include_str!("../../../fixtures/favorites.html");
const SESSION: &str = include_str!("../../../fixtures/session-v1.json");

#[test]
fn preview_keeps_order_empty_folders_entities_and_repeated_links() {
    let plan = read_favorites(HTML).unwrap();
    assert_eq!((plan.folders, plan.links, plan.skipped_links), (3, 4, 1));
    let [Folder { children, .. }, Link { title, .. }] = plan.items.as_slice() else {
        panic!()
    };
    assert_eq!(title, "Other favorites");
    let [
        first,
        Folder {
            title,
            children: links,
        },
        Folder {
            children: empty, ..
        },
    ] = children.as_slice()
    else {
        panic!()
    };
    assert!(empty.is_empty());
    assert_eq!(title, "Research & teaching");
    assert!(first == &links[1]);
    let Link { title, address } = &links[0] else {
        panic!()
    };
    assert_eq!(title, "Cafés & museums");
    assert_eq!(address.as_str(), "https://example.org/a?x=1&y=2");
    assert!(plan == read_favorites(HTML).unwrap());
}

#[test]
fn malformed_or_unrelated_html_is_not_an_empty_success() {
    for s in [
        "",
        "<a href='https://example.org'>website</a>",
        "<DL></DL>",
        &HTML[..HTML.rfind("</DL>").unwrap()],
        &HTML.replace("</H3>", "</a>"),
        &HTML.replace("<H1>", "<script>"),
    ] {
        assert_eq!(read_favorites(s).err(), Some(ImportError::InvalidFavorites));
    }
}

#[test]
fn bounded_folder_depth() {
    let deep = format!(
        "<!DOCTYPE NETSCAPE-Bookmark-file-1><dl>{}{}</dl>",
        "<h3>x</h3><dl>".repeat(65),
        "</dl>".repeat(65)
    );
    assert_eq!(
        read_favorites(&deep).err(),
        Some(ImportError::InvalidFavorites)
    );
}

#[test]
fn file_limits_apply_before_parsing() {
    let big = "a".repeat(MAX_BYTES + 1);
    assert_eq!(read_favorites(&big).err(), Some(ImportError::TooLarge));
    assert_eq!(read_session(&big).err(), Some(ImportError::TooLarge));
}

#[test]
fn window_labels_are_explicit_and_tabs_keep_their_order() {
    let w = read_session(SESSION).unwrap();
    assert_eq!(w.len(), 2);
    assert_eq!(w[0].workspace.as_ref().unwrap().name, "University");
    assert!(w[1].workspace.is_none());
    let layout = &w[0].layout;
    assert!(layout.tabs[0].pinned);
    assert!(layout.tabs[0].address == w[1].layout.tabs[0].address);
    assert_eq!(layout.active_index, 1);
    assert_eq!(layout.tabs[1].title, "Lectures");
    assert_eq!(layout.tabs[2].group, Some(layout.groups[0].id));
    assert_eq!(layout.groups[0].title, "Databases");
    assert!(w == read_session(SESSION).unwrap());
}

fn reject(change: impl FnOnce(&mut Value), expected: ImportError) {
    let mut snapshot: Value = serde_json::from_str(SESSION).unwrap();
    change(&mut snapshot);
    assert_eq!(read_session(&snapshot.to_string()).err(), Some(expected));
}

#[test]
fn reject_private_or_sensitive_data_even_in_the_last_window() {
    reject(
        |s| s["windows"][1]["incognito"] = json!(true),
        ImportError::PrivateWindow,
    );
    reject(
        |s| s["windows"][1]["cookies"] = json!([]),
        ImportError::InvalidSession,
    );
    reject(
        |s| s["windows"][1]["tabs"][0]["url"] = json!("https://u:pass@example.org/"),
        ImportError::UnsafeAddress,
    );
}

#[test]
fn unsupported_version_and_empty_session_fail() {
    reject(|s| s["version"] = json!(2), ImportError::UnsupportedVersion);
    reject(|s| s["windows"] = json!([]), ImportError::InvalidSession);
    reject(
        |s| s["windows"][1]["tabs"] = json!([]),
        ImportError::InvalidSelection,
    );
}

#[test]
fn require_one_active_tab_and_leading_pins() {
    reject(
        |s| s["windows"][0]["tabs"][0]["active"] = json!(true),
        ImportError::InvalidSelection,
    );
    reject(
        |s| s["windows"][1]["tabs"][0]["active"] = json!(false),
        ImportError::InvalidSelection,
    );
    reject(
        |s| s["windows"][0]["tabs"][2]["pinned"] = json!(true),
        ImportError::InvalidPins,
    );
}

#[test]
fn reject_unknown_duplicate_unused_or_discontinuous_groups() {
    reject(
        |s| s["windows"][1]["tabs"][0]["group"] = json!(7),
        ImportError::InvalidGroup,
    );
    reject(
        |s| {
            let g = s["windows"][0]["groups"][0].clone();
            s["windows"][0]["groups"].as_array_mut().unwrap().push(g);
        },
        ImportError::InvalidGroup,
    );
    reject(
        |s| s["windows"][1]["groups"] = s["windows"][0]["groups"].clone(),
        ImportError::InvalidGroup,
    );
    reject(
        |s| {
            let t = s["windows"][0]["tabs"][2].clone();
            s["windows"][0]["tabs"][2]["group"] = Value::Null;
            s["windows"][0]["tabs"].as_array_mut().unwrap().push(t);
        },
        ImportError::InvalidGroup,
    );
}
