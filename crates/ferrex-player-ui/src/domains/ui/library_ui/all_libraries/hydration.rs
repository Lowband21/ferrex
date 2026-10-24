//! Shared typed-reference transport, driven by bounded All-view demand only.
use super::*;
use ferrex_player_api::media_references::{
    MAX_REFERENCE_HYDRATION, ReferenceHydrationRequest,
    ReferenceHydrationResponse,
};
use ferrex_player_repository::QualifiedMediaQuery;
use library_surface::{SurfaceGeometry, SurfaceId, SurfaceState};

#[derive(Debug, Clone, Default)]
pub struct ReferenceState {
    pub flight: Option<ReferenceFlight>,
    pub failures: HashSet<MediaKey>,
    generation_retries: u8,
}
#[derive(Debug, Clone)]
pub struct ReferenceFlight {
    pub request: ReferenceHydrationRequest,
    pub authority: ContentTaskAuthority,
    pub generation: u64,
    pub index_request: Uuid,
    pub media: Vec<MediaKey>,
}
pub fn failed(state: &State, media: MediaKey) -> bool {
    retained(state).references.failures.contains(&media)
}
pub(crate) fn retry(state: &mut State, media: MediaKey) -> Task<DomainMessage> {
    let references = &mut retained_mut(state).references;
    references.failures.remove(&media);
    references.generation_retries = 0;
    ensure(state)
}
pub(crate) fn ensure(state: &mut State) -> Task<DomainMessage> {
    if library_surface::card_summaries::support(state).is_none()
        || !library_surface::catalogue_bootstrap::poster_ready(state)
    {
        return Task::none();
    }
    if library_surface::retained(state).preferences.browse
        == library_surface::ViewMode::Wide
    {
        match library_surface::card_summaries::support(state) {
            Some(false) => {}
            // Supported Wide demand is owned by the reducer tail
            // (`update.rs` calls `card_summaries::ensure_browse` right before
            // `all_libraries::reconcile`, after every reducer, including
            // `retry`/`loaded` here). Re-issuing it from this owner only
            // repeated the same visible-window scan in the same tail pass.
            _ => return Task::none(),
        }
    }
    if state.domains.ui.state.scope != Scope::BrowseAll
        || !matches!(
            state.domains.ui.state.view,
            crate::domains::ui::types::ViewState::Library
        )
        || retained(state).references.flight.is_some()
    {
        return Task::none();
    }
    let Some(applied) = applied(state) else {
        return Task::none();
    };
    let authority = applied.authority.clone();
    let index_request = applied.request;
    let Some(grant) = authority.snapshot.clone() else {
        return Task::none();
    };
    let id = SurfaceId::BrowseAll;
    let fallback = SurfaceState::default();
    let surfaces = library_surface::retained(state);
    let surface = surfaces.surfaces.get(&id).unwrap_or(&fallback);
    let mode = surfaces.preferences.mode(id);
    let layout = &state.domains.ui.state.scaled_layout;
    let inset = library_surface::view::content_inset(
        state.window_size.width,
        layout.scale,
    );
    let geometry = SurfaceGeometry::new(
        mode,
        state.window_size.width - 2.0 * inset,
        layout.scale,
        layout.container_width,
        layout.poster_total_height + 2.0 * layout.v_animation_padding,
    );
    let mut seen = HashSet::new();
    let media = applied
        .index
        .visible(geometry, surface, usize::MAX)
        .into_iter()
        .filter(|key| {
            !retained(state).references.failures.contains(key)
                && seen.insert(key.media_id)
        })
        .collect::<Vec<_>>();
    let queries = media
        .iter()
        .map(|key| QualifiedMediaQuery {
            media_id: key.media_id,
            expected_library: Some(key.library_id),
        })
        .collect::<Vec<_>>();
    if queries.is_empty() {
        return Task::none();
    }
    let Ok(local) = state
        .domains
        .ui
        .state
        .repo_accessor
        .qualified_media(&grant, None, &queries)
    else {
        return Task::none();
    };
    let missing = media
        .into_iter()
        .zip(local.records)
        .filter_map(|(key, record)| record.is_none().then_some(key))
        .take(MAX_REFERENCE_HYDRATION)
        .collect::<Vec<_>>();
    if missing.is_empty() {
        return Task::none();
    }
    let request = ReferenceHydrationRequest {
        request_id: Uuid::new_v4(),
        authority: grant,
        media_ids: missing.iter().map(|key| key.media_id).collect(),
    };
    let flight = ReferenceFlight {
        request: request.clone(),
        authority,
        generation: local.generation,
        index_request,
        media: missing,
    };
    // Capture now, before Task polling can observe another login or server.
    let read = state.api_service.hydrate_media_references(request);
    retained_mut(state).references.flight = Some(flight.clone());
    Task::perform(read, move |result| {
        DomainMessage::Ui(
            LibraryUiMessage::AllLibraryReferencesLoaded(
                flight.clone(),
                result.map_err(|_| "Title details could not be loaded".into()),
            )
            .into(),
        )
    })
}
pub(crate) fn loaded(
    state: &mut State,
    flight: ReferenceFlight,
    result: Result<ReferenceHydrationResponse, String>,
) -> Task<DomainMessage> {
    if !retained(state)
        .references
        .flight
        .as_ref()
        .is_some_and(|current| {
            current.request.request_id == flight.request.request_id
        })
    {
        return Task::none();
    }
    retained_mut(state).references.flight = None;
    if !flight.authority.is_current(state)
        || !applied(state).is_some_and(|a| a.request == flight.index_request)
    {
        return Task::none();
    }
    let valid = result.and_then(|response| {
        flight
            .request
            .validate_response(&response)
            .map_err(|_| "Invalid title details".to_string())?;
        Ok(response)
    });
    if valid.is_ok()
        && state
            .domains
            .ui
            .state
            .repo_accessor
            .qualified_media(
                &flight.request.authority,
                Some(flight.generation),
                &[],
            )
            .is_err()
    {
        let references = &mut retained_mut(state).references;
        references.generation_retries += 1;
        if references.generation_retries <= 2 {
            return ensure(state);
        }
        references.failures.extend(flight.media);
        return Task::none();
    }
    let mut failures = HashSet::new();
    match valid {
        Ok(response) => {
            for item in response.items {
                let Some(key) = flight
                    .media
                    .iter()
                    .find(|key| key.media_id == item.media_id)
                    .copied()
                else {
                    continue;
                };
                match (item.library_id, item.media) {
                    (Some(library), Some(media))
                        if library == key.library_id =>
                    {
                        if state
                            .domains
                            .library
                            .state
                            .repo_accessor
                            .upsert(media, &library)
                            .is_err()
                        {
                            failures.insert(key);
                        } else {
                            let verified = state
                                .domains
                                .ui
                                .state
                                .repo_accessor
                                .qualified_media(
                                    &flight.request.authority,
                                    None,
                                    &[QualifiedMediaQuery {
                                        media_id: key.media_id,
                                        expected_library: Some(key.library_id),
                                    }],
                                )
                                .ok()
                                .and_then(|mut lookup| {
                                    lookup.records.pop().flatten()
                                })
                                .is_some();
                            if !verified {
                                failures.insert(key);
                            }
                            match key.media_id {
                                MediaID::Movie(id) => state
                                    .domains
                                    .ui
                                    .state
                                    .movie_yoke_cache
                                    .remove(&id.0),
                                MediaID::Series(id) => state
                                    .domains
                                    .ui
                                    .state
                                    .series_yoke_cache
                                    .remove(&id.0),
                                _ => {}
                            }
                        }
                    }
                    _ => {
                        failures.insert(key);
                    }
                }
            }
        }
        Err(_) => failures.extend(flight.media),
    }
    let references = &mut retained_mut(state).references;
    // Each key comes from this applied index (at most 100k entries). Retain
    // failures until an explicit retry or a replacement index; eviction here
    // would turn repeated redraws into an automatic request loop.
    references.generation_retries = 0;
    references.failures.extend(failures);
    ensure(state)
}

#[cfg(test)]
#[path = "hydration_tests.rs"]
mod tests;
