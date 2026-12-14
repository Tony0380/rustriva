//! Self-contained hidden checks. The seeding process writes only inside a
//! fresh empty temporary directory and never receives a profile path.
use super::*;
use std::{
    io::{self, Write},
    process::{Command, Stdio},
};

pub(super) enum Scenario {
    Regular,
    Seed(u16),
    Restore {
        port: u16,
        restore: Duration,
        started: Instant,
        seen: HashSet<u32>,
        late: bool,
        projection: Option<Duration>,
    },
    Open {
        port: u16,
        approved: bool,
        opened: bool,
        document: bool,
    },
}

fn scratch() -> Result<TempDir> {
    tempfile::Builder::new()
        .prefix("rustriva-recovery-")
        .tempdir()
        .map_err(|_| FAILED.into())
}

pub(in crate::host) fn run(port: u16) -> Result {
    let dir = scratch()?;
    // Terminate the seeding process without destructors at a known committed
    // checkpoint. The separate DATA tests crash inside the SQLite transaction.
    let output = Command::new(std::env::current_exe().map_err(|_| FAILED)?)
        .args(["--check-recovery-seed", &port.to_string()])
        .current_dir(dir.path())
        .stdin(Stdio::null())
        .output()
        .map_err(|_| FAILED)?;
    if output.status.code() != Some(73) || output.stdout != b"COMMITTED\n" {
        privacy::remove(dir.path())?;
        return Err("The synthetic writer did not reach its checkpoint.".into());
    }
    let mut test = Scenario::Restore {
        port,
        restore: Duration::ZERO,
        started: Instant::now(),
        seen: HashSet::new(),
        late: false,
        projection: None,
    };
    let result = super::run(dir.path().to_owned(), 1, &mut test);
    privacy::remove(dir.path())?;
    result?;
    test.finish()
}

pub(in crate::host) fn seed(port: u16) -> Result {
    let dir = std::env::current_dir().map_err(|_| FAILED)?;
    let canonical = dir.canonicalize().map_err(|_| FAILED)?;
    if canonical.parent()
        != Some(
            std::env::temp_dir()
                .canonicalize()
                .map_err(|_| FAILED)?
                .as_path(),
        )
        || !dir
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("rustriva-recovery-"))
        || dir.read_dir().map_err(|_| FAILED)?.next().is_some()
    {
        return Err(FAILED.into());
    }
    super::run(dir, 1, &mut Scenario::Seed(port))
}

pub(in crate::host) fn open(port: u16) -> Result {
    let dir = scratch()?;
    let mut test = Scenario::Open {
        port,
        approved: false,
        opened: false,
        document: false,
    };
    let result = super::run(dir.path().to_owned(), 1, &mut test);
    privacy::remove(dir.path())?;
    result?;
    test.finish()?;
    println!("PASS: one confirmed isolated item, source unchanged");
    Ok(())
}

impl Scenario {
    pub(super) fn port(&self) -> Option<u16> {
        match self {
            Self::Regular => None,
            Self::Seed(p) | Self::Restore { port: p, .. } | Self::Open { port: p, .. } => Some(*p),
        }
    }
    pub(super) fn import_port(&self) -> Option<u16> {
        if let Self::Open { port, .. } = self {
            Some(*port)
        } else {
            None
        }
    }
    pub(super) fn recovered(&mut self, elapsed: Duration) {
        if let Self::Restore {
            restore, started, ..
        } = self
        {
            *restore = elapsed;
            *started = Instant::now();
        }
    }
    pub(super) fn finish(self) -> Result {
        match self {
            Self::Regular => Ok(()),
            Self::Open {
                approved: true,
                opened: true,
                document: true,
                ..
            } => Ok(()),
            Self::Restore {
                restore,
                projection: Some(elapsed),
                late: true,
                ..
            } => {
                println!(
                    "PASS: recovery {}",
                    json!({"windows":2,"tabs":5,"loaded":0,
                    "restore_us":restore.as_micros().max(1),"project_us":elapsed.as_micros().max(1),
                    "late_rejected":true,"cleanup":true})
                );
                Ok(())
            }
            _ => Err("Desktop check closed before verification.".into()),
        }
    }

