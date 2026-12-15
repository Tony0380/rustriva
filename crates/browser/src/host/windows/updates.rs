use super::{Browser, Message, Result, Role};
use crate::update::{self, Candidate, Error};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tao::event_loop::EventLoopProxy;
use tempfile::{NamedTempFile, TempDir};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const PERIOD: Duration = Duration::from_secs(86_400);
const STARTUP_DELAY: Duration = Duration::from_secs(90);

pub(in crate::host) enum Event {
    Checked(std::result::Result<Option<Candidate>, Error>),
    Progress(u8),
    Downloaded(std::result::Result<Downloaded, Error>),
}

pub(in crate::host) struct Downloaded {
    _directory: TempDir,
    candidate: Candidate,
    path: PathBuf,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Preference {
    periodic: bool,
    last_check: u64,
}

pub(super) struct Updates {
    enabled: bool,
    fixture: bool,
    preference_path: Option<PathBuf>,
    preference: Preference,
    next: Option<Instant>,
    phase: &'static str,
    candidate: Option<Candidate>,
    downloaded: Option<Downloaded>,
    saved: Option<PathBuf>,
    progress: u8,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Updates {
    pub(super) fn new(enabled: bool, root: &Path) -> Self {
        let preference_path = root
            .parent()
            .filter(|_| enabled && installed())
            .map(|directory| directory.join("updates.json"));
        let preference = preference_path
            .as_deref()
            .and_then(read_preference)
            .unwrap_or_default();
        let next = next_periodic(&preference);
        Self {
            enabled,
            fixture: false,
            preference_path,
            preference,
            next,
            phase: if enabled { "idle" } else { "blocked" },
            candidate: None,
            downloaded: None,
            saved: None,
            progress: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            worker: None,
        }
    }

    pub(super) fn enable_fixture(&mut self) -> Result {
        if self.enabled || self.fixture || self.preference_path.is_some() {
            return Err(super::FAILED.into());
        }
        self.fixture = true;
        self.phase = "idle";
        Ok(())
    }

    fn snapshot(&self) -> Value {
        json!({
            "version": VERSION, "channel": "preview", "status": self.phase,
            "available": self.candidate.as_ref().map(Candidate::version),
            "availableChannel": self.candidate.as_ref().map(|value| if value.is_preview() { "preview" } else { "stable" }),
            "file": self.saved.as_deref().and_then(Path::file_name).and_then(|name| name.to_str())
                .or_else(|| self.downloaded.as_ref().map(|value| value.candidate.asset_name())),
            "progress": self.progress, "installed": self.preference_path.is_some(),
            "periodic": self.preference.periodic,
        })
    }

    fn set_periodic(&mut self, periodic: bool) {
        if self.preference_path.is_none() {
            return;
        }
        let value = Preference {
            periodic,
            last_check: self.preference.last_check,
        };
        if self.save_preference(&value).is_ok() {
            self.preference = value;
            self.next = next_periodic(&self.preference);
        } else if self.worker.is_none() {
            self.phase = "preference-error";
        }
    }

    fn save_preference(&self, value: &Preference) -> io::Result<()> {
        let path = self
            .preference_path
            .as_ref()
            .ok_or_else(|| io::Error::other("No installed copy."))?;
        let folder = path
            .parent()
            .ok_or_else(|| io::Error::other("No update settings directory."))?;
        let mut pending = NamedTempFile::new_in(folder)?;
        serde_json::to_writer(&mut pending, value)?;
        pending.as_file().sync_all()?;
        pending.persist(path)?;
        Ok(())
    }

    fn check(&mut self, proxy: EventLoopProxy<Message>) {
        if self.worker.is_some() || !(self.enabled || self.fixture) {
            return;
        }
        self.downloaded = None;
        self.saved = None;
        self.candidate = None;
        self.phase = "checking";
        if self.preference.periodic {
            self.preference.last_check = unix_now();
            if self.save_preference(&self.preference).is_err() {
                self.preference.periodic = false;
            }
        }
        self.next = next_periodic(&self.preference);
        let fixture = self.fixture;
        self.worker = Some(thread::spawn(move || {
            let result = if fixture {
                update::fixture::check(VERSION)
            } else {
                update::check(VERSION)
            };
            let _ = proxy.send_event(Message::Update(Event::Checked(result)));
        }));
    }

    fn download(&mut self, proxy: EventLoopProxy<Message>) {
        if self.worker.is_some() || !(self.enabled || self.fixture) || self.downloaded.is_some() {
            return;
        }
        let Some(candidate) = self.candidate.clone() else {
            return;
        };
        self.phase = "downloading";
        self.progress = 0;
        self.cancel.store(false, Ordering::Relaxed);
        let cancel = self.cancel.clone();
        let fixture = self.fixture;
        self.worker = Some(thread::spawn(move || {
            let result = (|| {
                let directory = tempfile::Builder::new()
                    .prefix("rustriva-update-")
                    .tempdir()
                    .map_err(|_| Error::LocalIo)?;
                let mut last = 0;
                let progress = |done: u64, size: u64| {
                    if cancel.load(Ordering::Relaxed) {
                        return false;
                    }
                    let percent = ((done.saturating_mul(100) / size.max(1)).min(99)) as u8;
                    if percent > last {
                        last = percent;
                        if proxy
                            .send_event(Message::Update(Event::Progress(percent)))
                            .is_err()
                        {
                            return false;
                        }
                    }
                    true
                };
                let path = if fixture {
                    update::fixture::download(&candidate, directory.path(), progress)
                } else {
                    update::download(&candidate, directory.path(), progress)
                }?;
                Ok(Downloaded {
                    _directory: directory,
                    candidate,
                    path,
                })
            })();
            let _ = proxy.send_event(Message::Update(Event::Downloaded(result)));
        }));
    }

    fn join(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }

    fn receive(&mut self, event: Event) {
        match event {
            Event::Progress(value) => self.progress = value,
            Event::Checked(result) => {
                self.join();
                match result {
                    Ok(Some(value)) => {
                        self.candidate = Some(value);
                        self.phase = "available";
                    }
                    Ok(None) => self.phase = "current",
                    Err(error) => self.phase = status(error),
                }
            }
            Event::Downloaded(result) => {
                self.join();
                match result {
                    Ok(value) => {
                        self.downloaded = Some(value);
                        self.phase = "ready";
                        self.progress = 100;
                    }
                    Err(Error::Cancelled) => self.phase = "available",
                    Err(error) => self.phase = status(error),
                }
            }
        }
    }
}

impl Drop for Updates {
    fn drop(&mut self) {
        if self.phase == "checking" {
            // Metadata checks hold no file resources and must not delay exit.
            return;
        }
        self.cancel.store(true, Ordering::Relaxed);
        self.join();
    }
}

fn status(error: Error) -> &'static str {
    match error {
        Error::Offline => "offline",
        Error::RateLimited => "busy",
        Error::Cancelled => "idle",
        _ => "untrusted",
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn next_periodic(value: &Preference) -> Option<Instant> {
    value.periodic.then(|| {
        let elapsed = Duration::from_secs(unix_now().saturating_sub(value.last_check));
        Instant::now() + PERIOD.saturating_sub(elapsed).max(STARTUP_DELAY)
    })
}

fn read_preference(path: &Path) -> Option<Preference> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(257)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > 256 {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

#[cfg(windows)]
fn installed() -> bool {
    let Some(base) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else {
        return false;
    };
    let expected = base.join("Programs/Rustriva/versions").join(VERSION);
    let Ok(directory) = expected.canonicalize() else {
        return false;
    };
    std::env::current_exe()
        .and_then(|path| path.canonicalize())
        .is_ok_and(|path| directory.join("rustriva.exe") == path)
        && fs::File::open(directory.join(".rustriva-installed")).is_ok_and(|file| {
            let mut bytes = Vec::new();
            file.take(80).read_to_end(&mut bytes).is_ok()
                && bytes == b"Rustriva developer preview installation v1\n"
        })
}

#[cfg(target_os = "macos")]
fn installed() -> bool {
    let relative = "Applications/Rustriva.app/Contents/MacOS/Rustriva";
    let global = Path::new("/").join(relative);
    let user = std::env::var_os("HOME").map(|home| PathBuf::from(home).join(relative));
    std::env::current_exe()
        .and_then(|path| path.canonicalize())
        .is_ok_and(|path| path == global || user.as_ref() == Some(&path))
}

fn save_verified(downloaded: &Downloaded, destination: &Path) -> io::Result<()> {
    let extension = Path::new(downloaded.candidate.asset_name()).extension();
    if !matches!((extension.and_then(|ext| ext.to_str()), destination.extension().and_then(|ext| ext.to_str())),
        (Some(wanted), Some(actual)) if wanted.eq_ignore_ascii_case(actual))
    {
        return Err(io::Error::other("Expected the installer file extension."));
    }
    let folder = destination
        .parent()
        .filter(|path| path.is_absolute())
        .ok_or_else(|| io::Error::other("Expected an absolute download folder."))?;
    let mut pending = NamedTempFile::new_in(folder)?;
    let source = fs::File::open(&downloaded.path)?;
    let count = io::copy(
        &mut source.take(downloaded.candidate.size() + 1),
        &mut pending,
    )?;
    if count != downloaded.candidate.size() {
        return Err(io::Error::other("Installer size mismatch."));
    }
    pending.as_file().sync_all()?;
    downloaded
        .candidate
        .verify(pending.path())
        .map_err(io::Error::other)?;
    mark_download(pending.path())?;
    pending.persist_noclobber(destination)?;
    Ok(())
}

#[cfg(windows)]
fn mark_download(path: &Path) -> io::Result<()> {
    let mut stream = path.as_os_str().to_os_string();
    stream.push(":Zone.Identifier");
    fs::write(stream, b"[ZoneTransfer]\r\nZoneId=3\r\n")
}

#[cfg(windows)]
fn downloads() -> io::Result<PathBuf> {
    rustriva_webview2_filter::download::directory().map_err(io::Error::other)
}

#[cfg(windows)]
fn reveal(path: &Path) -> io::Result<()> {
    rustriva_webview2_filter::download::reveal(path).map_err(io::Error::other)
}

#[cfg(windows)]
fn open_installer(
    path: &Path,
    candidate: &Candidate,
    window: &tao::window::Window,
) -> io::Result<()> {
    use tao::platform::windows::WindowExtWindows;
    let mut stream = path.as_os_str().to_os_string();
    stream.push(":Zone.Identifier");
    let mut marker = String::new();
    fs::File::open(stream)?
        .take(1024)
        .read_to_string(&mut marker)?;
    if marker.lines().next() != Some("[ZoneTransfer]")
        || !marker.lines().any(|line| line == "ZoneId=3")
    {
        return Err(io::Error::other(
            "The installer has no expected Internet Zone marker.",
        ));
    }
    rustriva_webview2_filter::download::open_attachment(path, candidate.source_url(), window.hwnd())
        .map_err(io::Error::other)
}

#[cfg(target_os = "macos")]
fn downloads() -> io::Result<PathBuf> {
    std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join("Downloads"))
        .filter(|path| path.is_absolute())
        .ok_or_else(|| io::Error::other("No Downloads folder."))
}

#[cfg(target_os = "macos")]
fn reveal(path: &Path) -> io::Result<()> {
    let status = std::process::Command::new("/usr/bin/open")
        .arg("-R")
        .arg(path)
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(
            "Could not select the installer in Finder.",
        ))
    }
}

#[cfg(target_os = "macos")]
fn mark_download(path: &Path) -> io::Result<()> {
    let value = format!("0081;{:x};Rustriva;", unix_now());
    let output = std::process::Command::new("/usr/bin/xattr")
        .args(["-w", "com.apple.quarantine", &value])
        .arg(path)
        .output()?;
    if output.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(
            "The download quarantine could not be marked.",
        ))
    }
}

