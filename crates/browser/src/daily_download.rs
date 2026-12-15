//! Anonymous text saves from the regular desktop toolbar. The host checks
//! policy and obtains the destination through the native Save dialog first.
//! Native WebView downloads are handled separately and remain denied.

use std::fmt;
use std::fs;
#[cfg(any(windows, target_os = "macos"))]
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ureq::Agent;
use ureq::http::header::{
    ACCEPT, ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE,
    TRANSFER_ENCODING,
};
use ureq::http::{HeaderMap, HeaderName, StatusCode};
use ureq::tls::{RootCerts, TlsConfig};

const MAX_BYTES: usize = 1024 * 1024;
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(30);
const IO_TIMEOUT: Duration = Duration::from_secs(3);

pub(crate) struct Address(String);

impl Address {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        let address = crate::options::address(raw)?;
        let authority = raw.split_once("://")?.1.split(['/', '?', '#']).next()?;
        let (target, _) = address.split_once('#').unwrap_or((&address, ""));
        if authority.is_empty() || authority.contains('@') || target.contains('?') {
            return None;
        }
        Some(Self(target.to_owned()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Error {
    Cancelled,
    InvalidDestination,
    DestinationExists,
    Network,
    InvalidResponse,
    UnsupportedContent,
    TooLarge,
    Protection,
    LocalIo,
}

impl fmt::Display for Error {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::Cancelled => "The text save was cancelled.",
            Self::InvalidDestination => "Choose an absolute path for a new .txt file.",
            Self::DestinationExists => "The destination already exists.",
            Self::Network => "The transfer failed or timed out.",
            Self::InvalidResponse => "The address did not return a complete HTTP 200 response.",
            Self::UnsupportedContent => "The address must return uncompressed UTF-8 plain text.",
            Self::TooLarge => "This text exceeds the 1 MiB save limit.",
            Self::Protection => "The chosen folder does not support a protected text save.",
            Self::LocalIo => "The text could not be saved to the chosen folder.",
        })
    }
}

/// Call on a background worker after the user picks a new absolute .txt path.
/// The request uses no WebView state, cookies, proxy, redirects, or referrer.
/// `cancel` is checked between I/O calls and immediately before publication.
/// Once publication succeeds, cancellation cannot undo the saved file.
pub(crate) fn save_text(
    address: &Address,
    destination: &Path,
    cancel: &AtomicBool,
) -> Result<u64, Error> {
    check_cancel(cancel)?;
    let destination = checked_destination(destination)?;
    let bytes = fetch_text(address, cancel, TRANSFER_TIMEOUT, IO_TIMEOUT)?;
    publish(&bytes, &destination, cancel, mark_download)?;
    Ok(bytes.len() as u64)
}

fn checked_destination(destination: &Path) -> Result<PathBuf, Error> {
    let name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(Error::InvalidDestination)?;
    let (stem, extension) = name.rsplit_once('.').ok_or(Error::InvalidDestination)?;
    if !destination.is_absolute()
        || destination
            .components()
            .any(|part| part == Component::ParentDir)
        || !extension.eq_ignore_ascii_case("txt")
        || stem.is_empty()
        || stem.trim() != stem
        || stem.starts_with('.')
        || !stem
            .chars()
            .all(|ch| ch.is_alphanumeric() || matches!(ch, ' ' | '.' | '_' | '-'))
        || !allowed_name(stem)
    {
        return Err(Error::InvalidDestination);
    }
    let parent = destination.parent().ok_or(Error::InvalidDestination)?;
    check_path_prefix(parent)?;
    let parent = parent
        .canonicalize()
        .map_err(|_| Error::InvalidDestination)?;
    check_path_prefix(&parent)?;
    let path = parent.join(name);
    match fs::symlink_metadata(&path) {
        Ok(_) => Err(Error::DestinationExists),
        Err(error) if error.kind() == io::ErrorKind::NotFound && parent.is_dir() => Ok(path),
        Err(_) => Err(Error::InvalidDestination),
    }
}

#[cfg(windows)]
fn allowed_name(stem: &str) -> bool {
    let device = stem.split('.').next().unwrap_or_default().trim_end();
    let upper = device.to_ascii_uppercase();
    if matches!(upper.as_str(), "AUX" | "CON" | "NUL" | "PRN") {
        return false;
    }
    !matches!(
        upper
            .strip_prefix("COM")
            .or_else(|| upper.strip_prefix("LPT")),
        Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
    )
}

#[cfg(not(windows))]
fn allowed_name(_: &str) -> bool {
    true
}

