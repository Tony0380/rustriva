//! Check official releases and stage verified installers for an explicit handoff.

mod releases;
mod transport;

use std::fmt;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use releases::{Release, Version, select_candidate};
use transport::Client;

const REPOSITORY: &str = "Tony0380/rustriva";
const PAGE_SIZE: usize = 20;
const MAX_PAGES: usize = 5;
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(180);
const MAX_ASSET_SIZE: u64 = 256 * 1024 * 1024;
const WINDOWS_ASSET: &str = "Rustriva-Windows-x64-Setup.exe";
const MACOS_ASSET: &str = "Rustriva-macOS-arm64.dmg";

#[derive(Clone, Debug)]
pub struct Candidate {
    version: String,
    is_preview: bool,
    asset_name: &'static str,
    asset_url: String,
    size: u64,
    digest: [u8; 32],
}

impl Candidate {
    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn is_preview(&self) -> bool {
        self.is_preview
    }

    pub fn asset_name(&self) -> &'static str {
        self.asset_name
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    #[cfg(windows)]
    pub fn source_url(&self) -> &str {
        &self.asset_url
    }

    /// Recheck a local copy before publishing it.
    pub fn verify(&self, path: &Path) -> Result<(), Error> {
        let file = File::open(path).map_err(|_| Error::LocalIo)?;
        let metadata = file.metadata().map_err(|_| Error::LocalIo)?;
        if !metadata.is_file() || metadata.len() != self.size {
            return Err(Error::InvalidVerification);
        }
        verify_bytes(self, file, None, Error::LocalIo, |_, _| true)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    UnsupportedPlatform,
    Offline,
    RateLimited,
    InvalidResponse,
    InvalidVerification,
    LocalIo,
    Cancelled,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnsupportedPlatform => "Updates are unavailable on this platform.",
            Self::Offline => "Could not reach the update service.",
            Self::RateLimited => "The update service rate limit was reached.",
            Self::InvalidResponse => "The update service returned an unexpected response.",
            Self::InvalidVerification => "The installer could not be verified.",
            Self::LocalIo => "Could not save or read the installer file.",
            Self::Cancelled => "The update download was cancelled.",
        })
    }
}

impl std::error::Error for Error {}

/// Check the bounded official release list, including published previews.
pub fn check(current_version: &str) -> Result<Option<Candidate>, Error> {
    let asset_name = native_asset()?;
    let current_version = Version::parse(current_version).ok_or(Error::InvalidResponse)?;
    let deadline = Instant::now() + CHECK_TIMEOUT;
    let client = Client::new();
    scan_releases(current_version, asset_name, |page| {
        client.release_page(page, deadline)
    })
}

fn native_asset() -> Result<&'static str, Error> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Ok(WINDOWS_ASSET),
        ("macos", "aarch64") => Ok(MACOS_ASSET),
        _ => Err(Error::UnsupportedPlatform),
    }
}

fn scan_releases(
    current_version: Version,
    asset_name: &'static str,
    mut load: impl FnMut(usize) -> Result<Vec<Release>, Error>,
) -> Result<Option<Candidate>, Error> {
    let mut releases = Vec::new();
    for page in 1..=MAX_PAGES {
        let mut batch = load(page)?;
        if batch.len() > PAGE_SIZE {
            return Err(Error::InvalidResponse);
        }
        let last_page = batch.len() < PAGE_SIZE;
        releases.append(&mut batch);
        if last_page {
            return select_candidate(releases, current_version, asset_name);
        }
    }
    Err(Error::InvalidResponse)
}

/// Download into a caller-owned directory and publish at the exact asset name.
/// The callback may cancel before publication. Full progress means the file is verified.
pub fn download(
    candidate: &Candidate,
    scratch_directory: &Path,
    mut on_progress: impl FnMut(u64, u64) -> bool,
) -> Result<PathBuf, Error> {
    let deadline = Instant::now() + DOWNLOAD_TIMEOUT;
    let client = Client::new();
    let mut response = client.asset(candidate, deadline, &mut on_progress)?;
    stage_asset(
        candidate,
        scratch_directory,
        response.body_mut().as_reader(),
        &mut on_progress,
    )
}

