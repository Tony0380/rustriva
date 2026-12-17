//! Full graph witness for the two-window desktop restart fixture.
use super::*;
use crate::saved::{Group, Layout, SavedTab};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};

pub(super) const WITNESS_REQUEST: &str = "RUSTRIVA_DESKTOP_RESTART_WITNESS";
pub(super) const WITNESS_FILE: &str = "desktop-restart.sha256";

fn expected_layouts(port: u16) -> (Layout, [Layout; 2]) {
    let url = format!("http://127.0.0.1:{port}/favorite");
    let personal = Layout {
        id: 1,
        name: "Personal".into(),
        selected: 0,
        tabs: vec![SavedTab::plain(2, None)],
        groups: Vec::new(),
    };
    let original = Layout {
        selected: 2,
        tabs: vec![
            SavedTab::plain(2, None),
            SavedTab::plain(3, Some(url.clone())),
            SavedTab::plain(4, Some(url)),
        ],
        ..personal.clone()
    };
    // The destination owns new workspace, group and tab IDs after its
    // untouched Personal workspace. The source group and tab IDs do not travel.
    let studio = Layout {
        id: 3,
        name: "Studio".into(),
        selected: 45,
        tabs: (5..=50)
            .map(|id| SavedTab {
                id,
                address: None,
                pinned: id == 5,
                group: (id == 6).then_some(4),
            })
            .collect(),
        groups: vec![Group {
            id: 4,
            name: "Study".into(),
            color: "green".into(),
            collapsed: false,
        }],
    };
    (original, [personal, studio])
}

pub(super) fn verify_seed(active: u32, windows: &[(u32, Book)], port: u16) -> Result {
    let [(1, source), (2, destination)] = windows else {
        return Err("Desktop seed windows changed.".into());
    };
    let (original, moved) = expected_layouts(port);
    if active != 2
        || source.active != 0
        || source.layouts != [original]
        || destination.active != 1
        || destination.layouts != moved
    {
        return Err("Desktop seed workspace order or metadata changed.".into());
    }
    Ok(())
}

fn fingerprint(revision: u64, active: u32, windows: &[(u32, Book)]) -> Result<[u8; 32]> {
    let graph = serde_json::to_vec(&(revision, active, windows)).map_err(|_| FAILED)?;
    Ok(Sha256::digest(graph).into())
}

pub(super) fn write_witness(path: &Path, control: &Desktop) -> Result {
    let witness = fingerprint(control.revision(), control.active(), control.windows())?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|_| FAILED)?;
    file.write_all(&witness).map_err(|_| FAILED.into())
}

pub(super) fn read_witness(path: &Path) -> Result<[u8; 32]> {
    // Restrict the witness to a single digest in the caller's fixture directory.
    let file = File::open(path).map_err(|_| FAILED)?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(file, 33), &mut bytes)
        .map_err(|_| FAILED)?;
    bytes.try_into().map_err(|_| FAILED.into())
}

pub(super) fn verify(browser: &Browser, expected: &[u8; 32]) -> Result {
    let control = &browser.profiles[&2].control;
    let saved = control.windows();
    if control.state() != "applied"
        || &fingerprint(control.revision(), control.active(), saved)? != expected
    {
        return Err("Reopened desktop graph differs from its seed.".into());
    }
    if browser.hosts.len() != saved.len()
        || saved.iter().any(|(id, book)| {
            let Some(host) = browser.key(2, *id).map(|key| &browser.hosts[&key]) else {
                return true;
            };
            host.session.book() != *book || !host.views.is_empty()
        })
    {
        return Err("Reopened native windows differ from the saved graph.".into());
    }
    Ok(())
}