    pub(super) fn intercept(
        &mut self,
        b: &mut Browser,
        target: &Target,
        key: u64,
        event: &Message,
    ) -> Result<Option<bool>> {
        let text = match event {
            Message::Shell(raw) => raw.as_str(),
            _ => "",
        };
        match self {
            Self::Regular => {}
            Self::Seed(port) if text == "ready" => {
                populate(b, target, key, *port)?;
                println!("COMMITTED");
                io::stdout().flush().map_err(|_| FAILED)?;
                std::process::exit(73)
            }
            Self::Restore {
                port,
                started,
                projection,
                seen,
                late,
                ..
            } => {
                if text == "ready" {
                    let h = b.host_mut(key)?;
                    h.render();
                    let id = h.window_id;
                    let address = json!(format!("http://127.0.0.1:{port}/same"));
                    let js = format!(
                        r#"(() => {{
                        const w = document.getElementById('windows').dataset;
                        const actual = [...document.querySelectorAll('#tabs .choose')].map(t=>t.id).join(',');
                        const ok = w.windowId === '{id}' && w.persistence === 'applied'
                            && actual === ({id} === 1 ? 'tab-2,tab-3,tab-5' : 'tab-2,tab-3')
                            && document.querySelector('#tabs .active .choose')?.id === ({id} === 1 ? 'tab-5' : 'tab-3')
                            && document.querySelector('#tabs .pinned #tab-2')
                            && document.getElementById('address').value === {address};
                        window.ipc.postMessage(ok ? 'projected' : 'projection-error');
                    }})()"#
                    );
                    h.toolbar.evaluate_script(&js).map_err(|_| FAILED)?;
                    return Ok(Some(false));
                }
                if text == "projection-error" {
                    return Err("Restored toolbar readback failed.".into());
                }
                if text == "projected" && seen.insert(b.hosts[&key].window_id) && seen.len() == 2 {
                    verify(b, *port)?;
                    *projection = Some(started.elapsed());
                    let a = b.key(1, 1).ok_or(FAILED)?;
                    let first = b.host_mut(a)?;
                    let delayed = first.controller.read_title(first.session.tab().id);
                    let stale_move =
                        format!("{}:{}:window-move:2", first.intent, first.session.tab().id);
                    b.shell(target, a, "window-focus:2")?;
                    let second = b.key(1, 2).ok_or(FAILED)?;
                    b.shell(target, second, "window-focus:1")?;
                    b.received(target, a, &stale_move)?;
                    *late = !b.host_mut(a)?.set_title(delayed, "Late".to_owned());
                    verify(b, *port)?;
                    return Ok(Some(true));
                }
                if text == "projected" {
                    return Ok(Some(false));
                }
            }
            Self::Open {
                port,
                approved,
                opened,
                document,
            } => {
                let h = b.host_mut(key)?;
                if h.role == Role::Regular(1) {
                    if text == "ready" {
                        h.render();
                        h.toolbar
                            .evaluate_script(include_str!("../../check-open.js"))
                            .map_err(|_| FAILED)?;
                        return Ok(Some(false));
                    }
                    if text == "reviewed" && !*approved && h.import_dialog {
                        if !h.views.is_empty() || h.session.book() != Book::default() {
                            return Err(FAILED.into());
                        }
                        println!("READY: reviewed");
                        io::stdout().flush().map_err(|_| FAILED)?;
                        let mut line = String::new();
                        io::stdin().read_line(&mut line).map_err(|_| FAILED)?;
                        if line.trim() != "confirm" {
                            return Err(FAILED.into());
                        }
                        *approved = true;
                        h.toolbar
                            .evaluate_script("document.getElementById('import-action').click()")
                            .map_err(|_| FAILED)?;
                        return Ok(Some(false));
                    }
                    if text == "open-error" {
                        return Err("Imported item review failed.".into());
                    }
                    if text == "open-ok" {
                        *opened = true;
                        if h.session.book() != Book::default() || !h.views.is_empty() {
                            return Err(FAILED.into());
                        }
                        return Ok(Some(*document));
                    }
                    if let Message::OpenImport(url) = event
                        && (!*approved || url != &format!("http://127.0.0.1:{port}/lectures"))
                    {
                        return Err("Unexpected imported destination.".into());
                    }
                } else if h.role == Role::Isolated
                    && let Message::Title(read, title) = event
                    && title == "Opened fixture"
                    && h.controller.accept_title(h.session.tab().id, read)
                {
                    if !*approved || !h.disposable || h.views.len() != 1 || h.role.profile().is_ok()
                    {
                        return Err(FAILED.into());
                    }
                    *document = true;
                    return Ok(Some(*opened));
                }
            }
            _ => {}
        }
        Ok(None)
    }
}

fn populate(b: &mut Browser, t: &Target, a: u64, port: u16) -> Result {
    for command in [
        r#"{"set_pinned":{"id":2,"pinned":true}}"#,
        r#""new_tab""#,
        r#"{"group_tab":{"id":3,"name":"Study","color":"green"}}"#,
        r#""new_tab""#,
        r#""new_tab""#,
        "window-new",
    ] {
        b.shell(t, a, command)?;
    }
    let second = b.key(1, 2).ok_or(FAILED)?;
    b.shell(t, second, r#"{"set_pinned":{"id":2,"pinned":true}}"#)?;
    let old_move = format!(
        "{}:{}:window-move:2",
        b.hosts[&a].intent,
        b.hosts[&a].session.tab().id
    );
    b.received(t, a, &old_move)?;
    // A duplicated IPC must not move the newly selected neighbour too.
    b.received(t, a, &old_move)?;
    for k in [a, second] {
        let h = b.host_mut(k)?;
        for space in &mut h.session.spaces {
            for tab in &mut space.tabs {
                tab.address = Some(format!("http://127.0.0.1:{port}/same"));
            }
        }
        b.save(k)?;
    }
    b.shell(t, second, "window-focus:1")?;
    verify(b, port)
}

fn verify(b: &Browser, port: u16) -> Result {
    let c = &b.profiles[&1].control;
    let [(1, a), (2, z)] = c.windows() else {
        return Err("Invalid window order.".into());
    };
    let first = &a.layouts[a.active];
    let last = &z.layouts[z.active];
    let url = format!("http://127.0.0.1:{port}/same");
    if a.layouts.len() != 1
        || z.layouts.len() != 1
        || c.active() != 1
        || c.state() != "applied"
        || b.hosts.len() != 2
        || first.selected != 2
        || last.selected != 1
        || first.tabs.iter().map(|t| t.id).ne([2, 3, 5])
        || last.tabs.iter().map(|t| t.id).ne([2, 3])
        || first.groups.len() != 1
        || first.groups[0].name != "Study"
        || first.groups[0].color != "green"
        || first.tabs[1].group != Some(4)
        || !first.tabs[0].pinned
        || !last.tabs[0].pinned
        || first
            .tabs
            .iter()
            .chain(&last.tabs)
            .any(|t| t.address.as_ref() != Some(&url))
        || b.hosts.values().any(|h| {
            !h.views.is_empty()
                || !c
                    .windows()
                    .iter()
                    .any(|(id, book)| *id == h.window_id && *book == h.session.book())
        })
    {
        return Err("Saved and projected windows differ.".into());
    }
    Ok(())
}
