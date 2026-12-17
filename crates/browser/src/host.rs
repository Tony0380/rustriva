//! The UI thread owns every WebView. Only the local toolbar has an IPC handler.
mod check;
mod windows;
use windows::recovery;
mod privacy;
mod worker;

use crate::{
    desktop_features::{DesktopFeatures, content_geometry},
    engine::{Controller, Read},
    import,
    options::{Access, Check, Options, address, origin},
    page,
    saved::{Book, Profile},
    session::Session,
    workspace::Edit,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rustriva_desktop::Command;
use rustriva_mcp::Action;
use rustriva_trust::policy::Policy;
use serde_json::{Value, json};
use std::sync::Arc;
use std::{
    collections::HashMap,
    io::Cursor,
    path::PathBuf,
    sync::mpsc::{self, Sender},
    time::{Duration, Instant},
};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    platform::run_return::EventLoopExtRunReturn,
    window::{Icon, Window, WindowBuilder},
};
use wry::{
    NewWindowResponse, PermissionResponse, Rect, WebContext, WebView, WebViewBuilder,
    dpi::{LogicalPosition, LogicalSize as ViewSize},
};

const BAR: u32 = 94;
const TIMEOUT: Duration = Duration::from_secs(10);
const FAILED: &str = "The native browser operation failed.";
#[cfg(windows)]
const APPLICATION_ICON: u16 = 1;
type Reply = Sender<Result<Value, String>>;
enum Message {
    Routed(u64, Box<Message>),
    OpenImport(String),
    Update(windows::updates::Event),
    TextSave(u64, Result<u64, crate::daily_download::Error>),
    #[cfg(windows)]
    LinkActivation(crate::link_activation::Request),
    Shell(String),
    Agent(Action, Reply, Instant),
    Changed(u32),
    Shortcut(u32, Arc<Activation>, u64, &'static str),
    #[cfg(target_os = "macos")]
    FixtureContentFocus(bool),
    #[cfg(target_os = "macos")]
    FixtureToolbarFocus(bool),
    FixtureViewport(Option<u16>),
    Visited(u32, Arc<Activation>, String),
    ReaderResult {
        id: u32,
        view: Arc<Activation>,
        document: u64,
        capture: u64,
        payload: String,
    },
    Title(Read, String),
    Document(Read, Option<String>, Value, Reply, Instant),
    ImportResult(Value),
    Quit(Result<(), String>),
}

// A routing key belongs to a particular native window lifetime. A restored
// layout or an OS handle may be reused, but this generation is never reused.
#[derive(Clone)]
struct Route {
    events: EventLoopProxy<Message>,
    generation: Option<u64>,
}

impl Route {
    fn send_event(&self, event: Message) -> Result<(), ()> {
        let event = match self.generation {
            Some(id) => Message::Routed(id, Box::new(event)),
            None => event,
        };
        self.events.send_event(event).map_err(|_| ())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Agent,
    Check,
    Regular(u8),
    Private,
    Isolated,
}

impl Role {
    fn profile(self) -> Result<u128, String> {
        use rustriva_identity::local::Origin;
        match self {
            Self::Regular(id) => Origin::Regular(u128::from(id)),
            Self::Check => Origin::Regular(1),
            Self::Agent => Origin::Agent,
            Self::Private | Self::Isolated => Origin::Private,
        }
        .persistent_profile()
        .map_err(|_| FAILED.into())
    }
}

/// A view can still exist after the user leaves and returns to a tab. Stamp
/// the queued native shortcut at receipt, separately from the view lifetime.
#[derive(Clone, Default)]
struct Activation(Arc<std::sync::atomic::AtomicU64>);

impl Activation {
    fn current(&self) -> u64 {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }
    fn invalidate(&self) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    fn allows(&self, stamp: u64) -> bool {
        self.current() == stamp
    }
}

#[test]
fn queued_shortcuts_retire_on_reactivation_and_focus_loss() {
    let gate = Activation::default();
    let handler = gate.clone();
    let close_a = handler.current();
    gate.invalidate();
    gate.invalidate();
    assert!(!gate.allows(close_a));
    let address = handler.current();
    assert!(gate.allows(address));
    gate.invalidate();
    assert!(!gate.allows(address));
    assert!(gate.allows(handler.current()));
}

struct Host {
    views: HashMap<u32, WebView>,
    shortcuts: HashMap<u32, Arc<Activation>>,
    activation: Activation,
    policy: Policy,
    favorites_dialog: bool,
    bookmark: Option<(String, String)>,
    #[cfg(target_os = "macos")]
    filter: Option<rustriva_webkit_filter::Filter>,
    toolbar: WebView,
    context: WebContext,
    window: Window,
    proxy: Route,
    role: Role,
    window_id: u32,
    window_list: Value,
    intent: u64,
    persistence: &'static str,
    profile: Option<Profile>,
    access: Access,
    session: Session,
    controller: Controller,
    visible: Option<u32>,
    secondary: Option<u32>,
    features: DesktopFeatures,
    desktop_dialog: bool,
    disposable: bool,
    imports: Option<worker::Worker>,
    import_path: PathBuf,
    import_fixture: Option<u16>,
    import_dialog: bool,
    about_open: bool,
    daily: Option<crate::daily::View>,
    daily_open: bool,
    can_reopen_tab: bool,
}

fn regular_directory() -> Result<PathBuf, String> {
    #[cfg(target_os = "macos")]
    {
        // Earlier WebKit versions silently use the application's default store.
        let version = std::process::Command::new("/usr/bin/sw_vers")
            .arg("-productVersion")
            .output()
            .ok()
            .filter(|result| result.status.success())
            .and_then(|result| String::from_utf8(result.stdout).ok())
            .and_then(|v| v.trim().split('.').next()?.parse::<u32>().ok());
        if !matches!(version, Some(14..)) {
            return Err("The isolated preview profile requires macOS 14 or later.".into());
        }
    }
    #[cfg(windows)]
    let path = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let path =
        std::env::var_os("HOME").map(|v| PathBuf::from(v).join("Library/Application Support"));
    let root = path
        .filter(|p| p.is_absolute())
        .ok_or("Missing application data directory.")?;
    Ok(root.join("Rustriva").join("Preview-0.2"))
}

fn configure(builder: WebViewBuilder<'_>) -> WebViewBuilder<'_> {
    #[cfg(windows)]
    let builder = {
        use wry::WebViewBuilderExtWindows;
        // Override Wry's additional flags to retain the runtime's security defaults.
        builder
            .with_additional_browser_args("")
            .with_browser_extensions_enabled(false)
    };
    builder
        .with_permission_handler(|_| PermissionResponse::Deny)
        .with_download_started_handler(|_, _| false)
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_general_autofill_enabled(false)
        .with_devtools(false)
}

fn content_builder(
    context: &mut WebContext,
    private: bool,
    store: Option<[u8; 16]>,
) -> WebViewBuilder<'_> {
    let builder = configure(WebViewBuilder::new_with_web_context(context)).with_incognito(private);
    #[cfg(target_os = "macos")]
    if let Some(id) = store
        && !private
    {
        use wry::WebViewBuilderExtDarwin;
        return builder.with_data_store_identifier(id);
    }
    #[cfg(windows)]
    let _ = store;
    builder
}

fn store_id(role: Role) -> Option<[u8; 16]> {
    match role {
        Role::Regular(1) => Some(0x19057dc1_2242_47b5_a4b2_9c5551b4c405_u128.to_be_bytes()),
        Role::Regular(2) => Some(0xc0a1f412_7562_462f_bbed_626a47f67fc3_u128.to_be_bytes()),
        _ => None,
    }
}

fn bounds(window: &Window, content: bool, expanded: bool) -> Rect {
    let size = window.inner_size().to_logical::<u32>(window.scale_factor());
    let top = if content { BAR } else { 0 };
    let height = if expanded || content {
        size.height.saturating_sub(top)
    } else {
        BAR
    };
    Rect {
        position: LogicalPosition::new(0, top).into(),
        size: ViewSize::new(size.width.max(1), height.max(1)).into(),
    }
}

fn branding() -> Result<(Icon, String), String> {
    let logo = image::load_from_memory(include_bytes!("../../../assets/rustriva.png"))
        .map_err(|_| "Invalid application image.")?
        .thumbnail(160, 160);
    let mut buffer = Cursor::new(Vec::new());
    logo.write_to(&mut buffer, image::ImageFormat::Png)
        .map_err(|_| FAILED)?;
    let logo_icon = || Icon::from_rgba(logo.to_rgba8().into_raw(), logo.width(), logo.height());
    #[cfg(windows)]
    let icon = {
        use tao::platform::windows::IconExtWindows;
        Icon::from_resource(APPLICATION_ICON, None).or_else(|_| logo_icon())
    };
    #[cfg(target_os = "macos")]
    let icon = logo_icon();
    let icon = icon.map_err(|_| FAILED)?;
    let html = include_str!("shell.html")
        .replace("/*SHELL_STYLE*/", include_str!("shell.css"))
        .replace("/*DESKTOP_STYLE*/", include_str!("desktop-surfaces.css"))
        .replace("/*DAILY_STYLE*/", include_str!("daily-settings.css"))
        .replace("/*DESKTOP_CODE*/", include_str!("desktop-surfaces.js"))
        .replace("/*DAILY_CODE*/", include_str!("daily-settings.js"))
        .replace("/*SHELL_LABELS*/", include_str!("labels.js"))
        .replace("/*SHELL_CODE*/", include_str!("shell.js"))
        .replace("LOGO_BASE64", &STANDARD.encode(buffer.into_inner()));
    Ok((icon, html))
}

#[cfg(windows)]
fn set_window_icons(window: &Window, scale_factor: f64) {
    use tao::platform::windows::{IconExtWindows, WindowExtWindows};

    let load = |logical_size: u32| {
        let size = LogicalSize::new(logical_size, logical_size).to_physical::<u32>(scale_factor);
        Icon::from_resource(APPLICATION_ICON, Some(size))
    };
    if let Ok(icon) = load(16) {
        window.set_window_icon(Some(icon));
    }
    if let Ok(icon) = load(32) {
        window.set_taskbar_icon(Some(icon));
    }
}

pub fn run(options: Options) -> Result<(), String> {
    #[cfg(windows)]
    if std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").is_some()
        || std::env::var_os("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").is_some()
    {
        return Err(
            "WebView2 environment overrides are incompatible with profile isolation.".into(),
        );
    }
    let policy = Policy::from_environment().map_err(|e| e.to_string())?;
    if let Some(profile) = options.profile {
        if options.external.is_some() && !policy.external() {
            return Err("External activation is disabled by policy.".into());
        }
        return windows::regular(profile, policy, options.external);
    }
    if policy.managed() && options.check.is_some() {
        return Err("Run isolated checks outside a managed session.".into());
    }
    match options.check {
        Some(Check::ImportRoutes(port)) => return windows::import_routes(port, policy),
        Some(Check::DesktopSeed(port)) => return recovery::desktop_seed(port),
        Some(Check::Desktop(port)) => return recovery::desktop(port),
        Some(Check::DailyModes(port)) => return recovery::daily_modes(port),
        Some(Check::DailyContent(port)) => return recovery::daily_content(port),
        Some(Check::LiveWorkspaces(port)) => return recovery::live_workspaces(port),
        Some(Check::Surfaces(port)) => return recovery::surfaces(port),
        Some(Check::Profiles { port, visible }) => return privacy::run(port, visible),
        Some(Check::Recovery(port)) => return recovery::run(port),
        Some(Check::Seed(port)) => return recovery::seed(port),
        Some(Check::Open(port)) => return recovery::open(port),
        _ => {}
    }
    let check = options.check;
    let scratch = (check.is_some() || options.transport.is_some())
        .then(|| tempfile::Builder::new().prefix("rustriva-agent-").tempdir())
        .transpose()
        .map_err(|_| "Cannot create isolated agent directory.")?;
    let dir = match &scratch {
        Some(temp) => temp.path().to_owned(),
        None => regular_directory()?,
    };
    let result = desktop(options, &dir, policy).and_then(|()| {
        if matches!(check, Some(Check::Toolbar)) {
            let (_, book) = Profile::open(&dir)?;
            if !check::matches_toolbar_save(&book) {
                return Err("Workspace readback failed.".into());
            }
            println!("PASS: native toolbar, workspace, tabs, Italian labels and SQLite reopen");
        }
        Ok(())
    });
    // A WebView2 helper can retain handles briefly after the final controller closes.
    if let Some(scratch) = scratch {
        privacy::remove(scratch.path()).map_err(|_| "The agent data directory is still in use.")?;
    }
    result
}

fn toolbar(
    window: &Window,
    context: &mut WebContext,
    route: &Route,
    html: &str,
    role: Role,
    temporary: bool,
    startup_diagnostics: bool,
) -> Result<WebView, String> {
    let shell_proxy = route.clone();
    // Only the initial bundled document may load in the privileged view.
    // WebView2 reports NavigateToString as a data URL, WebKit uses about:blank.
    let initial = std::cell::Cell::new(true);
    content_builder(context, temporary, store_id(role))
        .with_hotkeys_zoom(false)
        .with_bounds(bounds(window, false, true))
        .with_html(html)
        .with_navigation_handler(move |s| {
            initial.replace(false)
                && (s == "about:blank" || (cfg!(windows) && s.starts_with("data:text/html")))
        })
        .with_ipc_handler(move |request| {
            if request.body().len() <= 16384 {
                let _ = shell_proxy.send_event(Message::Shell(request.into_body()));
            }
        })
        .build_as_child(window)
        .map_err(|error| {
            #[cfg(windows)]
            if startup_diagnostics {
                return format!(
                    "Cannot start the platform WebView. {}",
                    rustriva_webview2_filter::toolbar_startup_diagnostic(&error)
                );
            }
            let _ = (error, startup_diagnostics);
            "Cannot start the platform WebView.".into()
        })
}

fn desktop(options: Options, dir: &std::path::Path, policy: Policy) -> Result<(), String> {
    let check = options.check.is_some();
    let mut probe = match options.check {
        Some(Check::Engine(port)) => Some(check::Probe::new(port)),
        _ => None,
    };
    let import_fixture = match options.check {
        Some(Check::Import(port)) => Some(port),
        _ => None,
    };
    let agent = options.transport.is_some();
    std::fs::create_dir_all(dir).map_err(|_| "Cannot create application directory.")?;
    let (profile, book) = if agent {
        (None, Book::default())
    } else {
        let (profile, book) = Profile::open(dir)?;
        (Some(profile), book)
    };
    let (icon, html) = branding()?;
    let mut events = EventLoopBuilder::<Message>::with_user_event().build();
    #[cfg(target_os = "macos")]
    let filter = if agent {
        let Access::Agent(origins) = &options.access else {
            return Err(FAILED.into());
        };
        Some(
            rustriva_webkit_filter::Filter::compile(dir, origins)
                .ok_or("Cannot prepare the WebKit agent request filter.")?,
        )
    } else {
        None
    };
    let window = WindowBuilder::new()
        .with_title(if agent { "Rustriva · MCP" } else { "Rustriva" })
        .with_window_icon(Some(icon))
        .with_visible(!options.hidden)
        .with_inner_size(LogicalSize::new(1220, 800))
        .with_min_inner_size(LogicalSize::new(560, 360))
        .build(&events)
        .map_err(|_| "Cannot create desktop window.")?;
    #[cfg(windows)]
    set_window_icons(&window, window.scale_factor());
    let mut context = WebContext::new(Some(dir.join("WebView")));
    let route = Route {
        events: events.create_proxy(),
        generation: None,
    };
    let role = if agent { Role::Agent } else { Role::Check };
    let toolbar = toolbar(
        &window,
        &mut context,
        &route,
        &html,
        role,
        true,
        matches!(options.check, Some(Check::Toolbar)),
    )?;
    let mut host = Host {
        views: HashMap::new(),
        shortcuts: HashMap::new(),
        activation: Activation::default(),
        policy,
        favorites_dialog: false,
        bookmark: None,
        toolbar,
        context,
        window,
        proxy: route,
        role,
        window_id: 0,
        window_list: json!([]),
        intent: 0,
        persistence: "applied",
        profile,
        access: options.access,
        session: Session::from_book(book),
        controller: Controller::default(),
        visible: None,
        secondary: None,
        features: DesktopFeatures::default(),
        desktop_dialog: false,
        #[cfg(target_os = "macos")]
        filter,
        disposable: agent || check,
        imports: None,
        import_path: dir.join("Imports"),
        import_fixture,
        import_dialog: false,
        about_open: false,
        daily: None,
        daily_open: false,
        can_reopen_tab: false,
    };
    if options.exit_on_stdin_close {
        let stop = events.create_proxy();
        std::thread::spawn(move || {
            let result = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink())
                .map(|_| ())
                .map_err(|_| "The supervisor pipe failed.".into());
            let _ = stop.send_event(Message::Quit(result));
        });
    }
    if let Some(transport) = options.transport {
        let proxy = events.create_proxy();
        let stop = events.create_proxy();
        std::thread::spawn(move || {
            let result = rustriva_mcp::serve(transport, move |action| {
                let (send, recv) = mpsc::channel();
                proxy
                    .send_event(Message::Agent(action, send, Instant::now() + TIMEOUT))
                    .map_err(|_| "Browser closed.")?;
                recv.recv_timeout(TIMEOUT)
                    .map_err(|_| "Timed out. Check the browser state before retrying.")?
            });
            let _ = stop.send_event(Message::Quit(result));
        });
    }
    if check {
        let proxy = events.create_proxy();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(35));
            let _ = proxy.send_event(Message::Quit(Err("Desktop check timed out.".into())));
        });
    }
    let mut result = if check {
        Err("Desktop check closed early.".into())
    } else {
        Ok(())
    };
    let mut next_read = Instant::now();
    events.run_return(|event, _, control| {
        if matches!(control, ControlFlow::ExitWithCode(_)) {
            return;
        }
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control = ControlFlow::Exit;
                return;
            }
            Event::UserEvent(Message::Quit(status)) => {
                result = status;
                *control = ControlFlow::Exit;
                return;
            }
            Event::WindowEvent {
                event: WindowEvent::Resized(_),
                ..
            } => host.layout(),
            Event::WindowEvent {
                event: WindowEvent::ScaleFactorChanged { scale_factor, .. },
                ..
            } => host.scale_changed(scale_factor),
            Event::UserEvent(event) if probe.is_some() => {
                match probe.as_mut().unwrap().step(&mut host, dir, event) {
                    Ok(false) => {}
                    outcome => {
                        result = outcome.map(|_| ());
                        *control = ControlFlow::Exit;
                        return;
                    }
                }
            }
            Event::UserEvent(Message::Shell(raw)) if check && raw == "ready" => {
                host.render();
                let script = if import_fixture.is_some() {
                    include_str!("check-import.js")
                } else {
                    include_str!("check-shell.js")
                };
                let _ = host.toolbar.evaluate_script(script);
            }
            Event::UserEvent(Message::Shell(raw))
                if import_fixture.is_some() && (raw == "import-ok" || raw == "import-failed") =>
            {
                result = if raw == "import-ok"
                    && host.views.is_empty()
                    && !host.import_dialog
                    && host.session.book() == Book::default()
                {
                    host.imports
                        .as_mut()
                        .filter(|w| !w.busy)
                        .ok_or_else(|| FAILED.to_owned())
                        .and_then(worker::Worker::finish)
                        .and_then(|measurements| measurements.verify(&host.import_path))
                        .map(|report| println!("PASS: import {report}"))
                } else {
                    Err("The desktop import check failed.".into())
                };
                *control = ControlFlow::Exit;
                return;
            }
            Event::UserEvent(Message::Shell(raw))
                if matches!(options.check, Some(Check::Toolbar))
                    && matches!(raw.as_str(), "verified" | "toolbar-check-failed") =>
            {
                result = if raw == "verified" {
                    Ok(())
                } else {
                    Err("The desktop toolbar asserted an invalid state.".into())
                };
                *control = ControlFlow::Exit;
                return;
            }
            Event::UserEvent(event) => host.handle(event),
            _ => {}
        }
        // Fragment and history API updates do not always produce navigation callbacks.
        if let Some(id) = host.visible {
            if Instant::now() >= next_read {
                next_read = Instant::now() + Duration::from_millis(450);
                if host.read_location(id) {
                    host.render();
                }
            }
            *control = ControlFlow::WaitUntil(next_read);
        } else {
            *control = ControlFlow::Wait;
        }
    });
    result
}

