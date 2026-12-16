//! Native shortcuts for focused regular content. No page message handler.

use webview2_com::{
    AcceleratorKeyPressedEventHandler,
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN, COREWEBVIEW2_PHYSICAL_KEY_STATUS,
    },
};
use windows::{
    Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, VIRTUAL_KEY, VK_CONTROL, VK_D, VK_F6, VK_L, VK_LWIN, VK_MENU, VK_O, VK_RWIN,
        VK_SHIFT, VK_T, VK_TAB, VK_W,
    },
    core::Result,
};
use wry::{WebView, WebViewExtWindows};

fn shortcut(key: VIRTUAL_KEY, ctrl: bool, shift: bool, other: bool) -> Option<&'static str> {
    if other {
        return None;
    }
    match (key, ctrl, shift) {
        (VK_L, true, false) | (VK_F6, false, false) => Some("address"),
        (VK_T, true, false) => Some("new"),
        (VK_T, true, true) => Some("reopen"),
        (VK_W, true, false) => Some("close"),
        (VK_D, true, false) => Some("favorite"),
        (VK_O, true, true) => Some("favorites"),
        (VK_TAB, true, false) => Some("next"),
        (VK_TAB, true, true) => Some("previous"),
        _ => None,
    }
}

/// Call once on a blank regular content view. Discard it on failure.
/// The callback must only enqueue the command for its original view.
#[allow(unsafe_code)]
pub fn install(view: &WebView, action: impl Fn(&'static str) + 'static) -> Result<()> {
    super::disable_autofill(view)?;
    let handler = AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        let mut kind = Default::default();
        let mut key = 0;
        let mut status = COREWEBVIEW2_PHYSICAL_KEY_STATUS::default();
        // SAFETY: WebView2 supplies live arguments on Wry's UI thread. Use
        // only stack outputs and the modifier state of this keyboard message.
        unsafe {
            args.KeyEventKind(&mut kind)?;
            if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN {
                return Ok(());
            }
            args.VirtualKey(&mut key)?;
            args.PhysicalKeyStatus(&mut status)?;
        }
        let Ok(key) = u16::try_from(key) else {
            return Ok(());
        };
        // SAFETY: these are documented modifier virtual keys. Only the high
        // bit denotes a depressed key. Exclude AltGr and OS shortcuts.
        let down = |code: VIRTUAL_KEY| unsafe { GetKeyState(i32::from(code.0)) < 0 };
        let other =
            status.IsMenuKeyDown.as_bool() || down(VK_MENU) || down(VK_LWIN) || down(VK_RWIN);
        if let Some(name) = shortcut(VIRTUAL_KEY(key), down(VK_CONTROL), down(VK_SHIFT), other) {
            // SAFETY: acknowledge before dispatch to unblock the browser.
            // Consume repeats without issuing another command, especially close.
            unsafe { args.SetHandled(true)? };
            if !status.WasKeyDown.as_bool() {
                action(name);
            }
        }
        Ok(())
    }));
    let mut token = 0;
    // SAFETY: the live UI-thread controller retains this subscription until
    // Wry closes it. The handler does not capture the controller or the view.
    unsafe {
        view.controller()
            .add_AcceleratorKeyPressed(&handler, &mut token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::Cell,
        path::Path,
        rc::Rc,
        time::{Duration, Instant},
    };
    use tao::{
        event::Event,
        event_loop::{ControlFlow, EventLoopBuilder},
        platform::{run_return::EventLoopExtRunReturn, windows::EventLoopBuilderExtWindows},
        window::WindowBuilder,
    };
    use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2_13, ICoreWebView2Profile6};
    use windows::core::{BOOL, Interface};
    use wry::{WebContext, WebViewBuilder, WebViewBuilderExtWindows};

    #[test]
    fn only_exact_native_chords_dispatch() {
        let allowed = [
            (VK_L, true, false, "address"),
            (VK_F6, false, false, "address"),
            (VK_T, true, false, "new"),
            (VK_T, true, true, "reopen"),
            (VK_W, true, false, "close"),
            (VK_D, true, false, "favorite"),
            (VK_O, true, true, "favorites"),
            (VK_TAB, true, false, "next"),
            (VK_TAB, true, true, "previous"),
        ];
        for key in (0..=255).map(VIRTUAL_KEY) {
            for mask in 0..8 {
                let (ctrl, shift, other) = (mask & 1 != 0, mask & 2 != 0, mask & 4 != 0);
                let expected = allowed.iter().find_map(|&(k, c, s, name)| {
                    (!other && (key, ctrl, shift) == (k, c, s)).then_some(name)
                });
                assert_eq!(shortcut(key, ctrl, shift, other), expected);
            }
        }
    }

    #[test]
    #[ignore = "requires a Windows desktop and the WebView2 runtime"]
    fn synthetic_page_cannot_issue_native_commands() {
        assert!(std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").is_none());
        assert!(std::env::var_os("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").is_none());
        let root = tempfile::Builder::new()
            .prefix("rustriva-keys-")
            .tempdir()
            .unwrap();
        let profile = root.path().join("view");
        let outcome = exercise(&profile);
        // The helper may still have files open after the controller closes.
        for _ in 0..60 {
            if !profile.exists() || std::fs::remove_dir_all(&profile).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        root.close().expect("Cannot remove the disposable profile");
        outcome.expect("Native shortcut control failed");
    }

    #[allow(unsafe_code)]
    fn exercise(profile: &Path) -> std::result::Result<(), &'static str> {
        let mut events = EventLoopBuilder::with_user_event()
            .with_any_thread(true)
            .build();
        let window = WindowBuilder::new()
            .with_visible(false)
            .build(&events)
            .map_err(|_| "window")?;
        let mut context = WebContext::new(Some(profile.to_owned()));
        let proxy = events.create_proxy();
        let view = WebViewBuilder::new_with_web_context(&mut context)
            .with_additional_browser_args("")
            .with_browser_extensions_enabled(false)
            .with_visible(false)
            .with_focused(false)
            .with_document_title_changed_handler(move |title| {
                if title == "finished" {
                    let _ = proxy.send_event(());
                }
            })
            .build_as_child(&window)
            .map_err(|_| "view")?;
        let called = Rc::new(Cell::new(false));
        let retained = called.clone();
        install(&view, move |_| retained.set(true)).map_err(|_| "registration")?;
        view.load_html(
            r#"<!doctype html><input id="field"><script>
            field.focus();
            let count = 0;
            field.addEventListener("keydown", e => { if (!e.isTrusted) count++; });
            for (const key of ["l","t","T","w","d","O","Tab","Tab","F6"])
                field.dispatchEvent(new KeyboardEvent("keydown", {
                    key, bubbles:true, ctrlKey:key !== "F6", shiftKey:key === "T" || key === "O" || count === 7
                }));
            if (count === 9 && !window.ipc) document.title = "finished";
        </script>"#,
        )
        .map_err(|_| "fixture")?;
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut finished = false;
        events.run_return(|event, _, control| {
            if matches!(event, Event::UserEvent(())) {
                finished = true;
            }
            *control = if finished || Instant::now() >= deadline {
                ControlFlow::Exit
            } else {
                ControlFlow::WaitUntil(deadline)
            };
        });
        if !finished || called.get() {
            return Err("unconfirmed or privileged DOM key");
        }
        // SAFETY: query this same live view's profile on the UI apartment.
        // Check the profile independently of the Settings4 setter and getter.
        let mut passwords = BOOL::from(true);
        let mut forms = BOOL::from(true);
        unsafe {
            let web = view
                .webview()
                .cast::<ICoreWebView2_13>()
                .map_err(|_| "web")?;
            let settings = web
                .Profile()
                .and_then(|p| p.cast::<ICoreWebView2Profile6>())
                .map_err(|_| "profile")?;
            settings
                .IsPasswordAutosaveEnabled(&mut passwords)
                .map_err(|_| "autosave")?;
            settings
                .IsGeneralAutofillEnabled(&mut forms)
                .map_err(|_| "autofill")?;
        }
        if passwords.as_bool() || forms.as_bool() {
            return Err("profile settings");
        }
        drop(view);
        if Rc::strong_count(&called) != 1 {
            return Err("retained callback");
        }
        Ok(())
    }
}
