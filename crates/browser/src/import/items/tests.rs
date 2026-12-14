use super::*;
use crate::import::{Job, Request};
use std::{env, path::Path, process, time::Duration};

const OWNER: u128 = 1;
const SECOND_OWNER: u128 = 2;

fn import(path: &Path, profile: u128) -> Flow {
    let mut flow = Flow::new(path.to_path_buf(), profile);
    let preview = flow.dispatch(Job::Fixture(8001));
    apply(&mut flow, preview);
    flow
}

fn apply(flow: &mut Flow, preview: Value) {
    assert_eq!(preview["kind"], "preview");
    let applied = flow.dispatch(Job::Request(Request::ApplyImport {
        token: handle(&preview),
        duplicate: preview["duplicate"].as_bool().unwrap(),
    }));
    assert_eq!(applied["kind"], "applied");
}

fn handle(item: &Value) -> String {
    item["token"].as_str().unwrap().to_owned()
}

fn history(flow: &mut Flow) -> Value {
    flow.dispatch(Job::Request(Request::ImportHistory {}))
}

fn browse(flow: &mut Flow) -> Value {
    let token = handle(&history(flow)["batches"][0]);
    let page = flow.dispatch(Job::Request(Request::BrowseImport { token }));
    assert_eq!(page["kind"], "items");
    page
}

fn turn(flow: &mut Flow, token: &Value) -> Value {
    flow.dispatch(Job::Request(Request::PageImport {
        token: token.as_str().unwrap().to_owned(),
    }))
}

#[test]
fn sqlite_reopen_preserves_duplicate_occurrences_and_releases_only_one_reviewed_address() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Imports");
    let mut original = import(&path, SECOND_OWNER);
    let old = handle(&browse(&mut original)["items"][0]);
    drop(original);

    let mut other = Flow::new(path.clone(), OWNER);
    assert_eq!(history(&mut other)["error"], "recovery");
    let mut flow = Flow::new(path, SECOND_OWNER);
    assert_eq!(flow.open_item(&old), Err("stale"));
    let before = flow.destination().unwrap().status().unwrap();
    let page = browse(&mut flow);
    assert_eq!(page["number"], 1);
    assert_eq!(page["total"], 8);
    assert_eq!(page["unavailable"], 0);
    assert_eq!(page["start"], 1);
    assert!(page["next"].is_null() && page["previous"].is_null());
    let items = page["items"].as_array().unwrap();
    assert_eq!(items.len(), 8);
    for (index, item) in items.iter().enumerate() {
        assert_eq!(item.as_object().unwrap().len(), 4);
        assert_eq!(item["kind"], if index < 4 { "favorite" } else { "tab" });
        assert_eq!(item["origin"], "http://127.0.0.1:8001");
        assert_eq!(handle(item).len(), 32);
    }
    assert!(!page.to_string().contains("/a?"));
    assert!(!page.to_string().contains("lectures"));
    assert_eq!(items[0]["title"], items[2]["title"]);
    assert_eq!(items[4]["title"], "Portal");
    assert_eq!(items[4]["title"], items[7]["title"]);
    let id = |n: usize| flow.items[&handle(&items[n])].item.id();
    assert_ne!(id(0), id(2));
    assert_ne!(id(4), id(7));
    let chosen = handle(&items[1]);
    assert_eq!(
        flow.open_item(&chosen).unwrap(),
        "http://127.0.0.1:8001/a?x=1&y=2"
    );
    assert_eq!(flow.open_item(&chosen), Err("stale"));
    assert_eq!(flow.open_item(&handle(&items[4])), Err("stale"));

    let tab = handle(&browse(&mut flow)["items"][5]);
    assert_eq!(
        flow.open_item(&tab).unwrap(),
        "http://127.0.0.1:8001/lectures"
    );
    assert_eq!(flow.destination().unwrap().status().unwrap(), before);
}

