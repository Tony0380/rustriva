//! Observe retirement of the exact test environment before its data root is reused.

use webview2_com::{
    BrowserProcessExitedEventHandler,
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_BROWSER_PROCESS_EXIT_KIND, COREWEBVIEW2_BROWSER_PROCESS_EXIT_KIND_NORMAL,
        ICoreWebView2Environment5,
    },
};
use windows::core::{Interface, Result};
use wry::{WebView, WebViewExtWindows};

pub struct Retirement {
    environment: ICoreWebView2Environment5,
    token: i64,
}

impl Retirement {
    #[allow(unsafe_code)]
    pub fn watch(view: &WebView, completed: impl Fn(bool) + 'static) -> Result<Self> {
        let environment = view.environment().cast::<ICoreWebView2Environment5>()?;
        let mut expected = 0;
        // SAFETY: The view and its environment are live on their COM apartment.
        // The output storage stays valid for each synchronous property read.
        unsafe { view.webview().BrowserProcessId(&mut expected)? };
        let handler = BrowserProcessExitedEventHandler::create(Box::new(move |_, args| {
            let normal = args.is_some_and(|args| {
                let mut actual = 0;
                let mut kind = COREWEBVIEW2_BROWSER_PROCESS_EXIT_KIND::default();
                // SAFETY: The event supplies this reference on the UI apartment.
                // Neither the callback nor its queued receipt retains it.
                let read = unsafe {
                    args.BrowserProcessId(&mut actual).is_ok()
                        && args.BrowserProcessExitKind(&mut kind).is_ok()
                };
                read && expected != 0
                    && actual == expected
                    && kind == COREWEBVIEW2_BROWSER_PROCESS_EXIT_KIND_NORMAL
            });
            completed(normal);
            Ok(())
        }));
        let mut token = 0;
        // SAFETY: Retain the environment so that the subscription remains valid
        // after the last controller closes. The handler never captures the view.
        unsafe { environment.add_BrowserProcessExited(&handler, &mut token)? };
        Ok(Self { environment, token })
    }
}

impl Drop for Retirement {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: The subscription is owned and dropped on the same UI apartment.
        let _ = unsafe { self.environment.remove_BrowserProcessExited(self.token) };
    }
}