#[cfg(windows)]
fn check_path_prefix(parent: &Path) -> Result<(), Error> {
    use std::path::Prefix;

    match parent.components().next() {
        Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) =>
        {
            Ok(())
        }
        _ => Err(Error::InvalidDestination),
    }
}

#[cfg(not(windows))]
fn check_path_prefix(_: &Path) -> Result<(), Error> {
    Ok(())
}

fn fetch_text(
    address: &Address,
    cancel: &AtomicBool,
    timeout: Duration,
    io_timeout: Duration,
) -> Result<Vec<u8>, Error> {
    let config = Agent::config_builder()
        .tls_config(TlsConfig::builder().root_certs(RootCerts::WebPki).build())
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .max_response_header_size(16 * 1024)
        .timeout_global(Some(timeout))
        .timeout_resolve(Some(io_timeout))
        .timeout_connect(Some(io_timeout))
        .timeout_recv_response(Some(io_timeout))
        .timeout_per_read(Some(io_timeout))
        .timeout_per_write(Some(io_timeout))
        .user_agent("Rustriva")
        .build();
    let agent: Agent = config.into();
    let response = agent
        .get(address.as_str())
        .header(ACCEPT, "text/plain")
        .header(ACCEPT_ENCODING, "identity")
        .call();
    check_cancel(cancel)?;
    let mut response = response.map_err(|_| Error::Network)?;
    if response.status() != StatusCode::OK {
        return Err(Error::InvalidResponse);
    }

    let expected = response_length(response.headers())?;
    let mut reader = response.body_mut().as_reader();
    let mut buffer = [0; 8192];
    let mut bytes = Vec::with_capacity(expected);
    loop {
        check_cancel(cancel)?;
        let count = reader.read(&mut buffer);
        check_cancel(cancel)?;
        let count = count.map_err(|error| match error.kind() {
            io::ErrorKind::UnexpectedEof | io::ErrorKind::InvalidData => Error::InvalidResponse,
            _ => Error::Network,
        })?;
        if count == 0 {
            break;
        }
        if bytes.len() + count > expected {
            return Err(Error::InvalidResponse);
        }
        bytes.extend_from_slice(&buffer[..count]);
    }
    if bytes.len() != expected {
        return Err(Error::InvalidResponse);
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| Error::UnsupportedContent)?;
    if text
        .chars()
        .any(|ch| ch.is_control() && !matches!(ch, '\t' | '\r' | '\n'))
    {
        return Err(Error::UnsupportedContent);
    }
    Ok(bytes)
}

fn response_length(headers: &HeaderMap) -> Result<usize, Error> {
    if headers.contains_key(CONTENT_RANGE) || headers.contains_key(TRANSFER_ENCODING) {
        return Err(Error::InvalidResponse);
    }
    if single_header(headers, CONTENT_ENCODING)?
        .is_some_and(|value| !value.eq_ignore_ascii_case("identity"))
        || !single_header(headers, CONTENT_TYPE)?.is_some_and(plain_text_type)
    {
        return Err(Error::UnsupportedContent);
    }
    let length = single_header(headers, CONTENT_LENGTH)?
        .filter(|value| value.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|value| value.parse::<u64>().ok())
        .ok_or(Error::InvalidResponse)?;
    if length > MAX_BYTES as u64 {
        return Err(Error::TooLarge);
    }
    Ok(length as usize)
}

fn single_header(headers: &HeaderMap, name: HeaderName) -> Result<Option<&str>, Error> {
    let mut values = headers.get_all(name).iter();
    let first = values.next();
    if values.next().is_some() {
        return Err(Error::InvalidResponse);
    }
    first
        .map(|value| value.to_str().map_err(|_| Error::InvalidResponse))
        .transpose()
}

fn plain_text_type(value: &str) -> bool {
    let mut parts = value.split(';');
    let Some(mime) = parts.next() else {
        return false;
    };
    if !mime.trim().eq_ignore_ascii_case("text/plain") {
        return false;
    }
    let Some(charset) = parts.next() else {
        return true;
    };
    charset.split_once('=').is_some_and(|(key, value)| {
        key.trim().eq_ignore_ascii_case("charset")
            && (value.trim().eq_ignore_ascii_case("utf-8")
                || value.trim().eq_ignore_ascii_case("\"utf-8\""))
    }) && parts.next().is_none()
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), Error> {
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    Ok(())
}