#[test]
fn a_changed_tab_requires_fresh_review_and_survives_restart_and_undo_conflict() {
    const CHILD: &str = "RUSTRIVA_TEST_IMPORT_REVIEW";
    if env::var_os(CHILD).is_some() {
        let mut flow = Flow::new(".".into(), OWNER);
        let token = handle(&browse(&mut flow)["items"][5]);
        assert_eq!(
            flow.open_item(&token).unwrap(),
            "http://127.0.0.1:8001/lectures"
        );
        let token = handle(&browse(&mut flow)["items"][7]);
        flow.owner.revoke();
        assert_eq!(flow.open_item(&token), Err("policy"));
        let token = handle(&browse(&mut flow)["items"][7]);
        let selected = &flow.items[&token];
        flow.destination()
            .unwrap()
            .rename(
                selected.batch.receipt.batch,
                selected.item.id(),
                "Second portal".into(),
                1,
            )
            .unwrap();
        assert_eq!(flow.open_item(&token), Err("stale"));
        process::exit(73);
    }

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Imports");
    let mut flow = import(&path, OWNER);
    let token = handle(&browse(&mut flow)["items"][7]);
    let selected = &flow.items[&token];
    let batch = selected.batch.receipt.batch;
    let id = selected.item.id();
    let child = process::Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "import::items::tests::a_changed_tab_requires_fresh_review_and_survives_restart_and_undo_conflict",
        ])
        .current_dir(&path)
        .env(CHILD, "1")
        .output()
        .unwrap();
    assert_eq!(child.status.code(), Some(73));
    assert_eq!(flow.open_item(&token), Err("stale"));
    drop(flow);

    let mut flow = Flow::new(path, OWNER);
    let page = browse(&mut flow);
    assert_eq!(page["items"][4]["title"], "Portal");
    assert_eq!(page["items"][7]["title"], "Second portal");
    assert_eq!(flow.items[&handle(&page["items"][7])].item.id(), id);
    let token = handle(&history(&mut flow)["batches"][0]);
    assert_eq!(
        flow.dispatch(Job::Request(Request::UndoImport { token }))["error"],
        "conflict"
    );
    let db = flow.destination().unwrap();
    assert_eq!(db.status().unwrap().revision, 2);
    assert_eq!(
        db.read(batch).unwrap().unwrap().tabs[3].title,
        "Second portal"
    );
}

#[test]
fn stale_or_revoked_approvals_fail_at_both_review_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let mut flow = import(dir.path(), OWNER);
    let batch = handle(&history(&mut flow)["batches"][0]);
    flow.owner.revoke();
    assert_eq!(
        flow.dispatch(Job::Request(Request::BrowseImport { token: batch }))["error"],
        "policy"
    );
    let token = handle(&browse(&mut flow)["items"][0]);
    flow.owner.revoke();
    assert_eq!(flow.open_item(&token), Err("policy"));

    let token = handle(&history(&mut flow)["batches"][0]);
    flow.batches.get_mut(&token).unwrap().batch.issued -= Duration::from_secs(300);
    assert_eq!(
        flow.dispatch(Job::Request(Request::BrowseImport { token }))["error"],
        "stale"
    );
    let token = handle(&browse(&mut flow)["items"][0]);
    flow.items.get_mut(&token).unwrap().batch.issued += Duration::from_secs(300);
    assert_eq!(flow.open_item(&token), Err("stale"));

    let token = handle(&browse(&mut flow)["items"][0]);
    flow.items
        .get_mut(&token)
        .unwrap()
        .batch
        .receipt
        .destination ^= 1;
    assert_eq!(flow.open_item(&token), Err("stale"));
    let token = handle(&browse(&mut flow)["items"][5]);
    let Item::Tab(row) = &mut flow.items.get_mut(&token).unwrap().item else {
        panic!()
    };
    row.url.push_str("?changed");
    assert_eq!(flow.open_item(&token), Err("stale"));

    let token = handle(&browse(&mut flow)["items"][4]);
    flow.profile = SECOND_OWNER;
    assert_eq!(flow.open_item(&token), Err("recovery"));
}

