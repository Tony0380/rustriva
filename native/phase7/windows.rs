//! Read and change only settings on the disposable WebView2 instance.
#![allow(unsafe_code)]

use super::Signal;
use serde_json::{Value, json};
use std::{cell::Cell, path::Path, rc::Rc, sync::mpsc};
use tao::event_loop::EventLoopProxy;
use webview2_com::{
    GetNonDefaultPermissionSettingsCompletedHandler,
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PDF_TOOLBAR_ITEMS, COREWEBVIEW2_PDF_TOOLBAR_ITEMS_SAVE,
        COREWEBVIEW2_PERMISSION_KIND_CAMERA, COREWEBVIEW2_PERMISSION_KIND_MICROPHONE,
        COREWEBVIEW2_PERMISSION_STATE, COREWEBVIEW2_PERMISSION_STATE_DEFAULT,
        COREWEBVIEW2_PERMISSION_STATE_DENY, ICoreWebView2_13, ICoreWebView2Environment7,
        ICoreWebView2Profile4, ICoreWebView2Settings7,
    },
    NavigationCompletedEventHandler, NavigationStartingEventHandler,
    SetPermissionStateCompletedHandler, take_pwstr,
};
use windows::core::{BOOL, HSTRING, Interface, PWSTR};
use wry::{WebView, WebViewExtWindows};

pub fn setup(
    view: &WebView,
    scratch: &Path,
    origin: &str,
    pdf: &str,
    proxy: &EventLoopProxy<Signal>,
) -> Result<Value, &'static str> {
    let stage = "WebView2 settings readback";
    let core = view.webview();
    let environment = view.environment();
    // Wry created the objects on this UI apartment and keeps the view alive.
    // WebView2 hands ownership of returned strings to take_pwstr.
    let runtime = unsafe {
        let environment7 = environment
            .cast::<ICoreWebView2Environment7>()
            .map_err(|_| stage)?;
        let mut path = PWSTR::null();
        environment7.UserDataFolder(&mut path).map_err(|_| stage)?;
        let actual = std::fs::canonicalize(take_pwstr(path)).map_err(|_| stage)?;
        let expected = scratch.join("Profile").canonicalize().map_err(|_| stage)?;
        if actual != expected {
            return Err("WebView2 data folder mismatch");
        }
        let mut version = PWSTR::null();
        environment
            .BrowserVersionString(&mut version)
            .map_err(|_| stage)?;
        take_pwstr(version)
    };
    let allowed_prefix = format!("{origin}/");
    rustriva_webview2_filter::install(view, move |url| url.starts_with(&allowed_prefix))
        .map_err(|_| "WebView2 fixture filter")?;
    rustriva_webview2_filter::disable_autofill(view).map_err(|_| stage)?;

    let (devtools, pdf_toolbar) = unsafe {
        let settings = core.Settings().map_err(|_| stage)?;
        let mut disabled = BOOL::default();
        let mut enabled = BOOL::default();
        let mut restored = BOOL::default();
        settings
            .AreDevToolsEnabled(&mut disabled)
            .map_err(|_| stage)?;
        settings.SetAreDevToolsEnabled(true).map_err(|_| stage)?;
        let read_enabled = settings.AreDevToolsEnabled(&mut enabled);
        settings.SetAreDevToolsEnabled(false).map_err(|_| stage)?;
        read_enabled.map_err(|_| stage)?;
        settings
            .AreDevToolsEnabled(&mut restored)
            .map_err(|_| stage)?;

        let pdf_settings = settings
            .cast::<ICoreWebView2Settings7>()
            .map_err(|_| stage)?;
        let mut original = COREWEBVIEW2_PDF_TOOLBAR_ITEMS::default();
        let mut changed = COREWEBVIEW2_PDF_TOOLBAR_ITEMS::default();
        let mut readback = COREWEBVIEW2_PDF_TOOLBAR_ITEMS::default();
        pdf_settings
            .HiddenPdfToolbarItems(&mut original)
            .map_err(|_| stage)?;
        let requested =
            COREWEBVIEW2_PDF_TOOLBAR_ITEMS(original.0 ^ COREWEBVIEW2_PDF_TOOLBAR_ITEMS_SAVE.0);
        pdf_settings
            .SetHiddenPdfToolbarItems(requested)
            .map_err(|_| stage)?;
        let read_changed = pdf_settings.HiddenPdfToolbarItems(&mut changed);
        pdf_settings
            .SetHiddenPdfToolbarItems(original)
            .map_err(|_| stage)?;
        read_changed.map_err(|_| stage)?;
        pdf_settings
            .HiddenPdfToolbarItems(&mut readback)
            .map_err(|_| stage)?;
        (
            !disabled.as_bool() && enabled.as_bool() && !restored.as_bool(),
            changed == requested && readback == original,
        )
    };

    let permission_stage = "WebView2 permission metadata readback";
    let permission_profile = unsafe {
        core.cast::<ICoreWebView2_13>()
            .and_then(|view| view.Profile())
    }
    .and_then(|profile| profile.cast::<ICoreWebView2Profile4>())
    .map_err(|_| permission_stage)?;
    let counts = [
        denied_device_kinds(&permission_profile, origin),
        set_device_states(
            &permission_profile,
            origin,
            COREWEBVIEW2_PERMISSION_STATE_DENY,
        )
        .and_then(|()| denied_device_kinds(&permission_profile, origin)),
        set_device_states(
            &permission_profile,
            origin,
            COREWEBVIEW2_PERMISSION_STATE_DEFAULT,
        )
        .and_then(|()| denied_device_kinds(&permission_profile, origin)),
    ];
    let [initial, denied, reset] = counts.map(|result| result.ok());

    let pdf_navigation = Rc::new(Cell::new(None));
    let starting_id = Rc::clone(&pdf_navigation);
    let pdf_url = pdf.to_owned();
    let starting = NavigationStartingEventHandler::create(Box::new(move |_, args| {
        if let Some(args) = args {
            let mut uri = PWSTR::null();
            unsafe {
                args.Uri(&mut uri)?;
                if take_pwstr(uri) == pdf_url {
                    let mut id = 0;
                    args.NavigationId(&mut id)?;
                    starting_id.set(Some(id));
                }
            }
        }
        Ok(())
    }));
    let pdf_proxy = proxy.clone();
    let completed = NavigationCompletedEventHandler::create(Box::new(move |_, args| {
        if let Some(args) = args {
            let mut id = 0;
            let mut success = BOOL::default();
            unsafe {
                args.NavigationId(&mut id)?;
                if pdf_navigation.get() == Some(id) {
                    args.IsSuccess(&mut success)?;
                    let _ = pdf_proxy.send_event(Signal::Pdf(success.as_bool()));
                }
            }
        }
        Ok(())
    }));
    // Closing the disposable view releases its event registrations.
    unsafe {
        core.add_NavigationStarting(&starting, &mut 0)
            .and_then(|()| core.add_NavigationCompleted(&completed, &mut 0))
    }
    .map_err(|_| "PDF event setup")?;

    Ok(json!({
        "webview2_version": runtime,
        "devtools_disabled_enabled_disabled": devtools,
        "pdf_toolbar_readback": pdf_toolbar,
        "permission_store_camera_microphone_deny_reset": [initial, denied, reset],
    }))
}

