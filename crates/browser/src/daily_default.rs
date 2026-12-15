//! Give a regular desktop user access to the operating system's default-app UI.

/// Whether this build has a settings handoff for the current platform.
pub(crate) const fn available() -> bool {
    cfg!(any(windows, target_os = "macos"))
}

/// Call only on the UI thread after a trusted, explicit regular desktop action.
/// Success means the OS accepted the settings launch request.
pub(crate) fn open_settings() -> Result<(), &'static str> {
    #[cfg(windows)]
    {
        rustriva_webview2_filter::open_default_apps()
            .then_some(())
            .ok_or("Could not open Windows Default Apps settings.")
    }

    #[cfg(target_os = "macos")]
    {
        // The supported macOS versions place the browser picker in Desktop & Dock.
        use std::process::{Command, Stdio};

        Command::new("/usr/bin/open")
            .arg("/System/Applications/System Settings.app")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
            .then_some(())
            .ok_or("Could not open macOS System Settings.")
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    {
        Err("Default browser settings are unavailable on this platform.")
    }
}

#[cfg(all(test, not(any(windows, target_os = "macos"))))]
mod tests {
    #[test]
    fn unsupported_platform_fails_without_a_handoff() {
        assert!(!super::available());
        assert!(super::open_settings().is_err());
    }
}
