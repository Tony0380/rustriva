//! MIG-02. Model two reads from one authorized test source. These are synthetic
//! observations, not live API calls or an extension bundled with the importer.
use rustriva_edge_import::{Coverage, Inventory, UnavailableReason, read_inventory};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

fn sample() -> Value {
    // The source and generation belong to the capture controller. Window order
    // follows the user's selection. The first tab query is deliberately shuffled.
    json!({
        "source": 1, "generation": 11,
        "windows": [
            {"id": 40, "incognito": false, "tabs": [
                {"id": 30, "windowId": 40, "index": 2, "incognito": false, "groupId": 7,
                 "title": "Exercises", "url": "https://example.org/exercises", "pinned": false, "active": false},
                {"id": 10, "windowId": 40, "index": 0, "incognito": false, "groupId": -1,
                 "title": "Portal", "url": "https://example.org/", "pinned": true, "active": false},
                {"id": 20, "windowId": 40, "index": 1, "incognito": false, "groupId": 7,
                 "title": "Lectures", "url": "https://example.org/lectures", "pinned": false, "active": true}
            ]},
            {"id": 60, "incognito": false, "tabs": [
                {"id": 50, "windowId": 60, "index": 0, "incognito": false, "groupId": -1,
                 "title": "Portal", "url": "https://example.org/", "pinned": false, "active": true}
            ]}
        ],
        "groups": [{"windowId": 40, "id": 7, "title": "Databases", "color": "blue", "collapsed": false}]
    })
}

#[derive(Deserialize)]
struct Read {
    source: u32,
    windows: Vec<Window>,
    groups: Vec<Group>,
}

#[derive(Deserialize)]
struct Window {
    id: u32,
    incognito: bool,
    tabs: Vec<Tab>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Tab {
    id: u32,
    window_id: u32,
    index: usize,
    incognito: bool,
    group_id: i32,
    title: String,
    url: String,
    pending_url: Option<String>,
    pinned: bool,
    active: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Group {
    window_id: u32,
    id: u32,
    title: String,
    color: String,
    collapsed: bool,
}

// A test oracle for the supported subset. It never writes a file or opens a page.
fn preview(first: &Value, last: &Value, association: Option<(u32, Value)>) -> Option<Inventory> {
    if first != last || first["generation"].as_u64().is_none() {
        return None;
    }
    let scan: Read = serde_json::from_value(first.clone()).ok()?;
    if scan.source != 1 {
        return None;
    }
    let mut ids = HashSet::new();
    let mut windows = Vec::new();
    let mut seen_tabs = HashSet::new();
    for mut window in scan.windows {
        if window.incognito || !ids.insert(window.id) {
            return None;
        }
        let mut tabs = Vec::new();
        window.tabs.sort_by_key(|t| t.index);
        for (index, t) in window.tabs.iter().enumerate() {
            if t.incognito
                || t.index != index
                || t.window_id != window.id
                || !seen_tabs.insert(t.id)
                || t.pending_url.is_some()
                || t.group_id < -1
            {
                return None;
            }
            tabs.push(json!({
                "title": t.title, "url": t.url, "group": (t.group_id != -1).then_some(t.group_id),
                "pinned": t.pinned, "active": t.active
            }));
        }
        let groups: Vec<_> = scan
            .groups
            .iter()
            .filter(|g| g.window_id == window.id)
            .map(|g| {
                json!({
                    "id": g.id, "title": g.title, "color": g.color, "collapsed": g.collapsed
                })
            })
            .collect();
        let workspace = association
            .as_ref()
            .filter(|(id, _)| *id == window.id)
            .map(|(_, label)| label);
        windows.push(
            json!({"incognito": false, "tabs": tabs, "groups": groups, "workspace": workspace}),
        );
    }
    if scan.groups.iter().any(|g| !ids.contains(&g.window_id))
        || association.is_some_and(|(id, _)| !ids.contains(&id))
    {
        return None;
    }
    let session = json!({"version": 1, "windows": windows});
    read_inventory(None, Some(&session.to_string())).ok()
}

#[test]
fn explicit_association_recovers_a_label_while_workspace_identity_remains_unknown() {
    let source = sample();
    let report: BTreeMap<_, _> = preview(&source, &source, None)
        .unwrap()
        .coverage()
        .collect();
    assert!(matches!(
        report["window_labels"],
        Coverage::Observed {
            total: 2,
            eligible: 0,
            ambiguous: 2,
            ..
        }
    ));
    let label = Some((40, json!({"name": "University", "color": "teal"})));
    let inventory = preview(&source, &source, label).unwrap();
    let expected = read_inventory(
        None,
        Some(include_str!("../../../fixtures/session-v1.json")),
    )
    .unwrap();
    assert!(inventory.windows() == expected.windows());
    assert!(inventory.tab_occurrences().eq(expected.tab_occurrences()));
    let report: BTreeMap<_, _> = inventory.coverage().collect();
    let reference: Value =
        serde_json::from_str(include_str!("../../../fixtures/migration-inventory.json")).unwrap();
    for key in ["windows", "tabs", "pinned_tabs", "groups", "window_labels"] {
        let Coverage::Observed {
            total,
            eligible,
            ambiguous,
            ..
        } = report[key]
        else {
            panic!("Missing category {key}");
        };
        assert_eq!(
            json!({"total": total, "eligible": eligible, "ambiguous": ambiguous}),
            reference["observed"][key]
        );
    }
    assert!(matches!(
        report["window_labels"],
        Coverage::Observed {
            eligible: 1,
            ambiguous: 1,
            ..
        }
    ));
    assert_eq!(
        report["open_workspaces"],
        Coverage::Unavailable(UnavailableReason::NoWorkspaceIdentity)
    );
    for key in [
        "closed_workspaces",
        "saved_groups",
        "tab_history",
        "remote_tabs",
    ] {
        assert_eq!(
            report[key],
            Coverage::Unavailable(UnavailableReason::NotInFormat)
        );
    }
}

#[test]
fn reject_torn_reads_including_replacement_at_the_same_url_and_a_return_to_the_same_state() {
    let before = sample();
    for (pointer, value) in [
        ("/windows/1/tabs/0/id", json!(55)),
        ("/groups/0/collapsed", json!(true)),
        ("/generation", json!(13)),
        ("/source", json!(2)),
    ] {
        let mut after = before.clone();
        *after.pointer_mut(pointer).unwrap() = value;
        assert!(preview(&before, &after, None).is_none());
    }
}

#[test]
fn private_incomplete_or_inconsistent_captures_never_reach_a_partial_preview() {
    for (pointer, value) in [
        ("/source", json!(2)),
        ("/windows/1/incognito", json!(true)),
        ("/windows/1/tabs/0/incognito", json!(true)),
        ("/windows/1/tabs/0/windowId", json!(40)),
        ("/windows/1/tabs/0/id", json!(10)),
        ("/windows/1/tabs/0/url", Value::Null),
        ("/windows/1/tabs/0/url", json!("edge://settings/")),
        ("/windows/0/tabs/0/index", json!(1)),
        ("/groups/0/windowId", json!(60)),
        ("/groups", json!([])),
    ] {
        let mut read = sample();
        *read.pointer_mut(pointer).unwrap() = value;
        assert!(preview(&read, &read, None).is_none());
    }
    let mut read = sample();
    read["windows"][1]["tabs"][0]["pendingUrl"] = json!("https://example.org/next");
    assert!(preview(&read, &read, None).is_none());
}
