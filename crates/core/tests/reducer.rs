//! C02 uses synthetic content, injected IDs and an empty ledger for new moves.
use rustriva_core::{
    WebAddress, WorkspaceLabel,
    bindings::{BindingError, Bindings, Observation},
    identity::{
        GroupId, HostSessionId, IntentId, LayoutId, LayoutRef, MembershipError, ProfileId, Scope,
        SlotId, TabId, WorkspaceId,
    },
    intents::{Admission, GroupAction, IntentError, IntentKey, MoveRequest, ProfileEndpoint},
    reducer::{Action, Error, Graph, Group, Layout, Snapshot, Tab, Workspace},
};
use std::collections::HashSet;

fn profile() -> ProfileId {
    ProfileId::new(1).unwrap()
}
fn slot(id: u128) -> SlotId {
    SlotId::new(id).unwrap()
}
fn tid(id: u128) -> TabId {
    TabId::new(id).unwrap()
}
fn group() -> GroupId {
    GroupId::new(1).unwrap()
}
fn workspace(id: u128) -> Workspace {
    Workspace {
        id: WorkspaceId::new(id).unwrap(),
        label: WorkspaceLabel {
            name: "Study".into(),
            color: "orange".into(),
        },
    }
}

// L1 and L2 belong to the same workspace. L3 is an ordinary window.
fn target(id: u128) -> LayoutRef {
    LayoutRef {
        scope: Scope::Profile(profile()),
        workspace: match id {
            1 | 2 => WorkspaceId::new(1),
            3 => None,
            _ => WorkspaceId::new(2),
        },
        layout: LayoutId::new(id).unwrap(),
    }
}

fn tab(id: u128) -> Tab {
    Tab {
        id: tid(id),
        address: WebAddress::parse("https://example.test/duplicate"),
        title: "Repeated".into(),
        pinned: false,
        group: None,
    }
}

fn layout(id: u128, tabs: &[u128]) -> Layout {
    Layout {
        target: target(id),
        tabs: tabs.iter().copied().map(tab).collect(),
        selected: tabs.first().copied().map(tid),
        groups: Vec::new(),
    }
}

fn fixture() -> Snapshot {
    let mut first = layout(1, &[1, 2, 3, 4]);
    first.selected = Some(tid(2));
    first.groups.push(Group {
        id: group(),
        title: "References".into(),
        color: "blue".into(),
        collapsed: true,
    });
    first.tabs[0].pinned = true;
    first.tabs[1].group = Some(group());
    first.tabs[2].group = Some(group());
    Snapshot {
        profile: profile(),
        revision: 4,
        recent: vec![workspace(1), workspace(2)],
        layouts: vec![first, layout(2, &[5]), layout(3, &[6, 7]), layout(4, &[])],
        retired: Default::default(),
    }
}

fn apply(graph: &Graph, action: &Action) -> Result<Graph, Error> {
    graph.reduce(profile(), graph.snapshot().revision, action)
}

fn step(graph: &Graph, action: Action) -> Graph {
    apply(graph, &action).unwrap()
}

fn movement(
    graph: &Graph,
    src: u128,
    dst: u128,
    tabs: &[u128],
    before: Option<u128>,
    group_action: GroupAction,
    activate: bool,
) -> Action {
    let revision = graph.snapshot().revision;
    let request = MoveRequest {
        key: IntentKey {
            profile: profile(),
            id: IntentId::new(u128::from(revision) + 1).unwrap(),
        },
        expected_revision: revision,
        source: target(src),
        destination: target(dst),
        tabs: tabs.iter().copied().map(tid).collect(),
        before: before.map(tid),
        group_action,
        activate,
    };
    let endpoint = ProfileEndpoint::new(graph.membership(), revision).unwrap();
    let Admission::Fresh(approved) = endpoint.admit(request, |_| Ok(None)).unwrap() else {
        panic!("expected a fresh move")
    };
    Action::Move(approved)
}

