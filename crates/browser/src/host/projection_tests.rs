use super::{
    Activation, Host, Message, Role, Route, Session, branding,
    projection::{self, HostState, Mode, ObservationCoalescer, SnapshotInput},
    toolbar,
};
use crate::{desktop_features::DesktopFeatures, engine::Controller, options::Access, saved::Book};
use rustriva_desktop::Command;
use rustriva_mcp::Action;
use rustriva_trust::policy::Policy;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    io::{Read as _, Write as _},
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tao::{
    dpi::LogicalSize,
    event::Event,
    event_loop::{ControlFlow, EventLoopBuilder},
    platform::run_return::EventLoopExtRunReturn,
    window::WindowBuilder,
};
use wry::WebContext;

fn legacy_toolbar_value(input: &SnapshotInput<'_>, loaded: &HashSet<u32>) -> Value {
    let workspaces: Vec<_> = input
        .session
        .spaces
        .iter()
        .map(|w| json!({"id": w.id, "name": w.name}))
        .collect();
    let regular = matches!(input.role, Role::Regular(_));
    let desktop = regular.then(|| {
        let candidates: Vec<_> = input
            .session
            .space()
            .tabs
            .iter()
            .filter(|tab| {
                input.has_active_view && tab.id != input.active_id && loaded.contains(&tab.id)
            })
            .map(|tab| tab.id)
            .collect();
        json!({
            "vertical": input.features.vertical,
            "split": input.peer,
            "splitCandidates": candidates,
            "canRead": input.has_active_view,
        })
    });
    let locale = &input.session.language;
    let messages = [
        Command::Back,
        Command::Forward,
        Command::Reload,
        Command::SubmitAddress,
        Command::NewTab,
        Command::CloseTab,
        Command::CreateBlankWorkspace,
        Command::OpenWorkspaceMenu,
    ]
    .map(|c| c.accessible_name(locale));
    json!({
        "space": input.session.space().id,
        "spaces": workspaces,
        "tabs": input.session.space().tabs,
        "active": input.active_id,
        "live": input.has_active_view,
        "groups": input.session.space().groups,
        "compact": input.policy.compact().unwrap_or(input.session.compact),
        "compactManaged": input.policy.compact().is_some(),
        "managed": input.policy.managed(),
        "favoriteEnabled": regular && input.policy.favorites(),
        "canBookmark": input.session.tab().address.is_some() && input.policy.favorites() && regular,
        "canMoveTab": input.can_move_tab,
        "canMoveWorkspace": input.can_move_workspace,
        "importsEnabled": input.role.profile().is_ok() && input.policy.imports(),
        "back": input.back,
        "forward": input.forward,
        "agent": input.role == Role::Agent,
        "language": locale,
        "labels": messages,
        "intent": (input.intent != 0).then(|| input.intent.to_string()),
        "windowId": input.window_id,
        "windows": input.window_list,
        "persistence": input.persistence,
        "profile": input.role.profile().unwrap_or(0) as u8,
        "desktop": desktop,
        "private": input.role == Role::Private,
        "isolated": input.role == Role::Isolated,
    })
}

fn parse_script_payload(script: &str) -> Value {
    let json = script
        .strip_prefix("window.render?.(")
        .and_then(|rest| rest.strip_suffix(')'))
        .expect("toolbar script wrapper");
    serde_json::from_str(json).expect("valid toolbar JSON")
}

fn build_session(tabs: usize) -> Session {
    let mut session = Session::from_book(Book::default());
    let first = session.tab().id;
    session.get_mut(first).unwrap().address = Some("http://127.0.0.1:4000/page-0".into());
    session.get_mut(first).unwrap().title = "Title 0".into();
    for idx in 1..tabs {
        session.add().unwrap();
        let id = session.tab().id;
        let tab = session.get_mut(id).unwrap();
        tab.address = Some(format!("http://127.0.0.1:4000/page-{}", idx % 10));
        tab.title = format!("Title {idx}");
    }
    session
}