impl Host {
    fn is_foreground_window(&self) -> bool {
        #[cfg(windows)]
        {
            use tao::platform::windows::WindowExtWindows;

            // WebView2 can hold keyboard focus while Tao's thread-local active
            // window differs from the top-level window the user is using.
            rustriva_webview2_filter::is_foreground_window(self.window.hwnd())
        }
        #[cfg(target_os = "macos")]
        {
            self.window.is_focused()
        }
    }

    fn accepts_shortcut(&self, id: u32, token: &Arc<Activation>, stamp: u64) -> bool {
        self.visible == Some(id)
            && self.views.contains_key(&id)
            && self.session.tab().id == id
            && !self.dialog()
            && self.activation.allows(stamp)
            && self.persistence == "applied"
            && self
                .shortcuts
                .get(&id)
                .is_some_and(|current| Arc::ptr_eq(current, token))
    }

    fn dialog(&self) -> bool {
        self.import_dialog
            || self.favorites_dialog
            || self.desktop_dialog
            || self.about_open
            || self.daily_open
    }
    fn can_move_workspace(&self) -> bool {
        self.session.spaces.len() > 1
            && self
                .session
                .space()
                .tabs
                .iter()
                .all(|tab| !self.views.contains_key(&tab.id))
    }
    fn can_move_tab(&self) -> bool {
        self.session.space().tabs.len() > 1 && !self.views.contains_key(&self.session.tab().id)
    }
    fn scale_changed(&self, _scale_factor: f64) {
        #[cfg(windows)]
        set_window_icons(&self.window, _scale_factor);
        self.layout();
    }

