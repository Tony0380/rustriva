use serde::Deserialize;

use super::{Candidate, Error, MAX_ASSET_SIZE, REPOSITORY};

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Version([u64; 3]);

impl Version {
    pub(super) fn parse(text: &str) -> Option<Self> {
        let mut components = text.split('.').map(|part| {
            if part.is_empty()
                || !part.bytes().all(|byte| byte.is_ascii_digit())
                || (part.len() > 1 && part.starts_with('0'))
            {
                return None;
            }
            part.parse().ok()
        });
        let version = Self([
            components.next()??,
            components.next()??,
            components.next()??,
        ]);
        components.next().is_none().then_some(version)
    }
}

#[derive(Deserialize)]
pub(super) struct Release {
    tag_name: String,
    draft: Option<bool>,
    prerelease: Option<bool>,
    immutable: Option<bool>,
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    state: Option<String>,
    size: Option<u64>,
    browser_download_url: Option<String>,
    digest: Option<String>,
}

impl Release {
    fn published_version(&self) -> Option<Version> {
        if self.draft != Some(false)
            || self.immutable != Some(true)
            || self
                .published_at
                .as_deref()
                .is_none_or(|date| date.trim().is_empty())
        {
            return None;
        }
        Version::parse(self.tag_name.strip_prefix('v')?)
    }

    fn candidate(self, asset_name: &'static str) -> Result<Candidate, Error> {
        let mut assets = self
            .assets
            .into_iter()
            .filter(|asset| asset.name == asset_name);
        let asset = assets.next().ok_or(Error::InvalidVerification)?;
        let expected_url = format!(
            "https://github.com/{REPOSITORY}/releases/download/{}/{asset_name}",
            self.tag_name
        );
        if assets.next().is_some()
            || asset.state.as_deref() != Some("uploaded")
            || asset.browser_download_url.as_deref() != Some(expected_url.as_str())
        {
            return Err(Error::InvalidVerification);
        }
        let size = asset
            .size
            .filter(|&size| (1..=MAX_ASSET_SIZE).contains(&size))
            .ok_or(Error::InvalidVerification)?;
        let digest = asset
            .digest
            .as_deref()
            .and_then(parse_digest)
            .ok_or(Error::InvalidVerification)?;
        Ok(Candidate {
            version: self.tag_name[1..].to_owned(),
            is_preview: self.prerelease.ok_or(Error::InvalidResponse)?,
            asset_name,
            asset_url: expected_url,
            size,
            digest,
        })
    }
}

pub(super) fn select_candidate(
    releases: Vec<Release>,
    current_version: Version,
    asset_name: &'static str,
) -> Result<Option<Candidate>, Error> {
    let mut eligible: Vec<_> = releases
        .into_iter()
        .filter_map(|release| Some((release.published_version()?, release)))
        .filter(|(version, _)| *version > current_version)
        .collect();
    eligible.sort_unstable_by_key(|(version, _)| *version);
    let Some((version, release)) = eligible.pop() else {
        return Ok(None);
    };
    if eligible.last().is_some_and(|(other, _)| *other == version) {
        return Err(Error::InvalidResponse);
    }
    release.candidate(asset_name).map(Some)
}

fn parse_digest(value: &str) -> Option<[u8; 32]> {
    let value = value.strip_prefix("sha256:")?;
    if value.len() != 64 {
        return None;
    }
    let mut parsed = [0; 32];
    let (pairs, _) = value.as_bytes().as_chunks::<2>();
    for (byte, &[high, low]) in parsed.iter_mut().zip(pairs) {
        let high = char::from(high).to_digit(16)?;
        let low = char::from(low).to_digit(16)?;
        *byte = ((high << 4) | low) as u8;
    }
    Some(parsed)
}
