//! Per-library filter editing and submitted query ownership.
use super::super::UIDomainState;
use super::LibraryUiMessage;
use crate::{
    common::messages::{ContentTaskAuthority, DomainMessage},
    domains::ui::tabs::{TabId, TabState},
    infra::api_types::LibraryType,
    state::State,
};
use ferrex_core::{
    api::types::FilterIndicesRequest,
    player_prelude::{
        LibraryId, MediaTypeFilter, SortBy, SortOrder, UiDecade, UiGenre,
        UiResolution, UiWatchStatus,
    },
    query::filtering::{
        FilterRequestParams, build_filter_indices_request, hash_filter_spec,
    },
};
use iced::Task;

#[derive(Debug, Clone)]
pub(crate) struct FilterDraft {
    pub content_ratings: Vec<String>,
    pub genres: Vec<UiGenre>,
    pub decade: Option<UiDecade>,
    pub resolution: UiResolution,
    pub watch_status: UiWatchStatus,
}
impl Default for FilterDraft {
    fn default() -> Self {
        Self {
            content_ratings: Vec::new(),
            genres: Vec::new(),
            decade: None,
            resolution: UiResolution::Any,
            watch_status: UiWatchStatus::Any,
        }
    }
}
impl FilterDraft {
    pub(crate) fn from_ui(ui: &UIDomainState) -> Self {
        Self {
            content_ratings: ui.selected_content_ratings.clone(),
            genres: ui.selected_genres.clone(),
            decade: ui.selected_decade,
            resolution: ui.selected_resolution,
            watch_status: ui.selected_watch_status,
        }
    }

    pub(crate) fn project(self, ui: &mut UIDomainState) {
        ui.selected_genres = self.genres;
        ui.selected_content_ratings = self.content_ratings;
        ui.selected_decade = self.decade;
        ui.selected_resolution = self.resolution;
        ui.selected_watch_status = self.watch_status;
    }

    pub(crate) fn spec(
        &self,
        kind: LibraryType,
        sort: SortBy,
        order: SortOrder,
    ) -> FilterIndicesRequest {
        self.spec_kind(Some(kind), sort, order)
    }
    pub(crate) fn all_spec(
        &self,
        sort: SortBy,
        order: SortOrder,
    ) -> FilterIndicesRequest {
        self.spec_kind(None, sort, order)
    }
    fn spec_kind(
        &self,
        kind: Option<LibraryType>,
        sort: SortBy,
        order: SortOrder,
    ) -> FilterIndicesRequest {
        let genres = self
            .genres
            .iter()
            .map(|g| g.api_name().to_owned())
            .collect::<Vec<_>>();
        build_filter_indices_request(FilterRequestParams {
            media_type: kind.map(|kind| match kind {
                LibraryType::Movies => MediaTypeFilter::Movie,
                LibraryType::Series => MediaTypeFilter::Series,
            }),
            genres: &genres,
            content_ratings: &self.content_ratings,
            decade: self.decade,
            explicit_year_range: None,
            rating: None,
            resolution: self.resolution,
            watch_status: self.watch_status,
            search: None,
            sort,
            order,
        })
    }
}
/// Immutable request provenance; promotion to applied occurs only after the
/// matching response installs a grid projection.
#[derive(Debug, Clone)]
pub(crate) struct AcceptedQuery {
    pub request: uuid::Uuid,
    pub filters: FilterIndicesRequest,
    pub authority: ContentTaskAuthority,
}

#[derive(Debug, Clone)]
pub(crate) struct BrowseSaveCapture {
    pub input: ferrex_player_api::collection_authoring::BrowseCollectionInput,
    pub origin: crate::domains::ui::collection_save::OriginContext,
    pub authority: ContentTaskAuthority,
    pub request: uuid::Uuid,
}

/// Read-only query projection for consumers that must distinguish editing from
/// accepted results. This does not grant membership or write authority.
#[derive(Debug, Clone, serde::Serialize)]
pub struct BrowseQueryView {
    pub applied:
        Option<ferrex_player_api::collection_authoring::BrowseCollectionInput>,
    pub draft: FilterIndicesRequest,
}

