//! The trusted owner supplies opaque IDs, including deterministic IDs for tests.
//! DATA owns durable issuance and non-reuse. HostSessionId must be fresh per connection.
use std::{collections::HashMap, fmt, num::NonZeroU128};

macro_rules! ids {
    ($($name:ident),+) => {$(
        #[derive(Clone, Copy, PartialEq, Eq, Hash)]
        pub struct $name(NonZeroU128);

        impl $name {
            pub fn new(value: u128) -> Option<Self> {
                NonZeroU128::new(value).map(Self)
            }

            pub fn get(self) -> u128 {
                self.0.get()
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(concat!(stringify!($name), "(..)"))
            }
        }
    )+};
}

ids!(
    ProfileId,
    WorkspaceId,
    LayoutId,
    TabId,
    GroupId,
    FavoriteId,
    IntentId,
    PrivateSessionId,
    HostSessionId,
    SlotId
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Profile(ProfileId),
    Private(PrivateSessionId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayoutRef {
    pub scope: Scope,
    pub workspace: Option<WorkspaceId>,
    pub layout: LayoutId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MembershipError {
    WrongScope,
    DuplicateLayout,
    DuplicateTab,
    WrongLayout,
    WrongTab,
}

/// Read-only identity and order index for one trusted snapshot. This is
/// independent of page content, group and pin validation in the reducer.
#[derive(Debug, PartialEq, Eq)]
pub struct Membership {
    scope: Scope,
    layouts: HashMap<LayoutId, Option<WorkspaceId>>,
    tabs: HashMap<TabId, (LayoutId, usize)>,
}

impl Membership {
    pub fn new(
        scope: Scope,
        layouts: impl IntoIterator<Item = (LayoutRef, Vec<TabId>)>,
    ) -> Result<Self, MembershipError> {
        let mut index = Self {
            scope,
            layouts: HashMap::new(),
            tabs: HashMap::new(),
        };
        for (reference, tabs) in layouts {
            if reference.scope != scope {
                return Err(MembershipError::WrongScope);
            }
            if index
                .layouts
                .insert(reference.layout, reference.workspace)
                .is_some()
            {
                return Err(MembershipError::DuplicateLayout);
            }
            for (position, tab) in tabs.into_iter().enumerate() {
                if index
                    .tabs
                    .insert(tab, (reference.layout, position))
                    .is_some()
                {
                    return Err(MembershipError::DuplicateTab);
                }
            }
        }
        Ok(index)
    }

    pub fn scope(&self) -> Scope {
        self.scope
    }

    pub fn check(&self, reference: LayoutRef) -> Result<(), MembershipError> {
        if self.scope != reference.scope {
            return Err(MembershipError::WrongScope);
        }
        if self.layouts.get(&reference.layout) != Some(&reference.workspace) {
            return Err(MembershipError::WrongLayout);
        }
        Ok(())
    }

    pub fn position(&self, reference: LayoutRef, tab: TabId) -> Result<usize, MembershipError> {
        self.check(reference)?;
        match self.tabs.get(&tab) {
            Some(&(layout, index)) if layout == reference.layout => Ok(index),
            _ => Err(MembershipError::WrongTab),
        }
    }
}
