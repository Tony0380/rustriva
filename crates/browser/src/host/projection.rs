//! Host toolbar projection deduplication and bounded replaceable-observation coalescing.
//!
//! Only replaceable observation hints (document title changes and page load notifications)
//! are coalesced per native view lifetime and document generation. Structural commands,
//! acknowledgements, saves, shortcuts, reader captures, history visits, MCP document
//! callbacks and the toolbar Ready handshake are never coalesced or suppressed.

use crate::{
    desktop_features::DesktopFeatures,
    host::Role,
    session::{Group, Session, Tab},
};
use rustriva_desktop::Command;
use rustriva_trust::policy::Policy;
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

const NONE_DOC: u64 = u64::MAX;
const MAX_ENCODED_DOC: u64 = (u64::MAX >> 1) - 1;
const TOOLBAR_SCRIPT_PREFIX: &str = "window.render?.(";
const TOOLBAR_SCRIPT_SUFFIX: &str = ")";

/// Selects optimized deduplication/coalescing versus unoptimized baseline behavior.
/// Production builds always use `Optimized`; `Baseline` exists only for local A/B tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Mode {
    #[default]
    Optimized,
    #[cfg(test)]
    Baseline,
}

impl Mode {
    pub(super) fn is_baseline(self) -> bool {
        match self {
            Self::Optimized => false,
            #[cfg(test)]
            Self::Baseline => true,
        }
    }
}

/// Allowlisted integer counters only (C04 / V13): no URLs, titles, paths or IDs.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Counters {
    pub toolbar_render_calls: u64,
    pub toolbar_deferred_before_ready: u64,
    pub toolbar_duplicate_skipped: u64,
    pub toolbar_js_dispatched: u64,
    pub toolbar_js_bytes_dispatched: u64,
    pub toolbar_js_bytes_avoided: u64,
    pub page_load_callbacks: u64,
    pub page_load_coalesced: u64,
    pub page_load_superseded_or_stale: u64,
    pub title_callbacks: u64,
    pub title_coalesced: u64,
    pub title_superseded_or_stale: u64,
    pub title_reads_started: u64,
    pub title_unchanged_or_stale: u64,
    pub location_reads: u64,
    pub location_noop: u64,
}

/// Lock-free pre-enqueue coalescer bound to one native content WebView lifetime.
///
/// Tracks pending replaceable `TitleHint` and `PageLoad` observations together with the
/// document generation stamp so:
/// - bursts of duplicate hints for the same `(view, document)` coalesce before `EventLoopProxy`;
/// - a newer document generation is never suppressed by an older queued hint;
/// - `PageLoadEvent::Finished` is never downgraded to `Started`;
/// - superseded queued messages self-drop on drain before touching COM/ObjC/JS.
pub(super) struct ObservationCoalescer {
    pending_title_doc: AtomicU64,
    pending_load: AtomicU64,
    #[cfg(test)]
    title_callbacks: AtomicU64,
    #[cfg(test)]
    title_coalesced: AtomicU64,
    #[cfg(test)]
    page_load_callbacks: AtomicU64,
    #[cfg(test)]
    page_load_coalesced: AtomicU64,
}

impl Default for ObservationCoalescer {
    fn default() -> Self {
        Self::new()
    }
}

impl ObservationCoalescer {
    pub(super) fn new() -> Self {
        Self {
            pending_title_doc: AtomicU64::new(NONE_DOC),
            pending_load: AtomicU64::new(0),
            #[cfg(test)]
            title_callbacks: AtomicU64::new(0),
            #[cfg(test)]
            title_coalesced: AtomicU64::new(0),
            #[cfg(test)]
            page_load_callbacks: AtomicU64::new(0),
            #[cfg(test)]
            page_load_coalesced: AtomicU64::new(0),
        }
    }

    /// Record a native title-change callback and return `true` if a `Message::TitleHint`
    /// should be enqueued to the event loop.
    pub(super) fn try_enqueue_title(&self, document: u64, mode: Mode) -> bool {
        #[cfg(test)]
        self.title_callbacks.fetch_add(1, Ordering::Relaxed);
        if mode.is_baseline() || document == NONE_DOC {
            return true;
        }
        let mut current = self.pending_title_doc.load(Ordering::Acquire);
        loop {
            if current == document {
                #[cfg(test)]
                self.title_coalesced.fetch_add(1, Ordering::Relaxed);
                return false;
            }
            match self.pending_title_doc.compare_exchange_weak(
                current,
                document,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return true,
                Err(actual) => current = actual,
            }
        }
    }