#[test]
fn undo_cancel_and_misdirected_requests_retire_item_grants() {
    let dir = tempfile::tempdir().unwrap();
    let mut flow = import(dir.path(), OWNER);
    let original = handle(&browse(&mut flow)["items"][4]);
    assert!(
        flow.dispatch(Job::Request(Request::CancelImport {}))
            .is_null()
    );
    assert!(flow.items.is_empty());
    assert_eq!(flow.open_item(&original), Err("stale"));

    let token = handle(&browse(&mut flow)["items"][1]);
    let view = flow.dispatch(Job::Request(Request::OpenImport {
        token: token.clone(),
    }));
    assert_eq!(view, json!({"kind":"error","error":"stale"}));
    assert_eq!(flow.open_item(&token), Err("stale"));

    let token = handle(&history(&mut flow)["batches"][0]);
    let page = flow.dispatch(Job::Request(Request::BrowseImport {
        token: token.clone(),
    }));
    assert_eq!(
        flow.dispatch(Job::Request(Request::UndoImport { token }))["error"],
        "stale"
    );
    assert_eq!(flow.open_item(&handle(&page["items"][0])), Err("stale"));
    let selected = handle(&browse(&mut flow)["items"][0]);
    let mut other = Flow::new(dir.path().into(), OWNER);
    let token = handle(&history(&mut other)["batches"][0]);
    assert_eq!(
        other.dispatch(Job::Request(Request::UndoImport { token }))["kind"],
        "undone"
    );
    assert_eq!(flow.open_item(&selected), Err("stale"));
    let after = history(&mut flow);
    assert_eq!(after["batches"][0]["undone"], true);
    assert!(after["batches"][0]["token"].is_null());
}

#[test]
fn v09_two_copies_keep_separate_items_and_the_original_check_still_verifies() {
    let dir = tempfile::tempdir().unwrap();
    let mut flow = Flow::new(dir.path().into(), OWNER);
    flow.dispatch(Job::Fixture(8001));
    flow.dispatch(Job::Request(Request::CancelImport {}));
    for duplicate in [false, true] {
        let preview = flow.dispatch(Job::Fixture(8001));
        assert_eq!(preview["duplicate"], duplicate);
        apply(&mut flow, preview);
    }

    let mut ids = Vec::new();
    for number in [1, 2] {
        let token = handle(&history(&mut flow)["batches"][2 - number]);
        let page = flow.dispatch(Job::Request(Request::BrowseImport { token }));
        assert_eq!(page["number"], number);
        ids.push(flow.items[&handle(&page["items"][4])].item.id());
    }
    assert_ne!(ids[0], ids[1]);
    for index in [0, 1] {
        let token = handle(&history(&mut flow)["batches"][index]);
        let result = flow.dispatch(Job::Request(Request::UndoImport { token }));
        assert_eq!(result["kind"], "undone");
        assert_eq!(result["number"], 2 - index);
    }
    let report = flow.measurements.verify(dir.path()).unwrap();
    assert_eq!(report["active_batches"], 0);
}

#[test]
fn folders_and_excluded_links_have_no_opening_grants() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("favorites.html");
    std::fs::write(
        &path,
        r#"<!DOCTYPE NETSCAPE-Bookmark-file-1><DL><DT><H3>Empty</H3><DL></DL>
        <DT><A HREF="edge://settings">Settings</A></DL>"#,
    )
    .unwrap();
    let mut flow = Flow::new(dir.path().join("Imports"), OWNER);
    let preview = flow.dispatch(Job::Files(vec![path]));
    apply(&mut flow, preview);
    let empty = browse(&mut flow);
    assert_eq!(empty["total"], 0);
    assert_eq!(empty["unavailable"], 0);
    assert_eq!(empty["start"], 0);
    assert_eq!(empty["items"], json!([]));
    assert!(flow.items.is_empty() && flow.pages.is_empty());
}

