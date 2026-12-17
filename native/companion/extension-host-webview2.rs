use rustriva_webview2_filter::shutdown::Retirement;
use std::{
    cell::Cell,
    collections::BTreeSet,
    path::{Path, PathBuf},
    rc::Rc,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use tao::{
    event::Event,
    event_loop::{ControlFlow, EventLoop, EventLoopBuilder},
    platform::run_return::EventLoopExtRunReturn,
    window::WindowBuilder,
};
use webview2_com::{
    BrowserExtensionRemoveCompletedHandler, ExecuteScriptCompletedHandler,
    Microsoft::Web::WebView2::Win32::{
        ICoreWebView2, ICoreWebView2_13, ICoreWebView2BrowserExtension, ICoreWebView2Environment7,
        ICoreWebView2Profile7,
    },
    ProfileAddBrowserExtensionCompletedHandler, ProfileGetBrowserExtensionsCompletedHandler,
    take_pwstr,
};
use windows::core::{BOOL, HSTRING, Interface, PWSTR};
use wry::{WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

const RETIREMENT_TIMEOUT: Duration = Duration::from_secs(6);
type RetirementReceipt = Result<(), &'static str>;

fn main() {
    let mut teardown_failure = None;
    if let Err(stage) = run(&mut teardown_failure) {
        eprintln!("WebView2 extension fixture failed at {stage}");
        if let Some(teardown) = teardown_failure {
            eprintln!("WebView2 extension fixture teardown also failed at {teardown}");
        }
        std::process::exit(1);
    }
}

fn run(teardown_failure: &mut Option<&'static str>) -> Result<(), &'static str> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [root, identity, seed, replacement] = args.as_slice() else {
        return Err("arguments");
    };
    let root = Path::new(root);
    let identity = identity
        .to_str()
        .filter(|value| {
            value.len() == 32 && value.bytes().all(|byte| (b'a'..=b'p').contains(&byte))
        })
        .ok_or("identity")?;
    let challenges = [seed, replacement].map(|value| {
        value
            .to_str()
            .filter(|value| value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or("fixture challenge")
    });
    let [seed, replacement] = challenges;
    let (seed, replacement) = (seed?, replacement?);
    let data = root.join("profile");
    std::fs::create_dir(&data).map_err(|_| "fresh profile")?;
    let data = data.canonicalize().map_err(|_| "fresh profile path")?;
    let mut event_loop = EventLoopBuilder::<RetirementReceipt>::with_user_event().build();
    let window = WindowBuilder::new()
        .with_visible(false)
        .build(&event_loop)
        .map_err(|_| "hidden parent")?;
    let mut context = WebContext::new(Some(data.clone()));
    let page = format!("chrome-extension://{identity}/probe.html");
    let allowed = [
        format!("{page}?trial=0#{seed}"),
        format!("{page}?trial=1#{replacement}"),
    ];
    let navigation = allowed.clone();
    let view = WebViewBuilder::new_with_web_context(&mut context)
        .with_visible(false)
        .with_devtools(false)
        .with_browser_extensions_enabled(true)
        .with_navigation_handler(move |url| navigation.contains(&url))
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .build(&window)
        .map_err(|_| "WebView2 host")?;

    require_owned_profile(&view, &data)?;
    let proxy = event_loop.create_proxy();
    let closing = Rc::new(Cell::new(false));
    let callback_phase = Rc::clone(&closing);
    let retirement = Retirement::watch(&view, move |normal| {
        let _ = proxy.send_event(retirement_receipt(callback_phase.get(), normal));
    })
    .map_err(|_| "browser exit subscription")?;

    // The profile and any extension handles remain inside exercise and drop on every return.
    let primary = exercise(&view, root, identity, seed, replacement, &allowed);
    let deadline = Instant::now() + RETIREMENT_TIMEOUT;
    closing.set(true);
    drop(view);
    drop(context);
    let cleanup = wait_for_retirement(&mut event_loop, deadline);
    drop(retirement);
    if primary.is_err() {
        *teardown_failure = cleanup.err();
        return primary;
    }
    cleanup?;
    println!("PASS WebView2 local MV3 fixture removed and profile released");
    Ok(())
}

fn require_owned_profile(view: &WebView, data: &Path) -> Result<(), &'static str> {
    // The Wry instance owns these COM objects on the current UI apartment.
    let actual = unsafe {
        let env = view.environment();
        let env7 = env
            .cast::<ICoreWebView2Environment7>()
            .map_err(|_| "environment")?;
        let mut path = PWSTR::null();
        env7.UserDataFolder(&mut path).map_err(|_| "profile path")?;
        PathBuf::from(take_pwstr(path))
            .canonicalize()
            .map_err(|_| "profile path")?
    };
    if actual != data {
        return Err("isolated profile path");
    }
    Ok(())
}

fn retirement_receipt(closing: bool, normal: bool) -> RetirementReceipt {
    match (closing, normal) {
        (false, _) => Err("browser exit before controller teardown"),
        (true, false) => Err("browser exit identity or disposition"),
        (true, true) => Ok(()),
    }
}

fn wait_for_retirement(
    event_loop: &mut EventLoop<RetirementReceipt>,
    deadline: Instant,
) -> RetirementReceipt {
    let mut result = Err("browser exit event loop");
    event_loop.run_return(|event, _, control| {
        *control = ControlFlow::WaitUntil(deadline);
        if Instant::now() >= deadline {
            result = Err("browser exit deadline");
            *control = ControlFlow::Exit;
        } else if let Event::UserEvent(receipt) = event {
            result = receipt;
            *control = ControlFlow::Exit;
        }
    });
    result
}

fn exercise(
    view: &WebView,
    root: &Path,
    identity: &str,
    seed: &str,
    replacement: &str,
    allowed: &[String; 2],
) -> Result<(), &'static str> {
    // Only the already attributed view is used on its COM apartment.
    let (version, profile) = unsafe {
        let env = view.environment();
        let mut version = PWSTR::null();
        env.BrowserVersionString(&mut version)
            .map_err(|_| "runtime version")?;
        let profile = view
            .webview()
            .cast::<ICoreWebView2_13>()
            .and_then(|view| view.Profile())
            .and_then(|profile| profile.cast::<ICoreWebView2Profile7>())
            .map_err(|_| "profile extension API")?;
        (take_pwstr(version), profile)
    };
    if !version.is_empty()
        && version
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
    {
        println!("WebView2 Runtime {version}");
    } else {
        return Err("unexpected runtime version");
    }
    let baseline = inventory(&profile)?;
    if baseline.contains(identity) {
        return Err("fixture present before install");
    }
    let mut expected = baseline.clone();
    expected.insert(identity.to_owned());
    for (index, (version, challenge)) in [("1.0.0", seed), ("1.0.1", replacement)]
        .into_iter()
        .enumerate()
    {
        let extension = install(&profile, &root.join(format!("fixture-{index}")), identity)?;
        if inventory(&profile)? != expected {
            return Err("fixture inventory after install");
        }
        let stage = if index == 0 {
            "fresh install"
        } else {
            "local replacement"
        };
        println!("WebView2 {stage}: {version}, API returned enabled fixture");
        observe(
            &view.webview(),
            &allowed[index],
            &format!("worker:{version}:{challenge}"),
        )?;
        println!("WebView2 {stage}: {version}, service worker replied");
        if index == 1 {
            remove(extension)?;
        }
    }
    if inventory(&profile)? != baseline {
        return Err("post-removal inventory");
    }
    println!("WebView2 fixture removal verified");
    Ok(())
}

fn remove(extension: ICoreWebView2BrowserExtension) -> Result<(), &'static str> {
    let (send, receive) = mpsc::channel();
    BrowserExtensionRemoveCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| unsafe { extension.Remove(&handler).map_err(Into::into) }),
        Box::new(move |result| {
            let _ = send.send(result);
            Ok(())
        }),
    )
    .map_err(|_| "remove extension")?;
    receive
        .recv()
        .map_err(|_| "removal callback")?
        .map_err(|_| "removal HRESULT")?;
    Ok(())
}