#[test]
fn toolbar_snapshot_matches_legacy_json_across_roles_and_features() {
    let mut session = build_session(6);
    session.language = "it".into();
    session.compact = true;
    let pinned_id = session.space().tabs[0].id;
    session.set_pinned(pinned_id, true).unwrap();
    let grouped_id = session.space().tabs[2].id;
    session
        .group_tab(grouped_id, "Research".into(), "green".into())
        .unwrap();
    session.create("Second".into()).unwrap();
    let first_space = session.spaces[0].id;
    session.switch(first_space).unwrap();

    let active_id = session.tab().id;
    let peer_id = session.space().tabs[1].id;
    let mut features = DesktopFeatures::default();
    features.vertical = true;
    assert!(features.split(&session, peer_id));

    let loaded: HashSet<u32> = [active_id, peer_id, session.space().tabs[0].id]
        .into_iter()
        .collect();
    let windows = json!([
        {"id": 1, "active": true, "closed": false, "workspace": first_space},
        {"id": 2, "active": false, "closed": true, "workspace": 9}
    ]);
    let managed: Policy = "compact=false,favorites=deny,imports=deny".parse().unwrap();

    for (role, policy, intent, persistence, has_view, peer, back, forward) in [
        (
            Role::Regular(1),
            Policy::default(),
            42,
            "applied",
            true,
            Some(peer_id),
            true,
            false,
        ),
        (
            Role::Regular(2),
            managed,
            7,
            "dirty",
            false,
            None,
            false,
            false,
        ),
        (
            Role::Agent,
            Policy::default(),
            0,
            "applied",
            true,
            None,
            false,
            true,
        ),
        (
            Role::Private,
            Policy::default(),
            0,
            "saved",
            false,
            None,
            false,
            false,
        ),
        (
            Role::Isolated,
            Policy::default(),
            0,
            "saved",
            true,
            None,
            true,
            true,
        ),
        (
            Role::Check,
            Policy::default(),
            0,
            "applied",
            false,
            None,
            false,
            false,
        ),
    ] {
        let input = SnapshotInput {
            session: &session,
            policy,
            role,
            features: &features,
            window_id: 1,
            window_list: &windows,
            intent,
            persistence,
            active_id,
            has_active_view: has_view,
            peer,
            back,
            forward,
            can_move_tab: !has_view,
            can_move_workspace: false,
        };
        let expected = legacy_toolbar_value(&input, &loaded);
        let script =
            projection::serialize_toolbar_script(&input, |tab_id| loaded.contains(&tab_id))
                .unwrap();
        let actual = parse_script_payload(&script);
        assert_eq!(actual, expected);
    }
}

#[test]
fn ready_handshake_defers_pre_ready_and_deduplicates_only_exact_matches() {
    let ready = Arc::new(AtomicBool::new(false));
    let mut state = HostState::new(ready.clone());
    let mut session = build_session(4);
    let features = DesktopFeatures::default();
    let windows = json!([]);
    let loaded: HashSet<u32> = HashSet::new();

    let build = |session: &Session, intent: u64, back: bool| {
        let input = SnapshotInput {
            session,
            policy: Policy::default(),
            role: Role::Regular(1),
            features: &features,
            window_id: 1,
            window_list: &windows,
            intent,
            persistence: "applied",
            active_id: session.tab().id,
            has_active_view: true,
            peer: None,
            back,
            forward: false,
            can_move_tab: false,
            can_move_workspace: false,
        };
        projection::serialize_toolbar_script(&input, |id| loaded.contains(&id)).unwrap()
    };

    // Pre-ready renders must be deferred and must never cache a snapshot.
    assert!(!state.toolbar_ready());
    state.record_render_call();
    state.record_deferred_before_ready();
    assert_eq!(state.counters().toolbar_deferred_before_ready, 1);
    assert_eq!(state.counters().toolbar_js_dispatched, 0);

    // Ready handshake flips flag; first render after ready must dispatch.
    ready.store(true, Ordering::Release);
    assert!(state.toolbar_ready());
    let active = session.tab().id;
    let s1 = build(&session, 1, false);
    assert!(!state.should_skip_script(&s1));
    // Simulate a failed evaluate_script (no commit_script): retry must still dispatch.
    assert!(!state.should_skip_script(&s1));
    state.commit_script(s1.clone(), active, false, false);
    assert!(!state.nav_changed(active, false, false));
    assert!(state.nav_changed(active, true, false));

    // Exact duplicate must skip.
    assert!(state.should_skip_script(&s1));
    assert_eq!(state.counters().toolbar_duplicate_skipped, 1);
    assert_eq!(state.counters().toolbar_js_bytes_avoided, s1.len() as u64);

    // Any single field mutation (back flag, intent, title) must dispatch.
    let s2 = build(&session, 1, true);
    assert!(!state.should_skip_script(&s2));
    state.commit_script(s2, active, true, false);
    assert!(!state.nav_changed(active, true, false));

    let s3 = build(&session, 2, true);
    assert!(!state.should_skip_script(&s3));
    state.commit_script(s3, active, true, false);

    session.get_mut(active).unwrap().title = "Updated title".into();
    let s4 = build(&session, 2, true);
    assert!(!state.should_skip_script(&s4));
    state.commit_script(s4, active, true, false);

    // Returning to an earlier snapshot after an intermediate change must dispatch.
    assert!(!state.should_skip_script(&s1));
    state.commit_script(s1, active, false, false);
    assert_eq!(state.counters().toolbar_js_dispatched, 5);
}

