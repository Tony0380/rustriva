//! Successful top-level completions for local regular-profile history.

use webview2_com::{CoTaskMemPWSTR, NavigationCompletedEventHandler};
use windows::core::{BOOL, PWSTR, Result};
use wry::{WebView, WebViewExtWindows};

/// Subscribe once before the first navigation. The callback only queues data.
#[allow(unsafe_code)]
pub fn on_success(view: &WebView, complete: impl Fn(String) + 'static) -> Result<()> {
    let handler = NavigationCompletedEventHandler::create(Box::new(move |sender, arguments| {
        let (Some(sender), Some(arguments)) = (sender, arguments) else {
            return Ok(());
        };
        // SAFETY: Both COM interfaces belong to this UI apartment and the
        // output parameters stay alive for each call. Own the returned string
        // and release it before returning from this notification.
        unsafe {
            let mut succeeded = BOOL::default();
            arguments.IsSuccess(&mut succeeded)?;
            if succeeded.as_bool() {
                let mut source = PWSTR::null();
                sender.Source(&mut source)?;
                if !source.is_null() {
                    let owned = CoTaskMemPWSTR::from(source);
                    if let Ok(url) = owned.as_ref().as_pcwstr().to_string() {
                        complete(url);
                    }
                }
            }
        }
        Ok(())
    }));
    // SAFETY: The view retains the handler until Wry closes its controller.
    // The handler does not capture the view or its COM interfaces.
    unsafe { view.webview().add_NavigationCompleted(&handler, &mut 0) }
}
