//! A single UI thread serializes commits for each profile. Native callbacks
//! carry a process-local generation, never a saved window or tab ID alone.
use super::*;
use crate::{
    controller::{Controller as Desktop, TabCommand, submitted_address},
    daily,
};
use rustriva_store::{DesktopStore, daily_preferences::DailyPreferences};
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
};
use tao::event_loop::EventLoopWindowTarget;
use tempfile::TempDir;

mod daily_settings;
mod daily_transfer;
mod favorites;
mod features;
mod import_check;
pub(super) mod recovery;
pub(super) mod updates;
use recovery::Scenario;

type Target = EventLoopWindowTarget<Message>;
type Result<T = ()> = std::result::Result<T, String>;

struct ProfileWindows {
    // Drop the relay before giving up the graph's writer lock.
    #[cfg(windows)]
    link: Option<crate::link_activation::Listener>,
    control: Desktop,
    favorites_identity: Option<u128>,
    favorites: Option<rustriva_store::favorites::Favorites>,
    history: Option<rustriva_store::history::History>,
    directory: PathBuf,
    daily: Option<DailyPreferences>,
    // OS close suspends a saved window. Only confirmed Forget removes it.
    suspended: HashSet<u32>,
}

struct Browser {
    hosts: BTreeMap<u64, Host>,
    profiles: BTreeMap<u8, ProfileWindows>,
    temporary: BTreeMap<u64, TempDir>,
    next: u64,
    root: PathBuf,
    policy: Policy,
    events: EventLoopProxy<Message>,
    logo: Icon,
    html: String,
    test_port: Option<u16>,
    import_fixture: Option<u16>,
    search_fixture: Option<u16>,
    updates: updates::Updates,
    text_save: Option<daily_transfer::TextSave>,
}

pub(super) fn regular(profile: u8, policy: Policy, external: Option<String>) -> Result {
    let root = if profile == 0 {
        PathBuf::new()
    } else {
        regular_directory()?
    };
    run(root, profile, &mut Scenario::Regular { policy, external })
}

fn run(root: PathBuf, profile: u8, test: &mut Scenario) -> Result {
    run_desktop(root, profile, test, None)
}

pub(super) fn import_routes(port: u16, policy: Policy) -> Result {
    import_check::run(port, policy)
}

