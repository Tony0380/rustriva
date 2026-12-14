use rustriva_edge_import::{Coverage, ImportError, MAX_PREVIEW_FIELD_BYTES, UnavailableReason};
use rustriva_transfer::{Counts, Destination, Error, Plan, Policy, Status};
use std::collections::HashSet;
use std::path::Path;
use tempfile::tempdir;

const FAVORITES: &[u8] = include_bytes!("../../../fixtures/favorites.html");
const SESSION: &[u8] = include_bytes!("../../../fixtures/session-v1.json");
const PROFILE: u128 = u128::MAX;

fn preview(path: &Path) -> Plan {
    Destination::preview_at(
        path,
        PROFILE,
        Some(FAVORITES),
        Some(SESSION),
        Policy::default(),
    )
    .unwrap()
}

fn apply(dest: &mut Destination, plan: &Plan) -> rustriva_transfer::Receipt {
    dest.apply(
        plan,
        plan.fingerprint(),
        plan.duplicate(),
        Policy::default(),
    )
    .unwrap()
}

#[test]
fn observed_zero_and_missing_inputs_have_distinct_coverage_and_no_writes() {
    let owner = tempdir().unwrap();
    let path = owner.path().join("fresh");
    let empty = b"<!DOCTYPE NETSCAPE-Bookmark-file-1><dl></dl>";
    let plan =
        Destination::preview_at(&path, PROFILE, Some(empty), None, Policy::default()).unwrap();
    let report = plan.preview();
    let mut keys = report
        .coverage()
        .collect::<std::collections::BTreeMap<_, _>>();
    assert!(matches!(
        keys.remove("favorites"),
        Some(Coverage::Observed { total: 0, .. })
    ));
    assert_eq!(
        keys.remove("windows"),
        Some(Coverage::Unavailable(UnavailableReason::MissingInput))
    );
    assert_eq!(
        keys.remove("remote_tabs"),
        Some(Coverage::Unavailable(UnavailableReason::NotInFormat))
    );
    let mut dest = Destination::open(&path, PROFILE).unwrap();
    assert_eq!(
        dest.apply(&plan, plan.fingerprint(), false, Policy::default()),
        Err(Error::Invalid)
    );
    assert_eq!(
        Destination::status_at(&path, PROFILE).unwrap(),
        Status::default()
    );
    assert!(!path.exists());
}

#[test]
fn v09_reopen_replay_after_an_edit_explicit_second_copy_and_undo() {
    let dir = tempdir().unwrap();
    let path = dir.path();
    let policy = Policy::default();
    let plan = preview(path);
    assert!(!plan.duplicate());
    assert_eq!(plan.revision(), 0);
    assert_eq!(path.read_dir().unwrap().count(), 0);
    let mut dest = Destination::open(path, PROFILE).unwrap();
    let receipt = apply(&mut dest, &plan);
    assert_eq!(
        receipt.counts,
        Counts {
            folders: 3,
            favorites: 4,
            skipped_links: 1,
            layouts: 2,
            tabs: 4,
            groups: 1,
            pinned: 1
        }
    );
    assert_eq!(receipt.profile, PROFILE);
    assert_eq!(receipt.batch, plan.batch());
    drop(dest);

    let reopened = Destination::status_at(path, PROFILE).unwrap();
    assert_eq!(reopened.latest, Some(receipt));
    assert_eq!(reopened.active_batches, 1);
    let mut dest = Destination::open(path, PROFILE).unwrap();
    dest.verify(&plan).unwrap();
    let graph = dest.read(receipt.batch).unwrap().unwrap();
    assert_eq!(graph.skipped, vec![vec![0, 1, 2]]);
    assert_eq!(graph.layouts[0].selected, graph.tabs[1].id);
    assert!(graph.layouts[1].workspace.is_none());
    assert_eq!(graph.tabs[0].title, graph.tabs[3].title);
    assert_eq!(graph.tabs[0].url, graph.tabs[3].url);
    assert_ne!(graph.tabs[0].id, graph.tabs[3].id);
    assert_eq!(graph.favorites[1].url, graph.favorites[4].url);
    assert_ne!(graph.favorites[1].id, graph.favorites[4].id);
    assert!(!format!("{graph:?}").contains("Portal"));
    let first_ids: HashSet<_> = graph.tabs.iter().map(|t| t.id).collect();
    let duplicate = dest.plan(Some(FAVORITES), Some(SESSION), policy).unwrap();
    assert!(duplicate.duplicate());
    assert_eq!(
        dest.apply(&duplicate, duplicate.fingerprint(), false, policy),
        Err(Error::CopyRequired)
    );
    assert_eq!(dest.status().unwrap(), reopened);
    let second = apply(&mut dest, &duplicate);
    assert_eq!(second.revision, 2);
    let other = dest.read(second.batch).unwrap().unwrap();
    assert!(other.tabs.iter().all(|t| !first_ids.contains(&t.id)));
    assert_eq!(dest.status().unwrap().counts.tabs, 8);

    let revision = dest
        .rename(second.batch, other.tabs[0].id, "Reviewed".into(), 2)
        .unwrap();
    drop(dest);
    let mut dest = Destination::open(path, PROFILE).unwrap();
    assert_eq!(apply(&mut dest, &plan), receipt);
    assert_eq!(apply(&mut dest, &duplicate), second);
    assert_eq!(dest.history().unwrap(), vec![second, receipt]);
    assert_eq!(
        dest.undo(second.batch, revision),
        Err(Error::Conflict { affected: 1 })
    );
    let edited = dest.read(second.batch).unwrap().unwrap();
    assert_eq!(edited.tabs[0].title, "Reviewed");
    let undone = dest.undo(receipt.batch, revision).unwrap();
    assert_eq!(undone.undone_at, Some(revision + 1));
    assert_eq!(dest.undo(receipt.batch, revision).unwrap(), undone);
    assert_eq!(apply(&mut dest, &plan), undone);
    assert!(dest.read(receipt.batch).unwrap().is_none());
    assert_eq!(dest.read(second.batch).unwrap().unwrap(), edited);
    assert_eq!(dest.status().unwrap().counts, second.counts);
    assert_eq!(dest.status().unwrap().revision, revision + 1);
}