fn check_layout(graph: &Graph, id: u128, tabs: &[u128], selected: Option<u128>) {
    let actual = graph
        .snapshot()
        .layouts
        .iter()
        .find(|l| l.target == target(id))
        .unwrap();
    assert_eq!(
        actual.tabs.iter().map(|t| t.id.get()).collect::<Vec<_>>(),
        tabs
    );
    assert_eq!(actual.selected, selected.map(tid));
    for (i, &n) in tabs.iter().enumerate() {
        assert_eq!(graph.membership().position(target(id), tid(n)), Ok(i));
    }
}

#[test]
fn v03_focus_existing_owner_and_reject_a_late_close_after_slot_reuse() {
    let g = Graph::restore(fixture()).unwrap();
    let mut host = Bindings::new(HostSessionId::new(1).unwrap(), g.membership());
    let h1 = host.show(slot(1), target(1)).unwrap();
    let h2 = host.show(slot(2), target(2)).unwrap();
    let a = step(&g, Action::Show(slot(1), target(1)));
    let b = step(&a, Action::Show(slot(2), target(2)));
    let focused = step(&b, Action::Show(slot(2), target(1)));
    assert_eq!(host.show(slot(2), target(1)).unwrap(), h1);
    assert_eq!(focused.owner(target(1)), Some(h1.slot()));
    assert_eq!(focused.shown(slot(2)), Some(target(2)));

    let close = Action::CloseWindow(slot(1));
    host.retire(h1).unwrap();
    let closed = step(&focused, close.clone());
    assert_eq!(closed.shown(slot(1)), None);
    assert!(closed.snapshot().layouts == fixture().layouts);
    let reopened = step(&closed, Action::Show(slot(1), target(1)));
    let current = host.show(slot(1), target(1)).unwrap();
    assert_ne!(h1.generation(), current.generation());
    assert_eq!(
        host.observe(Observation::WindowClosed(h1), 1),
        Err(BindingError::StaleBinding)
    );
    assert_eq!(host.show(slot(2), target(2)).unwrap(), h2);
    assert!(matches!(
        reopened.reduce(profile(), focused.snapshot().revision, &close),
        Err(Error::Conflict(_))
    ));
    assert_eq!(reopened.shown(slot(2)), Some(target(2)));
    check_layout(&reopened, 2, &[5], Some(5));
}

#[test]
fn v04_move_a_collapsed_group_and_reject_partial_or_split_runs_atomically() {
    let g = Graph::restore(fixture()).unwrap();
    for invalid in [
        movement(&g, 1, 2, &[2], None, GroupAction::Preserve, false),
        movement(&g, 2, 1, &[5], Some(3), GroupAction::Preserve, false),
        movement(&g, 1, 1, &[4], Some(3), GroupAction::Preserve, true),
    ] {
        assert!(matches!(apply(&g, &invalid), Err(Error::InvalidGroup)));
        assert!(g.snapshot() == &fixture());
    }
    let moved = step(
        &g,
        movement(&g, 1, 2, &[2, 3], Some(5), GroupAction::Preserve, false),
    );
    check_layout(&moved, 1, &[1, 4], Some(4));
    check_layout(&moved, 2, &[2, 3, 5], Some(5));
    assert!(moved.snapshot().layouts[0].groups.is_empty());
    assert!(moved.snapshot().layouts[1].groups == fixture().layouts[0].groups);
    let restored = Graph::restore(moved.snapshot().clone()).unwrap();
    assert!(moved == restored);
    let activate = step(
        &g,
        movement(&g, 1, 2, &[2, 3], None, GroupAction::Preserve, true),
    );
    check_layout(&activate, 2, &[5, 2, 3], Some(2));
}

