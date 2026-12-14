//! Real reducer, binding checks, SQLite and process exit. The two windows,
//! their contents and the host's non-destructive detach decisions are scripted.
use rustriva_core::{
    WebAddress, WorkspaceLabel,
    bindings::{BindingError, Bindings, Observation},
    identity::{
        GroupId, HostSessionId, IntentId, LayoutId, LayoutRef, ProfileId, Scope, SlotId, TabId,
        WorkspaceId,
    },
    intents::{Admission, GroupAction, IntentKey, MoveRequest, ProfileEndpoint},
    reducer::{Action, Graph, Group, Layout, Snapshot, Tab, Workspace},
};
use rustriva_store::{Commit, Receipt, Store, StoreError};
use std::{env, fmt::Write, path::Path, process};

const PROFILE: u128 = u128::MAX;
const CHILD: &str = "RUSTRIVA_TEST_PHASE_TWO_CHILD";
const LOST_REPLY: i32 = 73;
const P: u128 = 1;
const Q: u128 = 2;
const A: u128 = 3;
const B: u128 = (1 << 64) + A;
const C: u128 = 4;
const D: u128 = 5;

fn profile() -> ProfileId {
    ProfileId::new(PROFILE).unwrap()
}

fn target(id: u128) -> LayoutRef {
    LayoutRef {
        scope: Scope::Profile(profile()),
        workspace: WorkspaceId::new(1),
        layout: LayoutId::new(id).unwrap(),
    }
}

fn layout(id: u128, order: &[u128], selected: u128) -> Layout {
    let group = GroupId::new(7).unwrap();
    Layout {
        target: target(id),
        tabs: order
            .iter()
            .map(|&n| Tab {
                id: TabId::new(n).unwrap(),
                address: WebAddress::parse("https://example.test/duplicate"),
                title: "Portal".into(),
                pinned: matches!(n, P | Q),
                group: matches!(n, A | B).then_some(group),
            })
            .collect(),
        selected: TabId::new(selected),
        groups: if order.contains(&A) {
            vec![Group {
                id: group,
                title: "References".into(),
                color: "blue".into(),
                collapsed: true,
            }]
        } else {
            vec![]
        },
    }
}

fn original() -> Snapshot {
    Snapshot {
        profile: profile(),
        revision: 1,
        recent: vec![Workspace {
            id: WorkspaceId::new(1).unwrap(),
            label: WorkspaceLabel {
                name: "Study".into(),
                color: "orange".into(),
            },
        }],
        layouts: vec![layout(1, &[P, Q, A, B, C], A), layout(2, &[D], D)],
        retired: Default::default(),
    }
}

// Test-only record for one workspace, two populated layouts and single-word
// labels. Decode actual persisted fields, never infer membership from the URL.
fn encode(data: &Snapshot) -> Vec<u8> {
    let [workspace] = data.recent.as_slice() else {
        panic!("expected one workspace")
    };
    assert!(data.retired == Default::default());
    assert_eq!(data.layouts.len(), 2);
    let mut record = format!(
        "{} {} {} {} {}\n",
        data.profile.get(),
        data.revision,
        workspace.id.get(),
        workspace.label.name,
        workspace.label.color
    );
    for l in &data.layouts {
        assert_eq!(l.target.scope, Scope::Profile(data.profile));
        assert_eq!(l.target.workspace, Some(workspace.id));
        writeln!(
            record,
            "{} {} {} {}",
            l.target.layout.get(),
            l.selected.unwrap().get(),
            l.groups.len(),
            l.tabs.len()
        )
        .unwrap();
        for g in &l.groups {
            writeln!(
                record,
                "{} {} {} {}",
                g.id.get(),
                g.title,
                g.color,
                g.collapsed
            )
            .unwrap();
        }
        for t in &l.tabs {
            writeln!(
                record,
                "{} {} {} {} {}",
                t.id.get(),
                t.title,
                t.address.as_ref().unwrap().as_str(),
                t.pinned,
                t.group.map_or(0, GroupId::get)
            )
            .unwrap();
        }
    }
    record.into_bytes()
}