    /// Drain a queued `TitleHint`. Returns `false` if a newer document's `TitleHint`
    /// is already queued behind this one, meaning this message is superseded.
    pub(super) fn take_title(&self, document: u64, mode: Mode) -> bool {
        if mode.is_baseline() || document == NONE_DOC {
            return true;
        }
        match self.pending_title_doc.compare_exchange(
            document,
            NONE_DOC,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => true,
            Err(current) => current == NONE_DOC,
        }
    }

    /// Record a native page-load callback and return `true` if a `Message::PageLoad`
    /// should be enqueued to the event loop.
    pub(super) fn try_enqueue_load(&self, document: u64, finished: bool, mode: Mode) -> bool {
        #[cfg(test)]
        self.page_load_callbacks.fetch_add(1, Ordering::Relaxed);
        if mode.is_baseline() || document > MAX_ENCODED_DOC {
            return true;
        }
        let desired = encode_load(document, finished);
        let mut current = self.pending_load.load(Ordering::Acquire);
        loop {
            if let Some((queued_doc, queued_finished)) = decode_load(current)
                && queued_doc == document
                && (queued_finished || !finished)
            {
                #[cfg(test)]
                self.page_load_coalesced.fetch_add(1, Ordering::Relaxed);
                return false;
            }
            match self.pending_load.compare_exchange_weak(
                current,
                desired,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return true,
                Err(actual) => current = actual,
            }
        }
    }

    /// Drain a queued `PageLoad`. Returns `false` if a newer document or an upgraded
    /// `Finished` notification is already queued behind this one.
    pub(super) fn take_load(&self, document: u64, finished: bool, mode: Mode) -> bool {
        if mode.is_baseline() || document > MAX_ENCODED_DOC {
            return true;
        }
        let expected = encode_load(document, finished);
        match self
            .pending_load
            .compare_exchange(expected, 0, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => true,
            Err(current) => current == 0,
        }
    }

    #[cfg(test)]
    fn snapshot_counts(&self) -> (u64, u64, u64, u64) {
        (
            self.title_callbacks.load(Ordering::Relaxed),
            self.title_coalesced.load(Ordering::Relaxed),
            self.page_load_callbacks.load(Ordering::Relaxed),
            self.page_load_coalesced.load(Ordering::Relaxed),
        )
    }
}

fn encode_load(document: u64, finished: bool) -> u64 {
    ((document + 1) << 1) | u64::from(finished)
}

fn decode_load(encoded: u64) -> Option<(u64, bool)> {
    if encoded == 0 {
        return None;
    }
    let finished = (encoded & 1) != 0;
    let document = (encoded >> 1).checked_sub(1)?;
    Some((document, finished))
}

struct ActiveView {
    view_id: u64,
    #[cfg(test)]
    coalescer: Arc<ObservationCoalescer>,
}

/// Per-`Host` projection cache, active view registry, and test diagnostic counters.
pub(super) struct HostState {
    mode: Mode,
    toolbar_ready: Arc<AtomicBool>,
    last_script: Option<String>,
    last_nav: Option<(u32, bool, bool)>,
    next_view_id: u64,
    active_views: HashMap<u32, ActiveView>,
    #[cfg(test)]
    retired_counts: (u64, u64, u64, u64),
    #[cfg(test)]
    counters: Counters,
}

impl HostState {
    pub(super) fn new(toolbar_ready: Arc<AtomicBool>) -> Self {
        Self {
            mode: Mode::Optimized,
            toolbar_ready,
            last_script: None,
            last_nav: None,
            next_view_id: 0,
            active_views: HashMap::new(),
            #[cfg(test)]
            retired_counts: (0, 0, 0, 0),
            #[cfg(test)]
            counters: Counters::default(),
        }
    }