#[cfg(target_os = "macos")]
fn open_installer(path: &Path, _: &Candidate, _: &tao::window::Window) -> io::Result<()> {
    let quarantine = std::process::Command::new("/usr/bin/xattr")
        .args(["-p", "com.apple.quarantine"])
        .arg(path)
        .output()?;
    if !quarantine.status.success() || !quarantine.stdout.starts_with(b"0081;") {
        return Err(io::Error::other(
            "The disk image has no expected quarantine marker.",
        ));
    }
    let status = std::process::Command::new("/usr/bin/open")
        .arg(path)
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other("Finder could not open the disk image."))
    }
}

impl Browser {
    pub(super) fn update_event(&mut self, event: Event) -> Result {
        self.updates.receive(event);
        self.render_about()
    }

    pub(super) fn update_schedule(&mut self, now: Instant) -> Option<Instant> {
        use rustriva_trust::policy::{Context, Operation};
        self.policy
            .check(Context::Regular, Operation::Updates)
            .ok()?;
        let next = self.updates.next?;
        if next > now {
            return Some(next);
        }
        if !self
            .hosts
            .values()
            .any(|host| matches!(host.role, Role::Regular(_)))
        {
            return None;
        }
        if self.updates.worker.is_none() && self.updates.downloaded.is_none() {
            self.updates.check(self.events.clone());
        } else {
            self.updates.next = Some(now + STARTUP_DELAY);
        }
        self.updates.next
    }