fn run_desktop(
    root: PathBuf,
    profile: u8,
    test: &mut Scenario,
    mut import_check: Option<&mut import_check::Probe>,
) -> Result {
    let (logo, html) = branding()?;
    let mut events = EventLoopBuilder::<Message>::with_user_event().build();
    let import_port = import_check.as_ref().map(|probe| probe.port);
    let test_port = import_port.or_else(|| test.port());
    let updates = updates::Updates::new(
        profile != 0 && test_port.is_none() && !test.policy().managed(),
        &root,
    );
    let mut browser = Browser {
        hosts: BTreeMap::new(),
        profiles: BTreeMap::new(),
        temporary: BTreeMap::new(),
        next: 0,
        root,
        policy: test.policy(),
        events: events.create_proxy(),
        logo,
        html,
        test_port,
        import_fixture: import_port.or_else(|| test.import_port()),
        search_fixture: test.search_port(),
        updates,
        text_save: None,
    };
    let start = Instant::now();
    if profile == 0 {
        browser.temporary_window(&events, Role::Private, "en", None)?;
    } else {
        let startup = test.startup();
        if !browser.attach(profile, startup.as_deref())? {
            return Ok(());
        }
        test.recovered(start.elapsed());
        browser.project(&events, profile, true)?;
        browser.register_link_listener(profile);
        if let Some(url) = startup {
            browser.launch(&events, profile, &url)?;
        }
    }
    let mut next_read = Instant::now();
    let mut result = Ok(());
    let deadline = Instant::now() + Duration::from_secs(40);
    events.run_return(|event, target, flow| {
        if matches!(flow, ControlFlow::ExitWithCode(_)) {
            return;
        }
        let status = match event {
            Event::UserEvent(Message::Routed(key, event)) if browser.hosts.contains_key(&key) => {
                match import_check
                    .as_mut()
                    .map_or(Ok(None), |probe| probe.observe(&mut browser, key, &event))
                {
                    Ok(Some(done)) => Ok(done),
                    Ok(None) => browser.route(target, key, *event, test),
                    Err(error) => Err(error),
                }
            }
            Event::UserEvent(Message::Update(event)) => browser.update_event(event).map(|()| false),
            Event::UserEvent(Message::TextSave(key, outcome)) => {
                browser.finish_text_save(key, outcome);
                Ok(false)
            }
            #[cfg(windows)]
            Event::UserEvent(Message::LinkActivation(request)) => {
                request.handle(browser.policy.external(), |profile, url| {
                    let group = browser.profiles.get(&profile).ok_or(FAILED)?;
                    if group.link.is_none() {
                        return Err(FAILED.into());
                    }
                    browser.launch(target, profile, url)
                });
                Ok(false)
            }
            Event::WindowEvent {
                window_id, event, ..
            } => {
                let key = browser
                    .hosts
                    .iter()
                    .find(|(_, h)| h.window.id() == window_id)
                    .map(|(&k, _)| k);
                if let Some(key) = key {
                    browser.native(target, key, event)
                } else {
                    Ok(false)
                }
            }
            _ => Ok(false),
        };
        match status {
            Ok(true) => {
                *flow = ControlFlow::Exit;
                return;
            }
            Err(error) if test_port.is_some() => {
                result = Err(error);
                *flow = ControlFlow::Exit;
                return;
            }
            Err(error) if browser.hosts.is_empty() => {
                result = Err(error);
                *flow = ControlFlow::Exit;
                return;
            }
            Err(error) => {
                eprintln!("Rustriva: {error}");
                browser.report_states()
            }
            Ok(false) => {}
        }
        let now = Instant::now();
        if test_port.is_some() && now >= deadline {
            result = Err(import_check
                .as_ref()
                .map_or_else(|| test.deadline_error(), |probe| probe.error("timeout")));
            *flow = ControlFlow::Exit;
            return;
        }
        if now >= next_read {
            next_read = now + Duration::from_millis(450);
            browser.refresh();
        }
        let next_update = browser.update_schedule(now);
        let next_browser_read = (test_port.is_some()
            || browser.hosts.values().any(|h| h.visible.is_some()))
        .then_some(next_read);
        *flow = next_update
            .into_iter()
            .chain(next_browser_read)
            .min()
            .map_or(ControlFlow::Wait, ControlFlow::WaitUntil);
    });
    drop(browser.text_save.take());
    browser.hosts.clear();
    for dir in browser.temporary.values() {
        if let Err(error) = privacy::remove(dir.path()) {
            result = Err(error);
        }
    }
    result
}

impl Browser {
    fn attach(&mut self, profile: u8, startup: Option<&str>) -> Result<bool> {
        if !matches!(profile, 1 | 2) {
            return Err(FAILED.into());
        }
        let owner = Role::Regular(profile).profile()?;
        if self.profiles.contains_key(&profile) {
            return Ok(true);
        }
        let base = if profile == 1 {
            self.root.clone()
        } else {
            self.root.with_file_name("Preview-0.4-Profile-2")
        };
        let graph = base.join("Desktop-0.4");
        // A crash between creating the schema and committing revision one
        // must not suppress the legacy seed on the next launch.
        std::fs::create_dir_all(&graph).map_err(|_| FAILED)?;
        let store = match DesktopStore::open(&graph, owner) {
            Ok(store) => store,
            #[cfg(windows)]
            Err(rustriva_store::StoreError::ProfileInUse)
                if self.test_port.is_none() && self.policy.external() =>
            {
                if let Some(url) = startup {
                    crate::link_activation::forward(&graph, profile, url)?;
                    return Ok(false);
                }
                return Err(crate::controller::problem(
                    rustriva_store::StoreError::ProfileInUse,
                ));
            }
            Err(error) => return Err(crate::controller::problem(error)),
        };
        let mut control = Desktop::from_store(&graph, owner, store, || {
            if profile == 1
                && base
                    .join("profile.sqlite")
                    .try_exists()
                    .map_err(|_| FAILED)?
            {
                Ok(Profile::open(&base)?.1)
            } else {
                Ok(Book::default())
            }
        })?;
        let daily = DailyPreferences::load(&base, owner).ok();
        if startup.is_none()
            && let Some(settings) = &daily
            && let Err(error) =
                control.startup(control.revision(), daily::startup(self.policy, settings))
        {
            // The optional startup choice must not discard a recoverable graph.
            match control.state() {
                "dirty" => control.rollback()?,
                "uncertain" => control.repair()?,
                _ => {}
            }
            eprintln!("Rustriva: Startup choice was not applied. {error}");
        }
        self.profiles.insert(
            profile,
            ProfileWindows {
                #[cfg(windows)]
                link: None,
                control,
                favorites: None,
                favorites_identity: None,
                history: None,
                directory: base,
                daily,
                suspended: HashSet::new(),
            },
        );
        Ok(true)
    }