    #[cfg(test)]
    pub(super) fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        self.last_script = None;
        self.last_nav = None;
    }

    pub(super) fn mode(&self) -> Mode {
        self.mode
    }

    pub(super) fn register_view(
        &mut self,
        tab_id: u32,
    ) -> Result<(u64, Arc<ObservationCoalescer>), String> {
        self.next_view_id = self
            .next_view_id
            .checked_add(1)
            .ok_or("Native view identity limit reached.")?;
        let view_id = self.next_view_id;
        let coalescer = Arc::new(ObservationCoalescer::new());
        let entry = ActiveView {
            view_id,
            #[cfg(test)]
            coalescer: coalescer.clone(),
        };
        if let Some(old) = self.active_views.insert(tab_id, entry) {
            #[cfg(test)]
            self.fold_retired(&old.coalescer);
            #[cfg(not(test))]
            let _ = old;
        }
        Ok((view_id, coalescer))
    }

    pub(super) fn remove_view(&mut self, tab_id: u32) {
        if let Some(old) = self.active_views.remove(&tab_id) {
            #[cfg(test)]
            self.fold_retired(&old.coalescer);
            #[cfg(not(test))]
            let _ = old;
        }
    }

    pub(super) fn retain_views(&mut self, live_tabs: impl Fn(u32) -> bool) {
        let retired: Vec<u32> = self
            .active_views
            .keys()
            .copied()
            .filter(|&id| !live_tabs(id))
            .collect();
        for id in retired {
            self.remove_view(id);
        }
    }

    pub(super) fn matches_view(&self, tab_id: u32, view_id: u64) -> bool {
        self.active_views
            .get(&tab_id)
            .is_some_and(|entry| entry.view_id == view_id)
    }

    pub(super) fn toolbar_ready(&self) -> bool {
        self.mode.is_baseline() || self.toolbar_ready.load(Ordering::Acquire)
    }

    pub(super) fn nav_changed(&self, active_id: u32, back: bool, forward: bool) -> bool {
        self.last_nav != Some((active_id, back, forward))
    }

    pub(super) fn record_render_call(&mut self) {
        #[cfg(test)]
        {
            self.counters.toolbar_render_calls += 1;
        }
    }

    pub(super) fn record_deferred_before_ready(&mut self) {
        #[cfg(test)]
        {
            self.counters.toolbar_deferred_before_ready += 1;
        }
    }

    pub(super) fn should_skip_script(&mut self, script: &str) -> bool {
        let duplicate = !self.mode.is_baseline() && self.last_script.as_deref() == Some(script);
        #[cfg(test)]
        if duplicate {
            self.counters.toolbar_duplicate_skipped += 1;
            self.counters.toolbar_js_bytes_avoided += script.len() as u64;
        }
        duplicate
    }

    pub(super) fn commit_script(
        &mut self,
        script: String,
        active_id: u32,
        back: bool,
        forward: bool,
    ) {
        #[cfg(test)]
        {
            self.counters.toolbar_js_dispatched += 1;
            self.counters.toolbar_js_bytes_dispatched += script.len() as u64;
        }
        if !self.mode.is_baseline() {
            self.last_script = Some(script);
            self.last_nav = Some((active_id, back, forward));
        }
    }

    pub(super) fn record_stale_page_load(&mut self) {
        #[cfg(test)]
        {
            self.counters.page_load_superseded_or_stale += 1;
        }
    }

    pub(super) fn record_stale_title(&mut self) {
        #[cfg(test)]
        {
            self.counters.title_superseded_or_stale += 1;
        }
    }

    pub(super) fn record_title_read(&mut self) {
        #[cfg(test)]
        {
            self.counters.title_reads_started += 1;
        }
    }

    pub(super) fn record_title_unchanged_or_stale(&mut self) {
        #[cfg(test)]
        {
            self.counters.title_unchanged_or_stale += 1;
        }
    }

    pub(super) fn record_location_read(&mut self, changed: bool) {
        #[cfg(test)]
        {
            self.counters.location_reads += 1;
            if !changed {
                self.counters.location_noop += 1;
            }
        }
        #[cfg(not(test))]
        let _ = changed;
    }

    #[cfg(test)]
    pub(super) fn counters(&self) -> Counters {
        let mut total = self.counters;
        let (mut tc, mut tco, mut lc, mut lco) = self.retired_counts;
        for active in self.active_views.values() {
            let (a, b, c, d) = active.coalescer.snapshot_counts();
            tc += a;
            tco += b;
            lc += c;
            lco += d;
        }
        total.title_callbacks = tc;
        total.title_coalesced = tco;
        total.page_load_callbacks = lc;
        total.page_load_coalesced = lco;
        total
    }

    #[cfg(test)]
    fn fold_retired(&mut self, coalescer: &ObservationCoalescer) {
        let (a, b, c, d) = coalescer.snapshot_counts();
        self.retired_counts.0 += a;
        self.retired_counts.1 += b;
        self.retired_counts.2 += c;
        self.retired_counts.3 += d;
    }
}

