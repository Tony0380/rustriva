//! Browser-independent models. A workspace is an explicit label, never inferred
//! from a Chromium group or from the position of a window in a snapshot.
use url::Url;

#[derive(Clone, PartialEq, Eq)]
pub struct WebAddress(Url);

impl WebAddress {
    pub fn parse(raw: &str) -> Option<Self> {
        if raw.chars().any(char::is_control) || raw.trim() != raw || raw.contains('\\') {
            return None;
        }
        let url = Url::parse(raw).ok()?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.has_host()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return None;
        }
        Some(Self(url))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum Favorite {
    Folder {
        title: String,
        children: Vec<Favorite>,
    },
    Link {
        title: String,
        address: WebAddress,
    },
}

#[derive(Clone, PartialEq, Eq)]
pub struct Tab {
    pub title: String,
    pub address: WebAddress,
    pub pinned: bool,
    pub group: Option<u32>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Group {
    pub id: u32,
    pub title: String,
    pub color: String,
    pub collapsed: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct WorkspaceLabel {
    pub name: String,
    pub color: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Window {
    pub workspace: Option<WorkspaceLabel>,
    pub layout: TabLayout,
}

pub mod bindings;
pub mod correlation;
pub mod identity;
pub mod intents;
pub mod reducer;
pub mod transfer;
pub mod workspaces;

#[derive(Clone, PartialEq, Eq)]
pub struct TabLayout {
    pub groups: Vec<Group>,
    pub tabs: Vec<Tab>,
    pub active_index: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restrict_addresses_to_web_pages_without_userinfo() {
        for raw in [
            "edge://settings",
            "file:///C:/test",
            "javascript:void(0)",
            "data:,x",
            "https://a:b@example.org",
            "https://u@example.org",
            "bad",
            "https://example.org/\n",
            "https://example.org\\other",
        ] {
            assert!(WebAddress::parse(raw).is_none());
        }
        assert_eq!(
            WebAddress::parse("https://example.org/x?a=1#s")
                .unwrap()
                .as_str(),
            "https://example.org/x?a=1#s"
        );
    }
}
