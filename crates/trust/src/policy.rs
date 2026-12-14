//! Immutable development policy. The trusted host supplies the context and
//! must still check profile ownership, target validity and consent.

use std::{env, fmt, str::FromStr};

const VARIABLE: &str = "RUSTRIVA_MANAGED_POLICY";
const MAX_BYTES: usize =
    "external=deny,favorites=deny,imports=deny,compact=false,permissions=deny".len();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Context {
    Regular,
    Private,
    Agent,
}

/// Operations performed by Rustriva. WebView and OS behavior require
/// independent enforcement and verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    External,
    Favorites,
    Imports,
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
}

/// An absent policy leaves regular desktop features at their local defaults.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Policy {
    deny_external: bool,
    deny_favorites: bool,
    deny_imports: bool,
    deny_permissions: bool,
    compact: Option<bool>,
}

/// Never retain or echo the supplied environment value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PolicyError;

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
            match directive {
                "external=deny" if !policy.deny_external => policy.deny_external = true,
                "favorites=deny" if !policy.deny_favorites => policy.deny_favorites = true,
                "imports=deny" if !policy.deny_imports => policy.deny_imports = true,
                "permissions=deny" if !policy.deny_permissions => policy.deny_permissions = true,
                "compact=true" if policy.compact.is_none() => policy.compact = Some(true),
                "compact=false" if policy.compact.is_none() => policy.compact = Some(false),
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
        self.deny_external
            || self.deny_favorites
            || self.deny_imports
            || self.deny_permissions
            || self.compact.is_some()
    }

    /// The override is effective for this launch only. Preserve the user's value.
    pub fn compact(self) -> Option<bool> {
        self.compact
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
            Operation::External | Operation::Favorites | Operation::Imports => Ok(()),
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
