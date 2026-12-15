//! C07 scripted preferences for one regular profile. Schema 1 uses a locked
//! policy override for every registered key. Commit and executor readback
//! are separate steps. Neither OS policy nor a persistent store lives here.
use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU128,
};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Language {
    English,
    Italian,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum StartupMode {
    #[default]
    RestorePlaceholders,
    NewTab,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SearchProvider {
    #[default]
    Off,
    DuckDuckGo,
    Bing,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContentZoom(u16);

impl ContentZoom {
    pub fn new(percent: u16) -> Result<Self, Problem> {
        if (80..=150).contains(&percent) {
            Ok(Self(percent))
        } else {
            Err(Problem::Invalid)
        }
    }

    pub fn percent(self) -> u16 {
        self.0
    }

    pub fn factor(self) -> f64 {
        f64::from(self.percent()) / 100.0
    }
}

impl Default for ContentZoom {
    fn default() -> Self {
        Self(100)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Value {
    Locale(Option<Language>),
    WebLanguages(Vec<Language>),
    SpellingLanguages(Vec<Language>),
    NeverPrompt(Vec<Language>),
    Startup(StartupMode),
    Search(SearchProvider),
    ContentZoom(ContentZoom),
}

impl Value {
    pub fn key(&self) -> &'static str {
        match self {
            Self::Locale(_) => "ui.locale",
            Self::WebLanguages(_) => "web.languages",
            Self::SpellingLanguages(_) => "spelling.languages",
            Self::NeverPrompt(_) => "translation.preferences",
            Self::Startup(_) => "startup.restore",
            Self::Search(_) => "search.provider",
            Self::ContentZoom(_) => "content.zoom",
        }
    }

    fn validate(&self) -> Result<(), Problem> {
        match self {
            Self::WebLanguages(items) if items.is_empty() => Err(Problem::Invalid),
            Self::WebLanguages(items)
            | Self::SpellingLanguages(items)
            | Self::NeverPrompt(items) => {
                let extra = items.len() - items.iter().collect::<BTreeSet<_>>().len();
                if extra == 0 {
                    Ok(())
                } else {
                    Err(Problem::DuplicateLanguages(extra))
                }
            }
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Executor {
    Desktop,
    Engine,
    NextStartup,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Source {
    Default,
    User,
    Policy,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Problem {
    Invalid,
    DuplicateLanguages(usize),
    Managed,
    Stale,
    SaveFailed,
    ApplyFailed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RetryClass {
    Blocked,
    Refresh,
    Retry,
}

impl Problem {
    pub fn retry(self) -> RetryClass {
        match self {
            Self::Invalid | Self::DuplicateLanguages(_) | Self::Managed => RetryClass::Blocked,
            Self::Stale => RetryClass::Refresh,
            Self::SaveFailed | Self::ApplyFailed => RetryClass::Retry,
        }
    }

    pub fn message(self, locale: &str) -> String {
        crate::locales::message(self, locale)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    Pending,
    Effective,
    RestartRequired,
    Unsupported,
    Failed(Problem),
}

pub enum Readback {
    Applied(Value),
    RestartRequired,
    Unsupported,
    Failed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Apply {
    profile: NonZeroU128,
    value: Value,
    executor: Executor,
    revision: u64,
    policy_revision: u64,
}

impl Apply {
    pub fn value(&self) -> &Value {
        &self.value
    }
    pub fn executor(&self) -> Executor {
        self.executor
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn policy_revision(&self) -> u64 {
        self.policy_revision
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Reading {
    pub requested: Option<Value>,
    pub effective: Apply,
    pub source: Source,
    pub status: Status,
}

impl Reading {
    /// A protected dependent action may use only a verified value.
    pub fn confirmed(&self) -> Option<&Value> {
        (self.status == Status::Effective).then_some(&self.effective.value)
    }
}

pub struct Change {
    intent: NonZeroU128,
    value: Value,
    base: Apply,
}

impl Change {
    pub fn intent(&self) -> NonZeroU128 {
        self.intent
    }
    pub fn value(&self) -> &Value {
        &self.value
    }
    pub fn base(&self) -> &Apply {
        &self.base
    }
}

struct Entry {
    default: Value,
    reading: Reading,
}

pub struct Preferences {
    entries: BTreeMap<&'static str, Entry>,
    // Future keys pass through unchanged. They are never decoded as commands.
    unknown: BTreeMap<String, Vec<u8>>,
}

impl Preferences {
    pub fn new(profile: NonZeroU128, unknown: BTreeMap<String, Vec<u8>>) -> Result<Self, Problem> {
        // All language choices are profile-local. Never include these values
        // in diagnostics or forward them as site or permission settings.
        use Executor::*;
        use Value::*;
        let defaults = [
            (Locale(None), Desktop),
            (WebLanguages(vec![Language::English]), Engine),
            (SpellingLanguages(vec![]), Engine),
            (NeverPrompt(vec![]), Engine),
            (Startup(StartupMode::default()), NextStartup),
            (Search(SearchProvider::default()), Desktop),
            (ContentZoom(Default::default()), Engine),
        ];
        let mut entries = BTreeMap::new();
        for (default, executor) in defaults {
            if unknown.contains_key(default.key()) {
                return Err(Problem::Invalid);
            }
            let effective = Apply {
                profile,
                value: default.clone(),
                executor,
                revision: 0,
                policy_revision: 0,
            };
            let reading = Reading {
                effective,
                requested: None,
                source: Source::Default,
                status: Status::Pending,
            };
            entries.insert(default.key(), Entry { default, reading });
        }
        Ok(Self { entries, unknown })
    }

    pub fn unknown(&self) -> &BTreeMap<String, Vec<u8>> {
        &self.unknown
    }

    pub fn read(&self, key: &str) -> Result<&Reading, Problem> {
        self.entries
            .get(key)
            .map(|entry| &entry.reading)
            .ok_or(Problem::Invalid)
    }

    pub fn locale<'a>(&self, os: &'a str) -> &'a str {
        match self.entries["ui.locale"].reading.effective.value {
            Value::Locale(Some(Language::English)) => "en",
            Value::Locale(Some(Language::Italian)) => "it",
            _ => os,
        }
    }

    pub fn prepare(&self, intent: NonZeroU128, value: Value) -> Result<Change, Problem> {
        value.validate()?;
        let reading = self.read(value.key())?;
        if reading.source == Source::Policy {
            return Err(Problem::Managed);
        }
        Ok(Change {
            intent,
            value,
            base: reading.effective.clone(),
        })
    }

    /// The caller's scripted C05 boundary must confirm persistence before
    /// the provisional command becomes a pending executor request.
    pub fn commit(
        &mut self,
        change: Change,
        save: impl FnOnce(&Change) -> bool,
    ) -> Result<Apply, Problem> {
        let entry = self
            .entries
            .get_mut(change.value.key())
            .ok_or(Problem::Invalid)?;
        let reading = &mut entry.reading;
        if change.base.profile != reading.effective.profile {
            return Err(Problem::Stale);
        }
        if reading.source == Source::Policy {
            return Err(Problem::Managed);
        }
        if change.base != reading.effective {
            return Err(Problem::Stale);
        }
        let revision = change.base.revision.checked_add(1).ok_or(Problem::Stale)?;
        if !save(&change) {
            return Err(Problem::SaveFailed);
        }
        reading.requested = Some(change.value.clone());
        reading.effective.value = change.value;
        reading.effective.revision = revision;
        reading.source = Source::User;
        reading.status = Status::Pending;
        Ok(reading.effective.clone())
    }

    /// Only the trusted policy reader supplies this revision and override.
    pub fn policy(
        &mut self,
        key: &str,
        revision: u64,
        value: Option<Value>,
    ) -> Result<Apply, Problem> {
        let entry = self.entries.get_mut(key).ok_or(Problem::Invalid)?;
        let reading = &mut entry.reading;
        if revision <= reading.effective.policy_revision {
            return Err(Problem::Stale);
        }
        let (source, effective) = if let Some(value) = value {
            if value.key() != key {
                return Err(Problem::Invalid);
            }
            value.validate()?;
            (Source::Policy, value)
        } else if let Some(requested) = &reading.requested {
            (Source::User, requested.clone())
        } else {
            (Source::Default, entry.default.clone())
        };
        reading.source = source;
        reading.effective.value = effective;
        reading.effective.policy_revision = revision;
        reading.status = Status::Pending;
        Ok(reading.effective.clone())
    }

    pub fn acknowledge(&mut self, ticket: &Apply, result: Readback) -> Result<(), Problem> {
        let entry = self
            .entries
            .get_mut(ticket.value.key())
            .ok_or(Problem::Invalid)?;
        let reading = &mut entry.reading;
        if ticket != &reading.effective || reading.status != Status::Pending {
            return Err(Problem::Stale);
        }
        reading.status = match result {
            Readback::Applied(value) if value == ticket.value => Status::Effective,
            Readback::Applied(_) | Readback::Failed => Status::Failed(Problem::ApplyFailed),
            Readback::RestartRequired => Status::RestartRequired,
            Readback::Unsupported => Status::Unsupported,
        };
        Ok(())
    }
}