    fn layout(&self) {
        let visible = !self.dialog();
        let expanded = !visible || self.visible.is_none() || self.features.vertical;
        let _ = self
            .toolbar
            .set_bounds(bounds(&self.window, false, expanded));
        let size = self
            .window
            .inner_size()
            .to_logical::<u32>(self.window.scale_factor());
        let geometry =
            content_geometry(size.width, self.features.vertical, self.secondary.is_some());
        let height = size.height.saturating_sub(BAR).max(1);
        let panes = [
            (self.visible, Some((geometry.x, geometry.primary_width))),
            (self.secondary, geometry.secondary),
        ];
        for (id, placement) in panes {
            if let Some(view) = id.and_then(|id| self.views.get(&id)) {
                if let Some((x, width)) = placement {
                    let _ = view.set_bounds(Rect {
                        position: LogicalPosition::new(x, BAR).into(),
                        size: ViewSize::new(width.max(1), height).into(),
                    });
                }
                let _ = view.set_visible(visible && placement.is_some());
            }
        }
    }

    fn render(&mut self) {
        let _ = self.send_state();
    }

    fn send_state(&mut self) -> Result<(), String> {
        let id = self.session.tab().id;
        let next = self.views.contains_key(&id).then_some(id);
        self.features.reconcile(&self.session);
        let peer = self
            .features
            .panes(&self.session)
            .filter(|_| next.is_some())
            .map(|pair| pair[1])
            .filter(|peer| self.views.contains_key(peer));
        if self.visible != next || self.secondary != peer {
            self.activation.invalidate();
            for old in [self.visible, self.secondary].into_iter().flatten() {
                if Some(old) != next
                    && Some(old) != peer
                    && let Some(view) = self.views.get(&old)
                {
                    let _ = view.set_visible(false);
                }
            }
            self.visible = next;
            self.secondary = peer;
            self.layout();
            if next.is_some() {
                // Refresh the page separately from the durable layout projection.
                let _ = self.proxy.send_event(Message::Changed(id));
            } else {
                let _ = self.toolbar.focus();
            }
        }
        let view = self.views.get(&id);
        let desktop = matches!(self.role, Role::Regular(_)).then(|| {
            let candidates: Vec<_> = self
                .session
                .space()
                .tabs
                .iter()
                .filter(|tab| next.is_some() && tab.id != id && self.views.contains_key(&tab.id))
                .map(|tab| tab.id)
                .collect();
            json!({"vertical": self.features.vertical, "split": peer,
                   "splitCandidates": candidates, "canRead": next.is_some()})
        });
        let locale = &self.session.language;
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
        let state = json!({"space":self.session.space().id,"spaces":self.workspaces()["workspaces"],
   "tabs":self.session.space().tabs,"active":id,"live":view.is_some(),
   "groups":self.session.space().groups,"compact":self.policy.compact().unwrap_or(self.session.compact),
   "compactManaged":self.policy.compact().is_some(),"managed":self.policy.managed(),
   "favoriteEnabled":matches!(self.role,Role::Regular(_)) && self.policy.favorites(),
   "canBookmark":self.session.tab().address.is_some() && self.policy.favorites() && matches!(self.role,Role::Regular(_)),
   "canMoveTab":self.can_move_tab(),"canMoveWorkspace":self.can_move_workspace(),
   "importsEnabled":self.role.profile().is_ok() && self.policy.imports(),
   "back":view.is_some_and(|v|v.can_go_back().unwrap_or(false)),
   "forward":view.is_some_and(|v|v.can_go_forward().unwrap_or(false)),
   "agent":self.role==Role::Agent,"regular":matches!(self.role, Role::Regular(_)),"language":locale,"labels":messages,
   "intent":(self.intent!=0).then(||self.intent.to_string()),"windowId":self.window_id,"windows":self.window_list,"persistence":self.persistence,
   "profile":self.role.profile().unwrap_or(0) as u8,"desktop":desktop,"daily": self.daily,
   "canReopenTab":self.can_reopen_tab,
   "private":self.role==Role::Private,"isolated":self.role==Role::Isolated});
        self.toolbar
            .evaluate_script(&format!("window.render?.({state})"))
            .map_err(|_| FAILED.into())
    }