#[test]
fn desktop_address_limit_excludes_only_oversized_entries_without_truncating_the_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("favorites.html");
    let prefix = "https://example.org/";
    let exact = format!("{prefix}{}", "x".repeat(4096 - prefix.len()));
    let longer = format!("{exact}y");
    std::fs::write(
        &path,
        format!(
            r#"<!DOCTYPE NETSCAPE-Bookmark-file-1><DL>
        <DT><A HREF="{longer}">Oversized</A>
        <DT><A HREF="{exact}">{exact}</A></DL>"#
        ),
    )
    .unwrap();
    let mut flow = Flow::new(dir.path().join("Imports"), OWNER);
    let preview = flow.dispatch(Job::Files(vec![path]));
    assert_eq!(preview["summary"]["favorites"], 2);
    apply(&mut flow, preview);
    let page = browse(&mut flow);
    assert_eq!(page["total"], 1);
    assert_eq!(page["unavailable"], 1);
    assert_eq!(page["items"][0]["title"], "");
    assert!(!page.to_string().contains("Oversized"));
    let key = handle(&page["items"][0]);
    let batch = flow.items[&key].batch.receipt.batch;
    assert_eq!(flow.open_item(&key).unwrap(), exact);
    let graph = flow.destination().unwrap().read(batch).unwrap().unwrap();
    assert_eq!(graph.favorites[0].url.as_ref(), Some(&longer));
}

#[test]
fn a_large_batch_is_paged_in_order_with_only_current_handles_and_bounded_text() {
    let dir = tempfile::tempdir().unwrap();
    let mut flow = Flow::new(dir.path().join("Imports"), OWNER);
    let path = dir.path().join("session.json");
    let tabs: Vec<_> = (0..201)
        .map(|i| {
            json!({
                "title":format!("Tab {i}\n\u{202e}\u{2066}{}", "é".repeat(300)),
                "url":format!("https://example.org:8443/path/{i}?private#hidden"),
                "group":null, "pinned":false, "active":i==0
            })
        })
        .collect();
    std::fs::write(
        &path,
        json!({"version":1,"windows":[{
            "incognito":false,"workspace":null,"groups":[],"tabs":tabs
        }]})
        .to_string(),
    )
    .unwrap();
    let preview = flow.dispatch(Job::Files(vec![path]));
    apply(&mut flow, preview);
    let first = browse(&mut flow);
    assert_eq!(first["total"], 201);
    assert_eq!(first["items"].as_array().unwrap().len(), 100);
    assert!(first["previous"].is_null());
    let text = first["items"][0]["title"].as_str().unwrap();
    assert_eq!(text.chars().count(), TITLE_LIMIT);
    assert!(text.ends_with('…'));
    assert!(!text.contains(['\n', '\u{202e}', '\u{2066}']));
    assert_eq!(label("https://example.org/path?private"), "");
    let middle = turn(&mut flow, &first["next"]);
    assert_eq!(middle["start"], 101);
    assert_eq!(middle["items"].as_array().unwrap().len(), 100);
    assert!(!flow.items.contains_key(&handle(&first["items"][0])));
    let back = turn(&mut flow, &middle["previous"]);
    assert_eq!(back["start"], 1);
    assert_ne!(first["items"][0]["token"], back["items"][0]["token"]);
    assert_eq!(turn(&mut flow, &first["next"])["error"], "stale");
    let first = browse(&mut flow);
    let middle = turn(&mut flow, &first["next"]);
    let last = turn(&mut flow, &middle["next"]);
    assert_eq!(last["start"], 201);
    assert_eq!(last["items"].as_array().unwrap().len(), 1);
    assert!(last["next"].is_null());
    assert_eq!(last["items"][0]["origin"], "https://example.org:8443");
    assert!(!last.to_string().contains("private"));
    assert!(!last.to_string().contains("hidden"));
    assert_eq!(
        flow.open_item(&handle(&last["items"][0])).unwrap(),
        "https://example.org:8443/path/200?private#hidden"
    );
    assert!(flow.pages.is_empty());
}
