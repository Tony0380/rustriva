use rustriva_edge_import::{
    Coverage::{Observed, Unavailable},
    Exclusions, ImportError, MAX_BYTES, MAX_PREVIEW_FIELD_BYTES, MAX_PREVIEW_NODES,
    UnavailableReason, preview, read_inventory,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const HTML: &[u8] = include_bytes!("../../../fixtures/favorites.html");
const SESSION: &[u8] = include_bytes!("../../../fixtures/session-v1.json");
const EMPTY: &[u8] = b"<!DOCTYPE NETSCAPE-Bookmark-file-1><dl></dl>";

fn favorites(items: &str) -> String {
    format!("<!DOCTYPE NETSCAPE-Bookmark-file-1><dl>{items}</dl>")
}

#[test]
fn explicit_files_produce_counts_and_coverage_without_source_text() {
    let report = preview(Some(HTML), Some(SESSION)).unwrap();
    assert!(report.has_favorites && report.has_session);
    assert_eq!(
        (report.folders, report.favorites, report.skipped_links),
        (3, 4, 1)
    );
    assert_eq!(
        (report.windows, report.tabs, report.pinned, report.groups),
        (2, 4, 1, 1)
    );
    assert_eq!((report.labeled_windows, report.ambiguous_windows), (1, 1));
    assert_eq!(report.exclusions.unsupported_scheme, 1);
    let coverage: BTreeMap<_, _> = report.coverage().collect();
    assert_eq!(
        coverage["favorite_metadata"],
        Unavailable(UnavailableReason::UnmappedMetadata)
    );
    assert_eq!(
        coverage["open_workspaces"],
        Unavailable(UnavailableReason::NoWorkspaceIdentity)
    );
    for key in [
        "closed_workspaces",
        "remote_tabs",
        "saved_groups",
        "tab_history",
    ] {
        assert_eq!(coverage[key], Unavailable(UnavailableReason::NotInFormat));
    }
    for (_, category) in report.coverage() {
        if let Observed {
            total,
            eligible,
            ambiguous,
            excluded,
        } = category
        {
            assert_eq!(total, eligible + ambiguous + excluded.total());
        }
    }
    let source = read_inventory(
        Some(str::from_utf8(HTML).unwrap()),
        Some(str::from_utf8(SESSION).unwrap()),
    )
    .unwrap();
    assert!(report.coverage().eq(source.coverage()));
    assert_eq!(preview(Some(HTML), Some(SESSION)), Ok(report));
    for private in ["University", "Portal", "example.org", "Databases"] {
        assert!(!format!("{report:?}").contains(private));
    }
}

#[test]
fn omitted_files_are_distinct_from_observed_empty_categories() {
    assert_eq!(preview(None, None), Err(ImportError::MissingInput));
    let empty = preview(Some(EMPTY), None).unwrap();
    assert!(empty.has_favorites && !empty.has_session);
    let coverage: BTreeMap<_, _> = empty.coverage().collect();
    assert!(matches!(coverage["favorites"], Observed { total: 0, .. }));
    assert_eq!(
        coverage["windows"],
        Unavailable(UnavailableReason::MissingInput)
    );
    let session = preview(None, Some(SESSION)).unwrap();
    assert!(!session.has_favorites && session.has_session);
    let coverage: BTreeMap<_, _> = session.coverage().collect();
    assert_eq!(
        coverage["favorites"],
        Unavailable(UnavailableReason::MissingInput)
    );
    assert!(matches!(
        coverage["window_labels"],
        Observed {
            eligible: 1,
            ambiguous: 1,
            ..
        }
    ));
}

#[test]
fn exclusions_preserve_reasons_without_echoing_titles_or_addresses() {
    let html = favorites(
        r#"<a>CANARY</a><a href="edge://settings">CANARY</a>
           <a href="https://CANARY@example.org/">Denied</a>
           <a href="https://example.net/?q=CANARY">CANARY</a>"#,
    );
    let report = preview(Some(html.as_bytes()), None).unwrap();
    assert_eq!((report.favorites, report.skipped_links), (1, 3));
    assert_eq!(
        report.exclusions,
        Exclusions {
            missing_href: 1,
            unsupported_scheme: 1,
            invalid_or_unsafe_address: 1
        }
    );
    assert!(!format!("{report:?}").contains("CANARY"));
}

#[test]
fn one_bad_input_cancels_the_entire_request() {
    assert_eq!(
        preview(Some(&[0xff]), Some(SESSION)),
        Err(ImportError::InvalidFavorites)
    );
    assert_eq!(
        preview(Some(HTML), Some(&[0xff])),
        Err(ImportError::InvalidSession)
    );
    assert_eq!(
        preview(Some(b""), Some(SESSION)),
        Err(ImportError::InvalidFavorites)
    );
    assert_eq!(
        preview(Some(HTML), Some(b"")),
        Err(ImportError::InvalidSession)
    );
    let mut source: Value = serde_json::from_slice(SESSION).unwrap();
    source["windows"][1]["incognito"] = json!(true);
    let bytes = serde_json::to_vec(&source).unwrap();
    assert_eq!(
        preview(Some(HTML), Some(&bytes)),
        Err(ImportError::PrivateWindow)
    );
    source["windows"][1]["incognito"] = json!(false);
    source["windows"][1]["tabs"][0]["url"] = json!("https://CANARY@example.org/");
    let bytes = serde_json::to_vec(&source).unwrap();
    let error = preview(Some(HTML), Some(&bytes)).unwrap_err();
    assert_eq!(error, ImportError::UnsafeAddress);
    assert!(!format!("{error} {error:?}").contains("CANARY"));
}

#[test]
fn byte_limits_apply_per_file_before_decoding_either_input() {
    let mut input = SESSION.to_vec();
    input.resize(MAX_BYTES, b' ');
    assert!(preview(Some(HTML), Some(&input)).is_ok());
    input.push(0xff);
    assert_eq!(
        preview(Some(&[0xff]), Some(&input)),
        Err(ImportError::TooLarge)
    );
    assert_eq!(
        preview(Some(&input), Some(&[0xff])),
        Err(ImportError::TooLarge)
    );
}

#[test]
fn decoded_utf8_field_limits_include_split_html_labels_and_escaped_json() {
    let units = MAX_PREVIEW_FIELD_BYTES / 2;
    let html = favorites(&format!("<a>{}</a>", "&#233;".repeat(units)));
    assert!(preview(Some(html.as_bytes()), None).is_ok());
    let over = html.replace("</a>", "<b>x</b></a>");
    assert_eq!(
        preview(Some(over.as_bytes()), None),
        Err(ImportError::PreviewLimit)
    );
    let href = favorites(&format!(
        "<a href='{}'>x</a>",
        "x".repeat(MAX_PREVIEW_FIELD_BYTES + 1)
    ));
    assert_eq!(
        preview(Some(href.as_bytes()), None),
        Err(ImportError::PreviewLimit)
    );

    let encoded = str::from_utf8(SESSION)
        .unwrap()
        .replace("Portal", &r"\u00e9".repeat(units));
    assert!(preview(None, Some(encoded.as_bytes())).is_ok());
    let over = encoded.replacen(r"\u00e9", "xyz", 1);
    assert_eq!(
        preview(None, Some(over.as_bytes())),
        Err(ImportError::PreviewLimit)
    );
}

#[test]
fn one_node_budget_counts_exclusions_and_session_containers_across_files() {
    // Root, windows array, window, groups array, tabs array, tab.
    let session = br#"{"version":1,"windows":[{"incognito":false,"groups":[],"tabs":[
        {"title":"One","url":"https://example.org/","pinned":false,"active":true}
    ]}]}"#;
    let count = MAX_PREVIEW_NODES - 6;
    let mut items = "<a></a>".repeat(count);
    let at_limit = favorites(&items);
    assert_eq!(
        preview(Some(at_limit.as_bytes()), Some(session))
            .unwrap()
            .skipped_links,
        count
    );
    items.push_str("<a></a>");
    let over = favorites(&items);
    assert_eq!(
        preview(Some(over.as_bytes()), Some(session)),
        Err(ImportError::PreviewLimit)
    );
    let too_many = format!(r#"{{"windows":[{}null]}}"#, "{},".repeat(MAX_PREVIEW_NODES));
    assert_eq!(
        preview(None, Some(too_many.as_bytes())),
        Err(ImportError::PreviewLimit)
    );
}

