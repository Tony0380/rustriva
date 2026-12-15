//! Check native window and workspace selection with three resident fixture pages.
use super::*;
use rustriva_store::{Desktop as SavedDesktop, Layout, SavedTab};

const FIRST: u32 = 1;
const SECOND: u32 = 2;
const A: (u32, u32, &str, &str) = (1, 2, "workspace-a", "Reading");
const B: (u32, u32, &str, &str) = (4, 5, "workspace-b", "Reference");
const C: (u32, u32, &str, &str) = (8, 9, "workspace-c", "Notes");

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    LoadFirst,
    LoadSecond,
    EnglishFirst,
    EnglishSecond,
    ItalianFirst,
    ItalianSecond,
}

const STEPS: [Step; 6] = [
    Step::LoadFirst,
    Step::LoadSecond,
    Step::EnglishFirst,
    Step::EnglishSecond,
    Step::ItalianFirst,
    Step::ItalianSecond,
];

impl Step {
    fn name(self) -> &'static str {
        match self {
            Self::LoadFirst => "load-first",
            Self::LoadSecond => "load-second",
            Self::EnglishFirst => "en-first",
            Self::EnglishSecond => "en-second",
            Self::ItalianFirst => "it-first",
            Self::ItalianSecond => "it-second",
        }
    }

    fn window(self) -> u32 {
        match self {
            Self::LoadFirst | Self::EnglishFirst | Self::ItalianFirst => FIRST,
            Self::LoadSecond | Self::EnglishSecond | Self::ItalianSecond => SECOND,
        }
    }

    fn checks_denials(self) -> bool {
        matches!(self, Self::EnglishFirst | Self::ItalianFirst)
    }
}

pub(in super::super) struct Probe {
    pub(super) port: u16,
    initialized: HashSet<u32>,
    ready: HashSet<u32>,
    next: usize,
    denials: usize,
    resident: Vec<Arc<Activation>>,
    revision: u64,
}

pub(in crate::host) fn live_workspaces(port: u16) -> Result {
    if port == 0
        || std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").is_some()
        || std::env::var_os("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").is_some()
    {
        return Err(FAILED.into());
    }
    let dir = scratch()?;
    let result: Result = (|| {
        let graph = dir.path().join("Desktop-0.4");
        std::fs::create_dir(&graph).map_err(|_| FAILED)?;
        let owner = Role::Regular(1).profile()?;
        DesktopStore::open(&graph, owner)
            .and_then(|mut store| store.commit(1, &base_graph()))
            .map_err(crate::controller::problem)?;
        let mut test = Scenario::LiveWorkspaces(Probe {
            port,
            initialized: HashSet::new(),
            ready: HashSet::new(),
            next: 0,
            denials: 0,
            resident: Vec::new(),
            revision: 0,
        });
        super::super::run(dir.path().to_owned(), 1, &mut test)?;
        let Scenario::LiveWorkspaces(probe) = test else {
            return Err(FAILED.into());
        };
        if !probe.done() {
            return Err("Live workspaces closed before verification.".into());
        }
        let saved = DesktopStore::open(&graph, owner)
            .and_then(|store| store.load())
            .map_err(crate::controller::problem)?;
        if saved != Some(expected_graph(port, Step::ItalianSecond, probe.revision)) {
            return Err("Live workspaces saved graph did not match the final selection.".into());
        }
        Ok(())
    })();
    privacy::remove(dir.path())?;
    result?;
    println!("PASS: live workspace and window selection and move denials in EN and IT");
    Ok(())
}

impl Probe {
    pub(super) fn done(&self) -> bool {
        self.next == STEPS.len()
    }

    pub(super) fn deadline_error(&self) -> String {
        self.error("timeout")
    }

    fn error(&self, cause: &str) -> String {
        let stage = STEPS.get(self.next).map_or("complete", |step| step.name());
        format!("Live workspaces failed. stage={stage} cause={cause}")
    }

    pub(super) fn step(
        &mut self,
        browser: &mut Browser,
        target: &Target,
        key: u64,
        text: &str,
    ) -> Result<Option<bool>> {
        let host = browser.host_mut(key)?;
        let id = host.window_id;
        if text == "ready" && self.initialized.insert(id) {
            if host.role != Role::Regular(1) || !host.disposable || !matches!(id, FIRST | SECOND) {
                return Err(self.error("isolation"));
            }
            host.send_state()?;
            host.toolbar
                .evaluate_script(&format!(
                    "{}({});",
                    include_str!("../../../check-live-workspaces.js"),
                    self.port
                ))
                .map_err(|_| self.error("toolbar"))?;
            return Ok(Some(false));
        }
        if text == "live-workspaces-ready" {
            if !self.initialized.contains(&id) || !self.ready.insert(id) {
                return Err(self.error("sequence"));
            }
            if self.ready.len() == 2 {
                self.start(browser)?;
            }
            return Ok(Some(false));
        }
        if let Some(assertion) = text.strip_prefix("live-workspaces-error:") {
            let assertion = assertion
                .parse::<u8>()
                .ok()
                .filter(|value| (1..=16).contains(value))
                .ok_or_else(|| self.error("sequence"))?;
            return Err(self.error(&format!("assertion-{assertion}")));
        }
        if text.ends_with(":window-move:2") || text.ends_with(":window-workspace:2") {
            self.check_denial(browser, target, key, text)?;
            return Ok(Some(false));
        }
        if text != "live-workspaces-ok" {
            return Ok(None);
        }
        let step = *STEPS.get(self.next).ok_or_else(|| self.error("sequence"))?;
        if self.ready.len() != 2
            || step.window() != id
            || self.denials != 3 * usize::from(step.checks_denials())
        {
            return Err(self.error("sequence"));
        }
        self.check_projection(browser, step)?;
        self.next += 1;
        self.denials = 0;
        if self.done() {
            return Ok(Some(true));
        }
        self.start(browser)?;
        Ok(Some(false))
    }

