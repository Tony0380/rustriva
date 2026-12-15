use super::{Browser, Host, Message, Result, Role};
use crate::daily_download::{self, Address, Error};
use rustriva_trust::policy::{Context, Operation};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};

pub(super) struct TextSave {
    window: u64,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Drop for TextSave {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Host {
    fn text_save_window_is_focused(&self) -> bool {
        #[cfg(windows)]
        {
            use tao::platform::windows::WindowExtWindows;

            // WebView2 can hold keyboard focus while Tao's thread-local active
            // window differs from the top-level window the user is using.
            rustriva_webview2_filter::is_foreground_window(self.window.hwnd())
        }
        #[cfg(target_os = "macos")]
        {
            self.window.is_focused()
        }
    }

    pub(super) fn text_save_source(&self) -> Option<Address> {
        if !matches!(self.role, Role::Regular(_))
            || self.disposable
            || self.persistence != "applied"
            || self
                .policy
                .check(Context::Regular, Operation::Downloads)
                .is_err()
        {
            return None;
        }
        let address = Address::parse(self.session.tab().address.as_deref()?)?;
        self.access.allows(address.as_str()).then_some(address)
    }

    fn text_save_status(&self, status: &str) {
        let _ = self.toolbar.evaluate_script(&format!(
            "window.dailyTextSaveStatus?.({})",
            serde_json::json!(status)
        ));
    }
}

impl Browser {
    pub(super) fn start_text_save(&mut self, key: u64, profile: u8) -> Result {
        let host = &self.hosts[&key];
        if !host.daily_open
            || !host.window.is_visible()
            || !host.text_save_window_is_focused()
            || self.profiles[&profile].control.active() != host.window_id
        {
            return Ok(());
        }
        let Some(address) = host.text_save_source() else {
            host.text_save_status("unavailable");
            return Ok(());
        };
        if self.text_save.is_some() {
            host.text_save_status("busy");
            return Ok(());
        }
        let italian = host.session.language == "it";
        let title = if italian {
            "Salva una copia anonima del testo"
        } else {
            "Save an anonymous text copy"
        };
        let label = if italian { "Testo UTF-8" } else { "UTF-8 text" };
        let Some(destination) = rfd::FileDialog::new()
            .set_parent(&host.window)
            .set_title(title)
            .set_file_name("download.txt")
            .add_filter(label, &["txt"])
            .save_file()
        else {
            host.text_save_status("cancelled");
            return Ok(());
        };
        let events = self.events.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let Ok(worker) = thread::Builder::new()
            .name("rustriva-text-save".into())
            .spawn(move || {
                let result = daily_download::save_text(&address, &destination, &worker_cancel);
                let _ = events.send_event(Message::TextSave(key, result));
            })
        else {
            host.text_save_status("error");
            return Ok(());
        };
        self.text_save = Some(TextSave {
            window: key,
            cancel,
            worker: Some(worker),
        });
        host.text_save_status("saving");
        Ok(())
    }

    pub(super) fn cancel_text_save(&self, key: u64) {
        if let Some(save) = &self.text_save
            && save.window == key
        {
            save.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub(super) fn finish_text_save(&mut self, key: u64, result: std::result::Result<u64, Error>) {
        if self
            .text_save
            .as_ref()
            .is_none_or(|save| save.window != key)
        {
            return;
        }
        drop(self.text_save.take());
        let Some(host) = self.hosts.get(&key) else {
            return;
        };
        if host.daily_open {
            host.text_save_status(match result {
                Ok(_) => "saved",
                Err(Error::Cancelled) => "cancelled",
                Err(Error::DestinationExists) => "exists",
                Err(Error::UnsupportedContent | Error::InvalidResponse | Error::TooLarge) => {
                    "unsupported"
                }
                Err(Error::InvalidDestination | Error::Protection) => "destination",
                Err(Error::Network | Error::LocalIo) => "error",
            });
        } else if result.is_ok() {
            host.notice("saved");
        }
    }
}