#[test]
fn coalescer_title_burst_and_document_generation_isolation() {
    let coalescer = ObservationCoalescer::new();

    // 100 callbacks for document 1 coalesce into 1 enqueued event.
    assert!(coalescer.try_enqueue_title(1, Mode::Optimized));
    for _ in 0..99 {
        assert!(!coalescer.try_enqueue_title(1, Mode::Optimized));
    }

    // Draining document 1 accepts it and re-arms the slot (no wedging).
    assert!(coalescer.take_title(1, Mode::Optimized));
    assert!(coalescer.try_enqueue_title(1, Mode::Optimized));

    // A newer navigation (document 2) must NEVER be suppressed by a queued doc 1 hint.
    assert!(coalescer.try_enqueue_title(2, Mode::Optimized));
    assert!(!coalescer.try_enqueue_title(2, Mode::Optimized));

    // Draining stale doc 1 sees doc 2 is already queued and self-drops.
    assert!(!coalescer.take_title(1, Mode::Optimized));
    // Draining doc 2 succeeds and clears the slot.
    assert!(coalescer.take_title(2, Mode::Optimized));
    // Another callback for doc 2 enqueues cleanly.
    assert!(coalescer.try_enqueue_title(2, Mode::Optimized));
    assert!(coalescer.take_title(2, Mode::Optimized));
}

#[test]
fn coalescer_page_load_upgrades_started_to_finished_and_never_downgrades() {
    let coalescer = ObservationCoalescer::new();

    // Duplicate Started for doc 1 coalesces.
    assert!(coalescer.try_enqueue_load(1, false, Mode::Optimized));
    assert!(!coalescer.try_enqueue_load(1, false, Mode::Optimized));

    // Finished for doc 1 upgrades and enqueues.
    assert!(coalescer.try_enqueue_load(1, true, Mode::Optimized));
    // Late Started for doc 1 must not downgrade Finished.
    assert!(!coalescer.try_enqueue_load(1, false, Mode::Optimized));
    // Duplicate Finished for doc 1 coalesces.
    assert!(!coalescer.try_enqueue_load(1, true, Mode::Optimized));

    // Earlier Started(1) message sees it was superseded by Finished(1).
    assert!(!coalescer.take_load(1, false, Mode::Optimized));
    // Finished(1) drains cleanly.
    assert!(coalescer.take_load(1, true, Mode::Optimized));

    // Navigation to doc 2 while Finished(1) is still pending must enqueue.
    assert!(coalescer.try_enqueue_load(1, true, Mode::Optimized));
    assert!(coalescer.try_enqueue_load(2, false, Mode::Optimized));
    assert!(!coalescer.take_load(1, true, Mode::Optimized));
    assert!(coalescer.take_load(2, false, Mode::Optimized));
}

#[test]
fn view_identity_rejects_closed_or_replaced_views() {
    let mut state = HostState::new(Arc::new(AtomicBool::new(true)));
    let (v1, c1) = state.register_view(7).unwrap();
    assert!(state.matches_view(7, v1));
    assert!(c1.try_enqueue_title(1, Mode::Optimized));
    assert!(!c1.try_enqueue_title(1, Mode::Optimized));

    state.remove_view(7);
    assert!(!state.matches_view(7, v1));

    // Re-creating a view for the same tab ID allocates a fresh view_id.
    let (v2, _c2) = state.register_view(7).unwrap();
    assert_ne!(v1, v2);
    assert!(!state.matches_view(7, v1));
    assert!(state.matches_view(7, v2));

    // Retaining only a subset retires closed views while preserving counters.
    state.retain_views(|_| false);
    assert!(!state.matches_view(7, v2));
    assert_eq!(state.counters().title_callbacks, 2);
    assert_eq!(state.counters().title_coalesced, 1);
}