#[test]
fn transferred_tabs_reject_old_callbacks_after_rebinding_the_same_slots() {
    let g = Graph::restore(fixture()).unwrap();
    let a = step(&g, Action::Show(slot(1), target(1)));
    let b = step(&a, Action::Show(slot(2), target(2)));
    let mut host = Bindings::new(HostSessionId::new(1).unwrap(), b.membership());
    let old = host.show(slot(1), target(1)).unwrap();
    let tab = host.attach(old, tid(2)).unwrap();
    let load = host.start_load(tab).unwrap();
    let moved = step(
        &b,
        movement(&b, 1, 2, &[1, 2, 3], Some(5), GroupAction::Preserve, true),
    );
    check_layout(&moved, 1, &[4], Some(4));
    check_layout(&moved, 2, &[1, 2, 3, 5], Some(1));
    assert!(moved.snapshot().layouts[1].tabs[0].pinned);
    drop(host);

    // A reconnect starts with fresh membership. The numerical slot and
    // generation can both match a previous session.
    let mut host = Bindings::new(HostSessionId::new(2).unwrap(), moved.membership());
    let src = host
        .show(moved.owner(target(1)).unwrap(), target(1))
        .unwrap();
    let dst = host
        .show(moved.owner(target(2)).unwrap(), target(2))
        .unwrap();
    assert_eq!(src.generation(), old.generation());
    assert_eq!(
        host.attach(src, tid(2)),
        Err(BindingError::Membership(MembershipError::WrongTab))
    );
    let survivor = host.attach(src, tid(4)).unwrap();
    let transferred = host.attach(dst, tid(2)).unwrap();
    for late in [Observation::WindowClosed(old), Observation::TabClosed(tab)] {
        assert_eq!(host.observe(late, 9), Err(BindingError::StaleBinding));
    }
    assert_eq!(host.complete_load(load), Err(BindingError::StaleBinding));
    host.observe(Observation::Selection(survivor), 1).unwrap();
    host.observe(Observation::Selection(transferred), 1)
        .unwrap();
}

#[test]
fn a_noop_move_accepts_one_revision_and_retries_return_the_original_receipt() {
    let g = Graph::restore(fixture()).unwrap();
    let shown = step(&g, Action::Show(slot(1), target(1)));
    let action = movement(&shown, 1, 1, &[2, 3], Some(4), GroupAction::Preserve, true);
    let moved = step(&shown, action.clone());
    let mut expected = shown.snapshot().clone();
    expected.revision += 1;
    assert!(moved.snapshot() == &expected);
    assert_eq!(moved.owner(target(1)), Some(slot(1)));

    // Simulate a committed receipt and a lost response. By retry time the
    // anchor is gone, so resolving targets before the ledger would fail.
    let Action::Move(approved) = &action else {
        unreachable!()
    };
    let receipt = approved.clone().committed();
    assert_eq!(receipt.revision(), expected.revision);
    let later = step(&moved, Action::CloseTab(target(1), tid(4)));
    let endpoint = ProfileEndpoint::new(later.membership(), later.snapshot().revision).unwrap();
    let lookup = |key| {
        assert_eq!(key, receipt.key());
        Ok(Some(receipt.clone()))
    };
    let mut request = approved.request().clone();
    assert_eq!(
        endpoint.admit(request.clone(), lookup),
        Ok(Admission::Replay(receipt.clone()))
    );
    request.activate = false;
    assert_eq!(
        endpoint.admit(request, lookup),
        Err(IntentError::ChangedInput)
    );
    assert!(matches!(apply(&later, &action), Err(Error::InvalidMove)));
    check_layout(&later, 1, &[1, 2, 3], Some(2));
}

#[test]
fn move_checks_the_source_order_and_anchor_again_on_the_candidate() {
    let g = Graph::restore(fixture()).unwrap();
    let action = movement(&g, 1, 2, &[2, 3], Some(5), GroupAction::Preserve, false);
    let mut reordered = fixture();
    reordered.layouts[0].tabs.swap(1, 2);
    let mut missing_anchor = fixture();
    missing_anchor.layouts[1] = layout(2, &[]);
    for candidate in [reordered, missing_anchor] {
        let changed = Graph::restore(candidate.clone()).unwrap();
        assert!(matches!(apply(&changed, &action), Err(Error::InvalidMove)));
        assert!(changed.snapshot() == &candidate);
    }
}

