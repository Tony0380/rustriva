use std::fs;

use serde_json::{Value, json};
use tempfile::tempdir;
use ureq::http::header::{CONTENT_ENCODING, CONTENT_LENGTH, LOCATION};
use ureq::http::{HeaderMap, HeaderValue, Response};

use super::transport::{asset_redirect, check_asset_headers, check_status};
use super::*;

const PAYLOAD: &[u8] = b"synthetic installer bytes";
const DIGEST: &str = "sha256:6aeca35cec27083d8b27cac4f37f2b906cf02a2556810863b83eabdbad366d40";

fn release(tag: &str, asset: &str) -> Value {
    json!({
        "tag_name": tag,
        "draft": false,
        "immutable": true,
        "prerelease": true,
        "published_at": "2026-12-15T00:00:00Z",
        "assets": [{
            "name": asset,
            "state": "uploaded",
            "size": PAYLOAD.len(),
            "digest": DIGEST,
            "browser_download_url": format!("https://github.com/{REPOSITORY}/releases/download/{tag}/{asset}"),
        }],
    })
}

fn parse_release(value: Value) -> Release {
    serde_json::from_value(value).unwrap()
}

fn select(releases: Vec<Value>, asset_name: &'static str) -> Result<Option<Candidate>, Error> {
    select_candidate(
        releases.into_iter().map(parse_release).collect(),
        Version::parse("0.8.0").unwrap(),
        asset_name,
    )
}

fn candidate() -> Candidate {
    select(vec![release("v0.9.0", WINDOWS_ASSET)], WINDOWS_ASSET)
        .unwrap()
        .unwrap()
}

#[test]
fn selects_numerically_newest_published_immutable_preview() {
    let mut draft = release("v1.0.0", WINDOWS_ASSET);
    draft["draft"] = true.into();
    let mut mutable = release("v2.0.0", WINDOWS_ASSET);
    mutable["immutable"] = false.into();
    let mut unpublished = release("v3.0.0", WINDOWS_ASSET);
    unpublished["published_at"] = Value::Null;
    let newest = select(
        vec![
            release("v0.10.0", WINDOWS_ASSET),
            release("v0.9.0", WINDOWS_ASSET),
            release("v10.0.0-rc.1", WINDOWS_ASSET),
            draft,
            mutable,
            unpublished,
        ],
        WINDOWS_ASSET,
    )
    .unwrap()
    .unwrap();
    assert_eq!(newest.version(), "0.10.0");
    assert_eq!(newest.asset_name(), WINDOWS_ASSET);
    assert_eq!(newest.size(), PAYLOAD.len() as u64);
    assert!(newest.is_preview());
}

#[test]
fn same_older_and_noncanonical_tags_do_not_offer_an_update() {
    let values = [
        "v0.8.0",
        "v0.7.99",
        "0.9.0",
        "v0.09.0",
        "v0.9",
        "v0.+9.0",
        "v0.9.0+build",
        "v18446744073709551616.0.0",
        "v0.9.0.1",
    ]
    .into_iter()
    .map(|tag| release(tag, MACOS_ASSET))
    .collect();
    assert!(select(values, MACOS_ASSET).unwrap().is_none());
}

#[test]
fn checks_later_pages_and_rejects_an_incomplete_scan() {
    let current = Version::parse("0.8.0").unwrap();
    let selected = scan_releases(current, MACOS_ASSET, |page| {
        if page == 1 {
            return Ok((0..PAGE_SIZE)
                .map(|index| parse_release(release(&format!("v0.7.{index}"), MACOS_ASSET)))
                .collect());
        }
        assert_eq!(page, 2);
        Ok(vec![parse_release(release("v0.9.0", MACOS_ASSET))])
    })
    .unwrap()
    .unwrap();
    assert_eq!(selected.asset_name(), MACOS_ASSET);

    let mut pages = 0;
    let result = scan_releases(current, MACOS_ASSET, |_| {
        pages += 1;
        Ok((0..PAGE_SIZE)
            .map(|index| parse_release(release(&format!("v0.7.{index}"), MACOS_ASSET)))
            .collect())
    });
    assert_eq!(result.unwrap_err(), Error::InvalidResponse);
    assert_eq!(pages, MAX_PAGES);
}

#[test]
fn newest_release_requires_one_exact_verified_asset() {
    let source = release("v0.10.0", WINDOWS_ASSET);
    for (field, invalid_values) in [
        (
            "name",
            vec![json!("Rustriva-Windows-x64.zip"), json!(MACOS_ASSET)],
        ),
        ("state", vec![json!("new"), Value::Null]),
        (
            "size",
            vec![json!(0), json!(MAX_ASSET_SIZE + 1), Value::Null],
        ),
        (
            "digest",
            vec![json!("sha256:123"), json!("sha1:123"), Value::Null],
        ),
        (
            "browser_download_url",
            vec![
                json!(format!(
                    "https://github.com/another/rustriva/releases/download/v0.10.0/{WINDOWS_ASSET}"
                )),
                json!(format!(
                    "https://github.com/{REPOSITORY}/releases/download/v0.9.0/{WINDOWS_ASSET}"
                )),
                json!(format!(
                    "https://github.com/{REPOSITORY}/releases/download/v0.10.0/{WINDOWS_ASSET}?raw=1"
                )),
                Value::Null,
            ],
        ),
    ] {
        for invalid in invalid_values {
            let mut corrupted = source.clone();
            corrupted["assets"][0][field] = invalid;
            let error = select(
                vec![release("v0.9.0", WINDOWS_ASSET), corrupted],
                WINDOWS_ASSET,
            )
            .unwrap_err();
            assert_eq!(error, Error::InvalidVerification, "{field}");
        }
    }

    let mut duplicate_asset = source.clone();
    duplicate_asset["assets"] = json!([source["assets"][0], source["assets"][0]]);
    assert_eq!(
        select(vec![duplicate_asset], WINDOWS_ASSET).unwrap_err(),
        Error::InvalidVerification,
    );
    assert_eq!(
        select(vec![source.clone(), source], WINDOWS_ASSET).unwrap_err(),
        Error::InvalidResponse,
    );
}

