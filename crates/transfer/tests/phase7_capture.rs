//! MIG-04 acceptance slice for a synthetic, explicitly selected capture.

use rustriva_edge_import::{Coverage, UnavailableReason};
use rustriva_transfer::{Counts, Destination, Error, ImportGraph, Plan, Policy, Status};
use serde_json::{Value, json};
use std::{env, fs, io::Read, path::Path, process};
use tempfile::tempdir;

const PROFILE: u128 = 7;
const CHILD: &str = "RUSTRIVA_PHASE7_APPLY_CHILD";
const APPLIED_WITHOUT_REPLY: i32 = 73;
const SESSION: &str = "source/session.json";
const IMPORTS: &str = "destination/Imports";
const INVENTORY: &str = include_str!("../../../fixtures/migration-inventory.json");
const COUNTS: Counts = Counts {
    folders: 0,
    favorites: 0,
    skipped_links: 0,
    layouts: 2,
    groups: 1,
    tabs: 4,
    pinned: 1,
};

fn collapsed_session() -> Value {
    let mut session: Value =
        serde_json::from_str(include_str!("../../../fixtures/session-v1.json")).unwrap();
    session["windows"][0]["groups"][0]["collapsed"] = json!(true);
    session["windows"][0]["tabs"][0]["active"] = json!(true);
    session["windows"][0]["tabs"][1]["active"] = json!(false);
    session
}

fn preview(path: &Path, session: &[u8]) -> Plan {
    let plan =
        Destination::preview_at(path, PROFILE, None, Some(session), Policy::default()).unwrap();
    let inventory: Value = serde_json::from_str(INVENTORY).unwrap();
    for (name, coverage) in plan.preview().coverage() {
        let expected = match name {
            "favorites" | "folders" | "favorite_metadata" => {
                Coverage::Unavailable(UnavailableReason::MissingInput)
            }
            category if inventory["observed"][category].is_object() => {
                let expected = &inventory["observed"][category];
                Coverage::Observed {
                    total: expected["total"].as_u64().unwrap() as usize,
                    eligible: expected["eligible"].as_u64().unwrap() as usize,
                    ambiguous: expected["ambiguous"].as_u64().unwrap() as usize,
                    excluded: Default::default(),
                }
            }
            category => {
                let gap = &inventory["source_only"][category];
                assert!(!gap["items"].as_array().unwrap().is_empty());
                Coverage::Unavailable(match gap["reason"].as_str().unwrap() {
                    "NoWorkspaceIdentity" => UnavailableReason::NoWorkspaceIdentity,
                    "NotInFormat" => UnavailableReason::NotInFormat,
                    _ => panic!("Unexpected inventory gap"),
                })
            }
        };
        assert_eq!(coverage, expected, "coverage for {name}");
    }
    assert_eq!(plan.preview().coverage().count(), 16);
    plan
}

fn assert_graph(graph: &ImportGraph) {
    let mut inventory: Value = serde_json::from_str(INVENTORY).unwrap();
    // Independent inventory starts at the expanded stage of the same fixture.
    inventory["windows"][0]["groups"][0]["collapsed"] = json!(true);
    inventory["tabs"][0]["active"] = json!(true);
    inventory["tabs"][1]["active"] = json!(false);
    assert_eq!(graph.counts(), COUNTS);

    for (window, layout) in graph.layouts.iter().enumerate() {
        assert_eq!(layout.window, window);
        let groups: Vec<_> = graph
            .groups
            .iter()
            .filter(|group| group.window == window)
            .map(|group| {
                assert_eq!(group.layout, layout.id);
                json!({"id": group.source_id, "title": group.title, "color": group.color,
                       "collapsed": group.collapsed})
            })
            .collect();
        let label = layout.workspace.as_ref().map(|w| [&w.name, &w.color]);
        assert_eq!(
            json!({"label": label, "groups": groups}),
            inventory["windows"][window]
        );
    }

    let tabs: Vec<_> = graph
        .tabs
        .iter()
        .map(|tab| {
            let layout = &graph.layouts[tab.window];
            assert_eq!(tab.layout, layout.id);
            let group = tab.group.map(|id| {
                let group = graph.groups.iter().find(|group| group.id == id).unwrap();
                assert_eq!(group.layout, layout.id);
                json!([group.window, group.source_id])
            });
            json!({"path": [tab.window, tab.tab], "url": tab.url, "title": tab.title,
               "pinned": tab.pinned, "active": layout.selected == tab.id, "group": group})
        })
        .collect();
    assert_eq!(json!(tabs), inventory["tabs"]);
    assert_eq!(graph.tabs[0].url, graph.tabs[3].url);
    assert_ne!(graph.tabs[0].id, graph.tabs[3].id);
}