#[test]
fn split_pane_and_vertical_state_changes_never_deduplicate_falsely() {
    let mut session = build_session(3);
    let active_id = session.tab().id;
    let peer_id = session.space().tabs[0].id;
    let loaded: HashSet<u32> = [active_id, peer_id].into_iter().collect();
    let windows =
        json!([{"id": 1, "active": true, "closed": false, "workspace": session.space().id}]);
    let mut features = DesktopFeatures::default();
    let mut host_state = HostState::new(Arc::new(AtomicBool::new(true)));

    let emit = |session: &Session,
                features: &DesktopFeatures,
                peer: Option<u32>,
                host_state: &mut HostState| {
        let input = SnapshotInput {
            session,
            policy: Policy::default(),
            role: Role::Regular(1),
            features,
            window_id: 1,
            window_list: &windows,
            intent: 1,
            persistence: "applied",
            active_id,
            has_active_view: true,
            peer,
            back: false,
            forward: false,
            can_move_tab: false,
            can_move_workspace: false,
        };
        let script =
            projection::serialize_toolbar_script(&input, |id| loaded.contains(&id)).unwrap();
        let skipped = host_state.should_skip_script(&script);
        if !skipped {
            host_state.commit_script(script, active_id, false, false);
        }
        skipped
    };

    // Initial render dispatches.
    assert!(!emit(&session, &features, None, &mut host_state));
    // Exact duplicate skips.
    assert!(emit(&session, &features, None, &mut host_state));
    // Enabling vertical tabs dispatches.
    features.vertical = true;
    assert!(!emit(&session, &features, None, &mut host_state));
    // Enabling split view dispatches.
    assert!(features.split(&session, peer_id));
    assert!(!emit(&session, &features, Some(peer_id), &mut host_state));
    // Exact duplicate while split skips.
    assert!(emit(&session, &features, Some(peer_id), &mut host_state));
    // Secondary pane location change updates tab strip -> dispatches.
    session.get_mut(peer_id).unwrap().address =
        Some("http://127.0.0.1:4000/secondary-pushed".into());
    assert!(!emit(&session, &features, Some(peer_id), &mut host_state));
    // Closing split dispatches.
    features.unsplit();
    assert!(!emit(&session, &features, None, &mut host_state));

    let c = host_state.counters();
    assert_eq!(c.toolbar_js_dispatched, 5);
    assert_eq!(c.toolbar_duplicate_skipped, 2);
}

#[derive(Clone, Copy)]
enum SimEvent {
    TitleCallback { tab: u32, doc: u64 },
    PageLoad { tab: u32, doc: u64, finished: bool },
    MoveTab,
    SwitchTab { to_index: usize },
    NavigateDoc { tab: u32, next_doc: u64 },
    CloseAndAddTab,
}

enum Queued {
    TitleHint {
        tab: u32,
        view: u64,
        doc: u64,
        coalescer: Arc<ObservationCoalescer>,
    },
    PageLoad {
        tab: u32,
        view: u64,
        doc: u64,
        finished: bool,
        coalescer: Arc<ObservationCoalescer>,
    },
    Structural(SimEvent),
}

struct SimSummary {
    counters: projection::Counters,
    queued_observations: u64,
    structural_applied: u64,
    final_book: Book,
    elapsed_us: u128,
}