pub(super) fn projection_script(control: &Desktop, id: u32) -> Result<String> {
    let windows = control.windows();
    let (_, book) = windows
        .iter()
        .find(|(window, _)| *window == id)
        .ok_or(FAILED)?;
    let layout = &book.layouts[book.active];
    let selected = &layout.tabs[layout.selected];
    let spaces: Vec<_> = book
        .layouts
        .iter()
        .map(|space| json!([space.id, space.name]))
        .collect();
    let tabs: Vec<_> = layout
        .tabs
        .iter()
        .map(|tab| json!([tab.id, tab.address, tab.pinned, tab.group]))
        .collect();
    let groups: Vec<_> = layout
        .groups
        .iter()
        .map(|group| json!([group.id, group.name, group.color, group.collapsed]))
        .collect();
    let visible: Vec<_> = layout
        .tabs
        .iter()
        .filter_map(|tab| {
            let group = layout
                .groups
                .iter()
                .find(|group| Some(group.id) == tab.group);
            (!group.is_some_and(|group| group.collapsed)).then(|| {
                json!([
                    format!("tab-{}", tab.id),
                    tab.pinned,
                    group.map(|group| &group.color)
                ])
            })
        })
        .collect();
    let window_choices: Vec<_> = windows
        .iter()
        .map(|(id, book)| {
            json!([
                id,
                *id == control.active(),
                false,
                book.layouts[book.active].id
            ])
        })
        .collect();
    let expected = json!({
        "id": id, "workspace": layout.id, "workspaceName": layout.name,
        "spaces": spaces, "windows": window_choices,
        "tabs": tabs, "groups": groups, "visible": visible,
        "selected": selected.id, "address": selected.address.as_deref().unwrap_or(""),
    });
    Ok(format!(
        r#"(() => {{
        const expected = {expected};
        const equal = (actual, wanted) => JSON.stringify(actual) === JSON.stringify(wanted);
        const rows = [...document.querySelectorAll('#tabs .choose')];
        const choices = document.querySelectorAll('#favorite-list .favorite-open');
        const tabs = state.tabs.map(t => [t.id, t.address, t.pinned, t.group]);
        const groups = state.groups.map(g => [g.id, g.name, g.color, g.collapsed]);
        const domGroups = [...document.querySelectorAll('#tabs .group .toggle')].map(toggle => [
            toggle.id, toggle.textContent, toggle.parentElement.dataset.color,
            toggle.getAttribute('aria-expanded'),
        ]);
        const visible = rows.map(tab => [tab.id, tab.parentElement.classList.contains('pinned'),
                                        tab.parentElement.dataset.color ?? null]);
        const windows = state.windows.map(w => [w.id, w.active, w.closed, w.workspace]);
        const picker = document.getElementById('workspaces');
        const spaces = [...picker.querySelectorAll(':scope > option')].map(o => [Number(o.value), o.textContent]);
        const picked = 'tab-' + expected.selected;
        const ok = state.profile === 2 && state.regular && !state.live && state.windowId === expected.id
            && state.persistence === 'applied' && equal(windows, expected.windows)
            && state.space === expected.workspace && Number(picker.value) === expected.workspace
            && document.getElementById('space-name').textContent === expected.workspaceName
            && equal(spaces, expected.spaces) && equal(state.spaces.map(w => [w.id, w.name]), expected.spaces)
            && equal(tabs, expected.tabs) && equal(groups, expected.groups) && equal(visible, expected.visible)
            && equal(domGroups, expected.groups.map(([id, name, color, collapsed]) => [
                  'group-' + id, name, color, String(!collapsed)]))
            && state.active === expected.selected
            && equal(rows.filter(tab => tab.getAttribute('aria-pressed') === 'true').map(tab => tab.id), [picked])
            && document.querySelector('#tabs .active .choose')?.id === picked
            && document.getElementById('url').value === expected.address
            && document.getElementById('favorites-dialog').open && choices.length === 1
            && document.querySelector('#favorite-list bdi')?.textContent === 'Synthetic favorite';
        window.ipc.postMessage(ok ? 'resumed' : 'resume-error');
    }})()"#
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_rejects_graph_changes_including_ones_hidden_by_tab_counts() {
        let port = 48100;
        let (original, moved) = expected_layouts(port);
        let original = Book {
            issued: 9,
            layouts: vec![original],
            ..Book::default()
        };
        let moved = Book {
            issued: 50,
            active: 1,
            layouts: Vec::from(moved),
            ..Book::default()
        };
        let saved = vec![(1, original), (2, moved)];
        let witness = fingerprint(3, 2, &saved).unwrap();
        assert!(verify_seed(2, &saved, port).is_ok());
        for change in 0..7 {
            let mut changed = saved.clone();
            match change {
                0 => {
                    let layout = &mut changed[0].1.layouts[0];
                    assert_eq!(layout.tabs[1].address, layout.tabs[2].address);
                    layout.tabs.swap(1, 2);
                    // The old gate still saw the last position and two distinct IDs.
                    assert_eq!(layout.tabs.len(), 3);
                    assert_eq!(layout.selected, 2);
                    assert_ne!(layout.tabs[1].id, layout.tabs[2].id);
                }
                1 => {
                    changed[1].1.layouts.remove(0);
                    changed[1].1.active = 0;
                }
                2 => changed[1].1.layouts[0].name.push('!'),
                3 => changed[1].1.layouts[1].selected = 44,
                4 => changed[1].1.layouts[1].tabs[0].pinned = false,
                5 => changed[1].1.layouts[1].groups[0].color = "red".into(),
                _ => {
                    let layout = &mut changed[1].1.layouts[1];
                    layout.tabs.swap(44, 45);
                    assert_eq!(layout.selected, 45);
                    assert_ne!(layout.tabs[layout.selected].id, 50);
                }
            }
            assert!(verify_seed(2, &changed, port).is_err());
            assert_ne!(fingerprint(3, 2, &changed).unwrap(), witness);
        }
    }
}
