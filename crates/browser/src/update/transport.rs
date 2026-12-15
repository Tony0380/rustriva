use std::io::{self, Read};
use std::time::{Duration, Instant};

use ureq::http::header::{ACCEPT, ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_LENGTH, LOCATION};
use ureq::http::{HeaderMap, Response, StatusCode, Uri};
use ureq::tls::{RootCerts, TlsConfig};
use ureq::{Agent, Body};

use super::{Candidate, Error, PAGE_SIZE, REPOSITORY, Release};

const METADATA_LIMIT: u64 = 2 * 1024 * 1024;
const MAX_ASSET_REDIRECTS: usize = 3;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const IO_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) struct Client(Agent);

impl Client {
    pub(super) fn new() -> Self {
        let config = Agent::config_builder()
            .https_only(true)
            .tls_config(TlsConfig::builder().root_certs(RootCerts::WebPki).build())
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .max_response_header_size(16 * 1024)
            .timeout_resolve(Some(IO_TIMEOUT))
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .timeout_recv_response(Some(IO_TIMEOUT))
            .timeout_per_read(Some(IO_TIMEOUT))
            .timeout_per_write(Some(IO_TIMEOUT))
            .user_agent("Rustriva")
            .build();
        Self(config.into())
    }

    pub(super) fn release_page(
        &self,
        page: usize,
        deadline: Instant,
    ) -> Result<Vec<Release>, Error> {
        let url = format!(
            "https://api.github.com/repos/{REPOSITORY}/releases?per_page={PAGE_SIZE}&page={page}"
        );
        let url = url.parse().map_err(|_| Error::InvalidResponse)?;
        let mut response = self.request(url, deadline, true)?;
        check_status(&response)?;
        let mut metadata = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(METADATA_LIMIT + 1)
            .read_to_end(&mut metadata)
            .map_err(|_| Error::Offline)?;
        if metadata.len() as u64 > METADATA_LIMIT {
            return Err(Error::InvalidResponse);
        }
        serde_json::from_slice(&metadata).map_err(|_| Error::InvalidResponse)
    }

    pub(super) fn asset(
        &self,
        candidate: &Candidate,
        deadline: Instant,
        on_progress: &mut impl FnMut(u64, u64) -> bool,
    ) -> Result<Response<Body>, Error> {
        let mut url = candidate
            .asset_url
            .parse()
            .map_err(|_| Error::InvalidVerification)?;
        let mut redirects = 0;
        loop {
            if !on_progress(0, candidate.size) {
                return Err(Error::Cancelled);
            }
            let response = self.request(url, deadline, false)?;
            match response.status().as_u16() {
                301 | 302 | 303 | 307 | 308 if redirects < MAX_ASSET_REDIRECTS => {
                    url = asset_redirect(response.headers())?;
                    redirects += 1;
                }
                300..=399 => return Err(Error::InvalidVerification),
                _ => {
                    check_status(&response)?;
                    check_asset_headers(response.headers(), candidate.size)?;
                    return Ok(response);
                }
            }
        }
    }

    fn request(&self, url: Uri, deadline: Instant, api: bool) -> Result<Response<Body>, Error> {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .filter(|duration| !duration.is_zero())
            .ok_or(Error::Offline)?;
        let mut request = self
            .0
            .get(url)
            .header(ACCEPT_ENCODING, "identity")
            .config()
            .timeout_global(Some(remaining))
            .build();
        if api {
            request = request
                .header(ACCEPT, "application/vnd.github+json")
                .header("x-github-api-version", "2022-11-28");
        }
        request.call().map_err(map_request_error)
    }
}

fn map_request_error(error: ureq::Error) -> Error {
    use ureq::Error as HttpError;

    match error {
        HttpError::Io(error) if error.kind() == io::ErrorKind::InvalidData => {
            Error::InvalidVerification
        }
        HttpError::ConnectionFailed
        | HttpError::HostNotFound
        | HttpError::Io(_)
        | HttpError::Timeout(_) => Error::Offline,
        HttpError::Rustls(_) | HttpError::Tls(_) | HttpError::TlsRequired => {
            Error::InvalidVerification
        }
        _ => Error::InvalidResponse,
    }
}

pub(super) fn check_status<T>(response: &Response<T>) -> Result<(), Error> {
    let status = response.status();
    if status == StatusCode::OK {
        return Ok(());
    }
    let headers = response.headers();
    if status == StatusCode::TOO_MANY_REQUESTS
        || (status == StatusCode::FORBIDDEN
            && (headers.contains_key("retry-after")
                || headers
                    .get("x-ratelimit-remaining")
                    .is_some_and(|value| value == "0")))
    {
        return Err(Error::RateLimited);
    }
    Err(Error::InvalidResponse)
}

pub(super) fn asset_redirect(headers: &HeaderMap) -> Result<Uri, Error> {
    let mut locations = headers.get_all(LOCATION).iter();
    let location = locations
        .next()
        .and_then(|value| value.to_str().ok())
        .ok_or(Error::InvalidVerification)?;
    if locations.next().is_some()
        || location.len() > 8192
        || location
            .bytes()
            .any(|byte| matches!(byte, b'#' | b'\\') || byte.is_ascii_whitespace())
    {
        return Err(Error::InvalidVerification);
    }
    let url: Uri = location.parse().map_err(|_| Error::InvalidVerification)?;
    if url.scheme_str() != Some("https")
        || !matches!(
            url.authority().map(|authority| authority.as_str()),
            Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")
        )
        || url.path().len() <= 1
    {
        return Err(Error::InvalidVerification);
    }
    Ok(url)
}

pub(super) fn check_asset_headers(headers: &HeaderMap, size: u64) -> Result<(), Error> {
    let mut lengths = headers.get_all(CONTENT_LENGTH).iter();
    if let Some(length) = lengths.next() {
        let declared = length
            .to_str()
            .ok()
            .and_then(|value| value.parse::<u64>().ok());
        if declared != Some(size) || lengths.next().is_some() {
            return Err(Error::InvalidVerification);
        }
    }
    if headers
        .get_all(CONTENT_ENCODING)
        .iter()
        .any(|value| value != "identity")
    {
        return Err(Error::InvalidVerification);
    }
    Ok(())
}