#[test]
fn equal_labels_and_group_ids_do_not_merge_or_establish_identity() {
    let mut source: Value = serde_json::from_slice(SESSION).unwrap();
    source["windows"][1] = source["windows"][0].clone();
    let bytes = serde_json::to_vec(&source).unwrap();
    let report = preview(None, Some(&bytes)).unwrap();
    assert_eq!((report.windows, report.tabs, report.groups), (2, 6, 2));
    assert_eq!((report.labeled_windows, report.ambiguous_windows), (2, 0));
    let coverage: BTreeMap<_, _> = report.coverage().collect();
    assert_eq!(
        coverage["open_workspaces"],
        Unavailable(UnavailableReason::NoWorkspaceIdentity)
    );
}

#[test]
fn an_unchanged_summary_cannot_authorize_replay_or_undo_after_editing_one_duplicate() {
    let mut edited: Value = serde_json::from_slice(SESSION).unwrap();
    edited["windows"][1]["tabs"][0]["title"] = json!("Edited after import");
    let bytes = serde_json::to_vec(&edited).unwrap();
    let before = preview(Some(HTML), Some(SESSION)).unwrap();
    let after = preview(Some(HTML), Some(&bytes)).unwrap();
    assert_eq!(before, after);
    let original = read_inventory(None, Some(str::from_utf8(SESSION).unwrap())).unwrap();
    let changed = read_inventory(None, Some(str::from_utf8(&bytes).unwrap())).unwrap();
    let original = original.windows().unwrap();
    let changed = changed.windows().unwrap();
    assert!(original[0] == changed[0]);
    assert!(original[1] != changed[1]);
    assert!(original[0].layout.tabs[0].address == changed[1].layout.tabs[0].address);
}
