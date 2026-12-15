use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use tao::{event_loop::EventLoop, window::WindowBuilder};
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
use wry::{WebContext, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

fn main() {
    if let Err(stage) = run() {
        eprintln!("WebView2 extension fixture failed at {stage}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), &'static str> {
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
    let event_loop = EventLoop::new();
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

    // The Wry instance owns these COM objects on the current UI apartment.
    let (version, profile) = unsafe {
        let env = view.environment();
        let env7 = env
            .cast::<ICoreWebView2Environment7>()
            .map_err(|_| "environment")?;
        let mut path = PWSTR::null();
        env7.UserDataFolder(&mut path).map_err(|_| "profile path")?;
        let actual = PathBuf::from(take_pwstr(path))
            .canonicalize()
            .map_err(|_| "profile path")?;
        if actual != data {
            return Err("isolated profile path");
        }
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
    println!("PASS WebView2 local MV3 fixture removed");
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