fn inventory(profile: &ICoreWebView2Profile7) -> Result<BTreeSet<String>, &'static str> {
    let profile = profile.clone();
    let (send, receive) = mpsc::channel();
    ProfileGetBrowserExtensionsCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| unsafe {
            profile.GetBrowserExtensions(&handler).map_err(Into::into)
        }),
        Box::new(move |result, list| {
            let _ = send.send((result, list));
            Ok(())
        }),
    )
    .map_err(|_| "get extension inventory")?;
    let (result, list) = receive.recv().map_err(|_| "inventory callback")?;
    result.map_err(|_| "inventory HRESULT")?;
    let list = list.ok_or("inventory object")?;
    let mut count = 0;
    unsafe { list.Count(&mut count) }.map_err(|_| "inventory count")?;
    let mut ids = BTreeSet::new();
    for index in 0..count {
        let extension = unsafe { list.GetValueAtIndex(index) }.map_err(|_| "inventory entry")?;
        if !ids.insert(extension_id(&extension)?) {
            return Err("duplicate extension identity");
        }
    }
    Ok(ids)
}

fn extension_id(extension: &ICoreWebView2BrowserExtension) -> Result<String, &'static str> {
    let mut id = PWSTR::null();
    unsafe {
        extension.Id(&mut id).map_err(|_| "extension ID")?;
        Ok(take_pwstr(id))
    }
}

