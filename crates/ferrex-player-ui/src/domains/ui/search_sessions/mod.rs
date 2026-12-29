//! Search route/session ownership. Rendering primitives know nothing about this
//! repository or the authority of a restored operation.
pub mod history;
pub mod history_sync;
mod input;
mod legacy_export;
pub(crate) mod sync_binding;
pub mod view;
use super::exploration::{self, journal::Journal};
use crate::{
    common::messages::ContentTaskAuthority, domains::search::SearchState,
};
use ferrex_core::{
    api::types::semantic_discovery::DiscoveryAuthority,
    query::types::{MediaFilters, SearchField},
};
use ferrex_model::LibraryId;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;

/// How many rows of the history one page shows.
pub(crate) const PAGE_SIZE: usize = 20;

/// Input, history and clearing belong to one destination. Old checkpoints
/// already distinguish a builder by the presence of its operation journal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Workspace {
    #[default]
    Search,
    Builder,
}
impl Workspace {
    pub fn builder(self) -> bool {
        self == Self::Builder
    }
    fn from_journal(present: bool) -> Self {
        if present { Self::Builder } else { Self::Search }
    }
    pub fn title(self) -> &'static str {
        if self.builder() {
            "Collection builder"
        } else {
            "Search"
        }
    }
    pub fn new_label(self) -> &'static str {
        if self.builder() {
            "New draft"
        } else {
            "New search"
        }
    }
    pub fn history_title(self, full: bool) -> &'static str {
        match (self, full) {
            (Self::Builder, true) => "Collection drafts",
            (Self::Builder, false) => "Recent drafts",
            (Self::Search, true) => "Search history",
            (Self::Search, false) => "Recent searches",
        }
    }
    pub fn empty(self) -> &'static str {
        if self.builder() {
            "No collection drafts yet."
        } else {
            "No searches yet."
        }
    }
    pub fn confirmation(self) -> &'static str {
        if self.builder() {
            "Clear draft history on this device?"
        } else {
            "Clear search history on this device?"
        }
    }
    pub fn clear_detail(self) -> &'static str {
        if self.builder() {
            "Saved collections, active builds and search history stay intact."
        } else {
            "Your collection drafts stay in Collections."
        }
    }
    pub fn prompt(self) -> &'static str {
        if self.builder() {
            "Describe a mood, theme or occasion…"
        } else {
            "Search titles and people…"
        }
    }
    pub fn submit(self) -> crate::domains::search::SearchMessage {
        use crate::domains::search::SearchMessage;
        if self.builder() {
            SearchMessage::Discover
        } else {
            SearchMessage::ExecuteSearch
        }
    }
}

/// Return submits an editable idea. Reopening the keyboard on reviewed
/// picks must never silently start a second build with the old description.
pub(crate) fn editor_submit(
    state: &State,
) -> Option<crate::domains::search::SearchMessage> {
    let ui = &state.domains.ui.state;
    let workspace = ui.search_sessions.workspace;
    let draft = &ui.exploration;
    if workspace.builder() && (draft.current.is_some() || !draft.can_start()) {
        return None;
    }
    Some(workspace.submit())
}

/// Persist editing/cursor decisions, not hydrated media, playback URLs or caches.
/// Lookup restores through authorized deterministic Search; Discover reads its
/// stored server operation. Neither restoration starts model inference.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchCheckpoint {
    pub query: String,
    pub fields: Vec<SearchField>,
    pub filters: MediaFilters,
    pub fuzzy: bool,
    pub library: Option<LibraryId>,
    pub scroll_y: f32,
    pub card_offsets: HashMap<String, f32>,
    pub series: bool,
    pub tab_offsets: [f32; 2],
    pub selected_group: Option<String>,
}
impl SearchCheckpoint {
    fn capture(search: &SearchState) -> Self {
        Self {
            query: search.query.clone(),
            fields: search.search_fields.clone(),
            filters: search.filters.clone(),
            fuzzy: search.fuzzy_matching,
            library: search.library_id,
            scroll_y: search.window_scroll_offset,
            card_offsets: search.card_scroll_offsets.clone(),
            series: search.media_tab
                == crate::domains::search::types::SearchMediaTab::Series,
            tab_offsets: search.tab_scroll_offsets,
            selected_group: search.get_selected().map(|r| r.group_id.clone()),
        }
    }
    fn restore(&self, generation: u64) -> SearchState {
        let mut search = SearchState::default();
        search.generation = generation;
        search.query = self.query.clone();
        search.search_fields = self.fields.clone();
        search.filters = self.filters.clone();
        search.fuzzy_matching = self.fuzzy;
        search.library_id = self.library;
        search.window_scroll_offset = self.scroll_y.max(0.0);
        search.card_scroll_offsets = self.card_offsets.clone();
        search.media_tab = if self.series {
            crate::domains::search::types::SearchMediaTab::Series
        } else {
            crate::domains::search::types::SearchMediaTab::Movies
        };
        search.tab_scroll_offsets = self.tab_offsets;
        search
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Checkpoint {
    pub version: u32,
    pub id: Uuid,
    pub server_url: String,
    pub authority: DiscoveryAuthority,
    pub updated_at: i64,
    pub search: SearchCheckpoint,
    pub journal: Option<Journal>,
    /// Only the pre-session recovery record uses the original account journal.
    pub legacy: bool,
}
#[derive(Debug)]
pub struct Retained {
    workspace: Workspace,
    search: SearchState,
    exploration: exploration::ExplorationState,
    authority: Option<ContentTaskAuthority>,
    legacy: bool,
    cursor: Option<SearchCheckpoint>,
}
#[derive(Debug)]
pub struct Sessions {
    pub workspace: Workspace,
    // An unfinished description survives a visit to Search without becoming
    // a persisted history item or starting a lookup.
    last_builder: Option<Uuid>,
    // Clearing local history keeps recovery intact. Do not advertise a
    // settled, cleared session as the next draft on the directory.
    cleared_drafts: std::collections::HashSet<Uuid>,
    pub(crate) detached_viewport:
        Option<super::search_surface::viewport::DetachedViewport>,
    pub(crate) sync: sync_binding::Binding,
    pub active: Uuid,
    pub legacy: bool,
    retained: HashMap<Uuid, Retained>,
    pub store: Option<history::Store>,
    pub rows: Vec<history::Summary>,
    pub loading: bool,
    pub error: Option<String>,
    pub confirm_clear: bool,
    pub rename: Option<Rename>,
    pub(crate) detail_request: Option<super::search_surface::DetailRequest>,
    /// The page of the history that was turned to. `page()` says which one is
    /// there to be shown.
    page: usize,
    pub focused: Option<Focus>,
    pub generation: u64,
    pending_restore: Option<Uuid>,
    restore_failure: Option<(Uuid, String)>,
    removal_failure: Option<String>,
    cursor: Option<SearchCheckpoint>,
    history_return: Option<HistoryReturn>,
    /// The routes a search page went through inside its navigation frame
    /// (search-session internals, closed before a navigation Back).
    routes: Option<(ferrex_presentation::navigation::FrameId, Vec<Route>)>,
}

#[derive(Debug)]
pub struct Rename {
    id: Uuid,
    editor: Uuid,
    draft: String,
    saving: bool,
}

#[derive(Debug)]
struct HistoryReturn {
    session: Uuid,
    authority: ContentTaskAuthority,
    /// The route History was entered from, inside the same search frame.
    view: ViewState,
    presentation: crate::domains::search::types::SearchPresentation,
    mode: crate::domains::search::types::SearchMode,
    keyboard: crate::domains::search::keyboard::TenFootKeyboardState,
}
impl Sessions {
    pub(crate) fn history_loading_label(&self) -> &'static str {
        match (self.pending_restore, self.workspace) {
            (Some(_), Workspace::Builder) => "Opening draft…",
            (Some(_), Workspace::Search) => "Opening search…",
            (None, _) => "Loading history…",
        }
    }
    pub(crate) fn history_problem(&self) -> Option<&str> {
        self.restore_failure
            .as_ref()
            .map(|(_, reason)| reason.as_str())
            .or(self.removal_failure.as_deref())
            .or(self.error.as_deref())
    }

    pub fn visible_rows(&self) -> impl Iterator<Item = &history::Summary> {
        self.rows
            .iter()
            .filter(|e| e.discover == self.workspace.builder())
    }
    pub fn row_count(&self) -> usize {
        self.visible_rows().count()
    }

    fn last_page(&self) -> usize {
        self.row_count().saturating_sub(1) / PAGE_SIZE
    }

    /// The page of the history that is shown. Rows can go away, and the
    /// searches have more of them than the drafts.
    pub fn page(&self) -> usize {
        self.page.min(self.last_page())
    }

    /// What [`Message::Retry`] does, in words. It can open the same search
    /// again, but it does not repeat a deletion or a new name.
    pub(crate) fn retry_label(&self) -> &'static str {
        if self.restore_failure.is_some() {
            "Try again"
        } else {
            "Open the history again"
        }
    }