    fn start(&self, browser: &mut Browser) -> Result {
        let step = STEPS.get(self.next).ok_or_else(|| self.error("sequence"))?;
        let key = browser
            .key(1, step.window())
            .ok_or_else(|| self.error("sequence"))?;
        browser
            .host_mut(key)?
            .toolbar
            .evaluate_script(&format!(
                "window.runLiveWorkspaces({});",
                json!(step.name())
            ))
            .map_err(|_| self.error("toolbar"))
    }

    fn check_denial(
        &mut self,
        browser: &mut Browser,
        target: &Target,
        key: u64,
        text: &str,
    ) -> Result {
        let step = *STEPS.get(self.next).ok_or_else(|| self.error("sequence"))?;
        let host = browser.host_mut(key)?;
        let action = if self.denials == 0 {
            "window-move:2"
        } else {
            "window-workspace:2"
        };
        let blank = self.denials == 2;
        if !step.checks_denials()
            || self.denials >= 3
            || host.window_id != FIRST
            || host.session.space().id != A.0
            || host.session.tab().id != A.1 + u32::from(blank)
            || host.session.space().tabs.len() != 2
            || host.session.spaces.len() != 2
            || !host.views.contains_key(&A.1)
            || (blank && host.views.contains_key(&(A.1 + 1)))
            || text != format!("{}:{}:{action}", host.intent, host.session.tab().id)
            || browser.key(1, SECOND).is_none()
        {
            return Err(self.error("denial-input"));
        }
        let control = browser.control(1)?;
        let before = (
            control.revision(),
            control.active(),
            control.windows().to_vec(),
        );
        browser.received(target, key, text)?;
        let control = browser.control(1)?;
        if before.0 != control.revision()
            || before.1 != control.active()
            || before.2.as_slice() != control.windows()
        {
            return Err(self.error("denial-write"));
        }
        self.denials += 1;
        Ok(())
    }

    fn check_projection(&mut self, browser: &mut Browser, step: Step) -> Result {
        let control = browser.control(1)?;
        let expected = expected_graph(self.port, step, control.revision());
        if control.state() != "applied"
            || control.revision() <= self.revision
            || control.active() != expected.active
            || control.windows() != expected.windows.as_slice()
        {
            return Err(self.error("projection"));
        }
        let mut resident = Vec::new();
        for (window, book) in expected.windows {
            let key = browser
                .key(1, window)
                .ok_or_else(|| self.error("projection"))?;
            let host = &browser.hosts[&key];
            let selected = &book.layouts[book.active];
            let tab = &selected.tabs[selected.selected];
            if host.session.book() != book
                || host.visible != tab.address.as_ref().map(|_| tab.id)
                || host.views.len()
                    != book
                        .layouts
                        .iter()
                        .flat_map(|area| &area.tabs)
                        .filter(|tab| tab.address.is_some())
                        .count()
            {
                return Err(self.error("projection"));
            }
            for tab in book.layouts.iter().flat_map(|area| &area.tabs) {
                if let Some(address) = &tab.address {
                    let view = host
                        .views
                        .get(&tab.id)
                        .ok_or_else(|| self.error("document"))?;
                    let lifetime = host
                        .shortcuts
                        .get(&tab.id)
                        .ok_or_else(|| self.error("document"))?;
                    if view.url().as_deref().ok() != Some(address.as_str()) {
                        return Err(self.error("document"));
                    }
                    resident.push(lifetime.clone());
                }
            }
        }
        if resident.len() < self.resident.len()
            || self
                .resident
                .iter()
                .zip(&resident)
                .any(|(before, after)| !Arc::ptr_eq(before, after))
        {
            return Err(self.error("document"));
        }
        self.resident = resident;
        self.revision = expected.revision;
        Ok(())
    }
}

fn base_graph() -> SavedDesktop {
    let area = |(id, tab, _, name): (u32, u32, &str, &str)| Layout {
        id,
        tabs: vec![SavedTab::plain(tab, None), SavedTab::plain(tab + 1, None)],
        name: name.into(),
        groups: Vec::new(),
        selected: 0,
    };
    let first = Book {
        issued: B.1 + 1,
        layouts: vec![area(A), area(B)],
        ..Book::default()
    };
    let second = Book {
        issued: C.1 + 1,
        layouts: vec![area(C)],
        ..Book::default()
    };
    SavedDesktop {
        revision: 0,
        active: FIRST,
        high_water: SECOND,
        windows: vec![(FIRST, first), (SECOND, second)],
    }
}

fn expected_graph(port: u16, step: Step, revision: u64) -> SavedDesktop {
    let mut graph = base_graph();
    graph.revision = revision;
    graph.active = if step.window() == FIRST {
        SECOND
    } else {
        FIRST
    };
    let url = |path| Some(format!("http://127.0.0.1:{port}/{path}"));
    let first = &mut graph.windows[0].1;
    first.layouts[0].tabs[0].address = url(A.2);
    first.layouts[1].tabs[0].address = url(B.2);
    first.active = usize::from(matches!(step, Step::LoadFirst | Step::LoadSecond));
    if matches!(step, Step::ItalianFirst | Step::ItalianSecond) {
        first.language = "it".into();
    }
    let second = &mut graph.windows[1].1;
    if step != Step::LoadFirst {
        second.layouts[0].tabs[0].address = url(C.2);
    }
    if step == Step::ItalianSecond {
        second.language = "it".into();
    }
    graph
}
