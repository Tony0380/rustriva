//! Exercise search consent and measure the viewport of a real fixture page.
use super::*;

pub(in crate::host) fn daily_content(port: u16) -> Result {
    let dir = scratch()?;
    let mut test = Scenario::DailyContent(Probe {
        port,
        key: None,
        pending: None,
        last_width: None,
        measurements: Vec::new(),
        done: false,
    });
    let result = super::super::run(dir.path().to_owned(), 1, &mut test);
    privacy::remove(dir.path())?;
    result?;
    let Scenario::DailyContent(probe) = test else {
        return Err(FAILED.into());
    };
    if !probe.done() {
        return Err(FAILED.into());
    }
    for (locale, [base, zoom, restored]) in probe.measurements {
        println!("PASS: daily content {locale} width={base}/{zoom}/{restored} search=explicit");
    }
    Ok(())
}

/// A checked fixture maps only the already resolved provider URL to loopback.
/// The real host still authorizes the resulting navigation against its origin list.
pub(in crate::host::windows) fn search_target(port: u16, address: String) -> Result<String> {
    let url = url::Url::parse(&address).map_err(|_| FAILED)?;
    let fixture = format!("http://127.0.0.1:{port}");
    if url.origin().ascii_serialization() == fixture {
        return Ok(address);
    }
    let provider = match (url.scheme(), url.host_str(), url.path()) {
        ("https", Some("duckduckgo.com"), "/") => "duckduckgo",
        ("https", Some("www.bing.com"), "/search") => "bing",
        _ => return Err("The search fixture received an unexpected endpoint.".into()),
    };
    let mut query = url.query_pairs();
    if url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || !query
            .next()
            .is_some_and(|(key, value)| key == "q" && !value.is_empty())
        || query.next().is_some()
    {
        return Err("The search fixture received an unexpected query shape.".into());
    }
    let encoded = url.query().ok_or(FAILED)?;
    Ok(format!("{fixture}/search/{provider}?{encoded}"))
}

pub(in crate::host::windows) struct Probe {
    pub(super) port: u16,
    key: Option<u64>,
    pending: Option<(u32, u64)>,
    last_width: Option<u16>,
    measurements: Vec<(&'static str, [u16; 3])>,
    done: bool,
}

impl Probe {
    pub(super) fn done(&self) -> bool {
        self.done && self.measurements.len() == 2
    }

