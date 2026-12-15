//! Immutable development policy. The trusted host supplies the context and
//! must still check profile ownership, target validity and consent.

use std::{env, fmt, str::FromStr};

const VARIABLE: &str = "RUSTRIVA_MANAGED_POLICY";
const MAX_BYTES: usize = concat!(
    "external=deny,favorites=deny,imports=deny,compact=false,permissions=deny,",
    "startup=new-tab,zoom=150,contrast=normal,search=duckduckgo,",
    "onboarding=deny,default=deny,downloads=deny,updates=deny",
)
.len();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Context {
    Regular,
    Private,
    Agent,
}

/// Profile preferences which a launch policy can override.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DailyKey {
    Compact,
    Startup,
    Zoom,
    Contrast,
    Search,
}

impl DailyKey {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Startup => "startup",
            Self::Zoom => "zoom",
            Self::Contrast => "contrast",
            Self::Search => "search",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Startup {
    NewTab,
    Restore,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Contrast {
    Normal,
    High,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchProvider {
    Off,
    DuckDuckGo,
    Bing,
}

/// Operations performed by Rustriva. WebView and OS behavior require
/// independent enforcement and verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    External,
    Favorites,
    Imports,
    /// Gate opening settings and reading the owning profile's saved choices.
    DailySettings,
    SetDaily(DailyKey),
    /// Gate showing first-run setup and saving its completion.
    Onboarding,
    /// Opening the OS chooser requires a separate explicit user action.
    DefaultBrowser,
    Downloads,
    Updates,
    WebPermission,
    CredentialSave,
    CredentialFill,
    CredentialSync,
    /// Access to protected autofill records such as addresses and cards.
    PersonalData,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Denial {
    NonRegular,
    Managed,
    Unsupported,
    Disabled,
}

impl Denial {
    pub fn code(self) -> &'static str {
        match self {
            Self::NonRegular => "non_regular",
            Self::Managed => "managed",
            Self::Unsupported => "unsupported",
            Self::Disabled => "disabled",
        }
    }
}

/// Launch-local overrides. The host retains the saved profile choices and
/// projects overrides onto effective values without writing them back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Policy {
    deny_external: bool,
    deny_favorites: bool,
    deny_imports: bool,
    deny_permissions: bool,
    deny_onboarding: bool,
    deny_default: bool,
    deny_downloads: bool,
    deny_updates: bool,
    compact: Option<bool>,
    startup: Option<Startup>,
    zoom: Option<u16>,
    contrast: Option<Contrast>,
    search: Option<SearchProvider>,
}

/// Never retain or echo the supplied environment value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PolicyError;

impl PolicyError {
    pub fn code(self) -> &'static str {
        "invalid_policy"
    }
}

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Invalid {VARIABLE}.")
    }
}

impl std::error::Error for PolicyError {}

impl FromStr for Policy {
    type Err = PolicyError;

    fn from_str(value: &str) -> Result<Self, PolicyError> {
        if value.len() > MAX_BYTES || !value.is_ascii() {
            return Err(PolicyError);
        }
        let mut policy = Self::default();
        for directive in value.split(',') {
            let (key, value) = directive.split_once('=').ok_or(PolicyError)?;
            match (key, value) {
                ("external", "deny") if !policy.deny_external => policy.deny_external = true,
                ("favorites", "deny") if !policy.deny_favorites => policy.deny_favorites = true,
                ("imports", "deny") if !policy.deny_imports => policy.deny_imports = true,
                ("permissions", "deny") if !policy.deny_permissions => {
                    policy.deny_permissions = true
                }
                ("onboarding", "deny") if !policy.deny_onboarding => policy.deny_onboarding = true,
                ("default", "deny") if !policy.deny_default => policy.deny_default = true,
                ("downloads", "deny") if !policy.deny_downloads => policy.deny_downloads = true,
                ("updates", "deny") if !policy.deny_updates => policy.deny_updates = true,
                ("compact", "true" | "false") if policy.compact.is_none() => {
                    policy.compact = Some(value == "true");
                }
                ("startup", _) if policy.startup.is_none() => {
                    policy.startup = Some(match value {
                        "new-tab" => Startup::NewTab,
                        "restore" => Startup::Restore,
                        _ => return Err(PolicyError),
                    });
                }
                ("zoom", "80" | "90" | "100" | "110" | "125" | "150") if policy.zoom.is_none() => {
                    policy.zoom = Some(value.parse().map_err(|_| PolicyError)?);
                }
                ("contrast", _) if policy.contrast.is_none() => {
                    policy.contrast = Some(match value {
                        "normal" => Contrast::Normal,
                        "high" => Contrast::High,
                        _ => return Err(PolicyError),
                    });
                }
                ("search", _) if policy.search.is_none() => {
                    policy.search = Some(match value {
                        "off" => SearchProvider::Off,
                        "duckduckgo" => SearchProvider::DuckDuckGo,
                        "bing" => SearchProvider::Bing,
                        _ => return Err(PolicyError),
                    });
                }
                _ => return Err(PolicyError),
            }
        }
        Ok(policy)
    }
}