#[test]
#[ignore = "started by the capture round trip in its disposable directory"]
fn apply_phase7_in_child() {
    if env::var_os(CHILD).is_none() {
        return;
    }
    let input = fs::read(SESSION).unwrap();
    assert!(serde_json::from_slice::<Value>(&input).unwrap() == collapsed_session());
    let path = Path::new(IMPORTS);
    let plan = preview(path, &input);
    assert_eq!(plan.revision(), 0);
    assert!(!plan.duplicate());
    let mut writer = Destination::open(path, PROFILE).unwrap();
    assert_eq!(
        writer.apply(&plan, [0; 32], false, Policy::default()),
        Err(Error::Confirmation)
    );
    assert!(!path.exists());
    let receipt = writer
        .apply(&plan, plan.fingerprint(), false, Policy::default())
        .unwrap();
    assert_eq!((receipt.revision, receipt.counts), (1, COUNTS));
    // Lose the plan and the response. Leave the SQLite handle open.
    process::exit(APPLIED_WITHOUT_REPLY);
}

fn round_trip(session: &Value) {
    assert!(session == &collapsed_session());
    let input = serde_json::to_vec(session).unwrap();
    let scratch = tempdir().unwrap();
    let root = scratch.path();
    let source = root.join(SESSION);
    let path = root.join(IMPORTS);
    fs::create_dir(source.parent().unwrap()).unwrap();
    fs::write(&source, &input).unwrap();
    let review = preview(&path, &input);
    assert!(!review.duplicate());
    assert_eq!(
        Destination::status_at(&path, PROFILE).unwrap(),
        Status::default()
    );
    assert!(!path.parent().unwrap().exists());
    drop(review);

    let child = process::Command::new(env::current_exe().unwrap())
        .args(["--ignored", "--exact", "apply_phase7_in_child"])
        .current_dir(root)
        .env(CHILD, "1")
        .status()
        .unwrap();
    assert_eq!(child.code(), Some(APPLIED_WITHOUT_REPLY));

    let status = Destination::status_at(&path, PROFILE).unwrap();
    let original = status.latest.unwrap();
    assert_eq!(
        (status.revision, status.active_batches, status.counts),
        (1, 1, COUNTS)
    );
    let copy_plan = preview(&path, &input);
    let mut reopened = Destination::open(&path, PROFILE).unwrap();
    assert_eq!(reopened.history().unwrap(), [original]);
    let graph = reopened.read(original.batch).unwrap().unwrap();
    assert_graph(&graph);

    assert!(copy_plan.duplicate());
    let fingerprint = copy_plan.fingerprint();
    let policy = Policy::default();
    assert_eq!(
        reopened.apply(&copy_plan, fingerprint, false, policy),
        Err(Error::CopyRequired)
    );
    assert_eq!(reopened.status().unwrap(), status);
    let copy = reopened
        .apply(&copy_plan, fingerprint, true, policy)
        .unwrap();
    let copy_graph = reopened.read(copy.batch).unwrap().unwrap();
    assert_graph(&copy_graph);
    for tab in &copy_graph.tabs {
        assert!(!graph.tabs.iter().any(|original| original.id == tab.id));
    }

    assert_eq!(
        reopened.undo(original.batch, original.revision),
        Err(Error::Stale)
    );
    let undone_copy = reopened.undo(copy.batch, copy.revision).unwrap();
    assert_eq!(undone_copy.undone_at, Some(3));
    drop(reopened);

    let mut reopened = Destination::open(&path, PROFILE).unwrap();
    assert_eq!(reopened.history().unwrap(), [undone_copy, original]);
    assert_eq!(reopened.read(copy.batch), Ok(None));
    assert_eq!(reopened.read(original.batch), Ok(Some(graph)));
    assert_eq!(reopened.undo(copy.batch, copy.revision), Ok(undone_copy));
    let undone = reopened.undo(original.batch, 3).unwrap();
    assert_eq!(undone.undone_at, Some(4));
    drop(reopened);

    let reopened = Destination::open(&path, PROFILE).unwrap();
    assert_eq!(reopened.history().unwrap(), [undone_copy, undone]);
    assert_eq!(reopened.read(original.batch), Ok(None));
    assert_eq!(
        reopened.status().unwrap(),
        Status {
            revision: 4,
            latest: Some(undone_copy),
            ..Status::default()
        }
    );
    assert!(fs::read(source).unwrap() == input);
    drop(reopened);
    scratch.close().unwrap();
}

#[test]
fn phase7_offline_capture() {
    round_trip(&collapsed_session());
}

#[test]
#[ignore = "explicit opt-in with a synthetic envelope from the signed Windows Edge capture"]
fn phase7_live_capture() {
    const LIMIT: u64 = 16_384;
    let path = env::var_os("RUSTRIVA_PHASE7_CAPTURE").expect("Set the synthetic capture path");
    let mut bytes = Vec::new();
    fs::File::open(path)
        .unwrap()
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .unwrap();
    assert!(bytes.len() as u64 <= LIMIT);
    let capture: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(capture.as_object().unwrap().len(), 2);
    let version = capture["edge_version"].as_str().unwrap();
    assert_eq!(version.split('.').count(), 4);
    assert!(version.split('.').all(|field| field.parse::<u32>().is_ok()));
    round_trip(&capture["session"]);
    println!("PASS durable import from synthetic Edge {version} capture");
}