    fn register_link_listener(&mut self, profile: u8) {
        #[cfg(not(windows))]
        let _ = profile;
        #[cfg(windows)]
        if self.test_port.is_none()
            && let Some(group) = self.profiles.get_mut(&profile)
            && group.link.is_none()
        {
            let events = self.events.clone();
            match crate::link_activation::Listener::start(
                &group.directory.join("Desktop-0.4"),
                profile,
                move |request| {
                    let _ = events.send_event(Message::LinkActivation(request));
                },
            ) {
                Ok(link) => group.link = Some(link),
                Err(_) => eprintln!("Rustriva: Cannot accept links in the open profile."),
            }
        }
    }

    fn build(
        &mut self,
        target: &Target,
        dir: &Path,
        role: Role,
        id: u32,
        book: Book,
    ) -> Result<u64> {
        let disposable = self.test_port.is_some() || matches!(role, Role::Private | Role::Isolated);
        self.next = self.next.checked_add(1).ok_or(FAILED)?;
        let key = self.next;
        let route = Route {
            events: self.events.clone(),
            generation: Some(key),
        };
        let title = match (role, book.language.as_str()) {
            (Role::Private, "it") => "Rustriva · Privata".into(),
            (Role::Private, _) => "Rustriva · Private".into(),
            (Role::Isolated, "it") => "Rustriva · Copia isolata".into(),
            (Role::Isolated, _) => "Rustriva · Isolated copy".into(),
            (Role::Regular(profile), _) => format!("Rustriva · {profile} / {id}"),
            _ => return Err(FAILED.into()),
        };
        let window = WindowBuilder::new()
            .with_title(title)
            .with_window_icon(Some(self.logo.clone()))
            .with_visible(false)
            .with_inner_size(LogicalSize::new(1220, 800))
            .with_min_inner_size(LogicalSize::new(560, 360))
            .build(target)
            .map_err(|_| "Cannot create desktop window.")?;
        #[cfg(windows)]
        set_window_icons(&window, window.scale_factor());
        let mut context = WebContext::new(Some(dir.join("WebView")));
        let toolbar = toolbar(
            &window,
            &mut context,
            &route,
            &self.html,
            role,
            disposable,
            false,
        )?;
        let access = match self.test_port {
            Some(port) => Access::Agent([format!("http://127.0.0.1:{port}")].into()),
            None => Access::Regular,
        };
        let host = Host {
            views: HashMap::new(),
            policy: self.policy,
            shortcuts: HashMap::new(),
            activation: Activation::default(),
            favorites_dialog: false,
            bookmark: None,
            toolbar,
            context,
            window,
            proxy: route,
            profile: None,
            role,
            window_id: id,
            window_list: json!([]),
            intent: 0,
            persistence: "saved",
            access,
            session: Session::from_book(book),
            controller: Controller::default(),
            visible: None,
            secondary: None,
            features: DesktopFeatures::default(),
            desktop_dialog: false,
            #[cfg(target_os = "macos")]
            filter: None,
            disposable,
            imports: None,
            import_path: dir.join("Imports"),
            import_fixture: self.import_fixture,
            import_dialog: false,
            about_open: false,
            daily: if let Role::Regular(profile) = role {
                Some(self.daily_view(profile)?)
            } else {
                None
            },
            daily_open: false,
            can_reopen_tab: false,
        };
        if self.test_port.is_none() {
            host.window.set_visible(true);
        }
        self.hosts.insert(key, host);
        Ok(key)
    }