impl Policy {
    /// Read once before starting any service. Propagate errors to the launcher.
    pub fn from_environment() -> Result<Self, PolicyError> {
        match env::var(VARIABLE) {
            Ok(value) => value.parse(),
            Err(env::VarError::NotPresent) => Ok(Self::default()),
            Err(env::VarError::NotUnicode(_)) => Err(PolicyError),
        }
    }

    pub fn managed(self) -> bool {
        self != Self::default()
    }

    /// The override is effective for this launch only. Preserve the user's value.
    pub fn compact(self) -> Option<bool> {
        self.compact
    }

    pub fn startup(self) -> Option<Startup> {
        self.startup
    }

    pub fn zoom(self) -> Option<u16> {
        self.zoom
    }

    pub fn contrast(self) -> Option<Contrast> {
        self.contrast
    }

    pub fn search(self) -> Option<SearchProvider> {
        self.search
    }

    pub fn is_managed(self, key: DailyKey) -> bool {
        match key {
            DailyKey::Compact => self.compact.is_some(),
            DailyKey::Startup => self.startup.is_some(),
            DailyKey::Zoom => self.zoom.is_some(),
            DailyKey::Contrast => self.contrast.is_some(),
            DailyKey::Search => self.search.is_some(),
        }
    }

    /// Resolve an explicit desktop search using the owning profile's saved
    /// choice. Check `DailySettings` before loading a saved choice from disk.
    pub fn effective_search(
        self,
        context: Context,
        saved: SearchProvider,
    ) -> Result<SearchProvider, Denial> {
        self.check(context, Operation::DailySettings)?;
        match self.search.unwrap_or(saved) {
            SearchProvider::Off if self.search.is_some() => Err(Denial::Managed),
            SearchProvider::Off => Err(Denial::Disabled),
            provider => Ok(provider),
        }
    }

    pub fn check(self, context: Context, operation: Operation) -> Result<(), Denial> {
        if context != Context::Regular {
            return Err(Denial::NonRegular);
        }
        match operation {
            Operation::External if self.deny_external => Err(Denial::Managed),
            Operation::Favorites if self.deny_favorites => Err(Denial::Managed),
            Operation::Imports if self.deny_imports => Err(Denial::Managed),
            Operation::WebPermission if self.deny_permissions => Err(Denial::Managed),
            Operation::SetDaily(key) if self.is_managed(key) => Err(Denial::Managed),
            Operation::Onboarding if self.deny_onboarding => Err(Denial::Managed),
            Operation::DefaultBrowser if self.deny_default => Err(Denial::Managed),
            Operation::Downloads if self.deny_downloads => Err(Denial::Managed),
            Operation::Updates if self.deny_updates => Err(Denial::Managed),
            Operation::External
            | Operation::Favorites
            | Operation::Imports
            | Operation::DailySettings
            | Operation::SetDaily(_)
            | Operation::Onboarding
            | Operation::DefaultBrowser
            | Operation::Downloads
            | Operation::Updates => Ok(()),
            Operation::WebPermission
            | Operation::CredentialSave
            | Operation::CredentialFill
            | Operation::CredentialSync
            | Operation::PersonalData => Err(Denial::Unsupported),
        }
    }

    /// Regular desktop only. Other contexts must use `check`.
    pub fn favorites(self) -> bool {
        self.check(Context::Regular, Operation::Favorites).is_ok()
    }

    /// Regular desktop only. Other contexts must use `check`.
    pub fn imports(self) -> bool {
        self.check(Context::Regular, Operation::Imports).is_ok()
    }

    /// Regular desktop only. Other contexts must use `check`.
    pub fn external(self) -> bool {
        self.check(Context::Regular, Operation::External).is_ok()
    }

    /// The development host cannot grant web permissions, even when unmanaged.
    pub fn permissions(self) -> bool {
        self.check(Context::Regular, Operation::WebPermission)
            .is_ok()
    }
}