    fn notice(&self, code: &str) {
        let _ = self
            .toolbar
            .evaluate_script(&format!("window.notice?.({})", json!(code)));
    }

    fn read_location(&mut self, id: u32) -> bool {
        let Some(location) = self.views.get(&id).and_then(|v| v.url().ok()) else {
            return false;
        };
        let Some(tab) = self.session.get_mut(id) else {
            return false;
        };
        if !self.access.allows(&location) || tab.address.as_deref() == Some(&location) {
            return false;
        }
        tab.address = Some(location);
        true
    }

    // Wry events are hints, not commits. Read the current view instead of
    // accepting a title or a location from a potentially retired document.
    fn refresh_title(&mut self, id: u32) {
        let Some(view) = self.views.get(&id) else {
            return;
        };
        let read = self.controller.read_title(id);
        let proxy = self.proxy.clone();
        let _ = view.evaluate_script_with_callback("document.title.slice(0, 280)", move |raw| {
            if let Ok(title) = serde_json::from_str::<String>(&raw) {
                let text = title
                    .chars()
                    .filter(|ch| !ch.is_control())
                    .take(140)
                    .collect();
                let _ = proxy.send_event(Message::Title(read.clone(), text));
            }
        });
    }

    fn set_title(&mut self, read: Read, title: String) -> bool {
        let id = self.session.tab().id;
        if !self.controller.accept_title(id, &read) {
            return false;
        }
        if let Some(tab) = self.session.get_mut(id)
            && tab.title != title
        {
            tab.title = title;
            self.render();
        }
        true
    }

