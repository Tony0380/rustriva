//! Window-local presentation and trusted-toolbar commands for the desktop.
use crate::session::Session;
use serde::{Deserialize, Deserializer, Serialize, de};

pub const SIDEBAR_WIDTH: u32 = 192;
const MAX_READER_TITLE: usize = 140;
const MAX_READER_TEXT: usize = 48_000;

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Vertical {
        enabled: bool,
    },
    Split {
        tab: u32,
    },
    Unsplit {},
    History {},
    HistoryClose {},
    HistoryOpen {
        #[serde(deserialize_with = "entry_id")]
        entry: u64,
    },
    HistoryClear {
        #[serde(deserialize_with = "decimal")]
        revision: u64,
    },
    Reader {},
    ReaderClose {},
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    desktop: Command,
}

impl Command {
    /// Local toolbar IPC uses JSON.stringify and retains the host intent prefix.
    /// The caller checks that prefix and the window role before dispatch.
    pub fn parse(raw: &str) -> Result<Option<Self>, serde_json::Error> {
        if !raw.starts_with("{\"desktop\":") {
            return Ok(None);
        }
        serde_json::from_str::<Envelope>(raw).map(|request| Some(request.desktop))
    }
}

fn decimal<'de, D: Deserializer<'de>>(input: D) -> Result<u64, D::Error> {
    let value = String::deserialize(input)?;
    if value.is_empty()
        || value.len() > 20
        || value.len() > 1 && value.starts_with('0')
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(de::Error::custom("Invalid history number."));
    }
    value
        .parse()
        .map_err(|_| de::Error::custom("History number out of range."))
}

fn entry_id<'de, D: Deserializer<'de>>(input: D) -> Result<u64, D::Error> {
    let value = decimal(input)?;
    if value == 0 {
        return Err(de::Error::custom("Invalid history entry ID."));
    }
    Ok(value)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scope {
    pub workspace: u32,
    pub tab: u32,
}

impl Scope {
    pub fn current(session: &Session) -> Self {
        Self {
            workspace: session.space().id,
            tab: session.tab().id,
        }
    }
}

struct Split {
    workspace: u32,
    tabs: [u32; 2],
}

#[derive(Default)]
pub struct DesktopFeatures {
    pub vertical: bool,
    pub history_open: bool,
    pub reader: Reader,
    split: Option<Split>,
}

impl DesktopFeatures {
    /// Record a second occurrence in the selected workspace. The host checks
    /// both native views are available and carries out the visual projection.
    pub fn split(&mut self, session: &Session, peer: u32) -> bool {
        let scope = Scope::current(session);
        if scope.tab == peer || !has_tab(session, peer) {
            return false;
        }
        self.split = Some(Split {
            workspace: scope.workspace,
            tabs: [scope.tab, peer],
        });
        true
    }

    pub fn unsplit(&mut self) {
        self.split = None;
    }

    /// Keep the active occurrence first, even after selecting the other pane.
    pub fn panes(&self, session: &Session) -> Option<[u32; 2]> {
        let split = self.split.as_ref()?;
        let scope = Scope::current(session);
        if split.workspace != scope.workspace || !split.tabs.contains(&scope.tab) {
            return None;
        }
        let peer = if split.tabs[0] == scope.tab {
            split.tabs[1]
        } else {
            split.tabs[0]
        };
        has_tab(session, peer).then_some([scope.tab, peer])
    }

    /// Retire the pair on departure so selecting its old tab again cannot
    /// redisplay it. Reader captures also retire on workspace or tab changes.
    pub fn reconcile(&mut self, session: &Session) {
        if self.panes(session).is_none() {
            self.unsplit();
        }
        self.reader.retain_scope(Scope::current(session));
    }
}

fn has_tab(session: &Session, id: u32) -> bool {
    session.space().tabs.iter().any(|tab| tab.id == id)
}

#[derive(Debug, PartialEq, Eq)]
pub struct ContentGeometry {
    pub x: u32,
    pub primary_width: u32,
    pub secondary: Option<(u32, u32)>,
}

/// Layout in logical pixels, after the host converts its scaled window size.
pub fn content_geometry(width: u32, vertical: bool, split: bool) -> ContentGeometry {
    let width = width.max(1);
    let x = if vertical {
        SIDEBAR_WIDTH.min(width - 1)
    } else {
        0
    };
    let content = width - x;
    if split && content >= 3 {
        let primary_width = (content - 1) / 2;
        ContentGeometry {
            x,
            primary_width,
            secondary: Some((x + primary_width + 1, content - primary_width - 1)),
        }
    } else {
        ContentGeometry {
            x,
            primary_width: content,
            secondary: None,
        }
    }
}

#[derive(Serialize)]
pub struct ReaderDocument {
    pub title: String,
    pub text: String,
}

#[derive(Default)]
pub struct Reader {
    issued: u64,
    current: Option<Capture>,
}

struct Capture {
    scope: Scope,
    token: u64,
    document: Option<ReaderDocument>,
}

impl Capture {
    fn awaiting(&self, scope: Scope, token: u64) -> bool {
        self.scope == scope && self.token == token && self.document.is_none()
    }
}

impl Reader {
    /// One pending capture per window. The host separately verifies the native
    /// view and document generation before delivering an asynchronous result.
    pub fn begin(&mut self, scope: Scope) -> Option<u64> {
        self.close();
        let token = self.issued.checked_add(1)?;
        self.issued = token;
        self.current = Some(Capture {
            scope,
            token,
            document: None,
        });
        Some(token)
    }

    pub fn awaiting(&self, scope: Scope, token: u64) -> bool {
        self.current
            .as_ref()
            .is_some_and(|capture| capture.awaiting(scope, token))
    }

    pub fn accept(&mut self, scope: Scope, token: u64, title: &str, text: &str) -> bool {
        let Some(capture) = self
            .current
            .as_mut()
            .filter(|capture| capture.awaiting(scope, token))
        else {
            return false;
        };
        let text = plain(text, MAX_READER_TEXT, true);
        if text.is_empty() {
            self.close();
            return false;
        }
        capture.document = Some(ReaderDocument {
            title: plain(title, MAX_READER_TITLE, false),
            text,
        });
        true
    }

    pub fn document(&self) -> Option<&ReaderDocument> {
        self.current.as_ref()?.document.as_ref()
    }

    pub fn close(&mut self) {
        self.current = None;
    }

    pub fn retain_scope(&mut self, scope: Scope) {
        if self.current.as_ref().is_some_and(|c| c.scope != scope) {
            self.close();
        }
    }
}

fn plain(value: &str, limit: usize, multiline: bool) -> String {
    let clean: String = value
        .chars()
        .take(limit)
        .filter(|&ch| !ch.is_control() || (multiline && matches!(ch, '\n' | '\t')))
        .collect();
    clean.trim().to_owned()
}

#[cfg(test)]
mod tests;