#[test]
fn only_exact_https_asset_hosts_can_receive_redirects() {
    let mut headers = HeaderMap::new();
    for host in [
        "release-assets.githubusercontent.com",
        "objects.githubusercontent.com",
    ] {
        let url = format!("https://{host}/a/path?opaque=signed%2Fvalue");
        headers.insert(LOCATION, HeaderValue::from_str(&url).unwrap());
        assert_eq!(asset_redirect(&headers).unwrap().to_string(), url);
    }
    headers.append(
        LOCATION,
        HeaderValue::from_static("https://objects.githubusercontent.com/asset"),
    );
    assert_eq!(asset_redirect(&headers), Err(Error::InvalidVerification));

    for url in [
        "http://objects.githubusercontent.com/asset",
        "//objects.githubusercontent.com/asset",
        "https://objects.githubusercontent.com",
        "https://objects.githubusercontent.com/asset#fragment",
        "https://objects.githubusercontent.com:443/asset",
        "https://objects.githubusercontent.com./asset",
        "https://objects.githubusercontent.com.example.test/asset",
        "https://objects.githubusercontent.com@example.test/asset",
        "https://name@objects.githubusercontent.com/asset",
        "https://github.com/Tony0380/rustriva/releases",
        "https://api.github.com/repos/Tony0380/rustriva/releases",
    ] {
        headers.insert(LOCATION, HeaderValue::from_static(url));
        assert_eq!(
            asset_redirect(&headers),
            Err(Error::InvalidVerification),
            "{url}"
        );
    }
}

#[test]
fn status_and_asset_headers_fail_closed() {
    for (status, error) in [
        (301, Error::InvalidResponse),
        (404, Error::InvalidResponse),
        (403, Error::InvalidResponse),
        (429, Error::RateLimited),
    ] {
        let response = Response::builder().status(status).body(()).unwrap();
        assert_eq!(check_status(&response), Err(error));
    }
    for (name, value) in [("retry-after", "30"), ("x-ratelimit-remaining", "0")] {
        let response = Response::builder()
            .status(403)
            .header(name, value)
            .body(())
            .unwrap();
        assert_eq!(check_status(&response), Err(Error::RateLimited));
    }

    let mut headers = HeaderMap::new();
    assert_eq!(check_asset_headers(&headers, 12), Ok(()));
    headers.insert(CONTENT_LENGTH, HeaderValue::from_static("12"));
    assert_eq!(check_asset_headers(&headers, 12), Ok(()));
    assert_eq!(
        check_asset_headers(&headers, 13),
        Err(Error::InvalidVerification)
    );
    headers.insert(CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    assert_eq!(
        check_asset_headers(&headers, 12),
        Err(Error::InvalidVerification)
    );
    headers.remove(CONTENT_ENCODING);
    headers.append(CONTENT_LENGTH, HeaderValue::from_static("12"));
    assert_eq!(
        check_asset_headers(&headers, 12),
        Err(Error::InvalidVerification)
    );
}

#[test]
fn staging_publishes_only_verified_bytes_and_preserves_existing_files() {
    let directory = tempdir().unwrap();
    let candidate = candidate();
    let destination = directory.path().join(WINDOWS_ASSET);
    let path = stage_asset(
        &candidate,
        directory.path(),
        PAYLOAD,
        |received, expected| {
            assert_eq!(destination.exists(), received == expected);
            true
        },
    )
    .unwrap();
    assert_eq!(path, destination);
    assert_eq!(fs::read(&path).unwrap(), PAYLOAD);
    candidate.verify(&path).unwrap();

    let changed = vec![b'x'; PAYLOAD.len()];
    fs::write(&path, &changed).unwrap();
    assert_eq!(candidate.verify(&path), Err(Error::InvalidVerification));
    assert_eq!(
        stage_asset(&candidate, directory.path(), PAYLOAD, |_, _| true),
        Err(Error::LocalIo),
    );
    assert_eq!(fs::read(&path).unwrap(), changed);
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
}

#[test]
fn invalid_or_cancelled_download_leaves_no_temporary_file() {
    let directory = tempdir().unwrap();
    let candidate = candidate();
    let oversize = [PAYLOAD, b"x"].concat();
    let wrong_digest = vec![b'x'; PAYLOAD.len()];
    for invalid in [&PAYLOAD[..PAYLOAD.len() - 1], &oversize, &wrong_digest] {
        assert_eq!(
            stage_asset(
                &candidate,
                directory.path(),
                invalid,
                |received, expected| {
                    assert!(received < expected);
                    true
                }
            ),
            Err(Error::InvalidVerification),
        );
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
    }

    let mut polls = 0;
    assert_eq!(
        stage_asset(&candidate, directory.path(), PAYLOAD, |_, _| {
            polls += 1;
            polls < 3
        }),
        Err(Error::Cancelled),
    );
    assert_eq!(polls, 3);
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
}