#[test]
fn undoing_the_only_batch_reports_undone_after_restart_and_allows_a_fresh_import() {
    let dir = tempdir().unwrap();
    let plan = preview(dir.path());
    let mut dest = Destination::open(&dir, PROFILE).unwrap();
    let receipt = apply(&mut dest, &plan);
    let undone = dest.undo(receipt.batch, receipt.revision).unwrap();
    drop(dest);
    let status = Destination::status_at(&dir, PROFILE).unwrap();
    assert_eq!(status.active_batches, 0);
    assert_eq!(status.counts, Counts::default());
    assert_eq!(status.latest, Some(undone));
    let fresh = preview(dir.path());
    assert!(!fresh.duplicate());
    assert_ne!(fresh.batch(), plan.batch());
    let mut dest = Destination::open(&dir, PROFILE).unwrap();
    assert_eq!(apply(&mut dest, &plan), undone);
    let next = apply(&mut dest, &fresh);
    assert_ne!(next.batch, undone.batch);
    assert_eq!(dest.status().unwrap().active_batches, 1);
}

#[test]
fn v10_reused_group_numbers_are_scoped_by_window() {
    let mut input: serde_json::Value = serde_json::from_slice(SESSION).unwrap();
    input["windows"][1] = input["windows"][0].clone();
    let json = serde_json::to_vec(&input).unwrap();
    let dir = tempdir().unwrap();
    let mut dest = Destination::open(&dir, PROFILE).unwrap();
    let plan = dest.plan(None, Some(&json), Policy::default()).unwrap();
    apply(&mut dest, &plan);
    let graph = dest.read(plan.batch()).unwrap().unwrap();
    assert_eq!(graph.groups.len(), 2);
    assert_ne!(graph.groups[0].id, graph.groups[1].id);
    assert_eq!(graph.groups[0].source_id, graph.groups[1].source_id);
    assert_eq!(graph.tabs[1].group, Some(graph.groups[0].id));
    assert_eq!(graph.tabs[4].group, Some(graph.groups[1].id));
    assert_ne!(
        graph.layouts[0].workspace.as_ref().unwrap().id,
        graph.layouts[1].workspace.as_ref().unwrap().id
    );
}

