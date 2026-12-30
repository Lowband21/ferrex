//! Applied server-query ownership for the combined All libraries surface.
pub mod hydration;

use super::{
    LibraryUiMessage,
    query_state::{AcceptedQuery, FilterDraft},
};
use crate::{
    common::messages::{ContentTaskAuthority, DomainMessage},
    domains::ui::{
        shell_ui::Scope,
        views::library_surface::{self, MediaKey, index::BrowseIndex},
    },
    state::State,
};
use ferrex_core::{
    api::types::{
        FilterIndicesRequest,
        catalog_indices::*,
        collection_authoring::{
            BrowseCollectionObservation, CollectionBrowseQuery,
        },
    },
    application::lab_selection::canonical_hash_media_ids,
    player_prelude::{MediaID, SortBy, SortOrder},
};
use iced::Task;
use std::{collections::HashSet, sync::Arc};
use uuid::Uuid;

#[derive(Debug)]
pub struct AppliedIndex {
    pub authority: ContentTaskAuthority,
    pub request: Uuid,
    pub filters: FilterIndicesRequest,
    pub stamp: AllLibraryIndexStamp,
    pub counts: CatalogPartitionCounts,
    pub normalized_query: Option<CollectionBrowseQuery>,
    pub observation: Option<BrowseCollectionObservation>,
    pub index: BrowseIndex,
    pub sort_groups: Vec<library_surface::cursor::Group>,
    /// Same display positions as the grid (movies then series). May be
    /// absent independently of whether the library needs a scrollbar.
    pub sort_values: Vec<Option<i64>>,
}
#[derive(Debug)]
pub struct BrowseAllState {
    pub(crate) draft: FilterDraft,
    pub sort: SortBy,
    pub order: SortOrder,
    pub(crate) submitted: Option<FilterIndicesRequest>,
    pub(crate) pending: Option<AcceptedQuery>,
    pub applied: Option<Arc<AppliedIndex>>,
    pub error: Option<String>,
    pub references: hydration::ReferenceState,
    authority: Option<ContentTaskAuthority>,
    dirty: bool,
    generation: u64,
    pending_generation: u64,
    preparing_retries: u8,
}
impl Default for BrowseAllState {
    fn default() -> Self {
        Self {
            draft: Default::default(),
            sort: SortBy::Title,
            order: SortOrder::Ascending,
            submitted: None,
            pending: None,
            applied: None,
            error: None,
            references: Default::default(),
            authority: None,
            dirty: false,
            generation: 0,
            pending_generation: 0,
            preparing_retries: 0,
        }
    }
}
pub fn retained(state: &State) -> &BrowseAllState {
    &library_surface::retained(state).browse_all
}
fn retained_mut(state: &mut State) -> &mut BrowseAllState {
    &mut library_surface::retained_mut(state).browse_all
}
pub fn applied(state: &State) -> Option<&AppliedIndex> {
    retained(state)
        .applied
        .as_deref()
        .filter(|a| a.authority.is_current(state))
}
pub fn pending_request(state: &State) -> Option<Uuid> {
    retained(state).pending.as_ref().map(|q| q.request)
}
pub(crate) fn capture(state: &mut State) {
    if state.domains.ui.state.scope != Scope::BrowseAll {
        return;
    }
    let ui = &state.domains.ui.state;
    let draft = FilterDraft {
        content_ratings: ui.selected_content_ratings.clone(),
        genres: ui.selected_genres.clone(),
        decade: ui.selected_decade,
        resolution: ui.selected_resolution,
        watch_status: ui.selected_watch_status,
    };
    retained_mut(state).draft = draft;
}
pub(crate) fn project(state: &mut State) {
    let all = retained(state);
    let (sort, order, draft) = (all.sort, all.order, all.draft.clone());
    let ui = &mut state.domains.ui.state;
    ui.sort_by = sort;
    ui.sort_order = order;
    ui.selected_genres = draft.genres;
    ui.selected_content_ratings = draft.content_ratings;
    ui.selected_decade = draft.decade;
    ui.selected_resolution = draft.resolution;
    ui.selected_watch_status = draft.watch_status;
}
pub fn draft_spec(state: &State) -> FilterIndicesRequest {
    let all = retained(state);
    all.draft.all_spec(all.sort, all.order)
}
pub(crate) fn invalidate(state: &mut State) {
    crate::domains::ui::home_rows::runtime::invalidate(state);
    super::scoped_indices::invalidate(state);
    refresh_all(state);
}

