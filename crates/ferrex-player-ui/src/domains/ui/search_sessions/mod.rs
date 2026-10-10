//! Search route/session ownership. Rendering primitives know nothing about this
//! repository or the authority of a restored operation.
pub mod history;
mod input;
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
    search: SearchState,
    exploration: exploration::ExplorationState,
    authority: Option<ContentTaskAuthority>,
    legacy: bool,
    cursor: Option<SearchCheckpoint>,
}
#[derive(Debug)]
pub struct Sessions {
    pub active: Uuid,
    pub legacy: bool,
    retained: HashMap<Uuid, Retained>,
    pub store: Option<history::Store>,
    pub rows: Vec<history::Summary>,
    pub loading: bool,
    pub error: Option<String>,
    pub confirm_clear: bool,
    pub page: usize,
    pub focused: Option<Focus>,
    pub generation: u64,
    pending_restore: Option<Uuid>,
    cursor: Option<SearchCheckpoint>,
}
impl Default for Sessions {
    fn default() -> Self {
        Self {
            active: Uuid::nil(),
            legacy: true,
            retained: HashMap::new(),
            store: None,
            rows: vec![],
            loading: false,
            error: None,
            confirm_clear: false,
            page: 0,
            focused: None,
            generation: 0,
            pending_restore: None,
            cursor: None,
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
    Back,
    Open(Uuid),
    Delete(Uuid),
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
    Focus(Focus),
    Step(bool),
    Activate,
    Fresh,
    History,
    Back,
    Resume(Uuid),
    Delete(Uuid),
    AskClear,
    CancelClear,
    Clear,
    Page(usize),
    Loaded(Result<history::Store, String>),
    Saved(Result<bool, String>),
    Removed(Result<(), String>),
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
    if state.interface_mode.is_tenfoot() || state.design_preview.is_some() {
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
    if let Some(store) = &s.store {
        store.invalidate();
    }
    for old in s.retained.values() {
        old.exploration.invalidate_store();
    }
    *s = Sessions::default();
}
fn checkpoint(state: &State) -> Option<Checkpoint> {
    let (_, grant) = authority(state)?;
    let e = &state.domains.ui.state.exploration;
    let s = &state.domains.search.state;
    let journal = (e.current.is_some()
        || e.pending().is_some()
        || e.preview.is_some()
        || e.failed_operation.is_some())
    .then(|| e.journal.clone())
    .flatten();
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
    if search.query.trim().is_empty() {
        if let Some(op) = e.current.as_ref().or(e.preview.as_ref()) {
            search.query = op.rule.prompt.clone();
        }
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
    s.retained.insert(
        s.active,
        Retained {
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
    state.domains.ui.state.search_sessions.cursor = retained.cursor;
    true
}
fn enter(state: &mut State, route: Route) {
    let same = matches!(state.domains.ui.state.view,ViewState::Search(old) if old==route || (old.session().is_some() && old.session()==route.session()));
    if !same {
        state
            .domains
            .ui
            .state
            .navigation_history
            .push(state.domains.ui.state.view.clone());
    }
    state.domains.ui.state.view = ViewState::Search(route);
    state.domains.search.state.presentation =
        crate::domains::search::types::SearchPresentation::Page;
}
/// Start a fresh editor without dropping a running operation or its identity.
pub fn fresh(state: &mut State, seed: Option<String>) -> DomainUpdateResult {
    cancel_restore(state);
    let saved = remember(state);
    let detached = super::windows::controller::close_search(state).task;
    retain_active(state);
    let id = Uuid::new_v4();
    let s = &mut state.domains.ui.state.search_sessions;
    s.active = id;
    s.legacy = false;
    s.generation = s.generation.wrapping_add(1);
    s.confirm_clear = false;
    s.pending_restore = None;
    s.focused = Some(Focus::Query);
    state.domains.search.state.generation = s.generation;
    state.domains.search.state.query = seed.unwrap_or_default();
    state.domains.ui.state.search_detail_return = None;
    enter(state, Route::Entry(id));
    DomainUpdateResult::task(Task::batch([
        saved,
        detached,
        crate::domains::ui::windows::focus::focus_active_search_input(state),
    ]))
}
pub fn before_query_edit(state: &mut State, query: &str) {
    if state
        .domains
        .ui
        .state
        .search_sessions
        .pending_restore
        .is_some()
    {
        cancel_restore(state);
        state.domains.ui.state.view = ViewState::Search(Route::Entry(
            state.domains.ui.state.search_sessions.active,
        ));
    }
    if state.interface_mode.is_tenfoot()
        || !matches!(state.domains.ui.state.view, ViewState::Search(_))
    {
        return;
    }
    if state.domains.search.state.query != query
        && (!state.domains.search.state.results.is_empty()
            || (state.domains.search.state.current_strategy.is_some()
                && !state.domains.search.state.is_searching)
            || state.domains.ui.state.exploration.pending().is_some())
    {
        // The public update wrapper checkpoints before this rotation.
        let draft = SearchCheckpoint::capture(&state.domains.search.state);
        retain_active(state);
        let s = &mut state.domains.ui.state.search_sessions;
        s.active = Uuid::new_v4();
        s.legacy = false;
        s.generation = s.generation.wrapping_add(1);
        state.domains.search.state = draft.restore(s.generation);
        state.domains.search.state.presentation =
            crate::domains::search::types::SearchPresentation::Page;
        state.domains.ui.state.view =
            ViewState::Search(Route::Results(s.active));
    }
}
pub fn result_route(state: &mut State, requested: bool) -> Task<DomainMessage> {
    if let ViewState::Search(Route::Entry(id)) = state.domains.ui.state.view {
        if id == state.domains.ui.state.search_sessions.active
            && !state.domains.search.state.query.is_empty()
            && (requested
                || state.domains.ui.state.exploration.pending().is_some())
        {
            state.domains.ui.state.view = ViewState::Search(Route::Results(id));
            return crate::domains::ui::windows::focus::focus_active_search_input(state);
        }
    }
    Task::none()
}
/// The primary route owns visibility; changing tabs immediately leaves Search.
pub fn reconcile(state: &mut State) -> Task<DomainMessage> {
    use crate::domains::search::types::SearchPresentation;
    if let ViewState::Search(route) = state.domains.ui.state.view {
        if state.domains.search.state.presentation
            != SearchPresentation::DetachedWindow
        {
            state.domains.search.state.presentation = SearchPresentation::Page;
        }
        if let Some(id) = route.session() {
            if id != state.domains.ui.state.search_sessions.active
                && state.domains.ui.state.search_sessions.pending_restore
                    != Some(id)
                && state.domains.ui.state.search_sessions.error.is_none()
            {
                let result = resume(state, id);
                state.domains.ui.state.view = ViewState::Search(route);
                return result.task;
            }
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
    let saved = remember(state);
    let Some((scope, _)) = authority(state) else {
        return DomainUpdateResult::task(saved);
    };
    if id == state.domains.ui.state.search_sessions.active
        || activate_memory(state, id)
    {
        enter(state, Route::Results(id));
        return DomainUpdateResult::task(saved);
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
    cancel_restore(state);
    let saved = remember(state);
    state.domains.ui.state.view = state
        .domains
        .ui
        .state
        .navigation_history
        .pop()
        .unwrap_or(ViewState::Library);
    state.domains.search.state.presentation =
        crate::domains::search::types::SearchPresentation::Hidden;
    DomainUpdateResult::task(saved)
}
pub fn update(state: &mut State, msg: Message) -> DomainUpdateResult {
    match msg {
        Message::Focus(f) => {
            state.domains.ui.state.search_sessions.focused = Some(f);
            DomainUpdateResult::task(Task::none())
        }
        Message::Step(reverse) => {
            let order = view::focus_order(state);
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
        Message::Back => back(state),
        Message::History => {
            cancel_restore(state);
            let task = remember(state);
            enter(state, Route::History);
            state.domains.ui.state.search_sessions.focused = Some(Focus::Back);
            DomainUpdateResult::task(task)
        }
        Message::Resume(id) => resume(state, id),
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
            s.page = page.min(s.rows.len().saturating_sub(1) / 20);
            s.focused = Some(Focus::Back);
            DomainUpdateResult::task(Task::none())
        }
        Message::Delete(id) => remove(state, vec![id], false),
        Message::Clear => {
            let ids = state
                .domains
                .ui
                .state
                .search_sessions
                .retained
                .keys()
                .copied()
                .chain([state.domains.ui.state.search_sessions.active])
                .collect();
            remove(state, ids, true)
        }
        Message::Loaded(result) => {
            let s = &mut state.domains.ui.state.search_sessions;
            s.loading = false;
            match result {
                Ok(store) => {
                    s.rows = store.summaries();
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
                if activate_memory(state, id) {
                    tasks.push(persist(state));
                }
            }
            if state.domains.ui.state.search_sessions.active != active {
                let _ = activate_memory(state, active);
            }
            DomainUpdateResult::task(Task::batch(tasks))
        }
        Message::Saved(result) => {
            let s = &mut state.domains.ui.state.search_sessions;
            if let Err(e) = result {
                s.error = Some(e);
            } else if let Some(store) = &s.store {
                s.rows = store.summaries();
            }
            DomainUpdateResult::task(Task::none())
        }
        Message::Removed(result) => {
            let s = &mut state.domains.ui.state.search_sessions;
            s.confirm_clear = false;
            if let Err(e) = result {
                s.error = Some(e);
            } else if let Some(store) = &s.store {
                s.rows = store.summaries();
                s.page = 0;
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
                    state.domains.ui.state.search_sessions.error = Some(
                        "This entry belongs to another account or server."
                            .into(),
                    );
                    return DomainUpdateResult::task(Task::none());
                }
                Err(e) => {
                    state.domains.ui.state.search_sessions.error = Some(e);
                    return DomainUpdateResult::task(Task::none());
                }
            };
            retain_active(state);
            state.domains.search.state = record.search.restore(generation);
            state.domains.ui.state.search_sessions.active = id;
            state.domains.ui.state.search_sessions.legacy = record.legacy;
            enter(state, Route::Results(id));
            let task = if let Some(journal) = record.journal {
                exploration::restore_history(state, journal)
            } else {
                state.domains.ui.state.search_sessions.cursor =
                    Some(record.search);
                crate::domains::search::update::update(
                    state,
                    crate::domains::search::SearchMessage::ExecuteSearch,
                )
                .task
            };
            DomainUpdateResult::task(task)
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
    if s.pending_restore
        .is_some_and(|id| clear || ids.contains(&id))
    {
        s.pending_restore = None;
        s.loading = false;
        s.generation = s.generation.wrapping_add(1);
    }
    DomainUpdateResult::task(Task::perform(
        store.remove(ids, clear),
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
    if background && !activate_memory(state, id) {
        return DomainUpdateResult::task(Task::none());
    }
    let view = state.domains.ui.state.view.clone();
    let detail = state.domains.ui.state.search_detail_return.take();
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
        let _ = activate_memory(state, original);
        state.domains.ui.state.view = view;
        state.domains.ui.state.search_detail_return = detail;
        result.task = Task::batch([result.task, saved]);
        result.events.clear();
    } else {
        state.domains.ui.state.search_detail_return = state
            .domains
            .ui
            .state
            .search_detail_return
            .take()
            .or(detail);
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
    if s.pending_restore.take().is_some() {
        s.generation = s.generation.wrapping_add(1);
        s.loading = false;
    }
}
