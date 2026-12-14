use rustriva_core::WebAddress;
use std::net::IpAddr;

pub(super) const MAX_BYTES: usize = 4096;

pub(super) fn sanitize(raw: &str) -> Option<String> {
    if raw.len() > MAX_BYTES || raw.trim() != raw || raw.chars().any(control) || raw.contains('\\')
    {
        return None;
    }
    // Check the raw authority before the URL parser can erase empty userinfo.
    let (scheme, rest) = raw.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    // Remove query and fragment before constructing a value for persistence.
    let address = WebAddress::parse(raw.split(['?', '#']).next()?)?;
    let canonical = address.as_str();
    let (_, rest) = canonical.split_once("://")?;
    let (authority, path) = rest.split_once('/')?;
    if canonical.len() > MAX_BYTES || !allowed_host(authority) || !valid_path(path) {
        return None;
    }
    Some(canonical.to_owned())
}

fn allowed_host(authority: &str) -> bool {
    if let Some(ipv6) = authority.strip_prefix('[') {
        return ipv6
            .split_once(']')
            .is_some_and(|(host, _)| host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()));
    }
    let host = authority
        .split(':')
        .next()
        .unwrap_or("")
        .trim_end_matches('.');
    if let Ok(ip) = host.parse::<IpAddr>() {
        return ip.is_loopback();
    }
    host == "localhost"
        || host.ends_with(".localhost")
        || (host.contains('.')
            && !host.split('.').any(str::is_empty)
            && ![
                ".local",
                ".lan",
                ".internal",
                ".localdomain",
                ".home",
                ".home.arpa",
            ]
            .iter()
            .any(|suffix| host.ends_with(suffix)))
}

fn valid_path(path: &str) -> bool {
    if !path.contains('%') {
        return true;
    }
    let mut decoded = Vec::with_capacity(path.len());
    let mut bytes = path.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let Some(high) = bytes.next().and_then(|b| char::from(b).to_digit(16)) else {
                return false;
            };
            let Some(low) = bytes.next().and_then(|b| char::from(b).to_digit(16)) else {
                return false;
            };
            decoded.push((high * 16 + low) as u8);
        } else {
            decoded.push(byte);
        }
    }
    std::str::from_utf8(&decoded).is_ok_and(|path| !path.chars().any(control))
}

fn control(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
        )
}