#[test]
fn explicit_detach_join_and_neighbor_fallback_keep_occurrences_distinct() {
    let g = Graph::restore(fixture()).unwrap();
    let joined = step(
        &g,
        movement(&g, 2, 1, &[5], Some(3), GroupAction::Join(group()), false),
    );
    check_layout(&joined, 1, &[1, 2, 5, 3, 4], Some(2));
    check_layout(&joined, 2, &[], None);
    let split = step(
        &joined,
        movement(&joined, 1, 2, &[2, 3, 4], None, GroupAction::Detach, false),
    );
    check_layout(&split, 1, &[1, 5], Some(5));
    check_layout(&split, 2, &[2, 3, 4], Some(2));
    assert!(
        split.snapshot().layouts[1]
            .tabs
            .iter()
            .all(|t| t.group.is_none())
    );
    let left = step(&split, Action::CloseTab(target(1), tid(5)));
    check_layout(&left, 1, &[1], Some(1));
    assert!(left.snapshot().retired.groups.contains(&group()));
    assert!(matches!(
        apply(&left, &Action::NewTab(target(1), tab(5))),
        Err(Error::RetiredId)
    ));
    let empty = step(&left, Action::CloseTab(target(1), tid(1)));
    check_layout(&empty, 1, &[], None);
    assert!(empty.snapshot().layouts[0].groups.is_empty());
}

#[test]
fn new_tabs_extend_the_pin_prefix_or_requested_group_without_splitting_a_run() {
    let g = Graph::restore(fixture()).unwrap();
    let mut pin = tab(8);
    pin.pinned = true;
    let pinned = step(&g, Action::NewTab(target(1), pin));
    check_layout(&pinned, 1, &[1, 8, 2, 3, 4], Some(8));

    let mut member = tab(9);
    member.group = Some(group());
    assert!(matches!(
        apply(&pinned, &Action::NewTab(target(2), member.clone())),
        Err(Error::InvalidGroup)
    ));
    let joined = step(&pinned, Action::NewTab(target(1), member.clone()));
    check_layout(&joined, 1, &[1, 8, 2, 3, 9, 4], Some(9));
    assert!(joined.snapshot().layouts[0].groups == fixture().layouts[0].groups);
    member.id = tid(10);
    member.pinned = true;
    assert!(matches!(
        apply(&joined, &Action::NewTab(target(1), member)),
        Err(Error::InvalidPins)
    ));
    let ordinary = step(&joined, Action::NewTab(target(1), tab(10)));
    check_layout(&ordinary, 1, &[1, 8, 2, 3, 9, 4, 10], Some(10));
}

#[test]
fn pin_boundaries_and_same_window_reorder_preserve_selection() {
    let g = Graph::restore(fixture()).unwrap();
    assert!(matches!(
        apply(&g, &Action::Pin(target(1), tid(2), true)),
        Err(Error::InvalidPins)
    ));
    let pinned = step(&g, Action::Pin(target(1), tid(4), true));
    check_layout(&pinned, 1, &[1, 4, 2, 3], Some(2));
    let unpinned = step(&pinned, Action::Pin(target(1), tid(1), false));
    check_layout(&unpinned, 1, &[4, 1, 2, 3], Some(2));
    let invalid = movement(&unpinned, 1, 1, &[1], Some(4), GroupAction::Preserve, true);
    assert!(matches!(
        apply(&unpinned, &invalid),
        Err(Error::InvalidPins)
    ));
    let reordered = step(
        &unpinned,
        movement(
            &unpinned,
            1,
            1,
            &[2, 3],
            Some(1),
            GroupAction::Preserve,
            true,
        ),
    );
    check_layout(&reordered, 1, &[4, 2, 3, 1], Some(2));
}