    pub fn can_clear(&self) -> bool {
        self.visible_rows().any(|row| !row.pending())
    }

    /// Whether a question has to be answered first. It holds the keyboard.
    pub(crate) fn asks(&self) -> bool {
        self.confirm_clear || self.rename.is_some()
    }

    /// An active build stays reachable immediately, even before the history
    /// store publishes its checkpoint. Reopening never starts a request.
    pub fn running_builder(&self, state: &State) -> Option<Uuid> {
        if state.domains.ui.state.exploration.pending().is_some() {
            return Some(self.active);
        }
        // Prefer the newest unfinished draft in history. A retained session
        // supersedes its last disk snapshot while a completion is being written.
        let running = |session: &Retained| {
            session.exploration.pending().is_some()
                && session
                    .authority
                    .as_ref()
                    .is_some_and(|a| a.is_current(state))
        };
        self.rows
            .iter()
            .find(|row| {
                row.discover
                    && row.id != self.active
                    && self.retained.get(&row.id).map_or(row.pending(), running)
            })
            .map(|row| row.id)
            .or_else(|| {
                self.retained
                    .iter()
                    .filter(|(_, session)| running(session))
                    .map(|(id, _)| *id)
                    .min()
            })
    }
    fn last_draft<'a>(
        &'a self,
        state: &'a State,
    ) -> Option<(Uuid, &'a str, &'a exploration::ExplorationState)> {
        let (id, search, draft) = if self.workspace.builder()
            || self.legacy
                && state.domains.ui.state.exploration.current.is_some()
        {
            (
                self.active,
                &state.domains.search.state,
                &state.domains.ui.state.exploration,
            )
        } else {
            let id = self.last_builder?;
            let retained = self.retained.get(&id)?;
            if !retained.workspace.builder()
                || !retained.authority.as_ref()?.is_current(state)
            {
                return None;
            }
            (id, &retained.search, &retained.exploration)
        };
        (!self.cleared_drafts.contains(&id)).then_some((
            id,
            search.query.as_str(),
            draft,
        ))
    }

    fn unfinished_idea(&self, state: &State) -> Option<Uuid> {
        let (id, query, draft) = self.last_draft(state)?;
        (!query.trim().is_empty()
            && draft.current.is_none()
            && draft.pending().is_none()
            && draft.preview.is_none()
            && draft.failed_operation.is_none())
        .then_some(id)
    }

    pub fn builder_entry(&self, state: &State) -> (&'static str, Message) {
        // A newly typed idea has no checkpoint yet. Keep it reachable even
        // while an earlier build progresses in draft history.
        if let Some(id) = self.unfinished_idea(state) {
            return ("Resume idea", Message::Resume(id));
        }
        if let Some(id) = self.running_builder(state) {
            let live = if id == self.active {
                Some(&state.domains.ui.state.exploration)
            } else {
                self.retained.get(&id).map(|r| &r.exploration)
            };
            let label = match live.and_then(|e| e.pending()) {
                Some(pending)
                    if matches!(
                        pending.command,
                        exploration::journal::Command::Create(_)
                    ) =>
                {
                    "Check collection save"
                }
                Some(_) => "View draft progress",
                None => "Check draft status",
            };
            (label, Message::Resume(id))
        } else if let Some((id, _, draft)) = self.last_draft(state)
            && draft.current.is_some()
            && draft.receipt.is_none()
            && draft.journal.is_some()
        {
            ("Resume draft", Message::Resume(id))
        } else {
            ("Build a collection", Message::BuildCollection)
        }
    }
}