/// A visit to All may revalidate its own ordering without evicting other
/// library indices or invalidating the accepted Home visit.
pub(crate) fn refresh_all(state: &mut State) {
    let all = retained_mut(state);
    all.dirty = true;
    all.generation = all.generation.wrapping_add(1);
}
/// Called at reducer boundaries, never from view construction. At most one read
/// per authority/query/invalidation; hover/frame/resize/scroll do no index work.
pub(crate) fn reconcile(state: &mut State) -> Task<DomainMessage> {
    let index = reconcile_index(state);
    let references = hydration::ensure(state);
    Task::batch([index, references])
}
fn reconcile_index(state: &mut State) -> Task<DomainMessage> {
    let current = ContentTaskAuthority::capture(state).filter(|a| {
        a.is_current(state)
            && a.snapshot
                .as_ref()
                .is_some_and(|s| s.account_id == a.account_id)
    });
    let valid = retained(state)
        .authority
        .as_ref()
        .is_some_and(|a| a.is_current(state));
    if !valid && retained(state).authority.is_some() {
        let all = retained_mut(state);
        all.pending = None;
        all.applied = None;
        all.authority = None;
        all.error = None;
        all.dirty = false;
        all.references = Default::default();
    }
    let Some(authority) = current else {
        return Task::none();
    };
    if state.domains.ui.state.scope != Scope::BrowseAll
        || !matches!(
            state.domains.ui.state.view,
            crate::domains::ui::types::ViewState::Library
        )
    {
        return Task::none();
    }
    let all = retained(state);
    if all.pending.is_some()
        || (!all.dirty && (all.applied.is_some() || all.error.is_some()))
    {
        return Task::none();
    }
    let spec = all
        .submitted
        .clone()
        .unwrap_or_else(|| all.draft.all_spec(all.sort, all.order));
    start(state, authority, spec)
}
fn start(
    state: &mut State,
    authority: ContentTaskAuthority,
    filters: FilterIndicesRequest,
) -> Task<DomainMessage> {
    let request = Uuid::new_v4();
    let all = retained_mut(state);
    all.pending_generation = all.generation;
    all.preparing_retries = 0;
    all.authority = Some(authority.clone());
    all.error = None;
    all.dirty = false;
    all.submitted = Some(filters.clone());
    all.pending = Some(AcceptedQuery {
        request,
        filters: filters.clone(),
        authority: authority.clone(),
    });
    let read = state.api_service.browse_page(
        AllLibraryIndicesRequest {
            library_id: None,
            schema_version: ALL_LIBRARY_INDEX_VERSION,
            request_id: request,
            filters,
            expected: None,
        },
        crate::domains::ui::views::library_surface::card_summaries::first_cards(
            state,
        ),
    );
    Task::perform(read, move |result| {
        DomainMessage::Ui(
            LibraryUiMessage::AllLibrariesLoaded(
                request,
                authority.clone(),
                result,
            )
            .into(),
        )
    })
}
pub(crate) fn submit(
    state: &mut State,
    apply_draft: bool,
) -> Task<DomainMessage> {
    capture(state);
    let ui = &state.domains.ui.state;
    let (sort, order) = (ui.sort_by, ui.sort_order);
    let all = retained_mut(state);
    all.sort = sort;
    all.order = order;
    let mut spec = if apply_draft {
        all.draft.all_spec(sort, order)
    } else {
        all.submitted
            .clone()
            .unwrap_or_else(|| FilterDraft::default().all_spec(sort, order))
    };
    spec.sort = Some(sort);
    spec.order = Some(order);
    all.submitted = Some(spec);
    all.pending = None;
    all.error = None;
    all.dirty = true;
    reconcile(state)
}
pub(crate) fn retry(state: &mut State) -> Task<DomainMessage> {
    let all = retained_mut(state);
    all.pending = None;
    all.error = None;
    all.dirty = true;
    reconcile(state)
}
pub(crate) fn preparing_current(state: &State, request: Uuid) -> bool {
    retained(state)
        .pending
        .as_ref()
        .is_some_and(|p| p.request == request && p.authority.is_current(state))
        && retained(state).pending_generation == retained(state).generation
}
pub(crate) fn cancel_pending(state: &mut State, request: Uuid) {
    if pending_request(state) == Some(request) {
        let all = retained_mut(state);
        all.pending = None;
        all.dirty = true;
    }
}
/// Request and authority checks precede the single O(N) index installation.
pub fn loaded(
    state: &mut State,
    request: Uuid,
    authority: ContentTaskAuthority,
    result: Result<
        AllLibraryIndicesResponse,
        ferrex_player_api::catalog_indices::IndexReadError,
    >,
) -> Task<DomainMessage> {
    if !authority.is_current(state) {
        return Task::none();
    }
    let Some(pending) = retained(state)
        .pending
        .as_ref()
        .filter(|p| p.request == request && p.authority.is_current(state))
    else {
        return Task::none();
    };
    if retained(state).pending_generation != retained(state).generation {
        retained_mut(state).pending = None;
        return reconcile(state);
    }
    let filters = pending.filters.clone();
    if let Err(
        ferrex_player_api::catalog_indices::IndexReadError::Preparing {
            retry_after_seconds,
            fence,
        },
    ) = &result
    {
        let retries = retained(state).preparing_retries + 1;
        retained_mut(state).preparing_retries = retries;
        if retries <= super::index_retry::MAX_RETRIES {
            return super::index_retry::schedule(
                None,
                retained(state).pending.clone().unwrap(),
                retries,
                *retry_after_seconds,
                fence.clone(),
            );
        }
    }
    let result = result.map_err(|e| e.message()).and_then(|response| {
        if response.request_id != request {
            return Err(
                "All libraries response did not match this request".into()
            );
        }
        validate(response, &authority, &filters, None)
    });
    let all = retained_mut(state);
    all.pending = None;
    match result {
        Ok(mut value) => {
            value.filters = filters;
            all.applied = Some(Arc::new(value));
            all.references = Default::default();
            all.error = None;
        }
        Err(error) => {
            all.error = Some(error);
        }
    }
    if all.dirty {
        return reconcile(state);
    }
    Task::none()
}
/// An index answer naming a newer access policy than the grant its request
/// was sent with, which [`validate`] refuses: the lifecycle verifies access
/// early (D6 `AccessStale`), under the epoch the request was sent with, and
/// ignores the report if that epoch has ended. The all-libraries index and
/// the library tabs share it.
pub(crate) fn newer_policy(
    result: &Result<
        AllLibraryIndicesResponse,
        ferrex_player_api::catalog_indices::IndexReadError,
    >,
    authority: &ContentTaskAuthority,
) -> Task<DomainMessage> {
    match (result, authority.snapshot.as_ref()) {
        (Ok(response), Some(grant))
            if response.stamp.policy_revision > grant.policy_revision =>
        {
            Task::done(DomainMessage::Connection(
                crate::connection::Message::AccessStale {
                    epoch: authority.authority.epoch,
                },
            ))
        }
        _ => Task::none(),
    }
}
pub(crate) fn validate(
    response: AllLibraryIndicesResponse,
    authority: &ContentTaskAuthority,
    filters: &FilterIndicesRequest,
    library: Option<ferrex_core::player_prelude::LibraryId>,
) -> Result<AppliedIndex, String> {
    let invalid =
        || "The server returned an invalid All libraries index".to_string();
    let grant = authority.snapshot.as_ref().ok_or_else(invalid)?;
    let expected_libraries = library
        .map_or_else(|| grant.permitted_library_ids.clone(), |id| vec![id]);
    if expected_libraries
        .iter()
        .any(|id| !grant.permitted_library_ids.contains(id))
    {
        return Err(invalid());
    }
    if response.schema_version != ALL_LIBRARY_INDEX_VERSION
        || !response.complete
        || response.request_id.is_nil()
        || response.stamp.account_id != authority.account_id
        || response.stamp.server_id != grant.server_id
        || response.stamp.policy_revision != grant.policy_revision
        || response.stamp.corpus_revision != grant.corpus_revision
        || response.stamp.catalog_sequence < 0
        || response.stamp.watch_sequence < 0
        || response.items.len() > ALL_LIBRARY_INDEX_LIMIT
        || response.movies.len() + response.series.len() != response.items.len()
        || response.counts.movies.matched != response.movies.len()
        || response.counts.series.matched != response.series.len()
        || response.counts.movies.total < response.counts.movies.matched
        || response.counts.series.total < response.counts.series.matched
    {
        return Err(invalid());
    }
    let mut identities = HashSet::with_capacity(response.items.len());
    for item in &response.items {
        if !matches!(item.media_id, MediaID::Movie(_) | MediaID::Series(_))
            || !expected_libraries.contains(&item.library_id)
            || !identities.insert((item.library_id, item.media_id))
        {
            return Err(invalid());
        }
    }
    let mut seen = vec![false; response.items.len()];
    let mut partitions = [
        Vec::with_capacity(response.movies.len()),
        Vec::with_capacity(response.series.len()),
    ];
    for (group, positions) in
        [&response.movies, &response.series].into_iter().enumerate()
    {
        for position in positions {
            let i = *position as usize;
            let Some(item) = response.items.get(i) else {
                return Err(invalid());
            };
            if std::mem::replace(&mut seen[i], true)
                || matches!(item.media_id, MediaID::Movie(_)) != (group == 0)
            {
                return Err(invalid());
            }
            partitions[group].push(MediaKey {
                library_id: item.library_id,
                media_id: item.media_id,
            });
        }
    }
    match (&response.normalized_query, &response.observation) {
        (None, None) if grant.permitted_library_ids.is_empty() => {}
        (None, None) => return Err(invalid()),
        (Some(query), Some(observation)) => {
            if serde_json::to_value(canonical_query(query.clone())).ok()
                != serde_json::to_value(expected_query(
                    filters,
                    &expected_libraries,
                ))
                .ok()
            {
                return Err(invalid());
            }
            let query_hash =
                ferrex_core::application::lab_selection::canonical_hash(query)
                    .map_err(|_| invalid())?;
            let ids = response
                .items
                .iter()
                .map(|item| item.media_id)
                .collect::<Vec<_>>();
            let membership_hash =
                canonical_hash_media_ids(&ids).map_err(|_| invalid())?;
            if observation.query_hash != query_hash
                || observation.ordered_membership_hash != membership_hash
            {
                return Err(invalid());
            }
            let libraries: HashSet<_> =
                query.filters.library_ids.iter().copied().collect();
            let permitted: HashSet<_> =
                expected_libraries.iter().map(|id| id.0).collect();
            if libraries != permitted
                || observation.member_count != response.items.len()
                || observation.authority.server_id != grant.server_id
                || observation.authority.policy_revision
                    != grant.policy_revision
                || observation.authority.corpus_revision
                    != grant.corpus_revision
                || observation.query_hash.is_empty()
                || observation.ordered_membership_hash.is_empty()
            {
                return Err(invalid());
            }
        }
        _ => return Err(invalid()),
    }
    let [movies, series] = partitions;
    let values = response.valid_sort_values();
    let sort_values = if values.is_empty() {
        Vec::new()
    } else {
        response
            .movies
            .iter()
            .chain(&response.series)
            .map(|&position| values[position as usize])
            .collect()
    };
    Ok(AppliedIndex {
        sort_groups: library_surface::cursor::project(&response),
        sort_values,
        authority: authority.clone(),
        request: response.request_id,
        filters: filters.clone(),
        stamp: response.stamp,
        counts: response.counts,
        normalized_query: response.normalized_query,
        observation: response.observation,
        index: BrowseIndex { movies, series },
    })
}