#[test]
fn distinct_blank_and_populated_projects_keep_source_order_and_recent_use() {
    let mut data = fixture();
    data.recent.clear();
    data.layouts.retain(|l| l.target.workspace.is_none());
    let mut g = Graph::restore(data).unwrap();
    for id in [1, 2] {
        g = step(&g, Action::Create(workspace(id)));
    }
    g = step(&g, Action::OpenWindow(slot(1), layout(1, &[])));
    g = step(&g, Action::OpenWindow(slot(2), layout(4, &[])));
    g = step(
        &g,
        movement(&g, 3, 4, &[6, 7], None, GroupAction::Preserve, false),
    );
    check_layout(&g, 1, &[], None);
    check_layout(&g, 3, &[], None);
    check_layout(&g, 4, &[6, 7], Some(6));
    for (id, recent) in [(1, 1), (4, 2), (1, 1)] {
        g = step(&g, Action::Show(slot(1), target(id)));
        assert_eq!(g.snapshot().recent[0].id, workspace(recent).id);
    }
    let mut renamed = workspace(2);
    renamed.label = WorkspaceLabel {
        name: "Edited".into(),
        color: "red".into(),
    };
    let updated = step(&g, Action::Rename(renamed.clone()));
    assert!(updated.snapshot().recent[1] == renamed);
    assert!(updated.snapshot().layouts == g.snapshot().layouts);
}

#[test]
fn close_is_reversible_and_only_a_current_confirmation_deletes_the_reviewed_set() {
    let id = workspace(1).id;
    let mut g = Graph::restore(fixture()).unwrap();
    for n in 1..=4 {
        g = step(&g, Action::Show(slot(n), target(n)));
    }
    drop(g.review_delete(id).unwrap());
    assert!(g.snapshot().layouts == fixture().layouts);
    let old = Action::DeleteWorkspace(g.review_delete(id).unwrap());
    let restored = Graph::restore(g.snapshot().clone()).unwrap();
    assert!(matches!(
        apply(&restored, &old),
        Err(Error::StaleConfirmation)
    ));
    let closed = step(&g, Action::CloseWorkspace(id));
    for n in 1..=2 {
        assert_eq!(closed.shown(slot(n)), None);
    }
    assert!(closed.snapshot().layouts == fixture().layouts);
    let reopened = step(&closed, Action::Show(slot(1), target(1)));
    assert!(matches!(
        apply(&reopened, &old),
        Err(Error::StaleConfirmation)
    ));
    let deleted = step(
        &reopened,
        Action::DeleteWorkspace(reopened.review_delete(id).unwrap()),
    );
    assert_eq!(deleted.shown(slot(1)), None);
    assert_eq!(deleted.shown(slot(3)), Some(target(3)));
    assert_eq!(deleted.shown(slot(4)), Some(target(4)));
    let retired = &deleted.snapshot().retired;
    assert_eq!(retired.workspaces, HashSet::from([id]));
    assert_eq!(retired.groups, HashSet::from([group()]));
    assert_eq!(retired.layouts.len(), 2);
    assert_eq!(retired.tabs.len(), 5);
    let saved = Graph::restore(deleted.snapshot().clone()).unwrap();
    assert!(saved.snapshot().recent == [workspace(2)]);
    check_layout(&saved, 3, &[6, 7], Some(6));
    check_layout(&saved, 4, &[], None);
    assert!(matches!(
        apply(&saved, &Action::Create(workspace(1))),
        Err(Error::RetiredId)
    ));
}

#[test]
fn deletion_confirmation_binds_owners_even_when_flattened_ids_are_identical() {
    let graph = Graph::restore(fixture()).unwrap();
    let delete = Action::DeleteWorkspace(graph.review_delete(workspace(1).id).unwrap());

    // Both alternatives have the original profile, revision, layout, tab
    // and group IDs in the original order, but different ownership edges.
    let mut moved = fixture();
    let last = moved.layouts[0].tabs.pop().unwrap();
    moved.layouts[1].tabs.insert(0, last);
    let mut regrouped = fixture();
    regrouped.layouts[0].tabs[3].group = Some(group());
    for candidate in [moved, regrouped] {
        let changed = Graph::restore(candidate.clone()).unwrap();
        assert!(matches!(
            apply(&changed, &delete),
            Err(Error::StaleConfirmation)
        ));
        assert!(changed.snapshot() == &candidate);
    }
}