fn run_p06_simulation(mode: Mode, trace: &[SimEvent]) -> SimSummary {
    let start = Instant::now();
    let ready = Arc::new(AtomicBool::new(true));
    let mut host_state = HostState::new(ready);
    host_state.set_mode(mode);

    let mut session = build_session(50);
    let features = DesktopFeatures::default();
    let windows =
        json!([{"id": 1, "active": true, "closed": false, "workspace": session.space().id}]);
    let mut loaded: HashSet<u32> = HashSet::new();
    let mut view_map: HashMap<u32, (u64, Arc<ObservationCoalescer>)> = HashMap::new();
    for tab in session.space().tabs.iter().take(4) {
        let pair = host_state.register_view(tab.id).unwrap();
        loaded.insert(tab.id);
        view_map.insert(tab.id, pair);
    }

    let mut intent = 1u64;
    let mut queue: Vec<Queued> = Vec::new();
    let mut queued_observations = 0u64;
    let mut structural_applied = 0u64;

    let render =
        |session: &Session, host_state: &mut HostState, loaded: &HashSet<u32>, intent: u64| {
            host_state.record_render_call();
            let active_id = session.tab().id;
            let has_active_view = loaded.contains(&active_id);
            let input = SnapshotInput {
                session,
                policy: Policy::default(),
                role: Role::Regular(1),
                features: &features,
                window_id: 1,
                window_list: &windows,
                intent,
                persistence: "applied",
                active_id,
                has_active_view,
                peer: None,
                back: has_active_view,
                forward: false,
                can_move_tab: !has_active_view,
                can_move_workspace: false,
            };
            let script = if mode.is_baseline() {
                let value = legacy_toolbar_value(&input, loaded);
                format!("window.render?.({value})")
            } else {
                projection::serialize_toolbar_script(&input, |id| loaded.contains(&id)).unwrap()
            };
            if !host_state.should_skip_script(&script) {
                host_state.commit_script(script, active_id, has_active_view, false);
            }
        };

    // Initial render.
    render(&session, &mut host_state, &loaded, intent);

    // Feed events in bursts of 16 callbacks between UI event-loop drain cycles,
    // mimicking realistic WebView2/WKWebView callback bursts interleaved with structural actions.
    for chunk in trace.chunks(16) {
        for &ev in chunk {
            match ev {
                SimEvent::TitleCallback { tab, doc } => {
                    if let Some((view, coalescer)) = view_map.get(&tab)
                        && coalescer.try_enqueue_title(doc, mode)
                    {
                        queued_observations += 1;
                        queue.push(Queued::TitleHint {
                            tab,
                            view: *view,
                            doc,
                            coalescer: coalescer.clone(),
                        });
                    }
                }
                SimEvent::PageLoad { tab, doc, finished } => {
                    if let Some((view, coalescer)) = view_map.get(&tab)
                        && coalescer.try_enqueue_load(doc, finished, mode)
                    {
                        queued_observations += 1;
                        queue.push(Queued::PageLoad {
                            tab,
                            view: *view,
                            doc,
                            finished,
                            coalescer: coalescer.clone(),
                        });
                    }
                }
                structural => queue.push(Queued::Structural(structural)),
            }
        }
        for item in queue.drain(..) {
            match item {
                Queued::TitleHint {
                    tab,
                    view,
                    doc,
                    coalescer,
                } => {
                    let current = coalescer.take_title(doc, mode);
                    let visible = session.tab().id;
                    if mode.is_baseline() {
                        host_state.record_location_read(false);
                        if visible == tab && loaded.contains(&tab) {
                            host_state.record_title_read();
                            render(&session, &mut host_state, &loaded, intent);
                        }
                    } else if !current
                        || !loaded.contains(&tab)
                        || !host_state.matches_view(tab, view)
                    {
                        host_state.record_stale_title();
                    } else {
                        host_state.record_location_read(false);
                        if visible == tab {
                            host_state.record_title_read();
                        }
                    }
                }
                Queued::PageLoad {
                    tab,
                    view,
                    doc,
                    finished,
                    coalescer,
                } => {
                    let current = coalescer.take_load(doc, finished, mode);
                    if !mode.is_baseline()
                        && (!current
                            || !loaded.contains(&tab)
                            || !host_state.matches_view(tab, view))
                    {
                        host_state.record_stale_page_load();
                        continue;
                    }
                    host_state.record_location_read(false);
                    if session.tab().id == tab && loaded.contains(&tab) {
                        if finished || mode.is_baseline() {
                            host_state.record_title_read();
                        }
                        render(&session, &mut host_state, &loaded, intent);
                    }
                }
                Queued::Structural(action) => {
                    structural_applied += 1;
                    match action {
                        SimEvent::MoveTab => {
                            let len = session.space().tabs.len();
                            let last_id = session.space().tabs[len - 1].id;
                            session.move_tab(last_id, len - 2).unwrap();
                            intent += 1;
                            render(&session, &mut host_state, &loaded, intent);
                        }
                        SimEvent::SwitchTab { to_index } => {
                            let target = session.space().tabs[to_index].id;
                            session.select(target).unwrap();
                            intent += 1;
                            render(&session, &mut host_state, &loaded, intent);
                        }
                        SimEvent::NavigateDoc { tab, next_doc } => {
                            if let Some(entry) = session.get_mut(tab) {
                                entry.title = format!("Doc {next_doc}");
                            }
                            render(&session, &mut host_state, &loaded, intent);
                        }
                        SimEvent::CloseAndAddTab => {
                            let victim = session.space().tabs.last().unwrap().id;
                            session.close(victim).unwrap();
                            loaded.remove(&victim);
                            view_map.remove(&victim);
                            host_state.remove_view(victim);
                            session.add().unwrap();
                            intent += 1;
                            render(&session, &mut host_state, &loaded, intent);
                        }
                        _ => unreachable!(),
                    }
                }
            }
        }
    }

    SimSummary {
        counters: host_state.counters(),
        queued_observations,
        structural_applied,
        final_book: session.book(),
        elapsed_us: start.elapsed().as_micros(),
    }
}