// Compare canonical simple-control semantics, including the server's spelling
// normalization. Hash checks still bind the exact received query and order.
fn canonical_query(mut query: CollectionBrowseQuery) -> CollectionBrowseQuery {
    query.filters.genres = query
        .filters
        .genres
        .iter()
        .map(|g| g.trim().to_lowercase())
        .collect();
    query.filters.content_ratings.sort_unstable();
    query.filters.content_ratings.dedup();
    query.filters.genres.sort();
    query.filters.genres.dedup();
    query.filters.library_ids.sort();
    query.filters.library_ids.dedup();
    query.search = query.search.and_then(|mut search| {
        search.text = search.text.trim().into();
        (!search.text.is_empty()).then_some(search)
    });
    query
}
pub(crate) fn expected_query(
    filters: &FilterIndicesRequest,
    libraries: &[ferrex_core::player_prelude::LibraryId],
) -> CollectionBrowseQuery {
    use ferrex_core::query::types::{
        MediaFilters, SearchField, SearchQuery, SortCriteria,
    };
    canonical_query(CollectionBrowseQuery {
        filters: MediaFilters {
            media_type: filters.media_type,
            watch_status: filters.watch_status.clone(),
            content_ratings: filters.content_ratings.clone(),
            genres: filters.genres.clone(),
            year_range: filters.year_range,
            rating_range: filters.rating_range,
            resolution_range: filters.resolution_range,
            library_ids: libraries.iter().map(|id| id.0).collect(),
        },
        sort: SortCriteria {
            primary: filters.sort.unwrap_or(SortBy::Title),
            order: filters.order.unwrap_or(SortOrder::Ascending),
            secondary: None,
        },
        search: filters.search.as_ref().map(|text| SearchQuery {
            text: text.clone(),
            fields: vec![SearchField::Title, SearchField::Overview],
            fuzzy: false,
        }),
        expression: None,
    })
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "all_libraries/cold_browse_tests.rs"]
mod cold_browse_tests;
