use super::*;
use crate::{Group, Tab, TabLayout, WorkspaceLabel};

const TITLE: &str = "Private title canary";
const URL: &str = "https://example.test/portal?sensitive-canary";

fn link() -> Favorite {
    Favorite::Link {
        title: TITLE.into(),
        address: WebAddress::parse(URL).unwrap(),
    }
}

fn window() -> Window {
    let tab = Tab {
        title: TITLE.into(),
        address: WebAddress::parse(URL).unwrap(),
        pinned: false,
        group: Some(7),
    };
    Window {
        workspace: Some(WorkspaceLabel {
            name: "Study".into(),
            color: "teal".into(),
        }),
        layout: TabLayout {
            groups: vec![Group {
                id: 7,
                title: "Research".into(),
                color: "green".into(),
                collapsed: true,
            }],
            tabs: vec![
                Tab {
                    pinned: true,
                    group: None,
                    ..tab.clone()
                },
                tab,
            ],
            active_index: 0,
        },
    }
}

fn sample(batch: u128) -> ImportGraph {
    let tree = [
        Favorite::Folder {
            title: "Root".into(),
            children: vec![
                link(),
                Favorite::Folder {
                    title: "Empty".into(),
                    children: vec![],
                },
                link(),
            ],
        },
        link(),
    ];
    let skipped = vec![vec![0], vec![1, 1], vec![1, 2, 0], vec![1, 4], vec![3]];
    ImportGraph::map(batch, Some(&tree), Some(&[window(), window()]), skipped).unwrap()
}

#[test]
fn original_paths_include_excluded_siblings_and_excluded_only_children() {
    let graph = sample(1);
    let paths: Vec<_> = graph.favorites.iter().map(|f| f.path.clone()).collect();
    assert_eq!(
        paths,
        [vec![1], vec![1, 0], vec![1, 2], vec![1, 3], vec![2]]
    );
    for row in &graph.favorites[1..4] {
        assert_eq!(row.parent, Some(graph.favorites[0].id));
    }
    assert!(graph.favorites[2].url.is_none());
    assert!(graph.favorites[4].parent.is_none());
    assert_eq!(
        graph.counts(),
        Counts {
            folders: 2,
            favorites: 3,
            skipped_links: 5,
            layouts: 2,
            groups: 2,
            tabs: 4,
            pinned: 2,
        }
    );
    for invalid in [
        vec![vec![0, 0]],
        vec![vec![2]],
        vec![vec![0], vec![0]],
        vec![vec![]],
    ] {
        assert_eq!(
            ImportGraph::map(1, Some(&[link()]), None, invalid),
            Err(GraphError::Path)
        );
    }
}

#[test]
fn repeated_labels_urls_and_group_numbers_never_merge() {
    let graph = sample(u128::MAX);
    assert_eq!(graph, sample(u128::MAX));
    // Persisted v1 keys must survive compiler, architecture and build changes.
    assert_eq!(graph.favorites[0].id, 0xf37bfbd8_32e7607b_9ace1e95_2493d395);
    assert_eq!(graph.tabs[0].id, 0x4e17e1f0_e59ae10c_75f1a799_92782166);
    assert_eq!(
        graph,
        serde_json::from_slice(&serde_json::to_vec(&graph).unwrap()).unwrap()
    );
    let other = sample(5);
    let ids = |g: &ImportGraph| {
        g.favorites
            .iter()
            .map(|f| f.id)
            .chain(g.layouts.iter().map(|w| w.id))
            .chain(
                g.layouts
                    .iter()
                    .filter_map(|w| w.workspace.as_ref().map(|s| s.id)),
            )
            .chain(g.groups.iter().map(|g| g.id))
            .chain(g.tabs.iter().map(|t| t.id))
            .collect::<HashSet<_>>()
    };
    assert_eq!(ids(&graph).len(), 15);
    assert!(ids(&graph).is_disjoint(&ids(&other)));
    for (i, layout) in graph.layouts.iter().enumerate() {
        assert_eq!(layout.selected, graph.tabs[2 * i].id);
        assert_eq!(graph.tabs[2 * i + 1].group, Some(graph.groups[i].id));
        assert_eq!(graph.groups[i].source_id, 7);
        assert!(graph.groups[i].collapsed);
    }
    let bare = Window {
        workspace: None,
        ..window()
    };
    let regular = ImportGraph::map(34, None, Some(&[bare]), vec![]).unwrap();
    assert!(regular.layouts[0].workspace.is_none());
    assert!(regular.favorites.is_empty());
}

