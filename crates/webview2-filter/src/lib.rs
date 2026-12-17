//! WebView2 profile settings, regular content shortcuts and disposable request filtering.
#![cfg(windows)]

pub mod accelerators;
pub mod download;
pub mod link_activation;
pub mod navigation;
pub mod shutdown;

use webview2_com::{
    CoTaskMemPWSTR,
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL, COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
        ICoreWebView2_22, ICoreWebView2Settings4, ICoreWebView2WebResourceRequestedEventArgs,
    },
    WebResourceRequestedEventHandler,
};
use windows::{
    Win32::Foundation::E_UNEXPECTED,
    core::{BOOL, Interface, PWSTR, Result, w},
};
use wry::{WebView, WebViewExtWindows};

/// A fixed diagnostic for the isolated toolbar check. Never format the error itself.
pub fn toolbar_startup_diagnostic(error: &wry::Error) -> String {
    use webview2_com::Error as WebView2Error;

    let category = match error {
        wry::Error::WebView2Error(WebView2Error::WindowsError(native)) => {
            return format!(
                "stage=toolbar category=webview2-native code=0x{:08X}",
                native.code().0 as u32
            );
        }
        wry::Error::WebView2Error(WebView2Error::CallbackError(_)) => "webview2-callback",
        wry::Error::WebView2Error(WebView2Error::TaskCanceled) => "webview2-cancelled",
        wry::Error::WebView2Error(WebView2Error::SendError) => "webview2-send",
        wry::Error::WindowHandleError(_) | wry::Error::UnsupportedWindowHandle => "wry-handle",
        wry::Error::NotMainThread => "wry-thread",
        wry::Error::InitScriptError => "wry-script",
        wry::Error::Io(io) => {
            if let Some(code) = io.raw_os_error() {
                return format!("stage=toolbar category=wry-io code={code}");
            }
            "wry-io"
        }
        _ => "wry-other",
    };
    format!("stage=toolbar category={category}")
}

#[cfg(test)]
#[test]
fn toolbar_startup_diagnostic_keeps_only_categories_and_numeric_codes() {
    use webview2_com::Error as WebView2Error;
    use windows::Win32::Foundation::E_ACCESSDENIED;

    let cases = [
        (
            wry::Error::WebView2Error(E_ACCESSDENIED.into()),
            "stage=toolbar category=webview2-native code=0x80070005",
        ),
        (
            wry::Error::WebView2Error(WebView2Error::CallbackError(
                "synthetic profile path".into(),
            )),
            "stage=toolbar category=webview2-callback",
        ),
        (
            wry::Error::WebView2Error(WebView2Error::TaskCanceled),
            "stage=toolbar category=webview2-cancelled",
        ),
        (
            wry::Error::Io(std::io::Error::from_raw_os_error(5)),
            "stage=toolbar category=wry-io code=5",
        ),
        (
            wry::Error::Io(std::io::Error::other("synthetic profile path")),
            "stage=toolbar category=wry-io",
        ),
        (
            wry::Error::DuplicateCustomProtocol("synthetic URL".into()),
            "stage=toolbar category=wry-other",
        ),
    ];
    for (error, expected) in cases {
        assert_eq!(toolbar_startup_diagnostic(&error), expected);
    }
}

/// Check the actual foreground window without transferring activation.
#[allow(unsafe_code)]
pub fn is_foreground_window(window: isize) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

    // SAFETY: This read-only call takes no arguments and returns a handle for
    // comparison only. A null result never authorizes an action.
    let foreground = unsafe { GetForegroundWindow() };
    window != 0 && foreground.0 as isize == window
}

/// Request the Windows Default Apps page from the initialized UI apartment.
#[allow(unsafe_code)]
pub fn open_default_apps() -> bool {
    use windows::{
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        core::PCWSTR,
    };

    // SAFETY: The verb and URI are static NUL-terminated strings. A protocol
    // target takes no arguments or working directory. The caller is on the UI STA.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            w!("ms-settings:defaultapps"),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // ShellExecuteW returns an integer status cast to HINSTANCE, not a handle.
    result.0 as isize > 32
}