#[test]
fn p06_ten_thousand_callbacks_with_interleaved_structural_edits_and_snapshot_dedupe() {
    let seed = build_session(50);
    let active_tab = seed.tab().id;
    let loaded_tab_a = seed.space().tabs[0].id;
    let loaded_tab_b = seed.space().tabs[1].id;

    let mut trace = Vec::with_capacity(10_500);
    let mut doc = 1u64;
    // Start on loaded_tab_a so bursts hit the active live view and background views.
    trace.push(SimEvent::SwitchTab { to_index: 0 });
    for i in 0..10_000usize {
        if i % 250 == 0 {
            // Interleaved navigation + PageLoad Started/Finished.
            doc += 1;
            trace.push(SimEvent::PageLoad {
                tab: loaded_tab_a,
                doc,
                finished: false,
            });
            trace.push(SimEvent::PageLoad {
                tab: loaded_tab_a,
                doc,
                finished: true,
            });
            trace.push(SimEvent::NavigateDoc {
                tab: loaded_tab_a,
                next_doc: doc,
            });
        }
        if i % 500 == 125 {
            trace.push(SimEvent::MoveTab);
        }
        if i % 1000 == 300 {
            // A -> B -> A round trip.
            trace.push(SimEvent::SwitchTab { to_index: 1 });
            trace.push(SimEvent::TitleCallback {
                tab: loaded_tab_a,
                doc,
            });
            trace.push(SimEvent::SwitchTab { to_index: 0 });
        }
        if i % 1000 == 700 {
            trace.push(SimEvent::CloseAndAddTab);
        }
        // Alternate mostly active tab title bursts with occasional background tab callbacks.
        let tab = if i % 10 == 0 {
            loaded_tab_b
        } else {
            loaded_tab_a
        };
        let _ = active_tab;
        trace.push(SimEvent::TitleCallback { tab, doc });
    }

    let base = run_p06_simulation(Mode::Baseline, &trace);
    let opt = run_p06_simulation(Mode::Optimized, &trace);

    // Conservative equivalence: identical durable book and identical structural edit count.
    assert!(base.final_book == opt.final_book);
    assert_eq!(base.structural_applied, opt.structural_applied);
    assert_eq!(base.counters.title_callbacks, opt.counters.title_callbacks);
    assert_eq!(
        base.counters.page_load_callbacks,
        opt.counters.page_load_callbacks
    );

    // Verified measurable reductions on P06 workload.
    assert!(opt.queued_observations < base.queued_observations / 4);
    assert!(opt.counters.title_coalesced > 8_000);
    assert!(opt.counters.location_reads < base.counters.location_reads / 5);
    assert!(opt.counters.title_reads_started < base.counters.title_reads_started / 5);
    assert!(opt.counters.toolbar_js_dispatched < base.counters.toolbar_js_dispatched / 10);
    assert!(
        opt.counters.toolbar_js_bytes_dispatched < base.counters.toolbar_js_bytes_dispatched / 10
    );

    eprintln!(
        "P06_RESULT baseline_us={} optimized_us={} queued_base={} queued_opt={} \
         loc_base={} loc_opt={} title_reads_base={} title_reads_opt={} \
         js_base={} js_opt={} js_bytes_base={} js_bytes_opt={} \
         title_coalesced={} dup_skipped={} structural={}",
        base.elapsed_us,
        opt.elapsed_us,
        base.queued_observations,
        opt.queued_observations,
        base.counters.location_reads,
        opt.counters.location_reads,
        base.counters.title_reads_started,
        opt.counters.title_reads_started,
        base.counters.toolbar_js_dispatched,
        opt.counters.toolbar_js_dispatched,
        base.counters.toolbar_js_bytes_dispatched,
        opt.counters.toolbar_js_bytes_dispatched,
        opt.counters.title_coalesced,
        opt.counters.toolbar_duplicate_skipped,
        opt.structural_applied,
    );
}

#[test]
fn toolbar_serialization_and_dedupe_50_and_128_tabs() {
    for tab_count in [50usize, 128usize] {
        let session = build_session(tab_count);
        let features = DesktopFeatures::default();
        let windows = json!([{"id": 1, "active": true, "closed": false, "workspace": 1}]);
        let loaded: HashSet<u32> = session.space().tabs.iter().take(3).map(|t| t.id).collect();
        let input = SnapshotInput {
            session: &session,
            policy: Policy::default(),
            role: Role::Regular(1),
            features: &features,
            window_id: 1,
            window_list: &windows,
            intent: 9,
            persistence: "applied",
            active_id: session.tab().id,
            has_active_view: true,
            peer: None,
            back: true,
            forward: false,
            can_move_tab: false,
            can_move_workspace: false,
        };

        let iterations = 400u64;
        let t0 = Instant::now();
        let mut legacy_bytes = 0usize;
        for _ in 0..iterations {
            let value = legacy_toolbar_value(&input, &loaded);
            let script = format!("window.render?.({value})");
            legacy_bytes += script.len();
        }
        let legacy_us = t0.elapsed().as_micros();

        let mut host_state = HostState::new(Arc::new(AtomicBool::new(true)));
        let t1 = Instant::now();
        let mut typed_bytes = 0usize;
        for _ in 0..iterations {
            let script =
                projection::serialize_toolbar_script(&input, |id| loaded.contains(&id)).unwrap();
            if !host_state.should_skip_script(&script) {
                typed_bytes += script.len();
                host_state.commit_script(script, session.tab().id, true, false);
            }
        }
        let optimized_us = t1.elapsed().as_micros();

        let c = host_state.counters();
        assert_eq!(c.toolbar_js_dispatched, 1);
        assert_eq!(c.toolbar_duplicate_skipped, iterations - 1);
        assert!(typed_bytes < legacy_bytes / 100);
        eprintln!(
            "SNAPSHOT_BENCH tabs={} iters={} legacy_us={} optimized_us={} legacy_bytes={} dispatched_bytes={} dup_skipped={}",
            tab_count,
            iterations,
            legacy_us,
            optimized_us,
            legacy_bytes,
            typed_bytes,
            c.toolbar_duplicate_skipped,
        );
    }
}