#[test]
fn reject_cross_window_links_and_mutated_saved_rows_on_decode() {
    let original = sample(18);
    let mutations: &[fn(&mut ImportGraph)] = &[
        |g| g.batch = 8,
        |g| g.tabs[1].id = g.tabs[0].id,
        |g| g.tabs[2].tab = 3,
        |g| g.tabs[1].group = g.tabs[3].group,
        |g| g.tabs[1].layout = g.layouts[1].id,
        |g| g.tabs[1].pinned = true,
        |g| g.tabs[1].url = "file:///synthetic".into(),
        |g| g.groups[1].window = 0,
        |g| g.layouts[0].selected = g.tabs[2].id,
        |g| g.layouts[1].workspace.as_mut().unwrap().name.clear(),
        |g| g.favorites[3].parent = Some(g.favorites[2].id),
        |g| g.favorites[3].url = Some("https://name:secret@example.test/".into()),
        |g| g.favorites[0].url = Some(URL.into()),
        |g| g.favorites[0].path[0] = usize::MAX,
        |g| g.favorites.swap(0, 1),
        |g| g.skipped.swap(0, 1),
        |g| g.skipped[1] = vec![1, 0],
        |g| g.skipped.push(vec![1, usize::MAX, 0]),
    ];
    for mutate in mutations {
        let mut graph = original.clone();
        mutate(&mut graph);
        assert!(graph.validate().is_err());
        assert!(
            serde_json::from_slice::<ImportGraph>(&serde_json::to_vec(&graph).unwrap()).is_err()
        );
    }
    // Missing nullable columns must not silently convert a link into a folder.
    let encoded = serde_json::to_string(&original.favorites[1]).unwrap();
    let truncated = encoded.replace(&format!(",\"url\":\"{URL}\""), "");
    assert!(serde_json::from_str::<ImportedFavorite>(&truncated).is_err());
}

#[test]
fn invalid_group_runs_and_pin_order_fail_at_mapping() {
    let invalid = |source: Window| ImportGraph::map(5, None, Some(&[source]), vec![]).unwrap_err();
    let mut w = window();
    w.layout.tabs.reverse();
    assert_eq!(invalid(w), GraphError::Tab);
    let mut w = window();
    let grouped = w.layout.tabs[1].clone();
    w.layout.tabs.push(Tab {
        group: None,
        ..grouped.clone()
    });
    w.layout.tabs.push(grouped);
    assert_eq!(invalid(w), GraphError::Group);
    let mut w = window();
    w.layout.groups.push(w.layout.groups[0].clone());
    assert_eq!(invalid(w), GraphError::Group);
    let mut w = window();
    w.layout.active_index = usize::MAX;
    assert_eq!(invalid(w), GraphError::Tab);
}

#[test]
fn field_depth_and_item_limits_fail_without_truncating_data() {
    let mut budget = Budget {
        nodes: 0,
        bytes: MAX_GRAPH_BYTES - size_of::<ImportedFavorite>() - size_of::<usize>() - 1,
    };
    budget.row::<ImportedFavorite>(1, &["x"]).unwrap();
    assert_eq!(budget.row::<Vec<usize>>(1, &[]), Err(GraphError::Limit));
    let mut tree = link();
    for _ in 0..MAX_FOLDERS {
        tree = Favorite::Folder {
            title: String::new(),
            children: vec![tree],
        };
    }
    let graph = ImportGraph::map(1, Some(std::slice::from_ref(&tree)), None, vec![]).unwrap();
    assert_eq!(graph.favorites.last().unwrap().path.len(), MAX_FOLDERS + 1);
    let excess = Favorite::Folder {
        title: String::new(),
        children: vec![tree],
    };
    assert_eq!(
        ImportGraph::map(1, Some(&[excess]), None, vec![]),
        Err(GraphError::Limit)
    );
    let mut w = window();
    w.layout.tabs[0].title = "é".repeat(MAX_FIELD_BYTES / 2);
    assert!(ImportGraph::map(1, None, Some(&[w.clone()]), vec![]).is_ok());
    w.layout.tabs[0].title.push('x');
    assert_eq!(
        ImportGraph::map(1, None, Some(&[w]), vec![]),
        Err(GraphError::Limit)
    );
    assert_eq!(
        ImportGraph::map(1, Some(&[]), None, vec![vec![]; MAX_NODES + 1]),
        Err(GraphError::Limit)
    );
    assert_eq!(
        ImportGraph::map(1, None, None, vec![]),
        Err(GraphError::MissingInput)
    );
    assert_eq!(
        ImportGraph::map(0, Some(&[link()]), None, vec![]),
        Err(GraphError::Identity)
    );
}

#[test]
fn edits_keep_occurrence_identity_and_diagnostics_hide_content() {
    let mut graph = sample(8);
    let original = graph.clone();
    let id = graph.favorites[1].id;
    assert_eq!(graph.rename(id, " ".into()), Err(GraphError::Rename));
    assert_eq!(graph.rename(0, "Test".into()), Err(GraphError::Rename));
    assert_eq!(graph, original);
    graph.rename(id, "Edited".into()).unwrap();
    assert_eq!(graph.favorites[1].id, id);
    assert_eq!(graph.favorites[1].title, "Edited");
    assert_eq!(graph.favorites[3].title, TITLE);
    assert_eq!(graph.counts(), original.counts());
    let diagnostic = format!("{graph:?}");
    for sensitive in [TITLE, URL, "Edited", "Research", "Study"] {
        assert!(!diagnostic.contains(sensitive));
    }
}