    fn navigate(&mut self, raw: &str) -> Result<(), String> {
        let url = address(raw)
            .filter(|s| self.access.allows(s))
            .ok_or("Invalid or unauthorized address.")?;
        let id = self.session.tab().id;
        if let Some(view) = self.views.get(&id) {
            view.load_url(&url).map_err(|_| FAILED)?;
        } else {
            // More placeholders can be restored without allocating more renderers.
            if self.views.len() >= 48 {
                return Err("Close a loaded tab before opening another page.".into());
            }
            let load = self.proxy.clone();
            let title = self.proxy.clone();
            let access = self.access.clone();
            let regular = matches!(self.role, Role::Regular(_));
            let token = Arc::new(Activation::default());
            let document = token.clone();
            #[cfg(target_os = "macos")]
            let history_token = token.clone();
            let builder = content_builder(&mut self.context, self.disposable, store_id(self.role))
                .with_bounds(bounds(&self.window, true, false))
                .with_visible(false)
                .with_navigation_handler(move |s| {
                    if !access.allows(&s) {
                        return false;
                    }
                    document.invalidate();
                    true
                })
                .with_on_page_load_handler(move |event, url| {
                    let _ = load.send_event(Message::Changed(id));
                    #[cfg(target_os = "macos")]
                    if regular && matches!(event, wry::PageLoadEvent::Finished) {
                        let _ = load.send_event(Message::Visited(id, history_token.clone(), url));
                    }
                    #[cfg(windows)]
                    let _ = (event, url);
                })
                .with_document_title_changed_handler(move |_| {
                    let _ = title.send_event(Message::Changed(id));
                });
            // Configure native permissions, accelerators and filters before the first load.
            let view = builder.build_as_child(&self.window).map_err(|_| FAILED)?;
            if regular {
                #[cfg(windows)]
                {
                    let route = self.proxy.clone();
                    let identity = token.clone();
                    rustriva_webview2_filter::navigation::on_success(&view, move |url| {
                        let _ = route.send_event(Message::Visited(id, identity.clone(), url));
                    })
                    .map_err(|_| "Cannot attach browser history controls.")?;
                }
                let route = self.proxy.clone();
                let lifetime = token.clone();
                let activation = self.activation.clone();
                #[cfg(target_os = "macos")]
                use rustriva_webkit_filter::accelerators;
                #[cfg(windows)]
                use rustriva_webview2_filter::accelerators;
                accelerators::install(&view, move |name| {
                    let _ = route.send_event(Message::Shortcut(
                        id,
                        lifetime.clone(),
                        activation.current(),
                        name,
                    ));
                })
                .map_err(|_| "Cannot attach browser keyboard controls.")?;
            }
            #[cfg(windows)]
            if !regular {
                rustriva_webview2_filter::disable_autofill(&view)
                    .map_err(|_| "Cannot disable browser autofill.")?;
            }
            if self.role == Role::Agent {
                #[cfg(windows)]
                crate::network::install(&view, &self.access)?;
                #[cfg(target_os = "macos")]
                {
                    use wry::WebViewExtMacOS;
                    self.filter.as_ref().ok_or(FAILED)?.install(&view.manager());
                }
            }
            if let Some(daily) = &self.daily
                && daily.zoom != 100
            {
                view.zoom(f64::from(daily.zoom) / 100.0)
                    .map_err(|_| FAILED)?;
            }
            view.load_url(&url).map_err(|_| FAILED)?;
            if regular {
                self.shortcuts.insert(id, token);
            }
            self.views.insert(id, view);
        }
        Ok(())
    }