    pub(super) fn about_command(&mut self, key: u64, command: &str) -> Result {
        use rustriva_trust::policy::{Context, Operation};
        let host = self.host_mut(key)?;
        if command == "updates-close" {
            return host.close_about();
        }
        let accesses_installer = matches!(
            command,
            "updates-download" | "updates-save" | "updates-show" | "updates-open"
        );
        if !matches!(host.role, Role::Regular(_))
            || host
                .policy
                .check(Context::Regular, Operation::Updates)
                .is_err()
            || (accesses_installer
                && host
                    .policy
                    .check(Context::Regular, Operation::Downloads)
                    .is_err())
        {
            host.notice("policyDenied");
            return Ok(());
        }
        if command == "updates" {
            if host.about_open || host.dialog() || host.persistence != "applied" {
                return Ok(());
            }
            host.about_open = true;
            host.layout();
            let _ = host.toolbar.focus();
            if self.updates.downloaded.is_none() {
                self.updates.check(self.events.clone());
            }
        } else if host.about_open && host.persistence == "applied" {
            match command {
                "updates-check" => self.updates.check(self.events.clone()),
                "updates-download" => self.updates.download(self.events.clone()),
                "updates-cancel" if self.updates.phase == "downloading" => {
                    self.updates.cancel.store(true, Ordering::Relaxed);
                    self.updates.phase = "cancelling";
                }
                "updates-periodic-on" => self.updates.set_periodic(true),
                "updates-periodic-off" => self.updates.set_periodic(false),
                "updates-save" if self.updates.enabled => {
                    if let Some(downloaded) = &self.updates.downloaded
                        && let Some(file) = rfd::FileDialog::new()
                            .set_file_name(downloaded.candidate.asset_name())
                            .save_file()
                    {
                        if save_verified(downloaded, &file).is_ok() {
                            self.updates.saved = Some(file);
                            self.updates.phase = "saved";
                        } else {
                            self.updates.phase = "save-error";
                        }
                    }
                }
                "updates-show" | "updates-open" if self.updates.enabled => {
                    let open = command == "updates-open";
                    let host = &self.hosts[&key];
                    if open && self.updates.downloaded.is_some() && !confirm_open(host) {
                        return Ok(());
                    }
                    if let Some(downloaded) = &self.updates.downloaded {
                        let result = (|| {
                            if self.updates.saved.is_none() {
                                let folder = downloads()?;
                                let asset = downloaded.candidate.asset_name();
                                let suffix = asset.strip_prefix("Rustriva-").unwrap_or(asset);
                                let file = folder.join(format!(
                                    "Rustriva-{}-{suffix}",
                                    downloaded.candidate.version()
                                ));
                                save_verified(downloaded, &file)?;
                                self.updates.saved = Some(file);
                            }
                            let file = self
                                .updates
                                .saved
                                .as_deref()
                                .ok_or_else(|| io::Error::other("No saved installer."))?;
                            downloaded
                                .candidate
                                .verify(file)
                                .map_err(io::Error::other)?;
                            if open {
                                open_installer(file, &downloaded.candidate, &host.window)
                            } else {
                                reveal(file)
                            }
                        })();
                        self.updates.phase = match (result.is_ok(), open) {
                            (true, true) => "handed-off",
                            (true, false) => "saved",
                            (false, true) if self.updates.saved.is_some() => "open-error",
                            (false, _) => "save-error",
                        };
                    }
                }
                _ => {}
            }
        }
        self.render_about()
    }