fn publish(
    bytes: &[u8],
    destination: &Path,
    cancel: &AtomicBool,
    protect: impl FnOnce(&Path) -> io::Result<()>,
) -> Result<(), Error> {
    check_cancel(cancel)?;
    let parent = destination.parent().ok_or(Error::InvalidDestination)?;
    let staging = Staging::new(parent).map_err(|_| Error::Protection)?;
    let mut file = tempfile::Builder::new()
        .prefix("text-")
        .suffix(".txt")
        .tempfile_in(&staging.path)
        .map_err(|_| Error::LocalIo)?;
    file.write_all(bytes).map_err(|_| Error::LocalIo)?;
    file.as_file().sync_all().map_err(|_| Error::LocalIo)?;
    protect(file.path()).map_err(|_| Error::Protection)?;
    check_cancel(cancel)?;
    file.persist_noclobber(destination).map_err(|error| {
        if error.error.kind() == io::ErrorKind::AlreadyExists {
            Error::DestinationExists
        } else {
            Error::LocalIo
        }
    })?;
    Ok(())
}

struct Staging {
    path: PathBuf,
    #[cfg(windows)]
    directory: Option<File>,
}

impl Staging {
    fn new(parent: &Path) -> io::Result<Self> {
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(io::Error::other)?;
        let path = parent.join(format!(
            ".rustriva-text-{:032x}",
            u128::from_ne_bytes(random)
        ));
        #[cfg(windows)]
        let directory = rustriva_webview2_filter::download::create_private_staging_dir(&path)?;
        #[cfg(unix)]
        create_private_staging_dir(&path)?;
        Ok(Self {
            path,
            #[cfg(windows)]
            directory: Some(directory),
        })
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        #[cfg(windows)]
        drop(self.directory.take());
        let _ = fs::remove_dir(&self.path);
    }
}

#[cfg(unix)]
fn create_private_staging_dir(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;

    fs::DirBuilder::new().mode(0o700).create(path)?;
    if let Err(error) = verify_private_staging_dir(path) {
        let _ = fs::remove_dir(path);
        return Err(error);
    }
    Ok(())
}

#[cfg(unix)]
fn verify_private_staging_dir(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    #[cfg(target_os = "macos")]
    {
        // Clear inherited extended ACLs while the directory is still empty.
        let status = std::process::Command::new("/bin/chmod")
            .arg("-N")
            .arg(path)
            .output()?;
        if !status.status.success() {
            return Err(io::Error::other("Could not clear the staging ACL"));
        }
        let status = std::process::Command::new("/bin/ls")
            .arg("-ldeq")
            .arg(path)
            .output()?;
        let listing = status.stdout.strip_suffix(b"\n").unwrap_or(&status.stdout);
        if !status.status.success()
            || !matches!(listing.get(10), Some(b' ' | b'@'))
            || listing.contains(&b'\n')
        {
            return Err(io::Error::other("Could not verify the staging ACL"));
        }
    }
    let directory = fs::symlink_metadata(path)?;
    if !directory.is_dir() || directory.mode() & 0o777 != 0o700 {
        return Err(io::Error::other("Could not verify private staging"));
    }
    Ok(())
}

#[cfg(windows)]
fn mark_download(path: &Path) -> io::Result<()> {
    const MARKER: &[u8] = b"[ZoneTransfer]\r\nZoneId=3\r\n";
    let mut stream = path.as_os_str().to_os_string();
    stream.push(":Zone.Identifier");
    let mut marker = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&stream)?;
    marker.write_all(MARKER)?;
    marker.sync_all()?;
    drop(marker);
    let mut actual = Vec::new();
    File::open(stream)?
        .take(MARKER.len() as u64 + 1)
        .read_to_end(&mut actual)?;
    if actual != MARKER {
        return Err(io::Error::other(
            "Could not verify Internet Zone provenance",
        ));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn mark_download(path: &Path) -> io::Result<()> {
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?;
    let value = format!("0081;{:x};Rustriva;", timestamp.as_secs());
    let written = Command::new("/usr/bin/xattr")
        .args(["-w", "com.apple.quarantine", &value])
        .arg(path)
        .output()?;
    if !written.status.success() {
        return Err(io::Error::other("Could not set quarantine provenance"));
    }
    let actual = Command::new("/usr/bin/xattr")
        .args(["-p", "com.apple.quarantine"])
        .arg(path)
        .output()?;
    let marker = actual.stdout.strip_suffix(b"\n").unwrap_or(&actual.stdout);
    if !actual.status.success() || marker != value.as_bytes() {
        return Err(io::Error::other("Could not verify quarantine provenance"));
    }
    File::open(path)?.sync_all()
}

#[cfg(not(any(windows, target_os = "macos")))]
fn mark_download(_: &Path) -> io::Result<()> {
    Err(io::Error::other("No supported download provenance marker"))
}

#[cfg(test)]
#[path = "daily_download/tests.rs"]
mod tests;