    fn workspaces(&self) -> Value {
        let workspaces: Vec<_> = self
            .session
            .spaces
            .iter()
            .map(|w| json!({"id":w.id,"name":w.name}))
            .collect();
        json!({"active":self.session.space().id,"workspaces":workspaces})
    }

    fn action(&mut self, action: Action) -> Result<Value, String> {
        use Action::*;
        match action {
            ListWorkspaces => return Ok(self.workspaces()),
            ListTabs => {
                return Ok(
                    json!({"active":self.session.tab().id,"tabs":self.session.space().tabs}),
                );
            }
            _ => self.controller.invalidate(),
        }
        match action {
            CreateWorkspace { name } => self.session.create(name)?,
            SelectWorkspace { id } => self.session.switch(id)?,
            NewTab => self.session.add()?,
            SelectTab { id } => self.session.select(id)?,
            CloseTab { id } => {
                self.session.close(id)?;
                self.views.remove(&id);
                self.shortcuts.remove(&id);
            }
            Navigate { url } => self.navigate(&url)?,
            Back | Forward | Reload => {
                let tab = self
                    .views
                    .get(&self.session.tab().id)
                    .ok_or("No page is open.")?;
                match action {
                    Back => tab.go_back(),
                    Forward => tab.go_forward(),
                    _ => tab.reload(),
                }
                .map_err(|_| FAILED)?;
            }
            _ => return Err("Unsupported command.".into()),
        }
        self.render();
        Ok(json!({"active":self.session.tab().id,"workspace":self.session.space().id}))
    }