fn run_native_fixture_trial(mode: Mode, port: u16) -> Result<(projection::Counters, u128), String> {
    let temp = tempfile::Builder::new()
        .prefix("rustriva-proj-bench-")
        .tempdir()
        .map_err(|_| "tempdir".to_owned())?;
    let (icon, html) = branding()?;
    #[cfg(windows)]
    let mut events = {
        use tao::platform::windows::EventLoopBuilderExtWindows;
        EventLoopBuilder::<Message>::with_user_event()
            .with_any_thread(true)
            .build()
    };
    #[cfg(target_os = "macos")]
    let mut events = EventLoopBuilder::<Message>::with_user_event().build();
    let window = WindowBuilder::new()
        .with_title("Rustriva · Native A/B")
        .with_window_icon(Some(icon))
        .with_visible(false)
        .with_inner_size(LogicalSize::new(960, 640))
        .build(&events)
        .map_err(|_| "window".to_owned())?;
    let mut context = WebContext::new(Some(temp.path().join("WebView")));
    let route = Route {
        events: events.create_proxy(),
        generation: None,
    };
    let (toolbar_view, ready) = toolbar(&window, &mut context, &route, &html, Role::Check, true)?;
    let origin = format!("http://127.0.0.1:{port}");
    let mut host = Host {
        views: HashMap::new(),
        shortcuts: HashMap::new(),
        activation: Activation::default(),
        projection: std::cell::RefCell::new(projection::HostState::new(ready)),
        policy: Policy::default(),
        favorites_dialog: false,
        bookmark: None,
        toolbar: toolbar_view,
        context,
        window,
        proxy: route,
        role: Role::Check,
        window_id: 0,
        window_list: json!([]),
        intent: 0,
        persistence: "applied",
        profile: None,
        access: Access::Agent([origin.clone()].into()),
        session: Session::from_book(Book::default()),
        controller: Controller::default(),
        visible: None,
        secondary: None,
        features: DesktopFeatures::default(),
        desktop_dialog: false,
        #[cfg(target_os = "macos")]
        filter: None,
        disposable: true,
        imports: None,
        import_path: temp.path().join("Imports"),
        import_fixture: None,
        import_dialog: false,
    };
    host.set_projection_mode(mode);

    // Pre-populate 49 additional placeholders (50 logical tabs total) before Ready.
    for _ in 1..50 {
        host.session.add()?;
    }
    // Simulate a pre-ready projection call (as regular windows do on launch).
    host.render();

    #[derive(PartialEq, Eq)]
    enum Stage {
        WaitReady,
        WaitFirst,
        WaitSecond,
        WaitReturned,
        WaitPushState,
        WaitBurstSettled,
        Done,
    }
    let mut stage = Stage::WaitReady;
    let mut first_space = 0u32;
    let started = Instant::now();
    let deadline = started + Duration::from_secs(30);
    let mut outcome: Result<(), String> = Err("native A/B closed early".into());

    events.run_return(|event, _, control| {
        if matches!(control, ControlFlow::ExitWithCode(_)) {
            return;
        }
        if Instant::now() >= deadline {
            outcome = Err("native A/B timed out".into());
            *control = ControlFlow::Exit;
            return;
        }
        if let Event::UserEvent(msg) = event {
            match msg {
                Message::Shell(ref raw) if raw == "ready" && stage == Stage::WaitReady => {
                    host.render();
                    first_space = host.session.space().id;
                    if let Err(err) = host.action(Action::Navigate {
                        url: format!("{origin}/duplicate"),
                    }) {
                        outcome = Err(err);
                        *control = ControlFlow::Exit;
                        return;
                    }
                    stage = Stage::WaitFirst;
                }
                Message::Title(read, title) => {
                    let accepted = host.set_title(read, title.clone());
                    if accepted {
                        match stage {
                            Stage::WaitFirst if title == "Instance 1" => {
                                let step = host
                                    .action(Action::CreateWorkspace {
                                        name: "Duplicate".into(),
                                    })
                                    .and_then(|_| {
                                        host.action(Action::Navigate {
                                            url: format!("{origin}/duplicate"),
                                        })
                                    });
                                if let Err(err) = step {
                                    outcome = Err(err);
                                    *control = ControlFlow::Exit;
                                    return;
                                }
                                stage = Stage::WaitSecond;
                            }
                            Stage::WaitSecond if title == "Instance 2" => {
                                if let Err(err) =
                                    host.action(Action::SelectWorkspace { id: first_space })
                                {
                                    outcome = Err(err);
                                    *control = ControlFlow::Exit;
                                    return;
                                }
                                stage = Stage::WaitReturned;
                            }
                            Stage::WaitReturned if title == "Instance 1" => {
                                if let Err(err) = host.action(Action::Navigate {
                                    url: format!("{origin}/pushstate"),
                                }) {
                                    outcome = Err(err);
                                    *control = ControlFlow::Exit;
                                    return;
                                }
                                stage = Stage::WaitPushState;
                            }
                            Stage::WaitPushState if title == "Pushed route" => {
                                // ENG cross-review invariant: same-document history.pushState +
                                // title change must update list_tabs/session address immediately
                                // via the admitted coalesced TitleHint (no 450 ms poll or snapshot).
                                let expected = format!("{origin}/pushed-path");
                                if host.session.tab().address.as_deref() != Some(expected.as_str())
                                {
                                    outcome = Err(format!(
                                        "pushState address stale: {:?}",
                                        host.session.tab().address
                                    ));
                                    *control = ControlFlow::Exit;
                                    return;
                                }
                                if let Err(err) = host.action(Action::Navigate {
                                    url: format!("{origin}/burst"),
                                }) {
                                    outcome = Err(err);
                                    *control = ControlFlow::Exit;
                                    return;
                                }
                                stage = Stage::WaitBurstSettled;
                            }
                            Stage::WaitBurstSettled if title == "Burst settled" => {
                                stage = Stage::Done;
                                outcome = Ok(());
                                *control = ControlFlow::Exit;
                                return;
                            }
                            _ => {}
                        }
                    }
                }
                other => host.handle(other),
            }
        }
        *control = ControlFlow::WaitUntil(deadline);
    });

    let elapsed_ms = started.elapsed().as_millis();
    let counters = host.projection_counters();
    drop(host);
    super::privacy::remove(temp.path())?;
    outcome?;
    Ok((counters, elapsed_ms))
}