fn recover(store: &Store) -> Graph {
    let saved = store.load(PROFILE).unwrap();
    let mut fields = str::from_utf8(&saved.payload)
        .unwrap()
        .split_ascii_whitespace();
    let mut next = || fields.next().unwrap();
    let profile_id = ProfileId::new(next().parse().unwrap()).unwrap();
    let revision = next().parse().unwrap();
    assert_eq!(profile_id, profile());
    assert_eq!(revision, saved.revision);
    let workspace = Workspace {
        id: WorkspaceId::new(next().parse().unwrap()).unwrap(),
        label: WorkspaceLabel {
            name: next().into(),
            color: next().into(),
        },
    };
    let mut layouts = Vec::new();
    for _ in 0..2 {
        let target = LayoutRef {
            scope: Scope::Profile(profile_id),
            workspace: Some(workspace.id),
            layout: LayoutId::new(next().parse().unwrap()).unwrap(),
        };
        let selected = TabId::new(next().parse().unwrap());
        let group_count: usize = next().parse().unwrap();
        let tab_count: usize = next().parse().unwrap();
        let groups = (0..group_count)
            .map(|_| Group {
                id: GroupId::new(next().parse().unwrap()).unwrap(),
                title: next().into(),
                color: next().into(),
                collapsed: next().parse().unwrap(),
            })
            .collect();
        let tabs = (0..tab_count)
            .map(|_| Tab {
                id: TabId::new(next().parse().unwrap()).unwrap(),
                title: next().into(),
                address: Some(WebAddress::parse(next()).unwrap()),
                pinned: next().parse().unwrap(),
                group: GroupId::new(next().parse().unwrap()),
            })
            .collect();
        layouts.push(Layout {
            target,
            selected,
            groups,
            tabs,
        });
    }
    assert!(fields.next().is_none());
    Graph::restore(Snapshot {
        profile: profile_id,
        revision,
        recent: vec![workspace],
        layouts,
        retired: Default::default(),
    })
    .unwrap()
}

fn transfer(intent: u128, base: u64, tabs: &[u128]) -> MoveRequest {
    MoveRequest {
        key: IntentKey {
            profile: profile(),
            id: IntentId::new(intent).unwrap(),
        },
        expected_revision: base,
        source: target(1),
        destination: target(2),
        tabs: tabs.iter().map(|&n| TabId::new(n).unwrap()).collect(),
        before: TabId::new(D),
        group_action: GroupAction::Preserve,
        activate: false,
    }
}

enum SimulatedClose {
    Veto,
    Ready,
}

fn move_tabs(
    store: &mut Store,
    graph: &mut Graph,
    request: MoveRequest,
    prepare_detach: impl FnOnce() -> SimulatedClose,
) -> Result<Option<Receipt>, StoreError> {
    // The fixture only submits these two targets, preserve mode and anchor D.
    // Profile, intent and base are separate fields in the store's key check.
    assert_eq!(request.key.profile, profile());
    assert_eq!(request.source, target(1));
    assert_eq!(request.destination, target(2));
    assert_eq!(request.before, TabId::new(D));
    assert_eq!(request.group_action, GroupAction::Preserve);
    let mut input = format!("move L1 L2 before D preserve activate={}", request.activate);
    for tab in &request.tabs {
        write!(input, " {}", tab.get()).unwrap();
    }
    let intent = request.key.id.get();
    let base = request.expected_revision;
    if let Some(receipt) = store.lookup(PROFILE, intent, base, input.as_bytes())? {
        return Ok(Some(receipt));
    }

    let endpoint = ProfileEndpoint::new(graph.membership(), graph.snapshot().revision).unwrap();
    let Admission::Fresh(approved) = endpoint.admit(request, |_| Ok(None)).unwrap() else {
        panic!("expected a new move after a ledger miss")
    };
    if let SimulatedClose::Veto = prepare_detach() {
        return Ok(None);
    }
    let candidate = graph
        .reduce(profile(), base, &Action::Move(approved))
        .unwrap();
    let receipt = Receipt {
        revision: candidate.snapshot().revision,
    };
    let result = store.commit(
        PROFILE,
        intent,
        base,
        input.as_bytes(),
        &encode(candidate.snapshot()),
    )?;
    assert_eq!(result, Commit::Committed(receipt));
    *graph = candidate;
    Ok(Some(receipt))
}