    pub(super) fn step(
        &mut self,
        browser: &mut Browser,
        key: u64,
        event: &Message,
        text: &str,
    ) -> Result<Option<bool>> {
        if text == "ready" && self.key.is_none() {
            let host = browser.host_mut(key)?;
            if host.role != Role::Regular(1) || !host.disposable {
                return Err(FAILED.into());
            }
            self.key = Some(key);
            host.window.set_visible(true);
            host.send_state()?;
            host.toolbar
                .evaluate_script(include_str!("../../../check-daily-content.js"))
                .map_err(|_| FAILED)?;
            return Ok(Some(false));
        }
        if self.key != Some(key) {
            return Ok(None);
        }
        if matches!(event, Message::FixtureViewport(_)) || text == "daily-content-sample" {
            let host = browser.host_mut(key)?;
            let tab = host.session.tab().id;
            if !host.disposable || host.dialog() || host.visible != Some(tab) {
                return Err("The viewport sample requires the active fixture view.".into());
            }
            let view = host.views.get(&tab).ok_or(FAILED)?;
            let address = view.url().map_err(|_| FAILED)?;
            if host.session.tab().address.as_deref() != Some(&address)
                || !host.access.allows(&address)
            {
                return Err("The viewport sample lost its active projection.".into());
            }
            let projection = (tab, host.intent);
            if let Message::FixtureViewport(width) = event {
                if self.pending.take() != Some(projection) {
                    return Err("The viewport sample lost its active projection.".into());
                }
                self.last_width = *width;
                host.toolbar
                    .evaluate_script(&format!("window.dailyContentSample({})", json!(width)))
                    .map_err(|_| FAILED)?;
            } else {
                if self.pending.replace(projection).is_some() {
                    return Err(FAILED.into());
                }
                let route = host.proxy.clone();
                view.evaluate_script_with_callback(
                    "document.documentElement.clientWidth",
                    move |raw| {
                        let width = raw.parse::<u16>().ok().filter(|n| (120..=8192).contains(n));
                        let _ = route.send_event(Message::FixtureViewport(width));
                    },
                )
                .map_err(|_| FAILED)?;
            }
            return Ok(Some(false));
        }
        if let Some(stage) = text.strip_prefix("daily-content-error:") {
            let stage = match stage {
                "ready" => "ready",
                "baseline" => "baseline",
                "zoom-apply" => "zoom-apply",
                "zoom-close" => "zoom-close",
                "zoom-read" => "zoom-read",
                "zoom-ratio" => "zoom-ratio",
                "restore-apply" => "restore-apply",
                "restore-close" => "restore-close",
                "restore-read" => "restore-read",
                "restore-ratio" => "restore-ratio",
                "contrast" => "contrast",
                "density" => "density",
                "search-off" => "search-off",
                "search-on" => "search-on",
                "search-receipt" => "search-receipt",
                _ => return Err(FAILED.into()),
            };
            return Err(format!(
                "Daily content check failed. stage={stage} last_width={}",
                self.last_width.unwrap_or(0)
            ));
        }
        if let Some(raw) = text.strip_prefix("daily-content-width:") {
            let (locale, raw) = raw.split_once(':').ok_or(FAILED)?;
            let locale = match (self.measurements.len(), locale) {
                (0, "en") => "en",
                (1, "it") => "it",
                _ => return Err(FAILED.into()),
            };
            let [base, zoom, restored] = parse_widths(raw).ok_or(FAILED)?;
            let host = browser.host_mut(key)?;
            if self.last_width != Some(restored)
                || host.session.language != locale
                || host.dialog()
                || !host.visible.is_some_and(|id| host.views.contains_key(&id))
            {
                return Err(FAILED.into());
            }
            self.measurements.push((locale, [base, zoom, restored]));
            return Ok(Some(false));
        }
        if text == "daily-content-ok" && self.measurements.len() == 2 {
            self.done = true;
            return Ok(Some(true));
        }
        Ok(None)
    }
}

fn parse_widths(raw: &str) -> Option<[u16; 3]> {
    let mut values = raw.split(':');
    let mut next = || {
        values
            .next()?
            .parse::<u16>()
            .ok()
            .filter(|n| (120..=8192).contains(n))
    };
    let [base, zoom, restored] = [next()?, next()?, next()?];
    let scaled = u32::from(zoom) * 100;
    (values.next().is_none()
        && (77 * u32::from(base)..=83 * u32::from(base)).contains(&scaled)
        && restored.abs_diff(base) <= 2)
        .then_some([base, zoom, restored])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_preserves_encoded_queries_and_rejects_other_routes() {
        assert_eq!(
            search_target(8123, "https://duckduckgo.com/?q=caf%C3%A9+%2B%26".into()).unwrap(),
            "http://127.0.0.1:8123/search/duckduckgo?q=caf%C3%A9+%2B%26"
        );
        for address in [
            "http://127.0.0.1:8124/page",
            "http://duckduckgo.com/?q=test",
            "https://duckduckgo.com/path?q=test",
            "https://www.bing.com/search?q=test&q=extra",
            "https://www.bing.com/search?q=test#fragment",
            "https://example.test/?q=test",
        ] {
            assert!(search_target(8123, address.into()).is_err());
        }
    }

    #[test]
    fn viewport_measurements_require_real_change_and_restoration() {
        assert_eq!(parse_widths("1220:976:1220"), Some([1220, 976, 1220]));
        for invalid in ["1220:1220:1220", "1220:976:976", "1220:976:1220:1", "0:0:0"] {
            assert!(parse_widths(invalid).is_none());
        }
    }
}
