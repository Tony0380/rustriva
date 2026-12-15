//! Disposable same-origin storage check. No toolbar, IPC, saved profile or agent.
use super::content_builder;
use std::{
    collections::HashMap,
    fs,
    path::Path,
    time::{Duration, Instant},
};
use tao::{
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    platform::run_return::EventLoopExtRunReturn,
    window::{Window, WindowBuilder},
};
use wry::{WebContext, WebView};

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Slot {
    First,
    Second,
    Private,
}
use Slot::*;

// Each distinct path corresponds to one document and one verified fetch.
// The listener independently checks their order and both Cookie headers.
const STEPS: &[(Slot, &str)] = &[
    (First, "/seed-1"),
    (Second, "/seed-2"),
    (Private, "/seed-private"),
    (First, "/read-1"),
    (Second, "/read-2"),
    (Private, "/read-private"),
    (First, "/retain-1"),
    (Second, "/retain-2"),
    (Private, "/fresh-private"),
    (Second, "/fresh-2"),
    (First, "/survivor"),
];
const FAILED: &str = "Profile isolation check failed.";

struct View {
    web: WebView,
    _context: WebContext,
}

struct Fixture<'a> {
    root: &'a Path,
    window: &'a Window,
    visible: bool,
    origin: String,
    proxy: EventLoopProxy<(Slot, String)>,
    #[cfg(target_os = "macos")]
    filter: rustriva_webkit_filter::Filter,
}

impl Fixture<'_> {
    fn open(&self, slot: Slot) -> Result<View, String> {
        let directory = self.root.join(match slot {
            First => "first",
            Second => "second",
            Private => "private",
        });
        let mut context = WebContext::new(Some(directory));
        // Never create a persistent WebKit store, even on a failed or
        // interrupted run. WebKit's UUID stores are outside our temp tree.
        let incognito = slot == Private || cfg!(target_os = "macos");
        let allowed: Vec<_> = STEPS
            .iter()
            .filter(|(owner, _)| *owner == slot)
            .map(|(_, path)| format!("{}{path}", self.origin))
            .collect();
        let proxy = self.proxy.clone();
        let web = content_builder(&mut context, incognito, None)
            .with_visible(false)
            .with_navigation_handler(move |url| allowed.contains(&url))
            .with_document_title_changed_handler(move |title| {
                if title == "mismatch" || title.starts_with("checked/") {
                    let _ = proxy.send_event((slot, title));
                }
            })
            .build_as_child(self.window)
            .map_err(|_| FAILED)?;
        // No initial URL. Install the same pre-navigation filter as MCP.
        #[cfg(windows)]
        crate::network::install(
            &web,
            &crate::options::Access::Agent([self.origin.clone()].into()),
        )?;
        #[cfg(target_os = "macos")]
        {
            use wry::WebViewExtMacOS;
            self.filter.install(&web.manager());
        }
        Ok(View {
            web,
            _context: context,
        })
    }

    fn load(&self, views: &mut HashMap<Slot, View>, step: usize) -> Result<(), String> {
        let (slot, path) = STEPS[step];
        if let std::collections::hash_map::Entry::Vacant(entry) = views.entry(slot) {
            entry.insert(self.open(slot)?);
        }
        if self.visible {
            for (owner, view) in views.iter() {
                view.web.set_visible(*owner == slot).map_err(|_| FAILED)?;
            }
            self.window.set_focus();
            views[&slot].web.focus().map_err(|_| FAILED)?;
        }
        views[&slot]
            .web
            .load_url(&format!("{}{path}", self.origin))
            .map_err(|_| FAILED.into())
    }

    fn advance(
        &self,
        views: &mut HashMap<Slot, View>,
        step: usize,
        (sender, title): (Slot, String),
    ) -> Result<bool, String> {
        let (slot, path) = STEPS[step];
        if sender != slot
            || title != format!("checked{path}")
            || views[&slot].web.url().map_err(|_| FAILED)? != format!("{}{path}", self.origin)
        {
            return Err(FAILED.into());
        }
        match path {
            "/read-private" => {
                // Reopen the private view on the SAME, still intact root.
                views.remove(&Private);
                // A normal Windows context must retain its data across view
                // recreation before testing deletion of the same directory.
                #[cfg(windows)]
                views.remove(&Second);
            }
            "/fresh-private" => {
                views.remove(&Second);
                let directory = self.root.join("second");
                remove(&directory)?;
                fs::create_dir(directory).map_err(|_| FAILED)?;
            }
            _ => {}
        }
        if step + 1 == STEPS.len() {
            return Ok(true);
        }
        self.load(views, step + 1)?;
        Ok(false)
    }
}

fn exercise(root: &Path, port: u16, visible: bool) -> Result<(), String> {
    for name in ["first", "second", "private"] {
        let dir = root.join(name);
        fs::create_dir(&dir).map_err(|_| FAILED)?;
        // The listener verifies which roots survive and which is replaced.
        fs::write(dir.join("initial"), []).map_err(|_| FAILED)?;
    }
    let mut events = EventLoopBuilder::with_user_event().build();
    let window = WindowBuilder::new()
        .with_visible(visible)
        .build(&events)
        .map_err(|_| FAILED)?;
    let origin = crate::options::origin(&format!("http://127.0.0.1:{port}/")).ok_or(FAILED)?;
    let fixture = Fixture {
        root,
        window: &window,
        visible,
        #[cfg(target_os = "macos")]
        filter: rustriva_webkit_filter::Filter::compile(root, &[origin.clone()].into())
            .ok_or(FAILED)?,
        origin,
        proxy: events.create_proxy(),
    };
    let mut views = HashMap::new();
    let mut step = 0;
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut result = Err("Profile isolation check closed early.".into());
    fixture.load(&mut views, step)?;
    events.run_return(|event, _, control| {
        if matches!(control, ControlFlow::ExitWithCode(_)) {
            return;
        }
        *control = ControlFlow::WaitUntil(deadline);
        if Instant::now() >= deadline {
            result = Err("Profile isolation check timed out.".into());
            *control = ControlFlow::Exit;
        } else if let Event::UserEvent(receipt) = event {
            match fixture.advance(&mut views, step, receipt) {
                Ok(false) => step += 1,
                outcome => {
                    result = outcome.map(|_| ());
                    *control = ControlFlow::Exit;
                }
            }
        } else if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            *control = ControlFlow::Exit;
        }
    });
    result
}

/// Only for host-owned temporary data after dropping its views. WebView2
/// helpers can briefly retain handles after the last controller closes.
pub(super) fn remove(directory: &Path) -> Result<(), String> {
    for _ in 0..60 {
        if fs::remove_dir_all(directory).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err("Cannot remove the temporary profile directory.".into())
}

pub(crate) fn run(port: u16, visible: bool) -> Result<(), String> {
    if port == 0
        || std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").is_some()
        || std::env::var_os("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").is_some()
    {
        return Err(FAILED.into());
    }
    let root = tempfile::Builder::new()
        .prefix("rustriva-profiles-")
        .tempdir()
        .map_err(|_| FAILED)?;
    let result = exercise(root.path(), port, visible);
    remove(root.path())?;
    result?;
    println!("PASS: native profile probe");
    Ok(())
}