#[test]
fn foreign_scope_is_rejected_before_window_or_workspace_lookup() {
    let graph = Graph::restore(fixture()).unwrap();
    let shown = step(&graph, Action::Show(slot(1), target(1)));
    let mut foreign = layout(8, &[]);
    foreign.target.scope = Scope::Profile(ProfileId::new(2).unwrap());
    foreign.target.workspace = WorkspaceId::new(99);
    for action in [
        Action::NewTab(foreign.target, tab(8)),
        Action::OpenWindow(slot(1), foreign.clone()),
        Action::OpenWindow(slot(2), foreign),
    ] {
        assert!(matches!(
            apply(&shown, &action),
            Err(Error::Membership(MembershipError::WrongScope))
        ));
    }
    assert_eq!(shown.shown(slot(1)), Some(target(1)));
    assert_eq!(shown.shown(slot(2)), None);
}

#[test]
fn reject_invalid_storage_scope_membership_and_revision_before_publication() {
    let invalid: [fn(&mut Snapshot); 10] = [
        |s| s.recent[0].label.name.clear(),
        |s| s.recent[1].id = s.recent[0].id,
        |s| s.layouts[0].selected = Some(tid(5)),
        |s| s.layouts[0].tabs.swap(0, 3),
        |s| s.layouts[0].tabs.swap(2, 3),
        |s| s.layouts[0].tabs[1].pinned = true,
        |s| s.layouts[0].groups.clear(),
        |s| s.layouts[0].tabs[0].id = tid(5),
        |s| s.layouts[0].target.scope = Scope::Profile(ProfileId::new(2).unwrap()),
        |s| s.layouts[3].selected = Some(tid(1)),
    ];
    for corrupt in invalid {
        let mut data = fixture();
        corrupt(&mut data);
        assert!(Graph::restore(data).is_err());
    }
    let g = Graph::restore(fixture()).unwrap();
    let select = Action::Select(target(1), tid(4));
    assert!(matches!(
        g.reduce(ProfileId::new(2).unwrap(), 4, &select),
        Err(Error::WrongProfile)
    ));
    let foreign = Action::Select(target(2), tid(4));
    assert!(matches!(apply(&g, &foreign), Err(Error::Membership(_))));
    let mut data = fixture();
    data.revision = u64::MAX;
    let exhausted = Graph::restore(data).unwrap();
    assert!(matches!(apply(&exhausted, &select), Err(Error::Exhausted)));
}

// Generate against the current graph so commands hit both populated and
// empty windows. The fixed seeds make every prefix independently reproducible.
fn generate(graph: &Graph, seed: &mut u64, fresh: u128) -> Action {
    let mut draw = |bound: usize| {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed % bound as u64) as usize
    };
    let layouts = &graph.snapshot().layouts;
    let src = &layouts[draw(layouts.len())];
    let place = slot(1 + draw(3) as u128);
    let command = draw(14);
    match command {
        0 => return Action::Show(place, src.target),
        1 => return Action::CloseWindow(place),
        2 => return Action::CloseWorkspace(workspace(1 + draw(2) as u128).id),
        3 => {
            let mut new = tab(fresh);
            new.pinned = draw(2) == 1;
            return Action::NewTab(src.target, new);
        }
        4 => return Action::OpenWindow(place, layout(fresh, &[])),
        5 => {
            return match src.target.workspace {
                Some(id) => Action::DeleteWorkspace(graph.review_delete(id).unwrap()),
                None => Action::Create(workspace(fresh)),
            };
        }
        6 => {
            let recent = &graph.snapshot().recent;
            if recent.is_empty() {
                return Action::Create(workspace(fresh));
            }
            let mut renamed = recent[draw(recent.len())].clone();
            renamed.label.name = format!("Study {fresh}");
            return Action::Rename(renamed);
        }
        _ if src.tabs.is_empty() => return Action::NewTab(src.target, tab(fresh)),
        _ => {}
    }
    let t = &src.tabs[draw(src.tabs.len())];
    match command {
        7 => Action::Pin(src.target, t.id, !t.pinned),
        8 => Action::Select(src.target, t.id),
        9 => Action::CloseTab(src.target, t.id),
        _ => {
            let dst = &layouts[draw(layouts.len())];
            let ids = if command == 12 && t.group.is_some() {
                src.tabs
                    .iter()
                    .filter(|x| x.group == t.group)
                    .map(|x| x.id.get())
                    .collect()
            } else {
                vec![t.id.get()]
            };
            let anchors: Vec<_> = dst
                .tabs
                .iter()
                .map(|x| x.id.get())
                .filter(|id| !ids.contains(id))
                .collect();
            let before = anchors.get(draw(anchors.len() + 1)).copied();
            let group_action = match command {
                11 => GroupAction::Detach,
                13 if !dst.groups.is_empty() => {
                    GroupAction::Join(dst.groups[draw(dst.groups.len())].id)
                }
                _ => GroupAction::Preserve,
            };
            movement(
                graph,
                src.target.layout.get(),
                dst.target.layout.get(),
                &ids,
                before,
                group_action,
                draw(2) == 1,
            )
        }
    }
}

