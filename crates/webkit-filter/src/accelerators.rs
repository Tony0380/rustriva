//! AppKit key events scoped to the first responder of a regular content view.

// Virtual keys kVK_Tab and kVK_F6. For letters use the current keyboard
// layout, not the physical positions of the keys on a US keyboard.
const TAB: u16 = 0x30;
const F6: u16 = 0x61;

fn shortcut(
    key: u16,
    letter: &str,
    command: bool,
    ctrl: bool,
    shift: bool,
) -> Option<&'static str> {
    match (key, command, ctrl, shift) {
        (F6, false, false, false) => Some("address"),
        (TAB, false, true, false) => Some("next"),
        (TAB, false, true, true) => Some("previous"),
        (TAB | F6, ..) => None,
        (_, true, false, _) => match (letter, shift) {
            ("l" | "L", false) => Some("address"),
            ("t" | "T", false) => Some("new"),
            ("t" | "T", true) => Some("reopen"),
            ("w" | "W", false) => Some("close"),
            ("d" | "D", false) => Some("favorite"),
            ("o" | "O", true) => Some("favorites"),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(target_os = "macos")]
pub use appkit::{dispatch_fixture_key, dispatch_fixture_reopen, fixture_first_responder, install};

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod appkit {
    use super::{F6, TAB, shortcut};
    use block2::RcBlock;
    use objc2::{
        MainThreadMarker, MainThreadOnly, define_class, ffi, msg_send,
        rc::{Retained, Weak},
        runtime::{AnyObject, NSObject},
    };
    use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags as Flags, NSView};
    use std::ptr::{self, NonNull};
    use wry::{WebView, WebViewExtMacOS};

    struct Monitor(Retained<AnyObject>);

    fn belongs_to_view(responder: &NSView, view: &NSView) -> bool {
        ptr::eq(responder, view) || responder.isDescendantOf(view)
    }

    /// Observe the real responder in the fixture window, including WebKit's child view.
    pub fn fixture_first_responder(view: &WebView) -> bool {
        let native = view.webview();
        native.window().is_some_and(|window| {
            window.isKeyWindow()
                && !native.isHiddenOrHasHiddenAncestor()
                && window.firstResponder().is_some_and(|responder| {
                    responder
                        .downcast_ref::<NSView>()
                        .is_some_and(|responder| belongs_to_view(responder, &native))
                })
        })
    }

    impl Drop for Monitor {
        fn drop(&mut self) {
            // SAFETY: this is the unique owner of the opaque AppKit monitor
            // token. The associated view releases its owner on the UI thread.
            unsafe { NSEvent::removeMonitor(&self.0) };
        }
    }

    // Let the native view own the registration. The block holds only a weak
    // view, so closing the view also retires the monitor and host callback.
    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[ivars = Monitor]
        struct RustrivaShortcutMonitor;
    );

    fn focused_shortcut(event: &NSEvent, view: &Weak<NSView>) -> Option<&'static str> {
        let flags = event.modifierFlags();
        let key = event.keyCode();
        let command = flags.contains(Flags::Command);
        if flags.contains(Flags::Option)
            || (key != F6 && flags.contains(Flags::Function))
            || (!command && !matches!(key, TAB | F6))
        {
            return None;
        }
        let view = view.load()?;
        if view.isHiddenOrHasHiddenAncestor() {
            return None;
        }
        let window = view.window()?;
        if !window.isKeyWindow() || event.windowNumber() != window.windowNumber() {
            return None;
        }
        let responder = window.firstResponder()?;
        let focused = responder.downcast_ref::<NSView>()?;
        if !belongs_to_view(focused, &view) {
            return None;
        }
        let letter = if command {
            event.charactersIgnoringModifiers()?.to_string()
        } else {
            String::new()
        };
        shortcut(
            key,
            &letter,
            command,
            flags.contains(Flags::Control),
            flags.contains(Flags::Shift),
        )
    }

    /// Exercise the local AppKit monitor only in the isolated desktop test.
    /// Dispatch through AppKit while the verified content responder still owns focus.
    pub fn dispatch_fixture_key(view: &WebView) -> Result<(), &'static str> {
        fixture_key(view, F6, "\u{f709}", Flags::Function, false)
    }

    pub fn dispatch_fixture_reopen(view: &WebView) -> Result<(), &'static str> {
        const T: u16 = 0x11;
        let flags = Flags::Command | Flags::Shift;
        fixture_key(view, T, "T", flags, false)?;
        fixture_key(view, T, "T", flags, true)
    }

    fn fixture_key(
        view: &WebView,
        key: u16,
        characters: &str,
        flags: Flags,
        repeat: bool,
    ) -> Result<(), &'static str> {
        use objc2_app_kit::{NSApplication, NSEventType};
        use objc2_foundation::NSString;
        let native = view.webview();
        let window = native.window().ok_or("Missing fixture window.")?;
        if !fixture_first_responder(view) {
            return Err("Web content did not receive focus.");
        }
        let text = NSString::from_str(characters);
        let event=NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            NSEventType::KeyDown,Default::default(),flags,0.0,window.windowNumber(),
            None,&text,&text,repeat,key
        ).ok_or("Cannot create the fixture event.")?;
        let main = MainThreadMarker::new().ok_or("Expected the AppKit main thread")?;
        NSApplication::sharedApplication(main).sendEvent(&event);
        Ok(())
    }

    /// Install once on a blank regular view. The callback must only enqueue
    /// the command for its original view, without re-entering WebKit.
    pub fn install(
        view: &WebView,
        action: impl Fn(&'static str) + 'static,
    ) -> Result<(), &'static str> {
        static KEY: u8 = 0;
        let main = MainThreadMarker::new().ok_or("Expected the AppKit main thread")?;
        let native = view.webview();
        let weak = Weak::<NSView>::new(&native);
        let handler = RcBlock::new(move |event: NonNull<NSEvent>| {
            // SAFETY: AppKit delivers a borrowed key-down event on the main
            // thread. Return it unchanged unless the focused view handles it.
            let key = unsafe { event.as_ref() };
            if let Some(name) = focused_shortcut(key, &weak) {
                if !key.isARepeat() {
                    action(name);
                }
                ptr::null_mut()
            } else {
                event.as_ptr()
            }
        });
        // SAFETY: this local monitor returns the incoming event or nil.
        // AppKit copies the block. The private key binds a retained NSObject
        // with no overridden methods to this view's lifetime on the main thread.
        unsafe {
            let token = NSEvent::addLocalMonitorForEventsMatchingMask_handler(
                NSEventMask::KeyDown,
                &handler,
            )
            .ok_or("Cannot register the local key monitor")?;
            let owner = main
                .alloc::<RustrivaShortcutMonitor>()
                .set_ivars(Monitor(token));
            let owner: Retained<RustrivaShortcutMonitor> = msg_send![super(owner), init];
            ffi::objc_setAssociatedObject(
                Retained::as_ptr(&native).cast_mut().cast(),
                (&raw const KEY).cast(),
                Retained::as_ptr(&owner).cast_mut().cast(),
                ffi::OBJC_ASSOCIATION_RETAIN_NONATOMIC,
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_letters_control_tab_and_plain_f6_only() {
        for (letter, plain, shifted) in [
            ("l", Some("address"), None),
            ("t", Some("new"), Some("reopen")),
            ("T", Some("new"), Some("reopen")),
            ("W", Some("close"), None),
            ("d", Some("favorite"), None),
            ("O", None, Some("favorites")),
        ] {
            assert_eq!(shortcut(0, letter, true, false, false), plain);
            assert_eq!(shortcut(0, letter, true, false, true), shifted);
            for shift in [false, true] {
                assert_eq!(shortcut(0, letter, false, true, shift), None);
                assert_eq!(shortcut(0, letter, true, true, shift), None);
            }
        }
        assert_eq!(shortcut(F6, "", false, false, false), Some("address"));
        assert_eq!(shortcut(F6, "", false, false, true), None);
        assert_eq!(shortcut(TAB, "", false, true, false), Some("next"));
        assert_eq!(shortcut(TAB, "", false, true, true), Some("previous"));
        assert_eq!(shortcut(TAB, "", false, false, false), None);
        assert_eq!(shortcut(TAB, "", true, false, false), None);
    }
}