#[test]
fn v10_invalid_private_or_changed_selection_cannot_create_a_profile() {
    let dir = tempdir().unwrap();
    let policy = Policy::default();
    let mut dest = Destination::open(&dir, PROFILE).unwrap();
    for (field, value, why) in [
        (
            "incognito",
            serde_json::json!(true),
            ImportError::PrivateWindow,
        ),
        (
            "private-canary",
            serde_json::json!("x".repeat(MAX_PREVIEW_FIELD_BYTES + 1)),
            ImportError::PreviewLimit,
        ),
    ] {
        let mut bad: serde_json::Value = serde_json::from_slice(SESSION).unwrap();
        bad["windows"][1][field] = value;
        let bytes = serde_json::to_vec(&bad).unwrap();
        let err = dest
            .plan(Some(FAVORITES), Some(&bytes), policy)
            .unwrap_err();
        assert_eq!(err, Error::Input(why));
        assert!(!format!("{err:?} {err}").contains("private-canary"));
    }
    let mut source = String::from_utf8(SESSION.to_vec()).unwrap();
    let original = dest
        .plan(Some(FAVORITES), Some(source.as_bytes()), policy)
        .unwrap();
    source = source.replace("Portal", "Altered");
    let changed = dest
        .plan(Some(FAVORITES), Some(source.as_bytes()), policy)
        .unwrap();
    assert_eq!(original.preview(), changed.preview());
    assert!(!format!("{changed:?}").contains("Altered"));
    let partial = dest.plan(Some(FAVORITES), None, policy).unwrap();
    for other in [&changed, &partial] {
        assert_eq!(
            dest.apply(other, original.fingerprint(), false, policy),
            Err(Error::Confirmation)
        );
    }
    assert_eq!(
        dest.apply(&original, original.fingerprint(), true, policy),
        Err(Error::Confirmation)
    );
    let denied = Policy {
        allow_session: false,
        ..policy
    };
    assert_eq!(
        dest.plan(None, Some(SESSION), denied).unwrap_err(),
        Error::Policy
    );
    for changed_policy in [denied, Policy { epoch: 2, ..policy }] {
        assert_eq!(
            dest.apply(&original, original.fingerprint(), false, changed_policy),
            Err(Error::Policy)
        );
    }
    let mut wrong_profile = Destination::open(&dir, 1).unwrap();
    assert_eq!(
        wrong_profile.apply(&original, original.fingerprint(), false, policy),
        Err(Error::ProfileMismatch)
    );
    let alternate = dir.path().join("other");
    let mut wrong_path = Destination::open(&alternate, PROFILE).unwrap();
    assert_eq!(
        wrong_path.apply(&original, original.fingerprint(), false, policy),
        Err(Error::ProfileMismatch)
    );
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    // Approval applies the exact reviewed snapshot even after caller buffers change.
    apply(&mut dest, &original);
    assert_eq!(
        dest.read(original.batch()).unwrap().unwrap().tabs[0].title,
        "Portal"
    );
}

#[test]
fn an_edit_between_preview_and_confirmation_invalidates_the_revision() {
    let dir = tempdir().unwrap();
    let mut dest = Destination::open(&dir, PROFILE).unwrap();
    let first = dest.plan(Some(FAVORITES), None, Policy::default()).unwrap();
    let receipt = apply(&mut dest, &first);
    let pending = dest.plan(None, Some(SESSION), Policy::default()).unwrap();
    let id = dest.read(receipt.batch).unwrap().unwrap().favorites[0].id;
    let changed = dest
        .rename(receipt.batch, id, "Study".into(), receipt.revision)
        .unwrap();
    assert_eq!(
        dest.apply(&pending, pending.fingerprint(), false, Policy::default()),
        Err(Error::Stale)
    );
    assert_eq!(dest.status().unwrap().revision, changed);
    assert_eq!(dest.status().unwrap().counts.layouts, 0);
    assert_eq!(
        dest.read(receipt.batch).unwrap().unwrap().favorites[0].title,
        "Study"
    );
}

#[test]
fn old_approvals_cannot_recreate_or_target_a_replaced_destination() {
    let owner = tempdir().unwrap();
    let scratch = tempfile::tempdir_in(&owner).unwrap();
    let path = scratch.path().to_owned();
    let original = preview(&path);
    let mut dest = Destination::open(&path, PROFILE).unwrap();
    let receipt = apply(&mut dest, &original);
    let pending = dest.plan(None, Some(SESSION), Policy::default()).unwrap();
    drop(dest);
    scratch.close().unwrap();

    let mut fresh = Destination::open(&path, PROFILE).unwrap();
    assert_eq!(
        fresh.apply(&original, original.fingerprint(), false, Policy::default()),
        Err(Error::Stale)
    );
    assert!(!path.exists());
    let replacement = preview(&path);
    let new_receipt = apply(&mut fresh, &replacement);
    assert_ne!(new_receipt.destination, receipt.destination);
    assert_eq!(fresh.status().unwrap().revision, pending.revision());
    assert_eq!(
        fresh.apply(&pending, pending.fingerprint(), false, Policy::default()),
        Err(Error::ProfileMismatch)
    );
    assert_eq!(fresh.history().unwrap(), vec![new_receipt]);
}

#[test]
fn repeated_inspection_is_read_only_even_with_prior_receipts() {
    let dir = tempdir().unwrap();
    let plan = preview(dir.path());
    let mut dest = Destination::open(&dir, PROFILE).unwrap();
    let original = apply(&mut dest, &plan);
    drop(dest);
    let contents = || {
        dir.path()
            .read_dir()
            .unwrap()
            .map(|file| {
                let file = file.unwrap();
                (file.file_name(), std::fs::read(file.path()).unwrap())
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let before = contents();
    assert_eq!(
        Destination::status_at(&dir, PROFILE).unwrap().latest,
        Some(original)
    );
    assert!(preview(dir.path()).duplicate());
    assert!(before == contents());
}