    fn document(&mut self, action: Action, reply: Reply, deadline: Instant) -> Result<(), String> {
        let id = self.session.tab().id;
        self.read_location(id);
        let view = self.views.get(&id).ok_or("Navigate to a page first.")?;
        let url = view.url().map_err(|_| FAILED)?;
        if !self.access.allows(&url) {
            return Err("This document is outside the authorized origins.".into());
        }
        let site = origin(&url).ok_or(FAILED)?;
        let (script, nonce) = match action {
            Action::Snapshot => {
                let mut bytes = [0u8; 16];
                getrandom::fill(&mut bytes).map_err(|_| FAILED)?;
                let nonce = format!("{:032x}", u128::from_be_bytes(bytes));
                (page::snapshot(&site, &nonce), Some(nonce))
            }
            Action::Click { index } => {
                let (nonce, local) = self.controller.consume(id, index)?;
                (page::click(&site, &nonce, local), None)
            }
            Action::Fill { index, text } => {
                let (nonce, local) = self.controller.consume(id, index)?;
                (page::fill(&site, &nonce, local, &text), None)
            }
            _ => return Err("Invalid document action.".into()),
        };
        let read = self.controller.read_document(id);
        let proxy = self.proxy.clone();
        view.evaluate_script_with_callback(&script, move |raw| {
            let value = (raw.len() <= 131072)
                .then(|| serde_json::from_str::<Value>(&raw).ok())
                .flatten()
                .unwrap_or(Value::Null);
            let _ = proxy.send_event(Message::Document(
                read.clone(),
                nonce.clone(),
                value,
                reply.clone(),
                deadline,
            ));
        })
        .map_err(|_| FAILED.to_owned())
    }

