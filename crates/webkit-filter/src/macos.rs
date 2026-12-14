use block2::RcBlock;
use objc2::{MainThreadMarker, rc::Retained};
use objc2_foundation::{NSDate, NSError, NSRunLoop, NSString, NSURL};
use objc2_web_kit::{WKContentRuleList, WKContentRuleListStore, WKUserContentController};
use std::{
    cell::OnceCell,
    collections::BTreeSet,
    path::Path,
    rc::Rc,
    time::{Duration, Instant},
};

pub struct Filter(Retained<WKContentRuleList>);

impl Filter {
    /// Called once on the main thread, before the event loop, toolbar or MCP
    /// server starts. Never use WebKit's persistent default rule store.
    #[allow(unsafe_code)]
    pub fn compile(scratch: &Path, origins: &BTreeSet<String>) -> Option<Self> {
        let main = MainThreadMarker::new()?;
        let directory = scratch.join("Rules");
        std::fs::create_dir(&directory).ok()?;
        let path = NSString::from_str(directory.to_str()?);
        let url = NSURL::fileURLWithPath_isDirectory(&path, true);
        let name = NSString::from_str("rustriva-agent");
        let encoded = NSString::from_str(&super::rules(origins));
        // SAFETY: the URL points to a new session directory and the main
        // thread marker is checked above. A missing store stops startup.
        let store = unsafe { WKContentRuleListStore::storeWithURL(Some(&url), main) }?;
        let result = Rc::new(OnceCell::new());
        let ready = Rc::clone(&result);
        let done = RcBlock::new(move |list: *mut WKContentRuleList, error: *mut NSError| {
            // SAFETY: WebKit calls the completion on the main thread with
            // a borrowed list or nil. Retain the successful result before
            // returning. The copied block owns its state even on timeout.
            let compiled = if error.is_null() {
                unsafe { Retained::retain(list) }
            } else {
                None
            };
            let _ = ready.set(compiled);
        });
        // SAFETY: all three arguments are non-null, typed and valid for
        // this call. WebKit copies the escaping completion block.
        unsafe {
            store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
                Some(&name),
                Some(&encoded),
                Some(&done),
            );
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        let run_loop = NSRunLoop::currentRunLoop();
        while result.get().is_none() && Instant::now() < deadline {
            run_loop.runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.01));
        }
        result.get()?.clone().map(Self)
    }

    /// Attach to a fresh incognito view before its initial navigation.
    #[allow(unsafe_code)]
    pub fn install(&self, controller: &WKUserContentController) {
        // SAFETY: both objects are live main-thread WebKit objects and
        // the list is the non-null retained result of compilation.
        unsafe { controller.addContentRuleList(&self.0) };
    }
}