pub fn browse_query_view(state: &State) -> Option<BrowseQueryView> {
    if state.domains.ui.state.scope == super::super::shell_ui::Scope::BrowseAll
    {
        return Some(BrowseQueryView {
            applied: capture_browse_save(state).map(|c| c.input),
            draft: super::all_libraries::draft_spec(state),
        });
    }
    let TabState::Library(tab) = state.tab_manager.active_tab() else {
        return None;
    };
    let (sort, order) = tab.sort();
    Some(BrowseQueryView {
        applied: capture_browse_save(state).map(|capture| capture.input),
        draft: tab.query.draft.spec(tab.library_type, sort, order),
    })
}

/// A local caller/query capture, never membership or write authority.
pub(crate) fn capture_browse_save(state: &State) -> Option<BrowseSaveCapture> {
    use crate::domains::ui::{shell_ui::Scope, types::ViewState};
    if !matches!(state.domains.ui.state.view, ViewState::Library)
        || state.domains.search.state.presentation.is_open()
        || state.domains.ui.state.collection_save.visible
    {
        return None;
    }
    if state.domains.ui.state.scope == Scope::BrowseAll {
        let applied = super::all_libraries::applied(state)?;
        applied.observation.as_ref()?;
        return Some(BrowseSaveCapture {input:ferrex_player_api::collection_authoring::BrowseCollectionInput::Expression {query:applied.normalized_query.clone()?},origin:crate::domains::ui::collection_save::capture_origin(state,None)?,authority:applied.authority.clone(),request:applied.request});
    }
    let Scope::Library(id) = state.domains.ui.state.scope else {
        return None;
    };
    let TabState::Library(tab) = state.tab_manager.active_tab() else {
        return None;
    };
    if let Some(applied) = super::scoped_indices::applied(state, id) {
        applied.observation.as_ref()?;
        return Some(BrowseSaveCapture { input: ferrex_player_api::collection_authoring::BrowseCollectionInput::Expression { query: applied.normalized_query.clone()? }, origin: crate::domains::ui::collection_save::capture_origin(state, None)?, authority: applied.authority.clone(), request: applied.request });
    }
    let accepted = tab.query.applied.as_ref()?;
    if tab.library_id != id || !accepted.authority.is_current(state) {
        return None;
    }
    Some(BrowseSaveCapture {
        input: ferrex_player_api::collection_authoring::BrowseCollectionInput::LibraryControls {
            library_id: id, filters: accepted.filters.clone(),
        },
        origin: crate::domains::ui::collection_save::capture_origin(state, None)?,
        authority: accepted.authority.clone(),
        request: accepted.request,
    })
}

#[derive(Debug, Default)]
pub(crate) struct LibraryQueryState {
    pub draft: FilterDraft,
    pub submitted: Option<FilterIndicesRequest>,
    pub in_flight: Option<AcceptedQuery>,
    pub applied: Option<AcceptedQuery>,
    pub needs_reapply: bool,
    pub preparing_retries: u8,
    pub authority: Option<ContentTaskAuthority>,
    pub error: Option<String>,
}