    fn import(&mut self, request: import::Request) -> Result<(), String> {
        let profile = self.role.profile()?;
        if self.disposable && self.import_fixture.is_none() {
            return Err(FAILED.into());
        }
        let job = match request {
            import::Request::PreviewImport {} => match self.import_fixture {
                Some(port) => import::Job::Fixture(port),
                None => match import::choose(&self.window, &self.session.language) {
                    Some(paths) => import::Job::Files(paths),
                    None => import::Job::Request(import::Request::CancelImport {}),
                },
            },
            other => import::Job::Request(other),
        };
        if self.imports.is_none() {
            self.imports = Some(worker::Worker::start(
                self.import_path.clone(),
                profile,
                self.proxy.clone(),
            )?);
        }
        self.imports.as_mut().ok_or(FAILED)?.send(job)
    }

    fn import_result(&mut self, view: Value) {
        if let Some(worker) = &mut self.imports {
            worker.busy = false;
        }
        self.activation.invalidate();
        self.import_dialog = !view.is_null();
        self.layout();
        let _ = self.toolbar.focus();
        let _ = self
            .toolbar
            .evaluate_script(&format!("window.renderImport({view})"));
    }

    fn shell(&mut self, raw: &str) -> Result<(), String> {
        if raw.starts_with('{')
            && let Ok(request) = serde_json::from_str::<import::Request>(raw)
        {
            if !self.policy.imports() || self.favorites_dialog {
                self.notice("policyDenied");
                return Ok(());
            }
            if self.imports.as_ref().is_some_and(|worker| worker.busy) {
                return Ok(());
            }
            let cancel = matches!(request, import::Request::CancelImport {});
            if self.import(request).is_err() && self.role.profile().is_ok() {
                self.imports = None;
                self.import_result(if cancel {
                    Value::Null
                } else {
                    json!({"kind":"error","error":"uncertain"})
                });
            }
            return Ok(());
        }
        if self.import_dialog {
            return Err(FAILED.into());
        }
        match raw {
            "ready" => self.render(),
            "language" => {
                self.session.language = if self.session.language == "it" {
                    "en"
                } else {
                    "it"
                }
                .into();
                self.render();
            }
            "save" => {
                for id in self.views.keys().copied().collect::<Vec<_>>() {
                    self.read_location(id);
                }
                self.profile
                    .as_mut()
                    .ok_or("Agent data is temporary.")?
                    .save(&self.session.book())?;
                self.notice("saved");
            }
            _ => {
                if let Ok(edit) = serde_json::from_str::<Edit>(raw) {
                    if self.policy.compact().is_some() && matches!(edit, Edit::Compact { .. }) {
                        self.notice("policyDenied");
                        return Ok(());
                    }
                    let retired = edit.apply(&mut self.session)?;
                    self.controller.invalidate();
                    for id in retired {
                        self.views.remove(&id);
                        self.shortcuts.remove(&id);
                    }
                    self.render();
                } else {
                    let action = serde_json::from_str::<Action>(raw).map_err(|_| FAILED)?;
                    self.action(action)?;
                }
            }
        }
        Ok(())
    }

    fn handle(&mut self, event: Message) {
        match event {
            Message::ImportResult(view) => self.import_result(view),
            Message::Shell(raw) => {
                if self.shell(&raw).is_err() {
                    self.notice(if raw == "save" { "saveError" } else { "error" });
                }
            }
            Message::Changed(id) => {
                self.read_location(id);
                if self.visible == Some(id) {
                    self.refresh_title(id);
                    self.render();
                }
            }
            Message::Title(read, title) => {
                self.set_title(read, title);
            }
            Message::Document(read, nonce, value, reply, deadline) => {
                let result = if Instant::now() >= deadline {
                    Err("Command expired.".into())
                } else {
                    self.controller
                        .finish(self.session.tab().id, read, nonce, value)
                };
                let _ = reply.send(result);
            }
            Message::Agent(action, reply, deadline) => {
                let result = if Instant::now() >= deadline {
                    Err("Command expired.".into())
                } else if matches!(
                    action,
                    Action::Snapshot | Action::Click { .. } | Action::Fill { .. }
                ) {
                    match self.document(action, reply.clone(), deadline) {
                        Ok(()) => return,
                        Err(e) => Err(e),
                    }
                } else {
                    self.action(action)
                };
                let _ = reply.send(result);
            }
            Message::OpenImport(_) => self.import_result(json!({"kind":"error","error":"policy"})),
            Message::Shortcut(id, token, stamp, name) => {
                if self.accepts_shortcut(id, &token, stamp) {
                    let _ = self.toolbar.focus();
                    let _ = self
                        .toolbar
                        .evaluate_script(&format!("if (state?.intent === '{}' && state.active === {id}) window.browserShortcut?.({})", self.intent, json!(name)));
                }
            }
            #[cfg(target_os = "macos")]
            Message::FixtureContentFocus(_) | Message::FixtureToolbarFocus(_) => {}
            Message::FixtureViewport(_) => {}
            #[cfg(windows)]
            Message::LinkActivation(_) => {}
            Message::ReaderResult { .. }
            | Message::Update(_)
            | Message::TextSave(..)
            | Message::Visited(..)
            | Message::Quit(_)
            | Message::Routed(_, _) => {}
        }
    }
}