    fn render_about(&self) -> Result {
        let snapshot = self.updates.snapshot();
        let script = format!("window.renderUpdates?.({snapshot})");
        for host in self.hosts.values().filter(|host| host.about_open) {
            host.toolbar
                .evaluate_script(&script)
                .map_err(|_| super::FAILED)?;
        }
        Ok(())
    }
}

impl super::super::Host {
    pub(super) fn close_about(&mut self) -> Result {
        if self.about_open {
            self.about_open = false;
            self.layout();
            self.toolbar
                .evaluate_script("window.renderUpdates?.(null)")
                .map_err(|_| super::FAILED)?;
        }
        Ok(())
    }
}

fn confirm_open(host: &super::super::Host) -> bool {
    let (title, description) = match host.session.language.as_str() {
        "it" => (
            "Aprire il programma di installazione?",
            "Il sistema controllerà il file. Chiudi Rustriva prima di applicare l’aggiornamento.",
        ),
        _ => (
            "Open the installer?",
            "Your system will check the file. Quit Rustriva before applying the update.",
        ),
    };
    rfd::MessageDialog::new()
        .set_parent(&host.window)
        .set_title(title)
        .set_description(description)
        .set_buttons(rfd::MessageButtons::OkCancel)
        .show()
        == rfd::MessageDialogResult::Ok
}