fn set_device_states(
    profile: &ICoreWebView2Profile4,
    origin: &str,
    state: COREWEBVIEW2_PERMISSION_STATE,
) -> webview2_com::Result<()> {
    for kind in [
        COREWEBVIEW2_PERMISSION_KIND_CAMERA,
        COREWEBVIEW2_PERMISSION_KIND_MICROPHONE,
    ] {
        let profile = profile.clone();
        let origin = HSTRING::from(origin);
        SetPermissionStateCompletedHandler::wait_for_async_operation(
            Box::new(move |handler| {
                // Only DENY and DEFAULT reach this function, before loading any content.
                unsafe { profile.SetPermissionState(kind, &origin, state, &handler) }?;
                Ok(())
            }),
            Box::new(|result| result),
        )?;
    }
    Ok(())
}

fn denied_device_kinds(
    profile: &ICoreWebView2Profile4,
    origin: &str,
) -> webview2_com::Result<usize> {
    let profile = profile.clone();
    let origin = origin.to_owned();
    let (sender, receiver) = mpsc::channel();
    GetNonDefaultPermissionSettingsCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| {
            unsafe { profile.GetNonDefaultPermissionSettings(&handler) }?;
            Ok(())
        }),
        Box::new(move |result, entries| {
            result?;
            let entries = entries.ok_or_else(windows::core::Error::empty)?;
            let mut length = 0;
            let mut kinds = [false; 2];
            // These are completion-owned COM objects on the view's UI apartment.
            unsafe {
                entries.Count(&mut length)?;
                for index in 0..length {
                    let entry = entries.GetValueAtIndex(index)?;
                    let mut entry_origin = PWSTR::null();
                    let mut kind = Default::default();
                    let mut state = Default::default();
                    entry.PermissionOrigin(&mut entry_origin)?;
                    let entry_origin = take_pwstr(entry_origin);
                    entry.PermissionKind(&mut kind)?;
                    entry.PermissionState(&mut state)?;
                    let slot = if kind == COREWEBVIEW2_PERMISSION_KIND_CAMERA {
                        Some(0)
                    } else if kind == COREWEBVIEW2_PERMISSION_KIND_MICROPHONE {
                        Some(1)
                    } else {
                        None
                    };
                    if let Some(slot) = slot
                        && entry_origin.trim_end_matches('/') == origin
                    {
                        if state != COREWEBVIEW2_PERMISSION_STATE_DENY || kinds[slot] {
                            return Err(windows::core::Error::empty());
                        }
                        kinds[slot] = true;
                    }
                }
            }
            sender
                .send(kinds.into_iter().filter(|found| *found).count())
                .map_err(|_| windows::core::Error::empty())
        }),
    )?;
    receiver
        .recv()
        .map_err(|_| webview2_com::Error::WindowsError(windows::core::Error::empty()))
}
