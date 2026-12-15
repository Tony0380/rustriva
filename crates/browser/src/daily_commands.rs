use crate::options::address;
use rustriva_desktop::settings::SearchProvider;
use url::Url;

const INVALID: &str = "Enter a valid absolute HTTP(S) address.";

/// Resolve one explicit regular-toolbar submission. The caller owns any
/// navigation; editing the field requires no call here.
pub fn submitted_address(raw: &str, provider: SearchProvider) -> Result<String, String> {
    let input = raw.trim();
    if input.is_empty() || raw.len() > 4096 || raw.chars().any(char::is_control) {
        return Err(INVALID.into());
    }

    if looks_like_address(input) {
        // The URL parser can repair an empty authority or discard empty
        // credentials. Treat those forms as input errors at this boundary.
        let authority = input
            .split_once(':')
            .and_then(|(_, tail)| tail.strip_prefix("//"))
            .and_then(|tail| tail.split(['/', '?', '#']).next())
            .filter(|host| !host.is_empty() && !host.contains('@'));
        if authority.is_none() || input.chars().any(char::is_whitespace) {
            return Err(INVALID.into());
        }
        return address(input).ok_or_else(|| INVALID.into());
    }

    let endpoint = match provider {
        SearchProvider::Off => return Err(INVALID.into()),
        SearchProvider::DuckDuckGo => "https://duckduckgo.com/",
        SearchProvider::Bing => "https://www.bing.com/search",
    };
    let mut url = Url::parse(endpoint).expect("fixed HTTPS search endpoint");
    url.query_pairs_mut().append_pair("q", input);
    address(url.as_str()).ok_or_else(|| "The search is too long.".into())
}

fn looks_like_address(input: &str) -> bool {
    let first = input.split_whitespace().next().unwrap_or_default();
    first.contains(':')
        || first.contains("//")
        || input.contains("://")
        || first.starts_with(['/', '\\', '['])
        || first.starts_with("./")
        || first.starts_with("../")
        || first
            .get(..4)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("www."))
        || (input == first
            && (first.contains(['/', '\\'])
                || first.eq_ignore_ascii_case("localhost")
                || first.split_once('.').is_some_and(|(left, right)| {
                    !right.is_empty() && left.chars().any(char::is_alphanumeric)
                })))
}

#[cfg(test)]
mod tests {
    use crate::controller::submitted_address;
    use rustriva_desktop::settings::SearchProvider;
    use url::Url;

    #[test]
    fn only_a_configured_provider_encodes_a_query_as_one_parameter() {
        let query = "rust + café &lang=it #文? 50%";
        assert!(submitted_address(query, SearchProvider::Off).is_err());
        for (provider, host, path) in [
            (SearchProvider::DuckDuckGo, "duckduckgo.com", "/"),
            (SearchProvider::Bing, "www.bing.com", "/search"),
        ] {
            let target = submitted_address(query, provider).unwrap();
            let url = Url::parse(&target).unwrap();
            assert_eq!(url.scheme(), "https");
            assert_eq!(url.host_str(), Some(host));
            assert_eq!(url.path(), path);
            assert_eq!(url.fragment(), None);
            assert_eq!(
                url.query_pairs().collect::<Vec<_>>(),
                [("q".into(), query.into())]
            );
            assert!(target.contains("%2B") && target.contains("%26") && target.contains("%23"));
            assert!(submitted_address(&"文".repeat(500), provider).is_err());
        }
    }

    #[test]
    fn absolute_web_addresses_take_precedence_and_malformed_ones_stay_errors() {
        for provider in [
            SearchProvider::Off,
            SearchProvider::DuckDuckGo,
            SearchProvider::Bing,
        ] {
            assert_eq!(
                submitted_address("  HTTPS://EXAMPLE.test:443/p?q=rust+%2B  ", provider),
                Ok("https://example.test/p?q=rust+%2B".into())
            );
            for input in [
                "",
                "   ",
                "hello\nworld",
                "https:example.test",
                "https:/example.test",
                "https:///example.test",
                "https//example.test",
                "https ://example.test/",
                "https://example.test:bad",
                "http://example.test/has whitespace",
                "https://@example.test/",
                "https://name:password@example.test/",
                "https://[::1",
                "file:///synthetic",
                "javascript:alert(1)",
                "rustriva://settings",
                "http://example.test\\path",
                "//example.test",
                "../synthetic record",
                "www.example.test bad path",
                "bare.example.test",
            ] {
                assert!(submitted_address(input, provider).is_err(), "{input}");
            }
        }
    }
}
