//! Self-contained checks. The AppKit focus test uses a visible fixture window. The seeding process writes only inside a
//! fresh empty temporary directory and never receives a profile path.
use super::*;
use crate::options::RecoveryCheck;
use std::{
    io::{self, Write},
    process::{Command, Stdio},
};

mod content;
#[cfg(target_os = "macos")]
mod focus;
mod modes;
mod restart;
mod startup;
mod workspaces;

pub(super) use content::search_target;
pub(in crate::host) use {content::daily_content, modes::daily_modes, workspaces::live_workspaces};

const DESKTOP_STAGES: [&str; 5] = ["favorites", "about", "update-fixture", "settings", "tabs"];
const DESKTOP_FAILURE: &str = "Desktop toolbar check failed.";

fn desktop_assertion(raw: &str) -> Option<u8> {
    raw.parse().ok().filter(|id| (0..=91).contains(id))
}

pub(super) enum Scenario {
    Regular {
        policy: Policy,
        external: Option<String>,
    },
    Desktop {
        port: u16,
        started: bool,
        ready: bool,
        done: bool,
        stage: Option<&'static str>,
        witness: Option<PathBuf>,
        #[cfg(target_os = "macos")]
        focus: focus::Probe,
    },
    DailyModes {
        port: u16,
        policy: Policy,
        probe: modes::Probe,
    },
    DailyContent(content::Probe),
    LiveWorkspaces(workspaces::Probe),
    Surfaces {
        port: u16,
        started: bool,
        projected: bool,
        done: bool,
    },
    Restart {
        port: u16,
        witness: [u8; 32],
        seen: HashSet<u32>,
    },
    Seed(u16),
    Restore {
        port: u16,
        restore: Duration,
        started: Instant,
        seen: HashSet<u32>,
        late: bool,
        projection: Option<Duration>,
    },
    Startup(Box<startup::Probe>),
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

pub(in crate::host) fn run(check: RecoveryCheck) -> Result {
    match check {
        RecoveryCheck::Restore(port) => restore(port),
        RecoveryCheck::Startup => startup::run(),
        RecoveryCheck::StartupStage {
            port,
            language,
            stage,
        } => startup::run_stage(port, language, stage),
    }
}

fn restore(port: u16) -> Result {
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

fn checked_seed_dir() -> Result<PathBuf> {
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
    Ok(dir)
}
pub(in crate::host) fn seed(port: u16) -> Result {
    super::run(checked_seed_dir()?, 1, &mut Scenario::Seed(port))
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

pub(in crate::host) fn surfaces(port: u16) -> Result {
    let dir = scratch()?;
    let mut test = Scenario::Surfaces {
        port,
        started: false,
        projected: false,
        done: false,
    };
    let result = super::run(dir.path().to_owned(), 1, &mut test);
    privacy::remove(dir.path())?;
    result?;
    test.finish()?;
    println!("PASS: two native panes, vertical tabs, reader, history open and confirmed clear");
    Ok(())
}

fn verify_panes(host: &Host) -> Result {
    let expected = crate::desktop_features::content_geometry(
        host.window
            .inner_size()
            .to_logical::<u32>(host.window.scale_factor())
            .width,
        true,
        true,
    );
    let (x, width) = expected.secondary.ok_or(FAILED)?;
    let primary = host
        .visible
        .and_then(|id| host.views.get(&id))
        .ok_or(FAILED)?;
    let secondary = host
        .secondary
        .and_then(|id| host.views.get(&id))
        .ok_or(FAILED)?;
    let scale = host.window.scale_factor();
    for (view, x, width) in [
        (primary, expected.x, expected.primary_width),
        (secondary, x, width),
    ] {
        let rect = view.bounds().map_err(|_| FAILED)?;
        let position = rect.position.to_logical::<u32>(scale);
        let size = rect.size.to_logical::<u32>(scale);
        if position.x.abs_diff(x) > 1
            || position.y.abs_diff(BAR) > 1
            || size.width.abs_diff(width) > 1
        {
            return Err("The native panes did not match the requested layout.".into());
        }
    }
    if std::ptr::eq(primary, secondary) || primary.url().ok() != secondary.url().ok() {
        return Err("The native panes did not preserve the duplicate address.".into());
    }
    Ok(())
}

impl Scenario {
    pub(super) fn deadline_error(&self) -> String {
        let stage = match self {
            Self::Desktop { ready: false, .. } => "toolbar-ready",
            Self::Desktop { started: false, .. } => "first-title",
            Self::Desktop { stage, .. } => stage.unwrap_or("start-controls"),
            Self::Restart { .. } => "restore",
            Self::Startup(probe) => return probe.deadline_error(),
            Self::LiveWorkspaces(probe) => return probe.deadline_error(),
            _ => "fixture",
        };
        format!("Desktop verification timed out. stage={stage}")
    }

    pub(super) fn policy(&self) -> Policy {
        match self {
            Self::Regular { policy, .. } | Self::DailyModes { policy, .. } => *policy,
            _ => Policy::default(),
        }
    }
    pub(super) fn startup(&self) -> Option<String> {
        match self {
            Self::Regular { external, .. } => external.clone(),
            Self::Desktop { port, .. } => Some(format!("http://127.0.0.1:{port}/favorite")),
            Self::DailyContent(probe) => {
                Some(format!("http://127.0.0.1:{}/daily-content", probe.port))
            }
            Self::Surfaces { port, .. } => {
                Some(format!("http://127.0.0.1:{port}/article?sample=1#heading"))
            }
            _ => None,
        }
    }
    pub(super) fn port(&self) -> Option<u16> {
        match self {
            Self::Regular { .. } => None,
            Self::Restart { port: p, .. }
            | Self::Desktop { port: p, .. }
            | Self::DailyModes { port: p, .. }
            | Self::Surfaces { port: p, .. }
            | Self::Seed(p)
            | Self::Restore { port: p, .. }
            | Self::Open { port: p, .. } => Some(*p),
            Self::Startup(probe) => Some(probe.port),
            Self::DailyContent(probe) => Some(probe.port),
            Self::LiveWorkspaces(probe) => Some(probe.port),
        }
    }
    pub(super) fn search_port(&self) -> Option<u16> {
        match self {
            Self::DailyContent(probe) => Some(probe.port),
            _ => None,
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
            Self::Restart { seen, .. } if seen.len() == 2 => Ok(()),
            Self::Regular { .. } | Self::Desktop { done: true, .. } => Ok(()),
            Self::DailyModes { probe, .. } if probe.done() => Ok(()),
            Self::DailyContent(probe) if probe.done() => Ok(()),
            Self::LiveWorkspaces(probe) if probe.done() => Ok(()),
            Self::Startup(probe) => probe.finish(),
            Self::Surfaces {
                projected: true,
                done: true,
                ..
            } => Ok(()),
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
            Self::Regular { .. } => {}
            Self::DailyModes { probe, .. } => return probe.step(b, target, key, text),
            Self::DailyContent(probe) => return probe.step(b, key, event, text),
            Self::LiveWorkspaces(probe) => return probe.step(b, target, key, text),
            Self::Startup(probe) => return probe.intercept(b, key, text),
            Self::Surfaces {
                started,
                projected,
                done,
                ..
            } => {
                let host = b.host_mut(key)?;
                if text == "ready" && !*started {
                    *started = true;
                    host.send_state()?;
                    host.toolbar
                        .evaluate_script(include_str!("../../check-surfaces.js"))
                        .map_err(|_| FAILED)?;
                    return Ok(Some(false));
                }
                if text == "surfaces-project" {
                    verify_panes(host)?;
                    *projected = true;
                    host.toolbar
                        .evaluate_script("window.surfacesProjected = true")
                        .map_err(|_| FAILED)?;
                    return Ok(Some(false));
                }
                if text == "surfaces-ok" && *projected {
                    if host.desktop_dialog || !host.features.vertical || host.secondary.is_some() {
                        return Err(FAILED.into());
                    }
                    *done = true;
                    return Ok(Some(true));
                }
                if let Some(stage) = text.strip_prefix("surfaces-failed:") {
                    return Err(match stage {
                        "start" => "The reader fixture did not load.",
                        "split" => "The split check did not reach both panes.",
                        "reader" => "The reader projection did not match the fixture.",
                        "history" => "The history projection did not match the fixture.",
                        "clear" => "The clear-history confirmation check failed.",
                        _ => FAILED,
                    }
                    .into());
                }
            }
            Self::Restart { witness, seen, .. } => {
                if text == "ready" {
                    restart::verify(b, witness)?;
                    let h = b.host_mut(key)?;
                    h.send_state()?;
                    b.shell(target, key, "favorites")?;
                    let id = b.hosts[&key].window_id;
                    let control = &b.profiles[&2].control;
                    let script = restart::projection_script(control, id)?;
                    let h = b.host_mut(key)?;
                    h.toolbar.evaluate_script(&script).map_err(|_| FAILED)?;
                    return Ok(Some(false));
                }
                if text == "resume-error" {
                    return Err("Reopened desktop toolbar mismatch.".into());
                }
                if text == "resumed" {
                    restart::verify(b, witness)?;
                    seen.insert(b.hosts[&key].window_id);
                    return Ok(Some(seen.len() == 2));
                }
            }
            Self::Desktop {
                started,
                ready,
                done,
                stage,
                witness,
                #[cfg(target_os = "macos")]
                focus,
                ..
            } => {
                if *started && let Some(next) = text.strip_prefix("desktop-step:") {
                    *stage = DESKTOP_STAGES
                        .into_iter()
                        .find(|candidate| *candidate == next);
                    if stage.is_none() {
                        return Err(FAILED.into());
                    }
                    return Ok(Some(false));
                }
                if *started
                    && let Some(id) = text
                        .strip_prefix("desktop-error:")
                        .and_then(desktop_assertion)
                {
                    let stage = stage.unwrap_or("start-controls");
                    return Err(format!("{DESKTOP_FAILURE} stage={stage} assertion={id}"));
                }
                if text == "desktop-ok" && *started {
                    verify_desktop(b, target, key)?;
                    if let Some(path) = witness {
                        restart::write_witness(path, &b.profiles[&2].control)
                            .map_err(|_| "Desktop fixture failed. stage=witness-write")?;
                    }
                    *done = true;
                    return Ok(Some(true));
                }
                if text == "updates-fixture" && *started {
                    let host = b.host_mut(key)?;
                    if host.role != Role::Regular(2) || host.about_open {
                        return Err(FAILED.into());
                    }
                    b.updates.enable_fixture()?;
                    b.host_mut(key)?
                        .toolbar
                        .evaluate_script("window.updatesFixtureReady = true")
                        .map_err(|_| FAILED)?;
                    return Ok(Some(false));
                }
                let h = b.host_mut(key)?;
                if text == "ready" {
                    // This synthetic desktop scenario observes a real visible
                    // page. Native media requests can stall in hidden views.
                    h.window.set_visible(true);
                    #[cfg(target_os = "macos")]
                    h.window.set_focus();
                    *ready = true;
                    h.send_state()?;
                }
                if !*started {
                    if let Message::Title(read, title) = event
                        && title == "Synthetic favorite"
                    {
                        h.set_title(read.clone(), title.clone());
                    }
                    if *ready && h.session.tab().title == "Synthetic favorite" {
                        *started = true;
                        h.send_state()?;
                        #[cfg(windows)]
                        check_controls(h)?;
                        #[cfg(target_os = "macos")]
                        focus.begin(h)?;
                        return Ok(Some(false));
                    }
                }
                #[cfg(target_os = "macos")]
                if *started && focus.step(h, event, text)? {
                    return Ok(Some(false));
                }
            }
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

fn check_controls(h: &Host) -> Result {
    h.toolbar
        .evaluate_script(include_str!("../../check-desktop.js"))
        .map_err(|_| FAILED.into())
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
pub(in crate::host) fn desktop_seed(port: u16) -> Result {
    let root = checked_seed_dir()?;
    // The restart parent opts in inside its fresh scratch root. Standalone
    // seeding, including rollback, retains the existing output and files.
    let witness = (std::env::var(restart::WITNESS_REQUEST).as_deref() == Ok("1"))
        .then(|| root.join(restart::WITNESS_FILE));
    let first = root.join("Preview-0.2");
    let mut test = Scenario::Desktop {
        port,
        ready: false,
        started: false,
        done: false,
        stage: None,
        witness,
        #[cfg(target_os = "macos")]
        focus: focus::Probe::default(),
    };
    super::run(first, 2, &mut test)?;
    test.finish()?;
    println!("DESKTOP SAVED");
    Ok(())
}

pub(in crate::host) fn desktop(port: u16) -> Result {
    let dir = scratch().map_err(|_| "Desktop fixture failed. stage=setup")?;
    let result = desktop_roundtrip(dir.path(), port);
    let cleanup = privacy::remove(dir.path());
    result?;
    cleanup.map_err(|_| "Desktop fixture failed. stage=cleanup")?;
    println!(
        "PASS: profile 2, two explicit opens, favorites, two windows, moved workspace, 50 tabs and restart"
    );
    Ok(())
}

fn desktop_roundtrip(dir: &Path, port: u16) -> Result {
    let executable =
        std::env::current_exe().map_err(|_| "Desktop fixture failed. stage=seed-executable")?;
    let seed = Command::new(executable)
        .args(["--check-desktop-seed", &port.to_string()])
        .env(restart::WITNESS_REQUEST, "1")
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| "Desktop fixture failed. stage=seed-launch")?;
    let output = seed
        .wait_with_output()
        .map_err(|_| "Desktop fixture failed. stage=seed-collect")?;
    if !output.status.success() || output.stdout != b"DESKTOP SAVED\n" {
        if output.status.success() {
            return Err("Desktop fixture failed. stage=seed-output".into());
        }
        let errors = String::from_utf8_lossy(&output.stderr);
        let reported = |code: &str| {
            errors
                .lines()
                .any(|line| line.strip_prefix("Rustriva: ") == Some(code))
        };
        for line in errors.lines() {
            if let Some((stage, id)) = line
                .strip_prefix(&format!("Rustriva: {DESKTOP_FAILURE} stage="))
                .and_then(|line| line.split_once(" assertion="))
                && (stage == "start-controls" || DESKTOP_STAGES.contains(&stage))
                && let Some(id) = desktop_assertion(id)
            {
                return Err(format!("{DESKTOP_FAILURE} stage={stage} assertion={id}"));
            }
        }
        for stage in [
            "toolbar-ready",
            "first-title",
            "start-controls",
            "favorites",
            "about",
            "update-fixture",
            "settings",
            "tabs",
        ] {
            let timeout = format!("Desktop verification timed out. stage={stage}");
            if reported(&timeout) {
                return Err(timeout);
            }
        }
        for code in [
            "AppKit did not move focus into the address bar.",
            "AppKit fixture window did not become key.",
            "AppKit content input did not receive focus.",
            "AppKit F6 did not reach the shortcut router.",
            "AppKit F6 lost its active projection.",
            "AppKit toolbar did not become first responder.",
            "Web content did not receive focus.",
            "Desktop verification timed out.",
            DESKTOP_FAILURE,
            "Cannot attach browser keyboard controls.",
            "Desktop seed windows changed.",
            "Desktop seed workspace order or metadata changed.",
            "Desktop fixture failed. stage=witness-write",
        ] {
            if reported(code) {
                return Err(code.into());
            }
        }
        return Err("The desktop writer failed to exit cleanly.".into());
    }
    let first = dir.join("Preview-0.2");
    if first.exists() {
        return Err("External activation touched the other profile.".into());
    }
    let mut test = Scenario::Restart {
        port,
        witness: restart::read_witness(&dir.join(restart::WITNESS_FILE))
            .map_err(|_| "Desktop fixture failed. stage=witness-read")?,
        seen: HashSet::new(),
    };
    super::run(first.clone(), 2, &mut test).map_err(|error| match error.as_str() {
        "Reopened desktop graph differs from its seed."
        | "Reopened native windows differ from the saved graph."
        | "Reopened desktop toolbar mismatch."
        | "Desktop verification timed out. stage=restore" => error,
        _ => "Desktop fixture failed. stage=restart-run".into(),
    })?;
    test.finish()
        .map_err(|_| "Desktop fixture failed. stage=restart-exit")?;
    if first.exists() {
        return Err(FAILED.into());
    }
    let base = dir.join("Preview-0.4-Profile-2");
    let favorites = rustriva_store::favorites::Favorites::open(&base.join("Favorites"), 2)
        .and_then(|f| f.snapshot())
        .map_err(|_| FAILED)?;
    if favorites.revision != 4
        || favorites.entries.len() != 1
        || favorites.entries[0].url != format!("http://127.0.0.1:{port}/favorite")
    {
        return Err("Favorite edits did not persist.".into());
    }
    Ok(())
}

fn verify_desktop(b: &mut Browser, t: &Target, a: u64) -> Result {
    let first = b.host_mut(a)?;
    if first.role != Role::Regular(2) || first.views.len() != 2 || first.dialog() {
        return Err(FAILED.into());
    }
    // Keep one favorite for the new process. The stale edit must not
    // recreate or delete anything after the toolbar's third revision.
    b.shell(t, a, "favorites")?;
    b.shell(t, a, r#"{"favorite":{"operation":"add","revision":"1"}}"#)?;
    b.shell(t, a, r#"{"favorite":{"operation":"add","revision":"3"}}"#)?;
    b.shell(t, a, "favorites-close")?;
    b.shell(t, a, "window-new")?;
    let z = b.key(2, 2).ok_or(FAILED)?;
    b.shell(t, z, "window-focus:1")?;
    b.shell(t, a, r#"{"create_workspace":{"name":"Studio"}}"#)?;
    let pin = b.hosts[&a].session.tab().id;
    b.shell(
        t,
        a,
        &json!({"set_pinned":{"id":pin,"pinned":true}}).to_string(),
    )?;
    b.shell(t, a, r#""new_tab""#)?;
    let group = b.hosts[&a].session.tab().id;
    b.shell(
        t,
        a,
        &json!({"group_tab":{"id":group,"name":"Study","color":"green"}}).to_string(),
    )?;
    // Keep creation independent of renderer throughput. Every tab is an
    // actual desktop occurrence, only the two explicit opens allocate views.
    let mut book = b.hosts[&a].session.book();
    for _ in 2..46 {
        book = reduce(&book, r#""new_tab""#)?.ok_or(FAILED)?;
    }
    let c = b.control(2)?;
    let mut windows = c.windows().to_vec();
    windows[0].1 = book;
    c.commit(c.revision(), windows, 1)?;
    b.project(t, 2, false)?;
    let command = format!(
        "{}:{}:window-workspace:2",
        b.hosts[&a].intent,
        b.hosts[&a].session.tab().id
    );
    b.received(t, a, &command)?;
    b.received(t, a, &command)?;
    if b.native(t, z, WindowEvent::CloseRequested)? || b.key(2, 2).is_some() {
        return Err(FAILED.into());
    }
    b.shell(t, a, "window-focus:2")?;
    if b.key(2, 2).is_none() || b.key(2, 2) == Some(z) {
        return Err("Closed window not recreated.".into());
    }
    let control = &b.profiles[&2].control;
    restart::verify_seed(
        control.active(),
        control.windows(),
        b.test_port.ok_or(FAILED)?,
    )
}