#[derive(Serialize)]
struct WorkspaceSummary<'a> {
    id: u32,
    name: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DesktopSnapshot {
    vertical: bool,
    split: Option<u32>,
    split_candidates: Vec<u32>,
    can_read: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ToolbarSnapshot<'a> {
    space: u32,
    spaces: Vec<WorkspaceSummary<'a>>,
    tabs: &'a [Tab],
    active: u32,
    live: bool,
    groups: &'a [Group],
    compact: bool,
    compact_managed: bool,
    managed: bool,
    favorite_enabled: bool,
    can_bookmark: bool,
    can_move_tab: bool,
    can_move_workspace: bool,
    imports_enabled: bool,
    back: bool,
    forward: bool,
    agent: bool,
    language: &'a str,
    labels: [&'static str; 8],
    intent: Option<String>,
    window_id: u32,
    windows: &'a Value,
    persistence: &'static str,
    profile: u8,
    desktop: Option<DesktopSnapshot>,
    private: bool,
    isolated: bool,
}

pub(super) struct SnapshotInput<'a> {
    pub session: &'a Session,
    pub policy: Policy,
    pub role: Role,
    pub features: &'a DesktopFeatures,
    pub window_id: u32,
    pub window_list: &'a Value,
    pub intent: u64,
    pub persistence: &'static str,
    pub active_id: u32,
    pub has_active_view: bool,
    pub peer: Option<u32>,
    pub back: bool,
    pub forward: bool,
    pub can_move_tab: bool,
    pub can_move_workspace: bool,
}

/// Directly serialize the toolbar snapshot into a `window.render?.(...)` call
/// without constructing an intermediate `serde_json::Value` tree.
pub(super) fn serialize_toolbar_script(
    input: &SnapshotInput<'_>,
    is_loaded: impl Fn(u32) -> bool,
) -> Result<String, String> {
    let space = input.session.space();
    let regular = matches!(input.role, Role::Regular(_));
    let desktop = regular.then(|| {
        let split_candidates = space
            .tabs
            .iter()
            .filter(|tab| input.has_active_view && tab.id != input.active_id && is_loaded(tab.id))
            .map(|tab| tab.id)
            .collect();
        DesktopSnapshot {
            vertical: input.features.vertical,
            split: input.peer,
            split_candidates,
            can_read: input.has_active_view,
        }
    });
    let locale = &input.session.language;
    let labels = [
        Command::Back,
        Command::Forward,
        Command::Reload,
        Command::SubmitAddress,
        Command::NewTab,
        Command::CloseTab,
        Command::CreateBlankWorkspace,
        Command::OpenWorkspaceMenu,
    ]
    .map(|command| command.accessible_name(locale));
    let spaces = input
        .session
        .spaces
        .iter()
        .map(|workspace| WorkspaceSummary {
            id: workspace.id,
            name: &workspace.name,
        })
        .collect();
    let snapshot = ToolbarSnapshot {
        space: space.id,
        spaces,
        tabs: &space.tabs,
        active: input.active_id,
        live: input.has_active_view,
        groups: &space.groups,
        compact: input.policy.compact().unwrap_or(input.session.compact),
        compact_managed: input.policy.compact().is_some(),
        managed: input.policy.managed(),
        favorite_enabled: regular && input.policy.favorites(),
        can_bookmark: input.session.tab().address.is_some() && input.policy.favorites() && regular,
        can_move_tab: input.can_move_tab,
        can_move_workspace: input.can_move_workspace,
        imports_enabled: input.role.profile().is_ok() && input.policy.imports(),
        back: input.back,
        forward: input.forward,
        agent: input.role == Role::Agent,
        language: locale,
        labels,
        intent: (input.intent != 0).then(|| input.intent.to_string()),
        window_id: input.window_id,
        windows: input.window_list,
        persistence: input.persistence,
        profile: input.role.profile().unwrap_or(0) as u8,
        desktop,
        private: input.role == Role::Private,
        isolated: input.role == Role::Isolated,
    };
    let mut bytes = Vec::with_capacity(
        TOOLBAR_SCRIPT_PREFIX.len() + TOOLBAR_SCRIPT_SUFFIX.len() + 512 + space.tabs.len() * 96,
    );
    bytes.extend_from_slice(TOOLBAR_SCRIPT_PREFIX.as_bytes());
    serde_json::to_writer(&mut bytes, &snapshot)
        .map_err(|_| "The native browser operation failed.".to_owned())?;
    bytes.extend_from_slice(TOOLBAR_SCRIPT_SUFFIX.as_bytes());
    String::from_utf8(bytes).map_err(|_| "The native browser operation failed.".to_owned())
}