#[test]
fn generated_prefixes_replay_acceptance_order_and_live_ownership_after_each_step() {
    let mut successes = 0;
    let mut failures = 0;
    for mut seed in 1..=32 {
        let mut graph = Graph::restore(fixture()).unwrap();
        let mut log = Vec::new();
        let mut issued: HashSet<_> = (1..=7).map(tid).collect();
        let mut recent = vec![workspace(1).id, workspace(2).id];
        for i in 0..48 {
            let action = generate(&graph, &mut seed, i + 8);
            let result = apply(&graph, &action);
            let error = match result {
                Ok(next) => {
                    successes += 1;
                    assert_eq!(next.snapshot().revision, graph.snapshot().revision + 1);
                    if let Action::NewTab(_, tab) = &action {
                        assert!(issued.insert(tab.id));
                    }
                    let active = match &action {
                        Action::Create(w) => Some(w.id),
                        Action::Show(_, target) => target.workspace,
                        Action::OpenWindow(_, layout) => layout.target.workspace,
                        _ => None,
                    };
                    if let Some(id) = active {
                        recent.retain(|&w| w != id);
                        recent.insert(0, id);
                    }
                    if matches!(action, Action::DeleteWorkspace(_)) {
                        recent.retain(|w| !next.snapshot().retired.workspaces.contains(w));
                    }
                    graph = next;
                    None
                }
                Err(error) => {
                    failures += 1;
                    Some(error)
                }
            };
            log.push((action, error));

            let mut replay = Graph::restore(fixture()).unwrap();
            for (event, expected_error) in &log {
                let result = apply(&replay, event);
                assert_eq!(result.as_ref().err(), expected_error.as_ref());
                if let Ok(next) = result {
                    replay = next;
                }
            }
            assert!(graph == replay);
            assert!(
                graph
                    .snapshot()
                    .recent
                    .iter()
                    .map(|w| w.id)
                    .eq(recent.iter().copied())
            );
            // The generator only opens empty windows. Every issued tab must
            // survive at exactly one live location or as one tombstone.
            let mut accounted = graph.snapshot().retired.tabs.clone();
            for layout in &graph.snapshot().layouts {
                for tab in &layout.tabs {
                    assert!(accounted.insert(tab.id));
                }
            }
            assert_eq!(accounted, issued);
            let restored = Graph::restore(graph.snapshot().clone()).unwrap();
            assert!(restored.snapshot() == graph.snapshot());
            for n in 1..=3 {
                assert_eq!(restored.shown(slot(n)), None);
                if let Some(target) = graph.shown(slot(n)) {
                    graph.membership().check(target).unwrap();
                    assert_eq!(graph.owner(target), Some(slot(n)));
                }
            }
        }
    }
    assert!(successes > 300 && failures > 20);
}