/// Apply and verify both profile-wide switches before navigating a fresh view.
/// Discard the view on error. Existing passwords and cards are outside these
/// switches. This does not read or erase previously saved data.
#[allow(unsafe_code)]
pub fn disable_autofill(view: &WebView) -> Result<()> {
    let mut passwords = BOOL::from(true);
    let mut forms = BOOL::from(true);
    // SAFETY: Wry owns this view on the UI apartment. Both BOOL outputs are
    // writable for the entire call. Missing interfaces and read failures fail
    // setup even if Wry already attempted to disable general autofill.
    unsafe {
        let settings = view
            .webview()
            .Settings()?
            .cast::<ICoreWebView2Settings4>()?;
        settings.SetIsPasswordAutosaveEnabled(false)?;
        settings.SetIsGeneralAutofillEnabled(false)?;
        settings.IsPasswordAutosaveEnabled(&mut passwords)?;
        settings.IsGeneralAutofillEnabled(&mut forms)?;
    }
    if passwords.as_bool() || forms.as_bool() {
        return Err(E_UNEXPECTED.into());
    }
    Ok(())
}

/// Install once on a new, blank content view on Wry's UI thread. Discard the
/// view on error. The predicate must be synchronous and must not call WebView2.
#[allow(unsafe_code)]
pub fn install(view: &WebView, allows: impl Fn(&str) -> bool + 'static) -> Result<()> {
    let controller = view.controller();
    // SAFETY: Wry owns this live controller and its environment on the UI
    // apartment. The filter and response use static NUL-terminated strings.
    // There is no body stream to retain or reset between blocked requests.
    let webview = unsafe { controller.CoreWebView2()? }.cast::<ICoreWebView2_22>()?;
    let denied = unsafe {
        view.environment().CreateWebResourceResponse(
            None,
            403,
            w!("Forbidden"),
            w!("Cache-Control: no-store\r\nContent-Length: 0\r\n"),
        )?
    };
    let handler = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
        // SAFETY: WebView2 delivers owned references on the same UI apartment.
        // Use the event arguments only during this callback. Do not rely on an
        // HRESULT alone to cancel traffic if a local response cannot be set.
        if let Some(args) = args {
            if request_uri(&args).is_some_and(|uri| allows(&uri)) {
                return Ok(());
            }
            if unsafe { args.SetResponse(&denied) }.is_ok() {
                return Ok(());
            }
        }
        unsafe { controller.Close()? };
        Err(E_UNEXPECTED.into())
    }));

    // SAFETY: the token out-parameter is writable for the duration of the call.
    // WebView2 retains the handler. Wry explicitly closes the controller on
    // drop, releasing the subscription and its captured COM references.
    let mut token = 0;
    unsafe {
        webview.add_WebResourceRequested(&handler, &mut token)?;
        webview.AddWebResourceRequestedFilterWithRequestSourceKinds(
            w!("*"),
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
            COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
        )
    }
}

#[allow(unsafe_code)]
fn request_uri(args: &ICoreWebView2WebResourceRequestedEventArgs) -> Option<String> {
    let mut uri = PWSTR::null();
    // SAFETY: get_Uri writes a NUL-terminated COM allocation to our local
    // out-parameter. Keep the owner alive through decoding and free it once,
    // including on invalid UTF-16. Any missing or unreadable URI is denied.
    unsafe {
        args.Request().ok()?.Uri(&mut uri).ok()?;
        if uri.is_null() {
            return None;
        }
        let owned = CoTaskMemPWSTR::from(uri);
        owned.as_ref().as_pcwstr().to_string().ok()
    }
}

#[cfg(test)]
mod foreground_tests {
    use super::is_foreground_window;
    use std::time::{Duration, Instant};
    use tao::{
        event_loop::{ControlFlow, EventLoopBuilder},
        platform::{
            run_return::EventLoopExtRunReturn,
            windows::{EventLoopBuilderExtWindows, WindowExtWindows},
        },
        window::WindowBuilder,
    };

    #[test]
    #[ignore = "requires an interactive Windows desktop"]
    fn only_the_foreground_fixture_window_is_authorized() {
        let mut events = EventLoopBuilder::new().with_any_thread(true).build();
        let source = WindowBuilder::new()
            .with_title("Text consent fixture")
            .build(&events)
            .unwrap();
        let other = WindowBuilder::new()
            .with_title("Alternate foreground fixture")
            .build(&events)
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut source_seen = false;
        let mut other_seen = false;
        source.set_focus();
        events.run_return(|_, _, flow| {
            let now = Instant::now();
            *flow = if now >= deadline || other_seen {
                ControlFlow::Exit
            } else {
                ControlFlow::WaitUntil(now + Duration::from_millis(10))
            };
            if !source_seen && is_foreground_window(source.hwnd()) {
                assert!(!is_foreground_window(other.hwnd()));
                source_seen = true;
                other.set_focus();
            } else if source_seen && is_foreground_window(other.hwnd()) {
                assert!(!is_foreground_window(source.hwnd()));
                other_seen = true;
            }
        });
        assert!(source_seen && other_seen, "fixture foreground transitions");
    }
}