fn check_reused_slot(graph: &Graph) {
    let mut host = Bindings::new(HostSessionId::new(1).unwrap(), graph.membership());
    let first = host
        .show(graph.owner(target(1)).unwrap(), target(1))
        .unwrap();
    let second = host
        .show(graph.owner(target(2)).unwrap(), target(2))
        .unwrap();
    let unchanged = host.attach(second, TabId::new(D).unwrap()).unwrap();
    assert_eq!(host.show(second.slot(), target(1)), Ok(first));
    // The simulated host replaces its first native window in the same slot.
    host.retire(first).unwrap();
    let fresh = host.show(first.slot(), target(1)).unwrap();
    assert_ne!(fresh.generation(), first.generation());
    assert_eq!(
        host.observe(Observation::WindowClosed(first), 1),
        Err(BindingError::StaleBinding)
    );
    let selected = host.attach(fresh, TabId::new(C).unwrap()).unwrap();
    assert_eq!(host.observe(Observation::Selection(selected), 1), Ok(()));
    assert_eq!(host.observe(Observation::Selection(unchanged), 1), Ok(()));
}

fn interrupted_writer() -> ! {
    assert!(Path::new("profile.sqlite").is_file());
    let mut store = Store::open(".", PROFILE).unwrap();
    let mut graph = recover(&store);
    assert!(graph.snapshot() == &original());
    for n in [1, 2] {
        let base = graph.snapshot().revision;
        let show = Action::Show(SlotId::new(n).unwrap(), target(n));
        let candidate = graph.reduce(profile(), base, &show).unwrap();
        let request = format!("show L{n} in H{n}");
        let commit = store
            .commit(
                PROFILE,
                n + 1,
                base,
                request.as_bytes(),
                &encode(candidate.snapshot()),
            )
            .unwrap();
        assert_eq!(commit, Commit::Committed(Receipt { revision: base + 1 }));
        graph = candidate;
    }
    assert_eq!(
        move_tabs(&mut store, &mut graph, transfer(4, 3, &[Q]), || {
            SimulatedClose::Ready
        }),
        Ok(Some(Receipt { revision: 4 }))
    );
    assert!(graph.snapshot().layouts == [layout(1, &[P, A, B, C], A), layout(2, &[Q, D], D)]);

    let before_veto = graph.snapshot().clone();
    assert_eq!(
        move_tabs(&mut store, &mut graph, transfer(9, 4, &[A, B]), || {
            SimulatedClose::Veto
        }),
        Ok(None)
    );
    assert!(graph.snapshot() == &before_veto);
    assert!(recover(&store).snapshot() == &before_veto);
    assert_eq!(
        move_tabs(&mut store, &mut graph, transfer(5, 4, &[A, B]), || {
            SimulatedClose::Ready
        }),
        Ok(Some(Receipt { revision: 5 }))
    );
    check_reused_slot(&graph);
    // Exit with the writer and SQLite connection still live, before any
    // acknowledgement can reach the requesting process.
    process::exit(LOST_REPLY);
}

#[test]
fn recover_two_windows_after_lost_move_reply() {
    if env::var(CHILD).as_deref() == Ok("1") {
        interrupted_writer();
    }
    let directory = tempfile::tempdir().unwrap();
    let start = Graph::restore(original()).unwrap();
    let mut store = Store::open(&directory, PROFILE).unwrap();
    assert_eq!(
        store.commit(PROFILE, 1, 0, b"seed", &encode(start.snapshot())),
        Ok(Commit::Committed(Receipt { revision: 1 }))
    );
    drop(store);

    let status = process::Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "recover_two_windows_after_lost_move_reply",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .current_dir(directory.path())
        .stdout(process::Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(LOST_REPLY));
    let mut store = Store::open(&directory, PROFILE).unwrap();
    let mut graph = recover(&store);

    // Derive the survivors from the original objects, independently of the
    // reducer. Q, A and B now precede D. Only L1's selection changes.
    let mut expected = start.snapshot().clone();
    expected.revision = 5;
    let [left, right] = expected.layouts.as_mut_slice() else {
        panic!("expected two layouts")
    };
    right.tabs.splice(..0, left.tabs.drain(1..4));
    right.groups.append(&mut left.groups);
    left.selected = TabId::new(C);
    assert!(graph.snapshot() == &expected);
    for n in [1, 2] {
        assert_eq!(graph.owner(target(n)), None);
    }
    let no_detach = || panic!("a retry must not prepare a second detach");
    let mut retry = transfer(5, 4, &[A, B]);
    assert_eq!(
        move_tabs(&mut store, &mut graph, retry.clone(), no_detach),
        Ok(Some(Receipt { revision: 5 }))
    );
    retry.activate = true;
    assert_eq!(
        move_tabs(&mut store, &mut graph, retry, no_detach),
        Err(StoreError::IntentMismatch)
    );
    assert!(graph.snapshot() == &expected);
    assert!(recover(&store).snapshot() == &expected);
    drop(store);
    directory.close().unwrap();
}
