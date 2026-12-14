#![deny(unsafe_code)]

use serde_json::{Value, json};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use tao::{
    event::Event,
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    platform::run_return::EventLoopExtRunReturn,
    window::WindowBuilder,
};
use wry::{NewWindowResponse, PermissionResponse, WebContext, WebViewBuilder};

#[cfg(windows)]
mod windows;

const DOWNLOAD_BYTES: &[u8] = b"Rustriva synthetic attachment\n";

enum Signal {
    Page(Value),
    Approved,
    Denied,
    Finished(bool),
    Pdf(bool),
    UnexpectedDownload,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Page,
    CancelDownload,
    StartDownload,
    FinishDownload,
    Pdf,
}

fn main() {
    if let Err(stage) = run() {
        eprintln!("Phase seven probe failed at {stage}.");
        std::process::exit(1);
    }
}

fn run() -> Result<(), &'static str> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [port, nonce, scratch] = args.as_slice() else {
        return Err("arguments");
    };
    let port: u16 = port
        .to_str()
        .and_then(|value| value.parse().ok())
        .filter(|port| *port > 0)
        .ok_or("port")?;
    let nonce = nonce
        .to_str()
        .filter(|value| value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or("fixture ID")?;
    let scratch = Path::new(scratch);
    if !scratch.is_absolute() || !scratch.is_dir() {
        return Err("scratch directory");
    }
    if std::env::vars_os().any(|(key, _)| {
        key.to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("WEBVIEW2_")
    }) {
        return Err("WebView2 environment overrides");
    }

    let origin = format!("http://127.0.0.1:{port}");
    let base = format!("{origin}/{nonce}");
    let page = format!("{base}/index");
    let denied = format!("{base}/deny");
    let allowed = format!("{base}/allow");
    let pdf = format!("{base}/document.pdf");
    let destination = scratch.join("approved.txt");
    let denied_destination = scratch.join("denied.txt");
    let profile = scratch.join("Profile");
    std::fs::create_dir(&profile).map_err(|_| "fresh profile directory")?;

    let mut event_loop = EventLoopBuilder::<Signal>::with_user_event().build();
    let window = WindowBuilder::new()
        .with_visible(false)
        .build(&event_loop)
        .map_err(|_| "hidden window")?;
    let mut context = WebContext::new(Some(profile));
    let proxy = event_loop.create_proxy();
    let navigation = [page.clone(), denied.clone(), allowed.clone(), pdf.clone()];
    let (page_proxy, page_url) = (proxy.clone(), page.clone());
    let (start_proxy, allowed_url, denied_url) = (proxy.clone(), allowed.clone(), denied.clone());
    let (finished_proxy, finished_url) = (proxy.clone(), allowed.clone());
    let (approved_path, denied_path, finished_path) = (
        destination.clone(),
        denied_destination.clone(),
        destination.clone(),
    );
    let builder = WebViewBuilder::new_with_web_context(&mut context)
        .with_visible(false)
        .with_incognito(cfg!(target_os = "macos"))
        .with_devtools(false)
        .with_general_autofill_enabled(false)
        .with_permission_handler(|_| PermissionResponse::Deny)
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_navigation_handler(move |url| navigation.contains(&url))
        .with_ipc_handler(move |request| {
            if request.uri().to_string() == page_url
                && request.body().len() <= 2048
                && let Ok(value) = serde_json::from_str(request.body())
            {
                let _ = page_proxy.send_event(Signal::Page(value));
            }
        })
        .with_download_started_handler(move |url, path| {
            if url == allowed_url {
                *path = approved_path.clone();
                let _ = start_proxy.send_event(Signal::Approved);
                true
            } else if url == denied_url {
                *path = denied_path.clone();
                let _ = start_proxy.send_event(Signal::Denied);
                false
            } else {
                let _ = start_proxy.send_event(Signal::UnexpectedDownload);
                false
            }
        })
        .with_download_completed_handler(move |url, path, success| {
            if url == finished_url {
                // WKDownload reports no path. Check the redirected file on disk either way.
                let expected_path = path.as_ref().is_none_or(|value| value == &finished_path);
                let _ = finished_proxy.send_event(Signal::Finished(success && expected_path));
            } else if success {
                let _ = finished_proxy.send_event(Signal::UnexpectedDownload);
            }
        });
    #[cfg(target_os = "macos")]
    let builder = {
        let pdf_url = pdf.clone();
        let pdf_proxy = proxy.clone();
        builder.with_on_page_load_handler(move |event, url| {
            if matches!(event, wry::PageLoadEvent::Finished) && url == pdf_url {
                let _ = pdf_proxy.send_event(Signal::Pdf(true));
            }
        })
    };
    let view = builder
        .build_as_child(&window)
        .map_err(|_| "webview creation")?;
    let native = setup(&view, scratch, &origin, &pdf, &proxy)?;
    view.load_url(&page).map_err(|_| "fixture navigation")?;

    let deadline = Instant::now() + Duration::from_secs(45);
    let mut step = Step::Page;
    let mut page_report = None;
    let mut result = Err("interrupted event loop");
    event_loop.run_return(|event, _, control| {
        *control = ControlFlow::WaitUntil(deadline);
        if Instant::now() >= deadline {
            result = Err(match step {
                Step::Page => "fixture receipt",
                Step::CancelDownload => "download cancellation callback",
                Step::StartDownload => "download start callback",
                Step::FinishDownload => "download completion callback",
                Step::Pdf => "PDF completion callback",
            });
            *control = ControlFlow::Exit;
        } else if let Event::UserEvent(signal) = event {
            let transition = match (step, signal) {
                (Step::Page, Signal::Page(report)) => {
                    page_report = Some(report);
                    step = Step::CancelDownload;
                    view.load_url(&denied)
                }
                (Step::CancelDownload, Signal::Denied) => {
                    step = Step::StartDownload;
                    view.load_url(&allowed)
                }
                (Step::StartDownload, Signal::Approved) => {
                    step = Step::FinishDownload;
                    Ok(())
                }
                (Step::FinishDownload, Signal::Finished(true)) => {
                    step = Step::Pdf;
                    view.load_url(&pdf)
                }
                (Step::Pdf, Signal::Pdf(success)) => {
                    result = Ok(success && view.url().is_ok_and(|url| url == pdf));
                    *control = ControlFlow::Exit;
                    return;
                }
                _ => {
                    result = Err("unexpected native callback");
                    *control = ControlFlow::Exit;
                    return;
                }
            };
            if transition.is_err() {
                result = Err("navigation after callback");
                *control = ControlFlow::Exit;
            }
        }
    });
    let pdf_committed = result?;
    drop(view);
    drop(context);
    let download_matches = std::fs::read(destination).is_ok_and(|bytes| bytes == DOWNLOAD_BYTES)
        && !denied_destination.exists();
    println!(
        "{}",
        json!({
            "page": page_report, "native": native,
            "pdf_navigation": pdf_committed, "download_matches": download_matches,
        })
    );
    Ok(())
}

#[cfg(windows)]
fn setup(
    view: &wry::WebView,
    scratch: &Path,
    origin: &str,
    pdf: &str,
    proxy: &EventLoopProxy<Signal>,
) -> Result<Value, &'static str> {
    windows::setup(view, scratch, origin, pdf, proxy)
}

#[cfg(target_os = "macos")]
fn setup(
    view: &wry::WebView,
    scratch: &Path,
    origin: &str,
    _: &str,
    _: &EventLoopProxy<Signal>,
) -> Result<Value, &'static str> {
    use wry::WebViewExtMacOS;
    let filter = rustriva_webkit_filter::Filter::compile(scratch, &[origin.to_owned()].into())
        .ok_or("WebKit fixture filter")?;
    filter.install(&view.manager());
    // The launcher requires macOS 14 or later and this view is on the main thread.
    #[allow(unsafe_code)]
    let (inspector, persistent) = unsafe {
        let webkit = view.webview();
        (
            webkit.isInspectable(),
            webkit.configuration().websiteDataStore().isPersistent(),
        )
    };
    if persistent {
        return Err("persistent WebKit store");
    }
    Ok(json!({"devtools_disabled": !inspector, "permission_store": "unmeasured"}))
}