    fn temporary_window(
        &mut self,
        target: &Target,
        role: Role,
        language: &str,
        url: Option<&str>,
    ) -> Result<u64> {
        if self.temporary.len() >= 8 || !matches!(role, Role::Private | Role::Isolated) {
            return Err(FAILED.into());
        }
        let dir = tempfile::Builder::new()
            .prefix("rustriva-disposable-")
            .tempdir()
            .map_err(|_| FAILED)?;
        let book = Book {
            language: language.into(),
            ..Book::default()
        };
        let key = match self.build(target, dir.path(), role, 0, book) {
            Ok(k) => k,
            Err(error) => {
                self.discard(self.next, dir)?;
                return Err(error);
            }
        };
        if let Some(url) = url
            && let Err(error) = self.host_mut(key)?.navigate(url)
        {
            self.hosts.remove(&key);
            self.discard(key, dir)?;
            return Err(error);
        }
        self.temporary.insert(key, dir);
        self.host_mut(key)?.render();
        Ok(key)
    }

    fn discard(&mut self, key: u64, dir: TempDir) -> Result {
        self.temporary.insert(key, dir);
        privacy::remove(self.temporary[&key].path())?;
        self.temporary.remove(&key);
        Ok(())
    }

    fn host_mut(&mut self, key: u64) -> Result<&mut Host> {
        self.hosts.get_mut(&key).ok_or_else(|| FAILED.into())
    }

    fn key(&self, profile: u8, id: u32) -> Option<u64> {
        self.hosts.iter().find_map(|(&k, h)| {
            (h.role == Role::Regular(profile) && h.window_id == id).then_some(k)
        })
    }

    fn control(&mut self, profile: u8) -> Result<&mut Desktop> {
        Ok(&mut self.profiles.get_mut(&profile).ok_or(FAILED)?.control)
    }

    fn report_states(&mut self) {
        for h in self.hosts.values_mut() {
            if let Role::Regular(p) = h.role {
                let state = self.profiles[&p].control.state();
                if state != h.persistence {
                    h.activation.invalidate();
                    if state != "applied" && h.favorites_dialog {
                        let _ = h.favorite_result(Value::Null);
                    }
                    if state != "applied" && h.desktop_dialog {
                        let _ = h.close_desktop_feature();
                    }
                    if state != "applied" {
                        let _ = h.close_about();
                        let _ = h.close_daily();
                    }
                    h.intent = h.intent.saturating_add(1);
                    h.persistence = state;
                    h.render()
                }
            }
        }
    }

