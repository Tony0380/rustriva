//! Types shared by the trusted toolbar and the regular desktop host.
use rustriva_desktop::settings::{SearchProvider as BrowserSearch, StartupMode};
use rustriva_store::daily_preferences::{DailyPreferences, Search, Startup};
use rustriva_trust::policy::{Context, Contrast, DailyKey, Operation, Policy, SearchProvider};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const KEYS: [DailyKey; 5] = [
    DailyKey::Startup,
    DailyKey::Zoom,
    DailyKey::Contrast,
    DailyKey::Search,
    DailyKey::Compact,
];

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub startup: &'static str,
    pub zoom: u16,
    pub contrast: bool,
    pub search: &'static str,
    pub completed: bool,
    pub managed: Vec<&'static str>,
    pub regular: bool,
    pub onboarding_available: bool,
    pub default_available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<&'static str>,
}

pub fn startup(policy: Policy, saved: &DailyPreferences) -> StartupMode {
    use rustriva_trust::policy::Startup as Managed;
    match policy.startup() {
        Some(Managed::Restore) => StartupMode::RestorePlaceholders,
        Some(Managed::NewTab) => StartupMode::NewTab,
        None => match saved.startup {
            Startup::Restore => StartupMode::RestorePlaceholders,
            Startup::NewTab => StartupMode::NewTab,
        },
    }
}

pub fn search(policy: Policy, saved: &DailyPreferences) -> BrowserSearch {
    let preference = match saved.search {
        Search::Off => SearchProvider::Off,
        Search::DuckDuckGo => SearchProvider::DuckDuckGo,
        Search::Bing => SearchProvider::Bing,
    };
    match policy.effective_search(Context::Regular, preference) {
        Ok(SearchProvider::DuckDuckGo) => BrowserSearch::DuckDuckGo,
        Ok(SearchProvider::Bing) => BrowserSearch::Bing,
        _ => BrowserSearch::Off,
    }
}

