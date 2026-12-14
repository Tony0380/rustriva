//! The UI thread owns every WebView. Only the local toolbar has an IPC handler.
use crate::{
    options::{Access, Options, address, origin},
    page,
    saved::{Book, Profile},
    session::Session,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rustriva_desktop::Command;
use rustriva_mcp::Action;
use serde_json::{Value, json};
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
type Reply = Sender<Result<Value, String>>;
enum Message {
    Shell(String),
    Agent(Action, Reply, Instant),
    Loaded(u32),
    Title(u32, String),
    Quit(Result<(), String>),
}

struct Host {
    views: HashMap<u32, WebView>,
    toolbar: WebView,
    context: WebContext,
    window: Window,
    proxy: EventLoopProxy<Message>,
    profile: Option<Profile>,
    access: Access,
    session: Session,
    snapshot: Option<(u32, String)>,
    visible: Option<u32>,
}

fn regular_directory() -> Result<PathBuf, String> {
    #[cfg(windows)]
    let path = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let path =
        std::env::var_os("HOME").map(|v| PathBuf::from(v).join("Library/Application Support"));
    let root = path
        .filter(|p| p.is_absolute())
        .ok_or("Missing application data directory.")?;
    Ok(root.join("Rustriva").join("Development"))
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
    let icon = Icon::from_rgba(logo.to_rgba8().into_raw(), logo.width(), logo.height())
        .map_err(|_| FAILED)?;
    let html = include_str!("shell.html")
        .replace("/*SHELL_STYLE*/", include_str!("shell.css"))
        .replace("/*SHELL_LABELS*/", include_str!("labels.js"))
        .replace("/*SHELL_CODE*/", include_str!("shell.js"))
        .replace("LOGO_BASE64", &STANDARD.encode(buffer.into_inner()));
    Ok((icon, html))
}

pub fn run(options: Options) -> Result<(), String> {
    let check = options.hidden && options.transport.is_none();
    let scratch = (check || options.transport.is_some())
        .then(|| tempfile::Builder::new().prefix("rustriva-agent-").tempdir())
        .transpose()
        .map_err(|_| "Cannot create isolated agent directory.")?;
    let dir = match &scratch {
        Some(temp) => temp.path().to_owned(),
        None => regular_directory()?,
    };
    let result = desktop(options, &dir, check).and_then(|()| {
        if check {
            let (_, book) = Profile::open(&dir)?;
            if book.active != 1
                || book.layouts.len() != 2
                || book.layouts[1].name != "Synthetic"
                || book.layouts[1].tabs != [None, None]
                || book.layouts[1].selected != 1
                || book.language != "it"
            {
                return Err("Workspace readback failed.".into());
            }
            println!("PASS: native toolbar, workspace, tabs, Italian labels and SQLite reopen");
        }
        Ok(())
    });
    // A WebView2 helper can retain handles briefly after the final controller closes.
    if let Some(scratch) = scratch {
        for _ in 0..40 {
            if std::fs::remove_dir_all(scratch.path()).is_ok() {
                return result;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        return Err("The agent data directory is still in use.".into());
    }
    result
}

fn desktop(options: Options, dir: &std::path::Path, check: bool) -> Result<(), String> {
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
    let window = WindowBuilder::new()
        .with_title(if agent { "Rustriva · MCP" } else { "Rustriva" })
        .with_window_icon(Some(icon))
        .with_visible(!options.hidden)
        .with_inner_size(LogicalSize::new(1220, 800))
        .with_min_inner_size(LogicalSize::new(560, 360))
        .build(&events)
        .map_err(|_| "Cannot create desktop window.")?;
    let mut context = WebContext::new(Some(dir.join("WebView")));
    let shell_proxy = events.create_proxy();
    // Only the initial bundled document may load in the privileged view.
    // WebView2 reports NavigateToString as a data URL, WebKit uses about:blank.
    let initial = std::cell::Cell::new(true);
    let toolbar = configure(WebViewBuilder::new_with_web_context(&mut context))
        .with_incognito(agent || check)
        .with_hotkeys_zoom(false)
        .with_bounds(bounds(&window, false, true))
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
        .build_as_child(&window)
        .map_err(|_| "Cannot start the platform WebView.")?;
    let mut host = Host {
        views: HashMap::new(),
        toolbar,
        context,
        window,
        proxy: events.create_proxy(),
        profile,
        access: options.access,
        session: Session::from_book(book),
        snapshot: None,
        visible: None,
    };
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
            std::thread::sleep(Duration::from_secs(20));
            let _ = proxy.send_event(Message::Quit(Err("Toolbar check timed out.".into())));
        });
    }
    let mut result = Ok(());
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
                event: WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. },
                ..
            } => host.layout(),
            Event::UserEvent(Message::Shell(raw)) if check && raw == "ready" => {
                host.render();
                let _ = host.toolbar.evaluate_script(include_str!("check-shell.js"));
            }
            Event::UserEvent(Message::Shell(raw)) if check && raw == "verified" => {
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
    fn layout(&self) {
        let _ = self
            .toolbar
            .set_bounds(bounds(&self.window, false, self.visible.is_none()));
        if let Some(view) = self.visible.and_then(|id| self.views.get(&id)) {
            let _ = view.set_bounds(bounds(&self.window, true, false));
        }
    }

    fn render(&mut self) {
        let id = self.session.tab().id;
        let next = self.views.contains_key(&id).then_some(id);
        if self.visible != next {
            if let Some(old) = self.visible.and_then(|id| self.views.get(&id)) {
                let _ = old.set_visible(false);
            }
            self.visible = next;
            self.layout();
            if let Some(view) = self.views.get(&id) {
                let _ = view.set_visible(true);
            } else {
                let _ = self.toolbar.focus();
            }
        }
        let view = self.views.get(&id);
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
   "back":view.is_some_and(|v|v.can_go_back().unwrap_or(false)),
   "forward":view.is_some_and(|v|v.can_go_forward().unwrap_or(false)),
   "agent":self.profile.is_none(),"language":locale,"labels":messages});
        let _ = self
            .toolbar
            .evaluate_script(&format!("window.render?.({state})"));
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

    fn navigate(&mut self, raw: &str) -> Result<(), String> {
        let url = address(raw)
            .filter(|s| self.access.allows(s))
            .ok_or("Invalid or unauthorized address.")?;
        let id = self.session.tab().id;
        if let Some(view) = self.views.get(&id) {
            view.load_url(&url).map_err(|_| FAILED)?;
        } else {
            let load = self.proxy.clone();
            let title = self.proxy.clone();
            let access = self.access.clone();
            let view = configure(WebViewBuilder::new_with_web_context(&mut self.context))
                .with_incognito(self.profile.is_none())
                .with_bounds(bounds(&self.window, true, false))
                .with_visible(false)
                .with_navigation_handler(move |s| access.allows(&s))
                .with_on_page_load_handler(move |_, _| {
                    let _ = load.send_event(Message::Loaded(id));
                })
                .with_document_title_changed_handler(move |value| {
                    let text = value
                        .chars()
                        .filter(|ch| !ch.is_control())
                        .take(140)
                        .collect();
                    let _ = title.send_event(Message::Title(id, text));
                })
                .with_url(url)
                .build_as_child(&self.window)
                .map_err(|_| FAILED)?;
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
            _ => self.snapshot = None,
        }
        match action {
            CreateWorkspace { name } => self.session.create(name)?,
            SelectWorkspace { id } => self.session.switch(id)?,
            NewTab => self.session.add()?,
            SelectTab { id } => self.session.select(id)?,
            CloseTab { id } => {
                self.session.close(id)?;
                self.views.remove(&id);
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

    fn document(&mut self, action: Action, reply: Reply) -> Result<(), String> {
        let id = self.session.tab().id;
        self.read_location(id);
        let view = self.views.get(&id).ok_or("Navigate to a page first.")?;
        let url = view.url().map_err(|_| FAILED)?;
        if !self.access.allows(&url) {
            return Err("This document is outside the authorized origins.".into());
        }
        let site = origin(&url).ok_or(FAILED)?;
        let script = if matches!(action, Action::Snapshot) {
            let mut bytes = [0u8; 16];
            getrandom::fill(&mut bytes).map_err(|_| FAILED)?;
            let nonce = format!("{:032x}", u128::from_be_bytes(bytes));
            self.snapshot = Some((id, nonce.clone()));
            page::snapshot(&site, &nonce)
        } else {
            let (_, nonce) = self
                .snapshot
                .take()
                .filter(|(tab, _)| *tab == id)
                .ok_or("Request a new page snapshot.")?;
            match action {
                Action::Click { index } => page::click(&site, &nonce, index),
                Action::Fill { index, text } => page::fill(&site, &nonce, index, &text),
                _ => return Err("Invalid document action.".into()),
            }
        };
        view.evaluate_script_with_callback(&script, move |raw| {
            let value = (raw.len() <= 131072)
                .then(|| serde_json::from_str::<Value>(&raw).ok())
                .flatten();
            let result = value
                .filter(|value| value.get("ok") == Some(&Value::Bool(true)))
                .ok_or_else(|| {
                    "Page changed or control unavailable. Request a fresh snapshot.".into()
                });
            let _ = reply.send(result);
        })
        .map_err(|_| FAILED.to_owned())
    }

    fn shell(&mut self, raw: &str) -> Result<(), String> {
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
                let action = serde_json::from_str::<Action>(raw).map_err(|_| FAILED)?;
                self.action(action)?;
            }
        }
        Ok(())
    }

    fn handle(&mut self, event: Message) {
        match event {
            Message::Shell(raw) => {
                if self.shell(&raw).is_err() {
                    self.notice(if raw == "save" { "saveError" } else { "error" });
                }
            }
            Message::Title(id, title) => {
                if let Some(tab) = self.session.get_mut(id) {
                    tab.title = title;
                    self.render();
                }
            }
            Message::Loaded(id) => {
                // A completion can follow a usable snapshot. The document script also
                // checks document identity and URL, even for same-URL reloads.
                self.read_location(id);
                self.render();
            }
            Message::Agent(action, reply, deadline) => {
                let result = if Instant::now() >= deadline {
                    Err("Command expired.".into())
                } else if matches!(
                    action,
                    Action::Snapshot | Action::Click { .. } | Action::Fill { .. }
                ) {
                    match self.document(action, reply.clone()) {
                        Ok(()) => return,
                        Err(e) => Err(e),
                    }
                } else {
                    self.action(action)
                };
                let _ = reply.send(result);
            }
            Message::Quit(_) => {}
        }
    }
}