    fn project(&mut self, target: &Target, p: u8, focus: bool) -> Result {
        let role = Role::Regular(p);
        let group = self.profiles.get_mut(&p).ok_or(FAILED)?;
        if matches!(group.control.state(), "dirty" | "uncertain") {
            return Err(FAILED.into());
        }
        let active = group.control.active();
        let revision = group.control.revision();
        if focus {
            group.suspended.remove(&active);
        }
        let books = group.control.windows().to_vec();
        let dir = group.directory.clone();
        let reopen: BTreeMap<_, _> = books
            .iter()
            .map(|(id, book)| {
                (
                    *id,
                    group
                        .control
                        .can_reopen_tab(*id, book.layouts[book.active].id),
                )
            })
            .collect();
        let list = Value::Array(
            books
                .iter()
                .map(|(id, book)| json!({"id":id,"active":*id==active,"closed":group.suspended.contains(id),"workspace":book.layouts[book.active].id}))
                .collect(),
        );

        for (id, book) in &books {
            if self.profiles[&p].suspended.contains(id) {
                continue;
            }
            let key = match self.key(p, *id) {
                Some(key) => key,
                None => self.build(target, &dir, role, *id, book.clone())?,
            };
            let h = self.host_mut(key)?;
            let changed = h.session.book() != *book;
            if changed {
                if h.favorites_dialog {
                    h.favorite_result(Value::Null)?;
                }
                if h.desktop_dialog {
                    h.close_desktop_feature()?;
                }
                h.close_about()?;
                h.controller.invalidate();
                let mut next = Session::from_book(book.clone());
                h.views.retain(|&id, _| {
                    let Some(old) = h.session.get_mut(id) else {
                        return false;
                    };
                    let Some(tab) = next.get_mut(id) else {
                        return false;
                    };
                    if old.address != tab.address {
                        return false;
                    }
                    tab.title = std::mem::take(&mut old.title);
                    true
                });
                h.shortcuts.retain(|id, _| h.views.contains_key(id));
                h.session = next;
            }
            if h.window_list != list {
                h.controller.invalidate();
            }
            if h.window_list != list
                || changed
                || h.persistence != "applied"
                || h.can_reopen_tab != reopen[id]
            {
                h.window_list = list.clone();
                h.can_reopen_tab = reopen[id];
                h.activation.invalidate();
                h.intent = h.intent.checked_add(1).ok_or(FAILED)?;
                h.persistence = "applied";
                h.send_state()?;
            }
            if h.session.book() != *book {
                return Err(FAILED.into());
            }
        }
        // A failed replacement must leave a reachable repair command.
        self.hosts
            .retain(|_, h| h.role != role || books.iter().any(|(id, _)| *id == h.window_id));
        self.control(p)?.applied(revision)?;
        if focus
            && self.test_port.is_none()
            && let Some(key) = self.key(p, active)
        {
            self.hosts[&key].window.set_minimized(false);
            self.hosts[&key].window.set_focus();
        }
        Ok(())
    }

    fn activate(&mut self, target: &Target, p: u8, id: u32, focus: bool) -> Result {
        if self.control(p)?.active() != id {
            for h in self
                .hosts
                .values_mut()
                .filter(|h| h.role == Role::Regular(p))
            {
                h.controller.invalidate();
            }
            let c = self.control(p)?;
            c.commit(c.revision(), c.windows().to_vec(), id)?;
        }
        self.project(target, p, focus)
    }

    fn save(&mut self, key: u64) -> Result {
        let h = self.host_mut(key)?;
        let Role::Regular(profile) = h.role else {
            return Ok(());
        };
        let id = h.window_id;
        let book = h.session.book();
        let c = self.control(profile)?;
        if c.state() != "applied" {
            return Err(FAILED.into());
        }
        let windows = c.windows();
        let index = windows
            .iter()
            .position(|(window, _)| *window == id)
            .ok_or(FAILED)?;
        if windows[index].1 == book {
            return Ok(());
        }
        let mut windows = windows.to_vec();
        windows[index].1 = book;
        c.commit(c.revision(), windows, c.active())?;
        c.applied(c.revision())?;
        Ok(())
    }

    fn refresh(&mut self) {
        let mut saves = Vec::new();
        for (&key, h) in &mut self.hosts {
            if let Some(id) = h.visible
                && h.read_location(id)
            {
                h.render();
                saves.push(key);
            }
        }
        for key in saves {
            if self.save(key).is_err() {
                self.report_states()
            }
        }
    }