impl View {
    pub fn from_preferences(
        policy: Policy,
        saved: Option<&DailyPreferences>,
        default_available: bool,
    ) -> Self {
        let valid = saved.is_some();
        let fallback = DailyPreferences::default();
        let saved = saved.unwrap_or(&fallback);
        Self {
            startup: match startup(policy, saved) {
                StartupMode::RestorePlaceholders => "restore",
                StartupMode::NewTab => "new-tab",
            },
            zoom: policy.zoom().unwrap_or(saved.zoom),
            contrast: policy
                .contrast()
                .map_or(saved.contrast, |mode| mode == Contrast::High),
            search: match search(policy, saved) {
                BrowserSearch::Off => "off",
                BrowserSearch::DuckDuckGo => "duckduckgo",
                BrowserSearch::Bing => "bing",
            },
            completed: saved.completed,
            managed: KEYS
                .into_iter()
                .filter(|&key| !valid || policy.is_managed(key))
                .map(DailyKey::as_str)
                .collect(),
            regular: policy
                .check(Context::Regular, Operation::DailySettings)
                .is_ok(),
            onboarding_available: valid
                && policy
                    .check(Context::Regular, Operation::Onboarding)
                    .is_ok(),
            default_available: default_available
                && policy
                    .check(Context::Regular, Operation::DefaultBrowser)
                    .is_ok(),
            error: (!valid).then_some("save"),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Open,
    Close,
    Finish,
    DefaultApps,
    Set(Setting),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Setting {
    Startup(Startup),
    Zoom(u16),
    Contrast(bool),
    Search(Search),
}

impl Setting {
    pub fn key(&self) -> DailyKey {
        match self {
            Self::Startup(_) => DailyKey::Startup,
            Self::Zoom(_) => DailyKey::Zoom,
            Self::Contrast(_) => DailyKey::Contrast,
            Self::Search(_) => DailyKey::Search,
        }
    }

    pub fn apply(self, prefs: &mut DailyPreferences) {
        match self {
            Self::Startup(value) => prefs.startup = value,
            Self::Zoom(value) => prefs.zoom = value,
            Self::Contrast(value) => prefs.contrast = value,
            Self::Search(value) => prefs.search = value,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    daily: Write,
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum Write {
    Set { key: String, value: Value },
}

impl Command {
    pub fn parse(raw: &str) -> Result<Option<Self>, &'static str> {
        match raw {
            "daily-settings" => Ok(Some(Self::Open)),
            "daily-settings-close" => Ok(Some(Self::Close)),
            "daily-setup-dismiss" => Ok(Some(Self::Finish)),
            "daily-default" => Ok(Some(Self::DefaultApps)),
            _ if raw.starts_with("{\"daily\":") => {
                if raw.len() > 160 {
                    return Err("invalid");
                }
                let Envelope {
                    daily: Write::Set { key, value },
                } = serde_json::from_str(raw).map_err(|_| "invalid")?;
                let setting = match (key.as_str(), &value) {
                    ("startup", Value::String(mode)) if mode == "restore" => {
                        Setting::Startup(Startup::Restore)
                    }
                    ("startup", Value::String(mode)) if mode == "new-tab" => {
                        Setting::Startup(Startup::NewTab)
                    }
                    ("contrast", Value::Bool(enabled)) => Setting::Contrast(*enabled),
                    ("search", Value::String(provider)) if provider == "off" => {
                        Setting::Search(Search::Off)
                    }
                    ("search", Value::String(provider)) if provider == "duckduckgo" => {
                        Setting::Search(Search::DuckDuckGo)
                    }
                    ("search", Value::String(provider)) if provider == "bing" => {
                        Setting::Search(Search::Bing)
                    }
                    ("zoom", Value::Number(percent)) => match percent.as_u64() {
                        Some(percent @ (80 | 90 | 100 | 110 | 125 | 150)) => {
                            Setting::Zoom(percent as u16)
                        }
                        _ => return Err("invalid"),
                    },
                    _ => return Err("invalid"),
                };
                Ok(Some(Self::Set(setting)))
            }
            _ => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projection_uses_policy_without_mutating_the_saved_choice() {
        let saved = DailyPreferences {
            zoom: 125,
            search: Search::DuckDuckGo,
            ..Default::default()
        };
        let policy =
            "startup=new-tab,zoom=90,contrast=high,search=off,default=deny,onboarding=deny"
                .parse()
                .unwrap();
        let view = View::from_preferences(policy, Some(&saved), true);
        assert_eq!(
            (view.startup, view.zoom, view.contrast, view.search),
            ("new-tab", 90, true, "off")
        );
        assert!(!view.onboarding_available && !view.default_available);
        assert_eq!(view.managed, ["startup", "zoom", "contrast", "search"]);
        assert_eq!((saved.zoom, saved.search), (125, Search::DuckDuckGo));
        let recovered = View::from_preferences(Default::default(), None, false);
        assert_eq!(recovered.error, Some("save"));
        assert!(!recovered.onboarding_available);
    }

    #[test]
    fn toolbar_commands_are_bounded_and_exact() {
        assert_eq!(
            Command::parse(r#"{"daily":{"operation":"set","key":"zoom","value":125}}"#),
            Ok(Some(Command::Set(Setting::Zoom(125))))
        );
        for raw in [
            r#"{"daily":{"operation":"set","key":"zoom","value":126}}"#,
            r#"{"daily":{"operation":"set","key":"contrast","value":"true"}}"#,
            r#"{"daily":{"operation":"set","key":"search","value":"https://invalid.example"}}"#,
            r#"{"daily":{"operation":"set","key":"startup","value":"restore","profile":2}}"#,
            r#"{"daily":{"operation":"default","target":"ms-settings:privacy"}}"#,
        ] {
            assert_eq!(Command::parse(raw), Err("invalid"));
        }
        assert_eq!(
            Command::parse(r#"{"navigate":{"url":"daily-settings"}}"#),
            Ok(None)
        );
    }
}
