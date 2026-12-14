use super::*;

const PROFILE: u128 = 1;

fn fixtures() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
    vec![dir.join("favorites.html"), dir.join("session-v1.json")]
}

#[test]
fn the_toolbar_cannot_supply_file_names_or_an_incomplete_confirmation() {
    assert!(serde_json::from_str::<Request>(r#"{"preview_import":{}}"#).is_ok());
    for action in ["browse_import", "page_import", "open_import"] {
        assert!(serde_json::from_value::<Request>(json!({action:{"token":"any"}})).is_ok());
    }
    for bad in [
        r#"{"preview_import":{"path":"any"}}"#,
        r#"{"apply_import":{"token":"any"}}"#,
        r#"{"undo_import":{"token":"token","batch":1}}"#,
        r#"{"browse_import":{"token":"token","profile":1}}"#,
        r#"{"page_import":{"token":"token","offset":100}}"#,
        r#"{"open_import":{"token":"token","url":"https://example.org/"}}"#,
        r#"{"open_import":{"token":"token","item":1}}"#,
    ] {
        assert!(serde_json::from_str::<Request>(bad).is_err());
    }
    let dir = tempfile::tempdir().unwrap();
    let large = dir.path().join("large.HTML");
    File::create(&large)
        .unwrap()
        .set_len(MAX_BYTES as u64 + 1)
        .unwrap();
    assert!(matches!(inputs(&[large]), Err("large")));
    assert!(matches!(inputs(&[]), Err("selection")));
    assert!(matches!(
        inputs(&[fixtures()[0].clone(), fixtures()[0].clone()]),
        Err("selection")
    ));
}

fn apply(handle: &Value, duplicate: bool) -> Job {
    Job::Request(Request::ApplyImport {
        token: handle.as_str().unwrap().into(),
        duplicate,
    })
}

#[test]
fn preview_is_inert_and_the_approved_bytes_survive_a_file_change() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Imports");
    let mut flow = Flow::new(path.clone(), PROFILE);
    let mut pair = fixtures();
    let html = dir.path().join("export.html");
    std::fs::copy(&pair[0], &html).unwrap();
    pair[0] = html.clone();
    let first = flow.dispatch(Job::Files(pair.clone()));
    assert_eq!(first["summary"]["favorites"], 4);
    assert!(!first.to_string().contains("Portal"));
    assert!(!path.exists());
    assert_eq!(
        flow.dispatch(apply(&first["token"], true))["error"],
        "stale"
    );
    assert!(!path.exists());
    let second = flow.dispatch(Job::Files(pair));
    std::fs::write(html, "different").unwrap();
    let saved = flow.dispatch(apply(&second["token"], false));
    assert_eq!(saved["kind"], "applied");
    assert_eq!(saved["summary"]["favorites"], 4);
    assert_eq!(
        flow.dispatch(apply(&second["token"], false))["error"],
        "stale"
    );
    let mut other = Flow::new(path.clone(), PROFILE);
    let history = other.dispatch(Job::Request(Request::ImportHistory {}));
    let token = history["batches"][0]["token"].as_str().unwrap();
    let undo = || {
        Job::Request(Request::UndoImport {
            token: token.to_owned(),
        })
    };
    assert_eq!(flow.dispatch(undo())["error"], "stale");
    assert_eq!(other.dispatch(undo())["kind"], "undone");
    assert_eq!(
        Destination::status_at(&path, PROFILE)
            .unwrap()
            .active_batches,
        0
    );
}

#[test]
fn cancellation_and_refresh_retire_approvals_and_edit_conflicts_keep_the_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Imports");
    let mut flow = Flow::new(path.clone(), PROFILE);
    let plan = flow.dispatch(Job::Files(fixtures()));
    assert!(
        flow.dispatch(Job::Request(Request::CancelImport {}))
            .is_null()
    );
    assert_eq!(
        flow.dispatch(apply(&plan["token"], false))["error"],
        "stale"
    );
    assert!(!path.exists());
    let plan = flow.dispatch(Job::Files(fixtures()));
    assert_eq!(
        flow.dispatch(apply(&plan["token"], false))["kind"],
        "applied"
    );
    let history = || Job::Request(Request::ImportHistory {});
    let undo = |v: &Value| {
        Job::Request(Request::UndoImport {
            token: v["batches"][0]["token"].as_str().unwrap().into(),
        })
    };
    let before = flow.dispatch(history());
    let batch;
    {
        let mut d = flow.destination().unwrap();
        batch = d.history().unwrap()[0].batch;
        let id = d.read(batch).unwrap().unwrap().favorites[0].id;
        d.rename(batch, id, "My folder".into(), 1).unwrap();
    }
    assert_eq!(flow.dispatch(undo(&before))["error"], "stale");
    let refreshed = flow.dispatch(history());
    assert_eq!(flow.dispatch(undo(&refreshed))["error"], "conflict");
    let graph = flow.destination().unwrap().read(batch).unwrap().unwrap();
    assert_eq!(graph.favorites[0].title, "My folder");
}