fn install(
    profile: &ICoreWebView2Profile7,
    path: &Path,
    identity: &str,
) -> Result<ICoreWebView2BrowserExtension, &'static str> {
    let path = HSTRING::from(path.as_os_str());
    let profile = profile.clone();
    let (send, receive) = mpsc::channel();
    ProfileAddBrowserExtensionCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| unsafe {
            profile
                .AddBrowserExtension(&path, &handler)
                .map_err(Into::into)
        }),
        Box::new(move |result, extension| {
            let _ = send.send((result, extension));
            Ok(())
        }),
    )
    .map_err(|_| "add local extension")?;
    let (result, extension) = receive.recv().map_err(|_| "installation callback")?;
    result.map_err(|_| "installation HRESULT")?;
    let extension = extension.ok_or("installation object")?;
    unsafe {
        let mut enabled = BOOL::default();
        extension
            .IsEnabled(&mut enabled)
            .map_err(|_| "enabled state")?;
        if extension_id(&extension)? != identity || !enabled.as_bool() {
            return Err("fixture identity or enabled state");
        }
    }
    Ok(extension)
}

fn observe(core: &ICoreWebView2, address: &str, expected: &str) -> Result<(), &'static str> {
    // Navigate only to the fixture. The script reads the page's receipt and cannot send a reply.
    unsafe { core.Navigate(&HSTRING::from(address)) }.map_err(|_| "extension page navigation")?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let expected = serde_json::json!([address, expected]);
    while Instant::now() < deadline {
        let core = core.clone();
        let (send, receive) = mpsc::channel();
        ExecuteScriptCompletedHandler::wait_for_async_operation(
            Box::new(move |handler| unsafe {
                core.ExecuteScript(&HSTRING::from("[location.href, document.title]"), &handler)
                    .map_err(Into::into)
            }),
            Box::new(move |result, value| {
                let _ = send.send(result.map(|_| value));
                Ok(())
            }),
        )
        .map_err(|_| "extension page readback")?;
        if let Ok(Ok(value)) = receive.recv()
            && serde_json::from_str::<serde_json::Value>(&value)
                .ok()
                .as_ref()
                == Some(&expected)
        {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err("service worker reply timeout")
}

#[cfg(test)]
mod tests {
    use super::retirement_receipt;

    #[test]
    fn browser_retirement_requires_post_close_normal_exit() {
        assert!(retirement_receipt(true, true).is_ok());
        assert!(retirement_receipt(true, false).is_err());
        assert!(retirement_receipt(false, true).is_err());
        assert!(retirement_receipt(false, false).is_err());
    }
}