impl Default for Sessions {
    fn default() -> Self {
        Self {
            workspace: Workspace::Search,
            last_builder: None,
            cleared_drafts: Default::default(),
            detached_viewport: None,
            sync: Default::default(),
            active: Uuid::nil(),
            legacy: true,
            retained: HashMap::new(),
            store: None,
            rows: vec![],
            loading: false,
            error: None,
            confirm_clear: false,
            rename: None,
            detail_request: None,
            page: 0,
            focused: None,
            generation: 0,
            pending_restore: None,
            restore_failure: None,
            removal_failure: None,
            cursor: None,
            history_return: None,
            routes: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Entry(Uuid),
    Results(Uuid),
    History,
}
impl Route {
    pub fn session(self) -> Option<Uuid> {
        match self {
            Self::Entry(id) | Self::Results(id) => Some(id),
            Self::History => None,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Focus {
    New,
    Query,
    Lookup,
    Discover,
    BuilderControl(iced::widget::Id),
    Example(usize),
    Back,
    Open(Uuid),
    Delete(Uuid),
    Rename(Uuid),
    RenameQuery,
    RenameSave,
    RenameCancel,
    Retry,
    History,
    Clear,
    Previous,
    Next,
    Cancel,
    Confirm,
}
impl Focus {
    pub fn id(&self) -> iced::widget::Id {
        iced::widget::Id::from(format!("history-focus:{self:?}"))
    }
}
#[derive(Clone, Debug)]
pub enum Message {
    Viewport {
        identity: super::search_surface::viewport::Identity,
        scroll: super::search_surface::viewport::Scroll,
    },
    Sync(sync_binding::Message),
    Focus(Focus),
    Step {
        reverse: bool,
        controls: Vec<iced::widget::Id>,
    },
    Activate,
    Fresh,
    BuildCollection,
    New,
    History,
    Back,
    Resume(Uuid),
    Delete(Uuid),
    Rename(Uuid),
    RenameDraft(String),
    RenameSave,
    RenameCancel,
    Renamed {
        id: Uuid,
        editor: Uuid,
        result: Result<(), String>,
    },
    Retry,
    DetailLoaded {
        request: Uuid,
        session: Uuid,
        generation: u64,
        media: crate::infra::api_types::Media,
        result: Result<crate::domains::library::series::SeriesBundle, String>,
    },
    AskClear,
    CancelClear,
    Clear,
    Page(usize),
    Loaded(Result<history::Store, String>),
    Saved(Result<bool, String>),
    Removed(Result<Vec<Uuid>, String>),
    Restored {
        id: Uuid,
        generation: u64,
        result: Result<Checkpoint, String>,
    },
    Forward {
        id: Uuid,
        message: Box<crate::common::messages::DomainMessage>,
    },
}
use crate::{
    common::messages::{DomainMessage, DomainUpdateResult},
    domains::ui::{messages::UiMessage, types::ViewState},
    state::State,
};
use iced::Task;
fn message(m: Message) -> DomainMessage {
    DomainMessage::Ui(UiMessage::SearchSession(m))
}
pub fn bind(id: Uuid, m: DomainMessage) -> DomainMessage {
    match m {
        DomainMessage::Ui(UiMessage::SearchSession(_)) => m,
        DomainMessage::ContentScoped {
            authority,
            message: inner,
        } => DomainMessage::ContentScoped {
            authority,
            message: Box::new(bind(id, *inner)),
        },
        m => message(Message::Forward {
            id,
            message: Box::new(m),
        }),
    }
}
pub fn remember(state: &mut State) -> Task<DomainMessage> {
    let id = state.domains.ui.state.search_sessions.active;
    Task::batch([
        exploration::remember_view(state).map(move |m| bind(id, m)),
        persist(state),
    ])
}
fn authority(
    state: &State,
) -> Option<(ContentTaskAuthority, DiscoveryAuthority)> {
    let a = ContentTaskAuthority::capture(state)?;
    let s = a.snapshot.as_ref()?;
    if !a.is_current(state) {
        return None;
    }
    let grant = DiscoveryAuthority {
        owner_id: s.account_id,
        server_id: s.server_id,
        policy_revision: s.policy_revision,
        corpus_revision: s.corpus_revision,
    };
    Some((a, grant))
}
pub fn initialize(state: &mut State) -> Task<DomainMessage> {
    Task::batch([initialize_local(state), sync_binding::initialize(state)])
}
fn initialize_local(state: &mut State) -> Task<DomainMessage> {
    if state.design_preview.is_some() {
        return Task::none();
    }
    let Some((scope, grant)) = authority(state) else {
        return Task::none();
    };
    let sessions = &mut state.domains.ui.state.search_sessions;
    if sessions.store.is_some() || sessions.loading || sessions.error.is_some()
    {
        return Task::none();
    }
    sessions.loading = true;
    let server = state.server_url.clone();
    Task::perform(
        history::Store::open(server, grant.owner_id, grant.server_id),
        move |result| DomainMessage::ContentScoped {
            authority: scope.clone(),
            message: Box::new(message(Message::Loaded(result))),
        },
    )
}
pub fn clear(state: &mut State) {
    let s = &mut state.domains.ui.state.search_sessions;
    let mut sync = std::mem::take(&mut s.sync);
    sync.revoke();
    if let Some(store) = &s.store {
        store.invalidate();
    }
    for old in s.retained.values() {
        old.exploration.invalidate_store();
    }
    *s = Sessions::default();
    s.sync = sync;
}
fn checkpoint(state: &State) -> Option<Checkpoint> {
    // A partial or failed restore is not a new saved search or exploration.
    if state.domains.ui.state.exploration.restoring_history {
        return None;
    }
    let (_, grant) = authority(state)?;
    let e = &state.domains.ui.state.exploration;
    let s = &state.domains.search.state;
    let journal = (e.current.is_some()
        || e.pending().is_some()
        || e.preview.is_some()
        || e.failed_operation.is_some())
    .then(|| e.journal.clone())
    .flatten();
    if state.domains.ui.state.search_sessions.workspace.builder()
        && journal.is_none()
    {
        return None;
    }
    if s.query.trim().is_empty() && journal.is_none() {
        return None;
    }
    // A draft is not history until Search returned or an explicit Discover was
    // admitted. Repeated render/input events cannot fill history with keystrokes.
    if journal.is_none()
        && (s.current_strategy.is_none() || s.is_searching || s.error.is_some())
    {
        return None;
    }
    let mut search = SearchCheckpoint::capture(s);
    if search.query.trim().is_empty()
        && let Some(op) = e.current.as_ref().or(e.preview.as_ref())
    {
        search.query = op.rule.prompt.clone();
    }
    Some(Checkpoint {
        version: 1,
        id: state.domains.ui.state.search_sessions.active,
        server_url: state.server_url.clone(),
        authority: grant,
        updated_at: chrono::Utc::now().timestamp_millis(),
        search,
        journal,
        legacy: state.domains.ui.state.search_sessions.legacy,
    })
}
pub fn persist(state: &State) -> Task<DomainMessage> {
    let Some((scope, _)) = authority(state) else {
        return Task::none();
    };
    let Some(store) = state.domains.ui.state.search_sessions.store.clone()
    else {
        return Task::none();
    };
    let Some(record) = checkpoint(state) else {
        return Task::none();
    };
    let ticket = store.ticket();
    Task::perform(async move { store.save(ticket, record).await }, move |r| {
        DomainMessage::ContentScoped {
            authority: scope.clone(),
            message: Box::new(message(Message::Saved(r))),
        }
    })
}
fn retain_active(state: &mut State) {
    let authority = ContentTaskAuthority::capture(state);
    let search = std::mem::take(&mut state.domains.search.state);
    let exploration = std::mem::take(&mut state.domains.ui.state.exploration);
    let s = &mut state.domains.ui.state.search_sessions;
    let workspace = if s.legacy
        && (exploration.pending().is_some() || exploration.current.is_some())
    {
        Workspace::Builder
    } else {
        s.workspace
    };
    if workspace.builder() {
        s.last_builder = Some(s.active);
    }
    s.retained.insert(
        s.active,
        Retained {
            workspace,
            search,
            exploration,
            authority,
            legacy: s.legacy,
            cursor: s.cursor.take(),
        },
    );
}
fn activate_memory(state: &mut State, id: Uuid) -> bool {
    let Some(retained) =
        state.domains.ui.state.search_sessions.retained.remove(&id)
    else {
        return false;
    };
    if !retained
        .authority
        .as_ref()
        .is_some_and(|a| a.is_current(state))
    {
        retained.exploration.invalidate_store();
        return false;
    }
    retain_active(state);
    state.domains.search.state = retained.search;
    state.domains.ui.state.exploration = retained.exploration;
    state.domains.ui.state.search_sessions.active = id;
    state.domains.ui.state.search_sessions.legacy = retained.legacy;
    state.domains.ui.state.search_sessions.workspace = retained.workspace;
    state.domains.ui.state.search_sessions.cursor = retained.cursor;
    true
}
// Progress and history writes temporarily enter a retained editor. Only
// explicit navigation may change which idea Collections will open next.
fn swap_for_dispatch(state: &mut State, id: Uuid) -> bool {
    let visible = state.domains.ui.state.search_sessions.last_builder;
    let switched = activate_memory(state, id);
    state.domains.ui.state.search_sessions.last_builder = visible;
    switched
}
fn enter(state: &mut State, route: Route) -> Task<DomainMessage> {
    state.domains.ui.state.search_sessions.rename = None;
    state.domains.ui.state.search_sessions.confirm_clear = false;
    if state.interface_mode.is_tenfoot()
        && route.session().is_some()
        && !matches!(state.domains.ui.state.view, ViewState::Search(_))
    {
        // A new/resumed overlay session has a new input lifetime even though
        // its underlying caller route and physical window can be unchanged.
        state.focus.clear();
        return super::search_surface::present_tenfoot(
            state,
            matches!(route, Route::Entry(_)),
        );
    }
    let same = matches!(state.domains.ui.state.view,ViewState::Search(old)
        if old==route || (old.session().is_some() && old.session()==route.session())
            || (state.interface_mode.is_tenfoot() && old.session().is_some() && route.session().is_some()));
    // Search opens as a frame over its caller; its routes change inside it.
    let top = state.domains.ui.state.navigation.view().top.id;
    let current = match &state.domains.ui.state.view {
        ViewState::Search(route) => Some(*route),
        _ => None,
    };
    let opened = match (same, current) {
        (true, _) => Task::none(),
        (false, Some(previous)) => {
            let sessions = &mut state.domains.ui.state.search_sessions;
            match sessions.routes.as_mut() {
                Some((frame, routes)) if *frame == top => routes.push(previous),
                _ => sessions.routes = Some((top, vec![previous])),
            }
            Task::none()
        }
        (false, None) => super::shell_ui::navigation::open(
            state,
            ViewState::Search(route),
            None,
        )
        .unwrap_or_else(Task::none),
    };
    state.domains.ui.state.view = ViewState::Search(route);
    state.domains.search.state.presentation =
        crate::domains::search::types::SearchPresentation::Page;
    if state.interface_mode.is_tenfoot() {
        state.domains.search.state.mode =
            crate::domains::search::types::SearchMode::FullScreen;
        if matches!(route, Route::Entry(_)) {
            state.domains.search.state.tenfoot_keyboard.open();
        } else {
            state.domains.search.state.tenfoot_keyboard.close();
        }
    }
    opened
}
/// Start a fresh editor without dropping a running operation or its identity.
pub fn fresh(state: &mut State, seed: Option<String>) -> DomainUpdateResult {
    new_editor(state, seed, Workspace::Search)
}

/// Keep the source draft separate from the viewer’s other collection work.
/// The caller records this session ID and waits for a verified creation.
pub(crate) fn collection_for_channel(
    state: &mut State,
    prompt: String,
) -> DomainUpdateResult {
    new_editor(state, Some(prompt), Workspace::Builder)
}

fn new_editor(
    state: &mut State,
    seed: Option<String>,
    workspace: Workspace,
) -> DomainUpdateResult {
    state.domains.ui.state.search_sessions.detail_request = None;
    state.domains.ui.state.search_sessions.history_return = None;
    cancel_restore(state);
    let saved = remember(state);
    let detached = if state.interface_mode.is_tenfoot() {
        Task::none()
    } else {
        super::windows::controller::close_search(state).task
    };
    retain_active(state);
    let id = Uuid::new_v4();
    let s = &mut state.domains.ui.state.search_sessions;
    s.active = id;
    s.workspace = workspace;
    s.page = 0;
    s.legacy = false;
    s.generation = s.generation.wrapping_add(1);
    s.confirm_clear = false;
    s.pending_restore = None;
    s.focused = Some(Focus::Query);
    state.domains.search.state.generation = s.generation;
    state.domains.search.state.query = seed.unwrap_or_default();
    let presented = enter(state, Route::Entry(id));
    DomainUpdateResult::task(Task::batch([
        presented,
        saved,
        detached,
        crate::domains::ui::windows::focus::focus_active_search_input(state),
    ]))
}
pub fn before_query_edit(state: &mut State, query: &str) {
    state.domains.ui.state.search_sessions.detail_request = None;
    state.domains.ui.state.search_sessions.restore_failure = None;
    if state
        .domains
        .ui
        .state
        .search_sessions
        .pending_restore
        .is_some()
    {
        cancel_restore(state);
        if matches!(state.domains.ui.state.view, ViewState::Search(_)) {
            state.domains.ui.state.view = ViewState::Search(Route::Entry(
                state.domains.ui.state.search_sessions.active,
            ));
        }
    }
    let builder = state.domains.ui.state.search_sessions.workspace.builder();
    if !builder
        && (state.interface_mode.is_tenfoot()
            || !matches!(state.domains.ui.state.view, ViewState::Search(_)))
    {
        return;
    }
    if state.domains.search.state.query != query
        && (!state.domains.search.state.results.is_empty()
            || (state.domains.search.state.current_strategy.is_some()
                && !state.domains.search.state.is_searching)
            || state.domains.ui.state.exploration.pending().is_some()
            || builder && state.domains.ui.state.exploration.current.is_some())
    {
        // The public update wrapper checkpoints before this rotation.
        let detached = state.domains.search.state.presentation
            == crate::domains::search::types::SearchPresentation::DetachedWindow
            && state.search_window_id.is_some();
        let draft = SearchCheckpoint::capture(&state.domains.search.state);
        let keyboard = state.domains.search.state.tenfoot_keyboard.clone();
        let overlay = state.interface_mode.is_tenfoot()
            && !matches!(state.domains.ui.state.view, ViewState::Search(_));
        let presentation = state.domains.search.state.presentation;
        let mode = state.domains.search.state.mode;
        let previous = state.domains.ui.state.search_sessions.active;
        let edit_source = builder
            && state.domains.ui.state.exploration.pending().is_none()
            && matches!(state.domains.ui.state.view, ViewState::Search(route)
                if route.session() == Some(previous));
        retain_active(state);
        let s = &mut state.domains.ui.state.search_sessions;
        s.active = Uuid::new_v4();
        if edit_source {
            state
                .domains
                .ui
                .state
                .channels
                .personal
                .builder
                .collection_edited(previous, s.active);
        }
        s.legacy = false;
        s.generation = s.generation.wrapping_add(1);
        state.domains.search.state = draft.restore(s.generation);
        if overlay {
            state.domains.search.state.presentation = presentation;
            state.domains.search.state.mode = mode;
            state.domains.search.state.tenfoot_keyboard = keyboard;
            return;
        }
        // Rotating a retained results session does not move its native editor.
        state.domains.search.state.presentation = if detached {
            crate::domains::search::types::SearchPresentation::DetachedWindow
        } else {
            crate::domains::search::types::SearchPresentation::Page
        };
        state.domains.ui.state.view = ViewState::Search(if builder {
            Route::Entry(s.active)
        } else {
            Route::Results(s.active)
        });
    }
}
pub fn result_route(state: &mut State, requested: bool) -> Task<DomainMessage> {
    if let ViewState::Search(Route::Entry(id)) = state.domains.ui.state.view
        && id == state.domains.ui.state.search_sessions.active
        && !state.domains.search.state.query.trim().is_empty()
        && (requested || state.domains.ui.state.exploration.pending().is_some())
    {
        state.domains.ui.state.view = ViewState::Search(Route::Results(id));
        return crate::domains::ui::windows::focus::focus_active_search_input(
            state,
        );
    }
    Task::none()
}
/// The primary route owns visibility; changing tabs immediately leaves Search.
pub fn reconcile(state: &mut State) -> Task<DomainMessage> {
    super::search_surface::reconcile_detail_request(state);
    use crate::domains::search::types::SearchPresentation;
    if let ViewState::Search(route) = state.domains.ui.state.view {
        if state.domains.search.state.presentation
            != SearchPresentation::DetachedWindow
        {
            state.domains.search.state.presentation = SearchPresentation::Page;
        }
        let sessions = &state.domains.ui.state.search_sessions;
        if let Some(id) = route.session()
            && id != sessions.active
            && sessions.pending_restore != Some(id)
            && sessions.history_problem().is_none()
        {
            let result = resume(state, id);
            state.domains.ui.state.view = ViewState::Search(route);
            return result.task;
        }
    } else if state.domains.search.state.presentation
        == SearchPresentation::Page
    {
        let sessions = &mut state.domains.ui.state.search_sessions;
        if sessions.pending_restore.take().is_some() {
            sessions.generation = sessions.generation.wrapping_add(1);
            sessions.loading = false;
        }
        state.domains.search.state.presentation = SearchPresentation::Hidden;
        return remember(state);
    }
    Task::none()
}
fn resume(state: &mut State, id: Uuid) -> DomainUpdateResult {
    cancel_restore(state);
    let s = &state.domains.ui.state.search_sessions;
    // A cold draft can be opened directly from the Collections directory.
    // Give loading, failure and retry a visible home before reading disk.
    // Editing the new idea or leaving the page cancels this readback.
    let opening_draft = id != s.active
        && !s.retained.contains_key(&id)
        && s.rows.iter().any(|row| row.id == id && row.discover)
        && !matches!(state.domains.ui.state.view, ViewState::Search(_))
        && state.domains.search.state.presentation
            == crate::domains::search::types::SearchPresentation::Hidden;
    let saved = if opening_draft {
        new_editor(state, None, Workspace::Builder).task
    } else {
        remember(state)
    };
    let Some((scope, _)) = authority(state) else {
        return DomainUpdateResult::task(saved);
    };
    if id == state.domains.ui.state.search_sessions.active
        || activate_memory(state, id)
    {
        if state.domains.ui.state.exploration.pending().is_some()
            || state.domains.ui.state.exploration.current.is_some()
        {
            state.domains.ui.state.search_sessions.workspace =
                Workspace::Builder;
        }
        let route = if state
            .domains
            .ui
            .state
            .search_sessions
            .unfinished_idea(state)
            == Some(id)
        {
            Route::Entry(id)
        } else {
            Route::Results(id)
        };
        let presented = enter(state, route);
        return DomainUpdateResult::task(Task::batch([saved, presented]));
    }
    let Some(store) = state.domains.ui.state.search_sessions.store.clone()
    else {
        return DomainUpdateResult::task(saved);
    };
    let s = &mut state.domains.ui.state.search_sessions;
    s.generation = s.generation.wrapping_add(1);
    let generation = s.generation;
    s.loading = true;
    s.pending_restore = Some(id);
    s.error = None;
    s.removal_failure = None;
    DomainUpdateResult::task(Task::batch([
        saved,
        Task::perform(async move { store.load(id).await }, move |result| {
            DomainMessage::ContentScoped {
                authority: scope.clone(),
                message: Box::new(message(Message::Restored {
                    id,
                    generation,
                    result,
                })),
            }
        }),
    ]))
}
pub fn back(state: &mut State) -> DomainUpdateResult {
    state.domains.ui.state.search_sessions.detail_request = None;
    if matches!(
        state.domains.ui.state.view,
        ViewState::Search(Route::History)
    ) && let Some(saved) =
        state.domains.ui.state.search_sessions.history_return.take()
        && saved.session == state.domains.ui.state.search_sessions.active
        && saved.authority.is_current(state)
    {
        cancel_restore(state);
        state.domains.ui.state.view = saved.view;
        state.domains.search.state.presentation = saved.presentation;
        state.domains.search.state.mode = if state.interface_mode.is_tenfoot() {
            crate::domains::search::types::SearchMode::FullScreen
        } else {
            saved.mode
        };
        if state.interface_mode.is_tenfoot() {
            state.domains.search.state.tenfoot_keyboard = saved.keyboard;
        } else {
            state.domains.search.state.tenfoot_keyboard.close();
        }
        state.domains.ui.state.search_sessions.confirm_clear = false;
        return DomainUpdateResult::task(
            super::search_surface::resume_current(state),
        );
    }
    if state.interface_mode.is_tenfoot()
        && !matches!(state.domains.ui.state.view, ViewState::Search(_))
    {
        return super::search_surface::close(state);
    }
    cancel_restore(state);
    let saved = remember(state);
    // An earlier route of this search frame first, then the frame itself.
    let top = state.domains.ui.state.navigation.view().top.id;
    let previous = match state.domains.ui.state.search_sessions.routes.as_mut()
    {
        Some((frame, routes)) if *frame == top => routes.pop(),
        _ => None,
    };
    let left = match previous {
        Some(route) => {
            state.domains.ui.state.view = ViewState::Search(route);
            Task::none()
        }
        None => {
            state.domains.ui.state.search_sessions.routes = None;
            super::shell_ui::navigation::back(
                state,
                ferrex_presentation::navigation::BackSource::Explicit,
            )
        }
    };
    state.domains.search.state.tenfoot_keyboard.close();
    state.domains.search.state.presentation =
        if matches!(state.domains.ui.state.view, ViewState::Search(_)) {
            crate::domains::search::types::SearchPresentation::Page
        } else {
            crate::domains::search::types::SearchPresentation::Hidden
        };
    DomainUpdateResult::task(Task::batch([saved, left]))
}
pub fn update(state: &mut State, msg: Message) -> DomainUpdateResult {
    match msg {
        Message::Viewport { identity, scroll } => {
            if let Some(message) =
                super::search_surface::viewport::update(state, identity, scroll)
            {
                crate::domains::search::update::update(state, message)
            } else {
                DomainUpdateResult::task(Task::none())
            }
        }
        Message::Sync(msg) => {
            DomainUpdateResult::task(sync_binding::update(state, msg))
        }
        Message::Focus(f) => {
            state.domains.ui.state.search_sessions.focused = Some(f);
            DomainUpdateResult::task(Task::none())
        }
        Message::Step { reverse, controls } => {
            let order = view::focus_order(state, &controls);
            let s = &mut state.domains.ui.state.search_sessions;
            let index = s
                .focused
                .as_ref()
                .and_then(|f| order.iter().position(|x| x == f));
            let next = match index {
                Some(i) if reverse => (i + order.len() - 1) % order.len(),
                Some(i) => (i + 1) % order.len(),
                None if reverse => order.len() - 1,
                None => 0,
            };
            s.focused = order.get(next).cloned();
            DomainUpdateResult::task(Task::none())
        }
        Message::Activate => {
            let action = state
                .domains
                .ui
                .state
                .search_sessions
                .focused
                .as_ref()
                .and_then(view::activation);
            DomainUpdateResult::task(
                action.map(Task::done).unwrap_or_else(Task::none),
            )
        }
        Message::Fresh => fresh(state, None),
        Message::BuildCollection => new_editor(state, None, Workspace::Builder),
        Message::New => new_editor(
            state,
            None,
            state.domains.ui.state.search_sessions.workspace,
        ),
        Message::Back => back(state),
        Message::History => {
            state.domains.ui.state.search_sessions.detail_request = None;
            cancel_restore(state);
            if !matches!(
                state.domains.ui.state.view,
                ViewState::Search(Route::History)
            ) {
                state.domains.ui.state.search_sessions.history_return = state
                    .domains
                    .search
                    .state
                    .presentation
                    .is_open()
                    .then(|| ContentTaskAuthority::capture(state))
                    .flatten()
                    .filter(|a| a.is_current(state))
                    .map(|authority| HistoryReturn {
                        session: state.domains.ui.state.search_sessions.active,
                        authority,
                        view: state.domains.ui.state.view.clone(),
                        presentation: state.domains.search.state.presentation,
                        mode: state.domains.search.state.mode,
                        keyboard: state
                            .domains
                            .search
                            .state
                            .tenfoot_keyboard
                            .clone(),
                    });
                state.domains.ui.state.search_sessions.page = 0;
            }
            state.domains.search.state.tenfoot_keyboard.close();
            let task = remember(state);
            let presented = enter(state, Route::History);
            state.domains.ui.state.search_sessions.focused = Some(Focus::Back);
            let refresh =
                sync_binding::update(state, sync_binding::Message::Refresh);
            DomainUpdateResult::task(Task::batch([task, presented, refresh]))
        }
        Message::Resume(id) => resume(state, id),
        Message::Rename(id) => {
            let s = &mut state.domains.ui.state.search_sessions;
            if let Some(row) = s.rows.iter().find(|row| {
                row.id == id && row.discover == s.workspace.builder()
            }) {
                s.rename = Some(Rename {
                    id,
                    editor: Uuid::new_v4(),
                    draft: row.label().into_owned(),
                    saving: false,
                });
                s.focused = Some(Focus::RenameQuery);
                s.error = None;
            }
            DomainUpdateResult::task(Task::none())
        }
        Message::RenameDraft(draft) => {
            if let Some(rename) =
                &mut state.domains.ui.state.search_sessions.rename
                && !rename.saving
            {
                rename.draft = draft;
            }
            DomainUpdateResult::task(Task::none())
        }
        Message::RenameCancel => {
            let s = &mut state.domains.ui.state.search_sessions;
            if let Some(rename) = s.rename.take() {
                s.focused = Some(Focus::Rename(rename.id));
            }
            DomainUpdateResult::task(Task::none())
        }
        Message::RenameSave => {
            let Some((scope, _)) = authority(state) else {
                return DomainUpdateResult::task(Task::none());
            };
            let s = &mut state.domains.ui.state.search_sessions;
            let Some(rename) = &mut s.rename else {
                return DomainUpdateResult::task(Task::none());
            };
            if rename.saving {
                return DomainUpdateResult::task(Task::none());
            }
            let Some(store) = s.store.clone() else {
                return DomainUpdateResult::task(Task::none());
            };
            let id = rename.id;
            let editor = rename.editor;
            let name = rename.draft.clone();
            rename.saving = true;
            s.error = None;
            DomainUpdateResult::task(Task::perform(
                async move { store.rename(id, name).await },
                move |result| DomainMessage::ContentScoped {
                    authority: scope.clone(),
                    message: Box::new(message(Message::Renamed {
                        id,
                        editor,
                        result,
                    })),
                },
            ))
        }
        Message::Renamed { id, editor, result } => {
            let s = &mut state.domains.ui.state.search_sessions;
            if let Some(store) = &s.store {
                s.rows = history::present(
                    store.summaries(),
                    s.sync.snapshot.as_deref(),
                );
            }
            if s.rename.as_ref().is_some_and(|rename| {
                rename.id == id && rename.editor == editor
            }) {
                match result {
                    Ok(()) => {
                        s.rename = None;
                        s.focused = Some(Focus::Rename(id));
                    }
                    Err(error) => {
                        s.rename.as_mut().unwrap().saving = false;
                        s.error = Some(error);
                    }
                }
            }
            DomainUpdateResult::task(Task::none())
        }
        Message::DetailLoaded {
            request,
            session,
            generation,
            media,
            result,
        } => super::search_surface::detail_loaded(
            state, request, session, generation, media, result,
        ),
        Message::Retry => {
            let s = &mut state.domains.ui.state.search_sessions;
            if s.loading {
                return DomainUpdateResult::task(Task::none());
            }
            if let Some((id, _)) = s.restore_failure.take() {
                return resume(state, id);
            }
            if let Some(store) = s.store.take() {
                store.invalidate();
            }
            s.error = None;
            s.removal_failure = None;
            DomainUpdateResult::task(initialize_local(state))
        }
        Message::AskClear => {
            state.domains.ui.state.search_sessions.confirm_clear = true;
            state.domains.ui.state.search_sessions.focused =
                Some(Focus::Cancel);
            DomainUpdateResult::task(Task::none())
        }
        Message::CancelClear => {
            state.domains.ui.state.search_sessions.confirm_clear = false;
            state.domains.ui.state.search_sessions.focused = Some(Focus::Clear);
            DomainUpdateResult::task(Task::none())
        }
        Message::Page(page) => {
            let s = &mut state.domains.ui.state.search_sessions;
            s.page = page.min(s.last_page());
            s.focused = Some(Focus::Back);
            DomainUpdateResult::task(Task::none())
        }
        Message::Delete(id) => {
            if !state
                .domains
                .ui
                .state
                .search_sessions
                .visible_rows()
                .any(|row| row.id == id && !row.pending())
            {
                return DomainUpdateResult::task(Task::none());
            }
            // Pointer activation supersedes an older keyboard target. Otherwise
            // shrinking the list can reveal an unrelated, previously named row.
            state.domains.ui.state.search_sessions.focused =
                Some(Focus::Delete(id));
            remove(state, vec![id], false)
        }
        Message::Clear => {
            let sessions = &state.domains.ui.state.search_sessions;
            // An unsent idea or empty search has never been a history
            // entry. Tombstoning its editor would also hide future work.
            let submitted =
                |search: &SearchState,
                 draft: &exploration::ExplorationState| {
                    if draft.pending().is_some() {
                        return false;
                    }
                    if draft.current.is_some()
                        || draft.preview.is_some()
                        || draft.failed_operation.is_some()
                    {
                        return sessions.workspace.builder();
                    }
                    !sessions.workspace.builder()
                        && (search.is_searching
                            || search.current_strategy.is_some())
                };
            let ids = sessions
                .retained
                .iter()
                .filter(|(_, saved)| {
                    saved.workspace == sessions.workspace
                        && submitted(&saved.search, &saved.exploration)
                })
                .map(|(id, _)| *id)
                .chain(
                    submitted(
                        &state.domains.search.state,
                        &state.domains.ui.state.exploration,
                    )
                    .then_some(sessions.active),
                )
                .collect();
            remove(state, ids, true)
        }
        Message::Loaded(result) => {
            let s = &mut state.domains.ui.state.search_sessions;
            s.loading = false;
            match result {
                Ok(store) => {
                    s.rows = history::present(
                        store.summaries(),
                        s.sync.snapshot.as_deref(),
                    );
                    s.store = Some(store);
                    s.error = None;
                }
                Err(e) => s.error = Some(e),
            }
            // Sessions created while the index was opening must also become durable.
            let active = state.domains.ui.state.search_sessions.active;
            let ids = state
                .domains
                .ui
                .state
                .search_sessions
                .retained
                .keys()
                .copied()
                .collect::<Vec<_>>();
            let mut tasks = vec![persist(state)];
            for id in ids {
                if swap_for_dispatch(state, id) {
                    tasks.push(persist(state));
                }
            }
            if state.domains.ui.state.search_sessions.active != active {
                let _ = swap_for_dispatch(state, active);
            }
            DomainUpdateResult::task(Task::batch(tasks))
        }
        Message::Saved(result) => {
            let s = &mut state.domains.ui.state.search_sessions;
            if let Err(e) = result {
                s.error = Some(e);
            } else if let Some(store) = &s.store {
                s.rows = history::present(
                    store.summaries(),
                    s.sync.snapshot.as_deref(),
                );
            }
            DomainUpdateResult::task(Task::none())
        }
        Message::Removed(result) => {
            let s = &mut state.domains.ui.state.search_sessions;
            s.confirm_clear = false;
            match result {
                Err(e) => s.removal_failure = Some(e),
                Ok(ids) => {
                    for id in ids {
                        if s.active == id || s.retained.contains_key(&id) {
                            s.cleared_drafts.insert(id);
                            // Keep recovery in memory, but don't offer a
                            // cleared proposal as this channel's next step.
                            state
                                .domains
                                .ui
                                .state
                                .channels
                                .personal
                                .builder
                                .unavailable(id);
                        }
                    }
                    if let Some(store) = &s.store {
                        s.rows = history::present(
                            store.summaries(),
                            s.sync.snapshot.as_deref(),
                        );
                        s.page = 0;
                    }
                }
            }
            DomainUpdateResult::task(Task::none())
        }
        Message::Restored {
            id,
            generation,
            result,
        } => {
            if generation != state.domains.ui.state.search_sessions.generation {
                return DomainUpdateResult::task(Task::none());
            }
            state.domains.ui.state.search_sessions.loading = false;
            state.domains.ui.state.search_sessions.pending_restore = None;
            let valid = authority(state).map(|(_, a)| a);
            let record = match result {
                Ok(r)
                    if r.server_url == state.server_url
                        && valid.as_ref().is_some_and(|a| {
                            a.owner_id == r.authority.owner_id
                                && a.server_id == r.authority.server_id
                        }) =>
                {
                    r
                }
                Ok(_) => {
                    state.domains.ui.state.search_sessions.restore_failure =
                        Some((
                            id,
                            "This entry belongs to another account or server."
                                .into(),
                        ));
                    return DomainUpdateResult::task(Task::none());
                }
                Err(e) => {
                    state.domains.ui.state.search_sessions.restore_failure =
                        Some((id, e));
                    return DomainUpdateResult::task(Task::none());
                }
            };
            retain_active(state);
            state.domains.search.state = record.search.restore(generation);
            state.domains.ui.state.search_sessions.active = id;
            state.domains.ui.state.search_sessions.legacy = record.legacy;
            state.domains.ui.state.search_sessions.workspace =
                Workspace::from_journal(record.journal.is_some());
            let presented = enter(state, Route::Results(id));
            let task = if let Some(journal) = record.journal {
                exploration::restore_history(state, journal)
            } else {
                state.domains.ui.state.search_sessions.cursor =
                    Some(record.search);
                sync_binding::admissions::reopen(state)
            };
            DomainUpdateResult::task(Task::batch([presented, task]))
        }
        Message::Forward { id, message: inner } => forward(state, id, *inner),
    }
}
fn remove(
    state: &mut State,
    ids: Vec<Uuid>,
    clear: bool,
) -> DomainUpdateResult {
    let Some((scope, _)) = authority(state) else {
        return DomainUpdateResult::task(Task::none());
    };
    let s = &mut state.domains.ui.state.search_sessions;
    if clear && !s.confirm_clear {
        return DomainUpdateResult::task(Task::none());
    }
    let Some(store) = s.store.clone() else {
        return DomainUpdateResult::task(Task::none());
    };
    s.removal_failure = None;
    if s.pending_restore
        .is_some_and(|id| clear || ids.contains(&id))
    {
        s.pending_restore = None;
        s.loading = false;
        s.generation = s.generation.wrapping_add(1);
    }
    // The journal can already be dispatching while the history index still
    // describes the previous, settled revision. Protect both observations.
    let in_flight = s
        .retained
        .iter()
        .filter_map(|(id, saved)| saved.exploration.pending().map(|_| *id))
        .chain(
            state
                .domains
                .ui
                .state
                .exploration
                .pending()
                .map(|_| s.active),
        )
        .collect();
    DomainUpdateResult::task(Task::perform(
        store.remove(ids, clear.then_some(s.workspace), in_flight),
        move |r| DomainMessage::ContentScoped {
            authority: scope.clone(),
            message: Box::new(message(Message::Removed(r))),
        },
    ))
}
fn forward(
    state: &mut State,
    id: Uuid,
    mut message: DomainMessage,
) -> DomainUpdateResult {
    while let DomainMessage::ContentScoped {
        authority,
        message: inner,
    } = message
    {
        if !authority.is_current(state) {
            return DomainUpdateResult::task(Task::none());
        }
        message = *inner;
    }
    let original = state.domains.ui.state.search_sessions.active;
    let background = id != original;
    if background && !swap_for_dispatch(state, id) {
        return DomainUpdateResult::task(Task::none());
    }
    let view = state.domains.ui.state.view.clone();
    let mut result = match message {
        DomainMessage::Search(m) => {
            crate::domains::search::update::update(state, m)
        }
        DomainMessage::Ui(UiMessage::Exploration(m)) => {
            exploration::update(state, m)
        }
        // Focus and navigation emitted by a background session cannot steal the
        // foreground. Other messages re-enter the normal authority-fenced router.
        m if !background => DomainUpdateResult::task(Task::done(m)),
        _ => DomainUpdateResult::task(Task::none()),
    };
    if background {
        let saved = persist(state);
        let _ = swap_for_dispatch(state, original);
        state.domains.ui.state.view = view;
        result.task = Task::batch([result.task, saved]);
        result.events.clear();
    }
    result
}

#[cfg(test)]
mod tests;

/// Apply the caller cursor only after fresh authorized results have arrived.
pub fn restore_cursor(state: &mut State) {
    if state.domains.search.state.is_searching {
        return;
    }
    let Some(cursor) = state.domains.ui.state.search_sessions.cursor.take()
    else {
        return;
    };
    let search = &mut state.domains.search.state;
    search.selected_index = cursor.selected_group.as_ref().and_then(|id| {
        search.results.iter().position(|row| &row.group_id == id)
    });
    search.window_scroll_offset = cursor.scroll_y.max(0.0);
    search.card_scroll_offsets = cursor.card_offsets;
    search.media_tab = if cursor.series {
        crate::domains::search::types::SearchMediaTab::Series
    } else {
        crate::domains::search::types::SearchMediaTab::Movies
    };
    search.tab_scroll_offsets = cursor.tab_offsets;
    search.tab_selections[search.media_tab.index()] = search.selected_index;
}

fn cancel_restore(state: &mut State) {
    let s = &mut state.domains.ui.state.search_sessions;
    s.restore_failure = None;
    if s.pending_restore.take().is_some() {
        s.generation = s.generation.wrapping_add(1);
        s.loading = false;
    }
}

#[cfg(test)]
mod tenfoot_session_tests {
    use super::*;
    use crate::domains::search::{
        SearchMessage,
        types::{SearchPresentation, SearchRequestIdentity, SearchStrategy},
    };
    use crate::domains::ui::{
        shell_ui::{UiShellMessage, update_shell_ui},
        windows::{self, WindowKind},
    };
    use ferrex_player_api::{
        services::api::ApiService, testing::TestApiService,
    };
    use ferrex_player_search::update::SearchUpdateContext;
    use std::sync::Arc;

    async fn fixture() -> State {
        let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
        let user = api.fetch_current_user().await.unwrap();
        let account_id = user.id;
        let mut state = State::new("http://127.0.0.1:9".into());
        state.api_service = api;
        state.interface_mode = crate::state::InterfaceMode::TenFoot;
        state.is_authenticated = true;
        state.domains.auth.state.is_authenticated = true;
        state.domains.auth.state.auth_flow =
            ferrex_player_auth::AuthenticationFlow::Authenticated {
                user,
                mode: ferrex_player_auth::types::AuthenticationMode::Online,
            };
        let now = chrono::Utc::now();
        state.content_access =
            Some(ferrex_player_api::testing::stubs::api::access_receipt(
                ferrex_core::domain::content_access::ContentAccessSnapshot {
                    account_id,
                    server_id: Uuid::new_v4(),
                    policy_revision: 1,
                    corpus_revision: 1,
                    permitted_library_ids: vec![],
                    verified_at: now,
                    expires_at: now + chrono::Duration::hours(1),
                },
            ));
        crate::connection::testing::bind(&mut state);
        state
    }

    #[tokio::test]
    async fn fresh_global_search_retains_background_request_and_resumes_exact_session()
     {
        use exploration::journal::{Command, Pending};
        use ferrex_core::api::types::semantic_discovery::DiscoveryRequest;
        let mut state = fixture().await;
        let _ = update_shell_ui(
            &mut state,
            UiShellMessage::OpenSearchOverlayWithSeed("older query".into()),
        );
        let old = state.domains.ui.state.search_sessions.active;
        state.domains.search.state.window_scroll_offset = 315.0;
        state.domains.search.state.is_searching = true;
        state.domains.search.state.current_strategy =
            Some(SearchStrategy::Server);
        let search = &state.domains.search.state;
        let identity = SearchRequestIdentity {
            generation: search.generation,
            scope: state.search_scope(),
            query: search.query.clone(),
            fields: search.search_fields.clone(),
            library_id: search.library_id,
            fuzzy: search.fuzzy_matching,
            filters_identity: format!("{:?}", search.filters),
        };
        let request_id = Uuid::new_v4();
        let (_, grant) = authority(&state).unwrap();
        let mut journal = Journal::new(state.server_url.clone(), grant);
        journal.current_request = Some(request_id);
        journal.pending = Some(Pending {
            command: Command::Discover(DiscoveryRequest {
                request_id,
                pipeline: Default::default(),
                prompt: "retained operation".into(),
                library_ids: vec![],
                filters: Default::default(),
                reference_media_ids: vec![],
                pinned_media_ids: vec![],
                target_count: 12,
                use_watch_history: false,
                language: None,
            }),
            cancel_requested: false,
            rejection: None,
        });
        state.domains.ui.state.exploration.journal = Some(journal);
        let _ = update_shell_ui(&mut state, UiShellMessage::OpenSearchOverlay);
        let fresh_id = state.domains.ui.state.search_sessions.active;
        assert_ne!(fresh_id, old);
        assert!(state.domains.search.state.query.is_empty());
        assert!(state.domains.ui.state.exploration.pending().is_none());
        assert_eq!(
            state.domains.search.state.presentation,
            SearchPresentation::Overlay
        );
        assert!(matches!(state.domains.ui.state.view, ViewState::Library));
        let _ = update(&mut state, Message::Resume(old));
        assert_eq!(state.domains.search.state.query, "older query");
        assert_eq!(state.domains.search.state.window_scroll_offset, 315.0);
        assert!(state.domains.search.state.is_searching);
        let _ = update(&mut state, Message::Resume(fresh_id));
        assert!(state.domains.search.state.query.is_empty());
        // A real result reducer completes the retained request without touching the new editor.
        let _ = update(
            &mut state,
            Message::Forward {
                id: old,
                message: Box::new(DomainMessage::Search(
                    SearchMessage::ResultsReceived {
                        identity,
                        results: vec![],
                        total_count: 0,
                        next_cursor: None,
                        append: false,
                        group_count: 0,
                    },
                )),
            },
        );
        assert_eq!(state.domains.ui.state.search_sessions.active, fresh_id);
        assert!(state.domains.search.state.query.is_empty());
        let _ = update(&mut state, Message::Resume(old));
        assert_eq!(state.domains.ui.state.search_sessions.active, old);
        assert_eq!(state.domains.search.state.query, "older query");
        assert!(!state.domains.search.state.is_searching);
        assert_eq!(state.domains.search.state.window_scroll_offset, 0.0);
        let journal =
            state.domains.ui.state.exploration.journal.as_ref().unwrap();
        assert_eq!(journal.current_request, Some(request_id));
        assert_eq!(journal.pending.as_ref().unwrap().command.id(), request_id);
        assert!(!journal.pending.as_ref().unwrap().cancel_requested);
        let _ = update(&mut state, Message::Back);
        assert_eq!(state.domains.ui.state.search_sessions.active, old);
        assert_eq!(
            state.domains.search.state.presentation,
            SearchPresentation::Hidden
        );
        assert!(matches!(state.domains.ui.state.view, ViewState::Library));
    }

    #[tokio::test]
    async fn detached_fresh_reuses_surface_but_popout_and_focus_preserve_session()
     {
        let mut state = fixture().await;
        let _ = update_shell_ui(&mut state, UiShellMessage::OpenSearchOverlay);
        let first = state.domains.ui.state.search_sessions.active;
        let _ = update_shell_ui(&mut state, UiShellMessage::PopOutSearch);
        let window = state.search_window_id.unwrap();
        let _ = windows::controller::focus_search(&state);
        assert_eq!(state.domains.ui.state.search_sessions.active, first);
        let _ = update_shell_ui(
            &mut state,
            UiShellMessage::OpenSearchOverlayWithSeed("new draft".into()),
        );
        let fresh_id = state.domains.ui.state.search_sessions.active;
        assert_ne!(fresh_id, first);
        assert_eq!(state.search_window_id, Some(window));
        assert_eq!(state.domains.search.state.query, "new draft");
        assert_eq!(
            state.domains.search.state.presentation,
            SearchPresentation::DetachedWindow
        );
        let _ = windows::controller::close_search(&mut state);
        assert!(state.windows.get(WindowKind::Search).is_none());
        let _ = update_shell_ui(&mut state, UiShellMessage::PopOutSearch);
        let replacement = state.search_window_id.unwrap();
        assert_ne!(replacement, window);
        assert_eq!(state.domains.ui.state.search_sessions.active, fresh_id);
        assert_eq!(
            windows::controller::on_search_opened(&mut state, window)
                .task
                .units(),
            0
        );
        let _ = windows::controller::on_raw_window_closed(&mut state, window);
        assert_eq!(state.search_window_id, Some(replacement));
        assert_eq!(
            state.domains.search.state.presentation,
            SearchPresentation::DetachedWindow
        );
    }

    #[tokio::test]
    async fn fresh_rebinds_focus_and_changed_authority_cannot_resume_retained_session()
     {
        let mut state = fixture().await;
        let _ = update_shell_ui(&mut state, UiShellMessage::OpenSearchOverlay);
        crate::common::input_focus::synchronize(&mut state);
        let input_generation = state.focus.input_generation();
        let old = state.domains.ui.state.search_sessions.active;
        state.domains.search.state.query = "private old query".into();
        let _ = update_shell_ui(&mut state, UiShellMessage::OpenSearchOverlay);
        crate::common::input_focus::synchronize(&mut state);
        assert_ne!(state.focus.input_generation(), input_generation);
        let fresh_id = state.domains.ui.state.search_sessions.active;
        ferrex_player_api::testing::stubs::api::edit_receipt(
            state.content_access.as_mut().unwrap(),
            |a| a.policy_revision += 1,
        );
        crate::connection::testing::bind(&mut state);
        let _ = update(&mut state, Message::Resume(old));
        assert_eq!(state.domains.ui.state.search_sessions.active, fresh_id);
        assert!(state.domains.search.state.query.is_empty());
        clear(&mut state);
        let _ = update(
            &mut state,
            Message::Forward {
                id: old,
                message: Box::new(DomainMessage::Search(
                    SearchMessage::UpdateQuery("late private query".into()),
                )),
            },
        );
        assert!(state.domains.search.state.query.is_empty());
    }
}