    fn native(&mut self, target: &Target, key: u64, event: WindowEvent<'_>) -> Result<bool> {
        let h = self.host_mut(key)?;
        let role = h.role;
        let id = h.window_id;
        match event {
            WindowEvent::CloseRequested => {
                if let Role::Regular(p) = role {
                    if self.profiles[&p].control.state() != "applied" {
                        self.hosts[&key].notice("saveError");
                        return Ok(false);
                    }
                    self.flush(key)?;
                    self.profiles
                        .get_mut(&p)
                        .ok_or(FAILED)?
                        .suspended
                        .insert(id);
                }
                self.cancel_text_save(key);
                self.hosts.remove(&key);
                if let Role::Regular(p) = role
                    && self.hosts.values().any(|other| other.role == role)
                {
                    self.project(target, p, false)?;
                }
                if let Some(dir) = self.temporary.get(&key) {
                    privacy::remove(dir.path())?;
                    self.temporary.remove(&key);
                }
                return Ok(self.hosts.is_empty());
            }
            WindowEvent::Resized(_) => h.layout(),
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => h.scale_changed(scale_factor),
            WindowEvent::Focused(false) => {
                h.activation.invalidate();
                h.controller.invalidate()
            }
            WindowEvent::Focused(true) if self.test_port.is_none() => {
                if let Role::Regular(p) = role
                    && self.control(p)?.state() == "applied"
                    && self.control(p)?.active() != id
                {
                    self.activate(target, p, id, false)?;
                }
            }
            _ => {}
        }
        Ok(false)
    }

    fn flush(&mut self, key: u64) -> Result {
        let h = self.host_mut(key)?;
        for tab in h.views.keys().copied().collect::<Vec<_>>() {
            h.read_location(tab);
        }
        self.save(key)
    }

    fn route(
        &mut self,
        target: &Target,
        key: u64,
        event: Message,
        test: &mut Scenario,
    ) -> Result<bool> {
        if let Some(done) = test.intercept(self, target, key, &event)? {
            return Ok(done);
        }
        let action = match event {
            Message::OpenImport(url) => self.open_import(target, key, &url),
            Message::Shell(raw) => self.received(target, key, &raw),
            Message::Visited(id, view, url) => self.visited(key, id, &view, &url),
            Message::ReaderResult {
                id,
                view,
                document,
                capture,
                payload,
            } => self
                .host_mut(key)?
                .reader_result(id, &view, document, capture, &payload),
            other => {
                self.host_mut(key)?.handle(other);
                self.save(key)
            }
        };
        if let Err(error) = action {
            if let Some(h) = self.hosts.get(&key) {
                h.notice("error");
            }
            self.report_states();
            if self.test_port.is_some() {
                return Err(error);
            }
        }
        Ok(false)
    }

    fn received(&mut self, target: &Target, key: u64, raw: &str) -> Result {
        let h = self.host_mut(key)?;
        if !matches!(h.role, Role::Regular(_))
            || raw == "ready"
            || (raw.starts_with('{') && serde_json::from_str::<import::Request>(raw).is_ok())
        {
            return self.shell(target, key, raw);
        }
        let prefix = format!("{}:{}:", h.intent, h.session.tab().id);
        let Some(command) = raw.strip_prefix(&prefix) else {
            // The action belongs to a previous projection, never retarget it.
            h.render();
            if h.favorites_dialog || raw.contains("favorite") {
                h.favorite_result(Value::Null)?;
            }
            if h.desktop_dialog || raw.contains("\"desktop\":") {
                h.close_desktop_feature()?;
            }
            if h.about_open && raw.contains(":updates") {
                return self.about_command(key, "updates-close");
            }
            if h.daily_open && (raw.contains(":daily") || raw.contains("\"daily\":")) {
                return h.show_daily(Some("save"));
            }
            h.notice("staleAction");
            return Ok(());
        };
        self.shell(target, key, command)
    }

    fn open_import(&mut self, target: &Target, key: u64, url: &str) -> Result {
        let source = self.host_mut(key)?;
        if !matches!(source.role, Role::Regular(_))
            || !source.policy.imports()
            || !source.import_dialog
            || !source.imports.as_ref().is_some_and(|w| w.busy)
            || !source.access.allows(url)
        {
            source.import_result(json!({"kind":"error","error":"policy"}));
            return Err(FAILED.into());
        }
        let lang = source.session.language.clone();
        let launch = self.temporary_window(target, Role::Isolated, &lang, Some(url));
        let result = if launch.is_ok() {
            json!({"kind":"opened"})
        } else {
            json!({"kind":"error","error":"unavailable"})
        };
        self.host_mut(key)?.import_result(result);
        let isolated = launch?;
        if self.test_port.is_none() {
            self.hosts[&isolated].window.set_focus();
        }
        Ok(())
    }