#[test]
#[ignore = "requires a native desktop WebView runtime"]
fn native_webview_baseline_vs_optimized_measurement() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_server = stop.clone();
    listener.set_nonblocking(true).unwrap();

    let server = std::thread::spawn(move || {
        let mut duplicates = 0u32;
        while !stop_server.load(Ordering::Relaxed) {
            let Ok((mut stream, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 2048];
            let Ok(read) = stream.read(&mut buf) else {
                continue;
            };
            let req = String::from_utf8_lossy(&buf[..read]);
            let path = req
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");
            let body = if path == "/duplicate" {
                duplicates += 1;
                let instance = ((duplicates - 1) % 2) + 1;
                format!(
                    "<!doctype html><meta charset='utf-8'><title>Instance {instance}</title><p>Dup {instance}</p>"
                )
            } else if path == "/pushstate" {
                "<!doctype html><meta charset='utf-8'><title>Before push</title><p>SPA</p><script>\
                 setTimeout(() => { history.pushState(null, '', '/pushed-path'); document.title = 'Pushed route'; }, 20);\
                 </script>"
                    .to_owned()
            } else if path == "/burst" {
                "<!doctype html><meta charset='utf-8'><title>Burst start</title><p>Burst</p><script>\
                 for (let i = 0; i < 200; i++) { document.title = 'Tick ' + i; }\
                 for (let i = 0; i < 50; i++) { document.title = 'Same title'; }\
                 setTimeout(() => { location.href = '/settled'; }, 40);\
                 </script>"
                    .to_owned()
            } else if path == "/settled" {
                "<!doctype html><meta charset='utf-8'><title>Burst settled</title><p>Done</p>"
                    .to_owned()
            } else {
                "<!doctype html><title>Empty</title>".to_owned()
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });

    let (base, base_ms) = run_native_fixture_trial(Mode::Baseline, port).unwrap();
    let (opt, opt_ms) = run_native_fixture_trial(Mode::Optimized, port).unwrap();
    stop.store(true, Ordering::Relaxed);
    let _ = server.join();

    eprintln!("NATIVE_AB baseline_ms={base_ms} {base:?}");
    eprintln!("NATIVE_AB optimized_ms={opt_ms} {opt:?}");

    assert!(opt.toolbar_deferred_before_ready >= 1);
    assert!(opt.toolbar_js_dispatched < base.toolbar_js_dispatched);
    assert!(opt.toolbar_js_bytes_dispatched < base.toolbar_js_bytes_dispatched);
    assert!(opt.location_reads < base.location_reads);
}