pub(crate) fn capture(state: &mut State) {
    if state.domains.ui.state.scope == super::super::shell_ui::Scope::BrowseAll
    {
        super::all_libraries::capture(state);
        return;
    }
    if let TabState::Library(tab) = state.tab_manager.get_active_tab() {
        tab.query.draft = FilterDraft::from_ui(&state.domains.ui.state);
    }
}
pub(crate) fn project(state: &mut State) {
    if state.domains.ui.state.scope == super::super::shell_ui::Scope::BrowseAll
    {
        super::all_libraries::project(state);
        return;
    }
    let ui = &mut state.domains.ui.state;
    if ui
        .error_message
        .as_deref()
        .is_some_and(|e| e.starts_with("Unable to apply sort/filter:"))
    {
        ui.error_message = None;
    }
    if let TabState::Library(tab) = state.tab_manager.active_tab() {
        (ui.sort_by, ui.sort_order) = tab.sort();
        tab.query.draft.clone().project(ui);
        if let Some(error) = &tab.query.error {
            ui.error_message =
                Some(format!("Unable to apply sort/filter: {error}"));
        }
    }
}
/// Submit now, capturing the target before any queued task can change tabs.
pub(crate) fn submit(
    state: &mut State,
    apply_draft: bool,
) -> Task<DomainMessage> {
    if state.domains.ui.state.scope == super::super::shell_ui::Scope::BrowseAll
    {
        return super::all_libraries::submit(state, apply_draft);
    }
    capture(state);
    let TabState::Library(tab) = state.tab_manager.get_active_tab() else {
        return Task::none();
    };
    let (sort, order) = tab.sort();
    let mut spec = if apply_draft {
        tab.query.draft.spec(tab.library_type, sort, order)
    } else {
        tab.query.submitted.clone().unwrap_or_else(|| {
            FilterDraft::default().spec(tab.library_type, sort, order)
        })
    };
    spec.sort = Some(sort);
    spec.order = Some(order);
    tab.query.submitted = Some(spec);
    tab.query.needs_reapply = true;
    let id = tab.library_id;
    reapply(state, id)
}
pub(crate) fn response_current(state: &State, id: LibraryId) -> bool {
    matches!(state.tab_manager.get_tab(TabId::Library(id)), Some(TabState::Library(tab)) if tab.query.authority.as_ref().is_some_and(|a| a.is_current(state)))
}
/// Resume a deferred legacy query once its explicitly compatible full catalogue is ready.
pub(crate) fn reconcile(state: &mut State) -> Task<DomainMessage> {
    if super::scoped_indices::enabled(state) {
        return super::scoped_indices::reconcile(state);
    }
    use crate::domains::ui::{
        shell_ui::Scope, types::ViewState, views::library_surface,
    };
    if library_surface::card_summaries::scoped_support(state) != Some(false)
        || !library_surface::catalogue_bootstrap::poster_ready(state)
        || !matches!(state.domains.ui.state.view, ViewState::Library)
    {
        return Task::none();
    }
    let Scope::Library(id) = state.domains.ui.state.scope else {
        return Task::none();
    };
    let Some(TabState::Library(tab)) =
        state.tab_manager.get_tab_mut(TabId::Library(id))
    else {
        return Task::none();
    };
    if tab.query.in_flight.is_some() || tab.query.error.is_some() {
        return Task::none();
    }
    if tab.query.submitted.is_none() {
        let (sort, order) = tab.sort();
        tab.query.submitted =
            Some(FilterDraft::default().spec(tab.library_type, sort, order));
        tab.query.needs_reapply = true;
    }
    reapply(state, id)
}

pub(crate) fn reapply(state: &mut State, id: LibraryId) -> Task<DomainMessage> {
    if super::scoped_indices::enabled(state) {
        return super::scoped_indices::start(state, id);
    }
    if !crate::domains::ui::views::library_surface::catalogue_bootstrap::poster_ready(state) { return Task::none(); }
    let Some(authority) = ContentTaskAuthority::capture(state) else {
        return Task::none();
    };
    if !authority.is_current(state)
        || !authority
            .snapshot
            .as_ref()
            .is_some_and(|s| s.permitted_library_ids.contains(&id))
    {
        return Task::none();
    }
    let Some(TabState::Library(tab)) =
        state.tab_manager.get_tab_mut(TabId::Library(id))
    else {
        return Task::none();
    };
    if !tab.query.needs_reapply {
        return Task::none();
    }
    let Some(spec) = tab.query.submitted.clone() else {
        return Task::none();
    };
    let request = tab.begin_filter_request();
    tab.query.needs_reapply = false;
    tab.query.authority = Some(authority.clone());
    tab.query.in_flight = Some(AcceptedQuery {
        request,
        filters: spec.clone(),
        authority: authority.clone(),
    });
    // Keep the previous failure visible until a successful retry replaces it.
    let hash = hash_filter_spec(&spec);
    let api = state.api_service.clone();
    Task::perform(
        async move {
            match api.fetch_filtered_indices(id.to_uuid(), &spec).await {
                Ok(positions) => LibraryUiMessage::ApplyFilteredPositions(
                    id, hash, request, positions,
                ),
                Err(error) => LibraryUiMessage::SortedIndexFailed(
                    id,
                    request,
                    error.to_string(),
                ),
            }
        },
        move |message| DomainMessage::ContentScoped {
            authority: authority.clone(),
            message: Box::new(DomainMessage::Ui(message.into())),
        },
    )
}