    fn shell(&mut self, target: &Target, key: u64, raw: &str) -> Result {
        let h = self.host_mut(key)?;
        let Role::Regular(p) = h.role else {
            return h.shell(raw);
        };
        let id = h.window_id;
        if raw == "focus-content" && !h.dialog() {
            if let Some(view) = h.visible.and_then(|id| h.views.get(&id)) {
                view.focus().map_err(|_| FAILED)?;
            }
            return Ok(());
        }
        if raw == "ready" {
            h.render();
            return Ok(());
        }
        if raw == "daily-text-save" {
            return self.start_text_save(key, p);
        }
        if raw == "daily-text-cancel" {
            self.cancel_text_save(key);
            return Ok(());
        }
        match daily::Command::parse(raw) {
            Ok(Some(command)) => return self.daily_command(key, p, command),
            Err(error) if h.daily_open => return h.show_daily(Some(error)),
            Err(_) => return Ok(()),
            Ok(None) => {}
        }
        let compact = matches!(serde_json::from_str::<Edit>(raw), Ok(Edit::Compact { .. }));
        if h.daily_open && !compact {
            return Ok(());
        }
        if raw == "updates" || raw.starts_with("updates-") {
            return self.about_command(key, raw);
        }
        if h.about_open {
            return Ok(());
        }
        if let Some(command) = crate::desktop_features::Command::parse(raw).map_err(|_| FAILED)? {
            return self.desktop_feature(target, key, p, command);
        }
        if h.desktop_dialog {
            return Ok(());
        }
        if h.favorites_dialog
            || raw == "favorites"
            || raw == "favorites-close"
            || raw.starts_with("{\"favorite\":")
        {
            return self.favorite_command(target, key, p, raw);
        }
        if h.import_dialog
            || raw.starts_with('{') && serde_json::from_str::<import::Request>(raw).is_ok()
        {
            return h.shell(raw);
        }
        if raw == "window-private" {
            let language = h.session.language.clone();
            return self
                .temporary_window(target, Role::Private, &language, None)
                .map(|_| ());
        }
        if let Some(other) = raw.strip_prefix("window-profile:") {
            if self.test_port.is_some() {
                return Err(FAILED.into());
            }
            let other = other.parse().map_err(|_| FAILED)?;
            // Finish saves before changing profiles. Never redirect a dirty edit.
            self.flush(key)?;
            self.attach(other, None)?;
            self.project(target, other, true)?;
            self.register_link_listener(other);
            return Ok(());
        }
        match raw {
            "window-repair" => {
                // Repair can give up the writer lock while opening a fresh
                // connection. Do not retain the old owner's pipe in that gap.
                #[cfg(windows)]
                drop(self.profiles.get_mut(&p).ok_or(FAILED)?.link.take());
                let resolved = self.control(p)?.repair();
                if self.control(p)?.state() == "saved" {
                    self.project(target, p, true)?;
                    self.register_link_listener(p);
                }
                return resolved;
            }
            "window-rollback" if self.control(p)?.state() == "dirty" => {
                self.control(p)?.rollback()?;
                return self.project(target, p, true);
            }
            _ if self.control(p)?.state() != "applied" => return Err(FAILED.into()),
            "save" => {
                let result = self.flush(key);
                self.hosts[&key].notice(if result.is_ok() { "saved" } else { "saveError" });
                return result;
            }
            "window-new" => {
                self.control(p)?.create()?;
                return self.project(target, p, true);
            }
            "window-forget" => {
                self.control(p)?.remove(id)?;
                return self.project(target, p, true);
            }
            _ => {}
        }
        if let Some(dest) = raw.strip_prefix("window-focus:") {
            return self.activate(target, p, dest.parse().map_err(|_| FAILED)?, true);
        }
        if let Some(dest) = raw.strip_prefix("window-workspace:") {
            let h = &self.hosts[&key];
            let space = h.session.space().id;
            if !h.can_move_workspace() {
                h.notice("moveError");
                return Ok(());
            }
            self.control(p)?
                .transfer_workspace(id, dest.parse().map_err(|_| FAILED)?, space)?;
            return self.project(target, p, true);
        }
        if let Some(dest) = raw.strip_prefix("window-move:") {
            let h = &self.hosts[&key];
            let tab = h.session.tab().id;
            if !h.can_move_tab() {
                h.notice("moveError");
                return Ok(());
            }
            self.control(p)?
                .transfer(id, dest.parse().map_err(|_| FAILED)?, tab)?;
            return self.project(target, p, true);
        }
        if self.policy.compact().is_some() && compact {
            if self.hosts[&key].daily_open {
                return self.hosts[&key].show_daily(Some("denied"));
            }
            self.hosts[&key].notice("policyDenied");
            return Ok(());
        }
        let action = serde_json::from_str::<Action>(raw).ok();
        let tab = self.hosts[&key].session.tab().id;
        let command = match (raw, &action) {
            (_, Some(Action::CloseTab { id })) => Some(TabCommand::Close { tab: *id }),
            ("daily-tab-duplicate", _) => Some(TabCommand::Duplicate { tab }),
            ("daily-tab-reopen", _) => Some(TabCommand::ReopenClosed),
            ("daily-tab-next", _) => Some(TabCommand::Next),
            ("daily-tab-previous", _) => Some(TabCommand::Previous),
            _ => None,
        };
        if let Some(command) = command {
            let space = self.hosts[&key].session.space().id;
            let control = self.control(p)?;
            control.tab_command(control.revision(), id, space, command)?;
            return self.project(target, p, false);
        }
        if let Some(Action::Navigate { url }) = action {
            let provider = self.profiles[&p]
                .daily
                .as_ref()
                .map_or(rustriva_desktop::settings::SearchProvider::Off, |saved| {
                    daily::search(self.policy, saved)
                });
            let url = submitted_address(&url, provider)?;
            let url = if let Some(port) = self.search_fixture {
                recovery::search_target(port, url)?
            } else {
                url
            };
            self.host_mut(key)?.action(Action::Navigate { url })?;
            return self.save(key);
        }
        // Validate structural edits in a detached session. Never tear down
        // live tabs for a speculative deletion that could fail to commit.
        let control = self.control(p)?;
        let revision = control.revision();
        let mut candidate = control.windows().to_vec();
        let book = &mut candidate
            .iter_mut()
            .find(|(w, _)| *w == id)
            .ok_or(FAILED)?
            .1;
        if let Some(next) = reduce(book, raw)? {
            if next != *book {
                *book = next;
                control.commit(revision, candidate, id)?;
                self.project(target, p, false)?;
            }
            if self.hosts[&key].daily_open {
                self.hosts[&key].show_daily(None)?;
            }
            Ok(())
        } else {
            self.host_mut(key)?.shell(raw)?;
            self.save(key)
        }
    }
}

fn reduce(book: &Book, raw: &str) -> Result<Option<Book>> {
    let mut session = Session::from_book(book.clone());
    if raw == "language" {
        session.language = if session.language == "it" { "en" } else { "it" }.into();
    } else if let Ok(edit) = serde_json::from_str::<Edit>(raw) {
        edit.apply(&mut session)?;
    } else {
        match serde_json::from_str::<Action>(raw).map_err(|_| FAILED)? {
            Action::CreateWorkspace { name } => session.create(name)?,
            Action::SelectWorkspace { id } => session.switch(id)?,
            Action::NewTab => session.add()?,
            Action::SelectTab { id } => session.select(id)?,
            Action::CloseTab { id } => session.close(id)?,
            Action::Navigate { .. } | Action::Back | Action::Forward | Action::Reload => {
                return Ok(None);
            }
            _ => return Err(FAILED.into()),
        }
    }
    Ok(Some(session.book()))
}
