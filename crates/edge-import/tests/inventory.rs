use rustriva_core::Favorite;
use rustriva_edge_import::{
    Coverage, Exclusion, Exclusions, FavoriteKind, ImportError, MAX_BYTES, UnavailableReason,
    read_favorites, read_inventory, read_session,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const HTML: &str = include_str!("../../../fixtures/favorites.html");
const SESSION: &str = include_str!("../../../fixtures/session-v1.json");

// Keep the independent reference entirely outside the reader. A known closed
// workspace in this fixture must never increase the file preview's coverage.
fn reference() -> Value {
    serde_json::from_str(include_str!("../../../fixtures/migration-inventory.json")).unwrap()
}

#[test]
fn coverage_matches_the_reference_and_accounts_for_every_loss() {
    let expected = reference();
    let inventory = read_inventory(Some(HTML), Some(SESSION)).unwrap();
    let mut observed = json!({});
    let mut unavailable = json!({});
    for (key, coverage) in inventory.coverage() {
        match coverage {
            Coverage::Observed {
                total,
                eligible,
                ambiguous,
                excluded,
            } => {
                assert_eq!(total, eligible + ambiguous + excluded.total(), "{key}");
                observed[key] =
                    json!({"total": total, "eligible": eligible, "ambiguous": ambiguous});
                if excluded.total() > 0 {
                    observed[key]["excluded"] = json!({
                        "missing_href": excluded.missing_href,
                        "unsupported_scheme": excluded.unsupported_scheme,
                        "invalid_or_unsafe_address": excluded.invalid_or_unsafe_address,
                    });
                }
            }
            Coverage::Unavailable(reason) => unavailable[key] = json!(format!("{reason:?}")),
        }
    }
    assert_eq!(observed, expected["observed"]);
    let mut gaps = json!({});
    for (key, source) in expected["source_only"].as_object().unwrap() {
        assert!(!source["items"].as_array().unwrap().is_empty(), "{key}");
        gaps[key] = source["reason"].clone();
    }
    assert_eq!(unavailable, gaps);
}

#[test]
fn favorite_positions_match_the_reference_tree_including_the_exclusion() {
    let inventory = read_inventory(Some(HTML), None).unwrap();
    let plan = inventory.favorites().unwrap();
    assert!(*plan == read_favorites(HTML).unwrap());
    let mut pending: Vec<_> = plan.items.iter().rev().map(|item| (vec![], item)).collect();
    let mut rows = Vec::new();
    for entry in inventory.favorite_occurrences() {
        let path = entry.path;
        if let FavoriteKind::Excluded(reason) = entry.kind {
            rows.push(json!({"path": path, "excluded": format!("{reason:?}")}));
            continue;
        }
        let (parent, item) = pending.pop().unwrap();
        assert_eq!(parent, path[..path.len() - 1]);
        match item {
            Favorite::Folder { title, children } => {
                assert_eq!(entry.kind, FavoriteKind::Folder);
                rows.push(json!({"path": path, "folder": title}));
                pending.extend(children.iter().rev().map(|item| (path.clone(), item)));
            }
            Favorite::Link { title, address } => {
                assert_eq!(entry.kind, FavoriteKind::Link);
                rows.push(json!({"path": path, "title": title, "url": address.as_str()}));
            }
        }
    }
    assert!(pending.is_empty());
    assert_eq!(json!(rows), reference()["favorites"]);
}

#[test]
fn session_positions_and_membership_match_the_reference_even_for_equal_urls() {
    let expected = reference();
    let inventory = read_inventory(None, Some(SESSION)).unwrap();
    let windows = inventory.windows().unwrap();
    assert!(windows == read_session(SESSION).unwrap());
    let mut layouts = Vec::new();
    for window in windows {
        let label = window.workspace.as_ref().map(|w| (&w.name, &w.color));
        let mut groups = Vec::new();
        for g in &window.layout.groups {
            groups.push(json!({
                "id": g.id, "title": g.title, "color": g.color, "collapsed": g.collapsed,
            }));
        }
        layouts.push(json!({"label": label, "groups": groups}));
    }
    let tabs: Vec<_> = inventory
        .tab_occurrences()
        .map(|entry| {
            let tab = &windows[entry.window].layout.tabs[entry.tab];
            json!({
                "path": [entry.window, entry.tab], "title": tab.title, "url": tab.address.as_str(),
                "pinned": entry.pinned, "active": entry.active,
                "group": entry.group.map(|g| (g.window, g.source_id)),
            })
        })
        .collect();
    assert_eq!(json!(layouts), expected["windows"]);
    assert_eq!(json!(tabs), expected["tabs"]);
}

#[test]
fn skipped_siblings_shift_later_source_paths_without_retaining_rejected_content() {
    use Exclusion::*;
    use FavoriteKind::*;
    let html = r#"<!DOCTYPE NETSCAPE-Bookmark-file-1><dl>
        <a>CANARY</a><h3>Folder</h3><dl>
          <a href="edge://settings">Internal</a><a href="broken">Invalid</a>
          <a href="https://example.net/?q=CANARY">CANARY</a>
        </dl><a href="https://CANARY@example.org/">Denied</a>
        <a href="https://example.org/">Last</a></dl>"#;
    let inventory = read_inventory(Some(html), None).unwrap();
    let entries: Vec<_> = inventory
        .favorite_occurrences()
        .map(|e| (e.path, e.kind))
        .collect();
    assert_eq!(
        entries,
        [
            (vec![0], Excluded(MissingHref)),
            (vec![1], Folder),
            (vec![1, 0], Excluded(UnsupportedScheme)),
            (vec![1, 1], Excluded(InvalidOrUnsafeAddress)),
            (vec![1, 2], Link),
            (vec![2], Excluded(InvalidOrUnsafeAddress)),
            (vec![3], Link),
        ]
    );
    let report: BTreeMap<_, _> = inventory.coverage().collect();
    assert_eq!(
        report["favorites"],
        Coverage::Observed {
            total: 6,
            eligible: 2,
            ambiguous: 0,
            excluded: Exclusions {
                missing_href: 1,
                unsupported_scheme: 1,
                invalid_or_unsafe_address: 2
            },
        }
    );
    assert_eq!(inventory.favorites().unwrap().skipped_links, 4);
    assert!(!format!("{report:?}{entries:?}").contains("CANARY"));
}

#[test]
fn identical_filtered_trees_and_counts_can_hide_different_input_positions() {
    let first = r#"<a href="https://example.org/">Home</a>"#;
    let skipped = "<a>Skipped</a>";
    let preview = |a: &str, b: &str| {
        let html = format!("<!DOCTYPE NETSCAPE-Bookmark-file-1><dl>{a}{b}</dl>");
        read_inventory(Some(&html), None).unwrap()
    };
    let before = preview(skipped, first);
    let after = preview(first, skipped);
    assert!(before.favorites() == after.favorites());
    assert!(before.coverage().eq(after.coverage()));
    let link_path = |inventory: &rustriva_edge_import::Inventory| {
        inventory
            .favorite_occurrences()
            .find(|e| e.kind == FavoriteKind::Link)
            .unwrap()
            .path
    };
    assert_eq!(link_path(&before), [1]);
    assert_eq!(link_path(&after), [0]);
}

#[test]
fn missing_input_is_distinct_from_an_observed_empty_category() {
    let empty = "<!DOCTYPE NETSCAPE-Bookmark-file-1><dl></dl>";
    let inventory = read_inventory(Some(empty), None).unwrap();
    let report: BTreeMap<_, _> = inventory.coverage().collect();
    assert_eq!(
        report["favorites"],
        Coverage::Observed {
            total: 0,
            eligible: 0,
            ambiguous: 0,
            excluded: Exclusions::default(),
        }
    );
    assert_eq!(
        report["windows"],
        Coverage::Unavailable(UnavailableReason::MissingInput)
    );
    assert!(inventory.windows().is_none());
    assert!(
        read_inventory(None, None)
            .unwrap()
            .coverage()
            .all(|(_, c)| matches!(c, Coverage::Unavailable(_)))
    );
}

#[test]
fn equal_labels_and_group_numbers_in_different_windows_do_not_merge() {
    let mut input: Value = serde_json::from_str(SESSION).unwrap();
    input["windows"][1] = input["windows"][0].clone();
    let inventory = read_inventory(None, Some(&input.to_string())).unwrap();
    let groups: Vec<_> = inventory
        .tab_occurrences()
        .filter_map(|t| t.group)
        .collect();
    assert_eq!(groups.len(), 4);
    assert_eq!(groups[0].source_id, groups[2].source_id);
    assert_ne!(groups[0], groups[2]);
    let report: BTreeMap<_, _> = inventory.coverage().collect();
    assert!(matches!(
        report["groups"],
        Coverage::Observed { eligible: 2, .. }
    ));
    assert!(matches!(
        report["window_labels"],
        Coverage::Observed { eligible: 2, .. }
    ));
    assert_eq!(
        report["open_workspaces"],
        Coverage::Unavailable(UnavailableReason::NoWorkspaceIdentity)
    );
}

#[test]
fn malformed_or_private_final_records_reject_the_entire_inventory() {
    let mut input: Value = serde_json::from_str(SESSION).unwrap();
    input["windows"][1]["incognito"] = json!(true);
    assert_eq!(
        read_inventory(Some(HTML), Some(&input.to_string())).err(),
        Some(ImportError::PrivateWindow)
    );
    assert_eq!(
        read_inventory(Some(&format!("{HTML}<a>")), Some(SESSION)).err(),
        Some(ImportError::InvalidFavorites)
    );
    let large = "x".repeat(MAX_BYTES + 1);
    assert_eq!(
        read_inventory(Some(&large), None).err(),
        Some(ImportError::TooLarge)
    );
    assert_eq!(
        read_inventory(Some(HTML), Some(&large)).err(),
        Some(ImportError::TooLarge)
    );
}