fn stage_asset(
    candidate: &Candidate,
    scratch_directory: &Path,
    reader: impl Read,
    mut on_progress: impl FnMut(u64, u64) -> bool,
) -> Result<PathBuf, Error> {
    let mut file = NamedTempFile::new_in(scratch_directory).map_err(|_| Error::LocalIo)?;
    verify_bytes(
        candidate,
        reader,
        Some(file.as_file_mut()),
        Error::Offline,
        &mut on_progress,
    )?;
    file.as_file().sync_all().map_err(|_| Error::LocalIo)?;
    // Keep cancellation available until immediately before the final name is published.
    if !on_progress(candidate.size - 1, candidate.size) {
        return Err(Error::Cancelled);
    }
    let destination = scratch_directory.join(candidate.asset_name);
    file.persist_noclobber(&destination)
        .map_err(|_| Error::LocalIo)?;
    on_progress(candidate.size, candidate.size);
    Ok(destination)
}

fn verify_bytes(
    candidate: &Candidate,
    mut reader: impl Read,
    mut output: Option<&mut File>,
    read_error: Error,
    mut on_progress: impl FnMut(u64, u64) -> bool,
) -> Result<(), Error> {
    let mut bytes = 0;
    let mut hash = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        if !on_progress(bytes.min(candidate.size - 1), candidate.size) {
            return Err(Error::Cancelled);
        }
        // Read at most one byte past the declared size to detect oversized responses.
        let limit = (candidate.size - bytes + 1).min(buffer.len() as u64) as usize;
        let count = match reader.read(&mut buffer[..limit]) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
                return Err(Error::InvalidVerification);
            }
            Err(_) => return Err(read_error),
        };
        bytes += count as u64;
        if bytes > candidate.size {
            return Err(Error::InvalidVerification);
        }
        let chunk = &buffer[..count];
        if let Some(output) = output.as_mut() {
            output.write_all(chunk).map_err(|_| Error::LocalIo)?;
        }
        hash.update(chunk);
    }
    if bytes != candidate.size || <[u8; 32]>::from(hash.finalize()) != candidate.digest {
        return Err(Error::InvalidVerification);
    }
    Ok(())
}

#[cfg(test)]
mod tests;

// Used only by the disposable native desktop scenario. The bytes are deliberately
// inert and the scenario never enables installer handoff or network transport.
pub(crate) mod fixture {
    use super::*;

    const BYTES: &[u8] = b"Rustriva native updater test fixture. This is not an installer.";

    pub fn check(current: &str) -> Result<Option<Candidate>, Error> {
        let version = Version::parse(current).ok_or(Error::InvalidResponse)?;
        let asset = native_asset()?;
        let mut parts = current.rsplitn(2, '.');
        let patch = parts
            .next()
            .and_then(|part| part.parse::<u64>().ok())
            .and_then(|patch| patch.checked_add(1))
            .ok_or(Error::InvalidResponse)?;
        let tag = format!("v{}.{patch}", parts.next().ok_or(Error::InvalidResponse)?);
        scan_releases(version, asset, |_| {
            let release = serde_json::json!({
                "tag_name": tag, "draft": false, "prerelease": true,
                "immutable": true, "published_at": "fixture",
                "assets": [{
                    "name": asset, "state": "uploaded", "size": BYTES.len(),
                    "browser_download_url": format!("https://github.com/{REPOSITORY}/releases/download/{tag}/{asset}"),
                    "digest": "sha256:bdb6f332935da0b7ff8750d046178defcb7be4574a57be5470f1d004cfbbe8bd",
                }],
            });
            let release = serde_json::from_value(release).map_err(|_| Error::InvalidResponse)?;
            Ok(vec![release])
        })
    }

    pub fn download(
        candidate: &Candidate,
        directory: &Path,
        on_progress: impl FnMut(u64, u64) -> bool,
    ) -> Result<PathBuf, Error> {
        stage_asset(candidate, directory, BYTES, on_progress)
    }
}
