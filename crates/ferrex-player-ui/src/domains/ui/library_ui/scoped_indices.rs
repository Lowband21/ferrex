//! Server-owned typed ordering for individual libraries, independent of rich carts.
use super::{
    LibraryUiMessage,
    all_libraries::{self, AppliedIndex},
    query_state::{AcceptedQuery, FilterDraft},
};
use crate::{
    common::messages::{ContentTaskAuthority, DomainMessage},
    domains::ui::{
        shell_ui::Scope,
        tabs::{TabId, TabState},
        types::ViewState,
        views::library_surface::{self, ViewMode},
    },
    state::State,
};
use ferrex_core::{
    api::types::catalog_indices::*,
    player_prelude::{LibraryId, MediaID},
};
use iced::Task;
use std::sync::Arc;
use uuid::Uuid;

pub(crate) fn enabled(state: &State) -> bool {
    library_surface::card_summaries::scoped_support(state) == Some(true)
}
pub fn applied(state: &State, id: LibraryId) -> Option<&Arc<AppliedIndex>> {
    library_surface::retained(state)
        .scoped_indices
        .get(&id)
        .filter(|a| a.authority.is_current(state))
}
pub fn keys(
    state: &State,
    id: LibraryId,
) -> Option<&[library_surface::MediaKey]> {
    let index = &applied(state, id)?.index;
    Some(if index.movies.is_empty() {
        &index.series
    } else {
        &index.movies
    })
}
pub(crate) fn invalidate(state: &mut State) {
    library_surface::retained_mut(state).scoped_indices.clear();
    let ids = state
        .domains
        .library
        .state
        .libraries
        .iter()
        .map(|l| l.id)
        .collect::<Vec<_>>();
    for id in ids {
        if let Some(TabState::Library(tab)) =
            state.tab_manager.get_tab_mut(TabId::Library(id))
        {
            tab.query.in_flight = None;
            tab.query.needs_reapply = tab.query.submitted.is_some();
            tab.query.error = None;
        }
    }
}
pub(crate) fn reconcile(state: &mut State) -> Task<DomainMessage> {
    if !enabled(state)
        || !matches!(state.domains.ui.state.view, ViewState::Library)
    {
        return Task::none();
    }
    let Scope::Library(id) = state.domains.ui.state.scope else {
        return Task::none();
    };
    if library_surface::retained(state)
        .preferences
        .mode(library_surface::SurfaceId::Library(id))
        == ViewMode::Posters
        && !state.interface_mode.is_tenfoot()
        && !library_surface::catalogue_bootstrap::poster_ready(state)
    {
        return Task::none();
    }
    let stale = matches!(state.tab_manager.get_tab(TabId::Library(id)), Some(TabState::Library(tab)) if tab.query.authority.as_ref().is_some_and(|a| !a.is_current(state)));
    if stale {
        library_surface::retained_mut(state)
            .scoped_indices
            .remove(&id);
        if let Some(TabState::Library(tab)) =
            state.tab_manager.get_tab_mut(TabId::Library(id))
        {
            if let Some(pending) = tab.query.in_flight.take() {
                tab.finish_filter_request(pending.request);
            }
            tab.query.applied = None;
            tab.query.authority = None;
            tab.query.error = None;
            tab.query.needs_reapply = tab.query.submitted.is_some();
        }
    }
    let valid = applied(state, id).is_some();
    let Some(TabState::Library(tab)) =
        state.tab_manager.get_tab_mut(TabId::Library(id))
    else {
        return Task::none();
    };
    if tab.query.in_flight.is_some()
        || (!tab.query.needs_reapply && (valid || tab.query.error.is_some()))
    {
        return Task::none();
    }
    if tab.query.submitted.is_none() {
        let (sort, order) = tab.sort();
        tab.query.submitted =
            Some(FilterDraft::default().spec(tab.library_type, sort, order));
    }
    tab.query.needs_reapply = true;
    start(state, id)
}
pub(crate) fn start(state: &mut State, id: LibraryId) -> Task<DomainMessage> {
    let Some(authority) = ContentTaskAuthority::capture(state).filter(|a| {
        a.is_current(state)
            && a.snapshot
                .as_ref()
                .is_some_and(|s| s.permitted_library_ids.contains(&id))
    }) else {
        return Task::none();
    };
    let Some(TabState::Library(tab)) =
        state.tab_manager.get_tab_mut(TabId::Library(id))
    else {
        return Task::none();
    };
    if !tab.query.needs_reapply {
        return Task::none();
    }
    let Some(filters) = tab.query.submitted.clone() else {
        return Task::none();
    };
    let request = tab.begin_filter_request();
    tab.query.needs_reapply = false;
    tab.query.authority = Some(authority.clone());
    tab.query.in_flight = Some(AcceptedQuery {
        request,
        filters: filters.clone(),
        authority: authority.clone(),
    });
    let read = state.api_service.catalog_index(AllLibraryIndicesRequest {
        schema_version: ALL_LIBRARY_INDEX_VERSION,
        request_id: request,
        library_id: Some(id),
        filters,
        expected: None,
    });
    Task::perform(read, move |result| {
        DomainMessage::Ui(
            LibraryUiMessage::ScopedIndexLoaded(
                id,
                request,
                authority.clone(),
                result,
            )
            .into(),
        )
    })
}
pub(crate) fn loaded(
    state: &mut State,
    id: LibraryId,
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
    let Some(TabState::Library(tab)) =
        state.tab_manager.get_tab(TabId::Library(id))
    else {
        return Task::none();
    };
    let Some(pending) = tab
        .query
        .in_flight
        .as_ref()
        .filter(|p| p.request == request && p.authority.is_current(state))
    else {
        return Task::none();
    };
    let filters = pending.filters.clone();
    let kind = tab.library_type;
    let pending = pending.clone();
    if let Err(
        ferrex_player_api::catalog_indices::IndexReadError::Preparing {
            retry_after_seconds,
            fence,
        },
    ) = &result
    {
        let Some(TabState::Library(tab)) =
            state.tab_manager.get_tab_mut(TabId::Library(id))
        else {
            return Task::none();
        };
        tab.query.preparing_retries += 1;
        if tab.query.preparing_retries <= super::index_retry::MAX_RETRIES {
            return super::index_retry::schedule(
                Some(id),
                pending,
                tab.query.preparing_retries,
                *retry_after_seconds,
                fence.clone(),
            );
        }
    }
    let result = result.map_err(|e| e.message()).and_then(|r| {
        if r.request_id != request {
            return Err("Library response did not match this request".into());
        }
        if r.items.iter().any(|m| {
            matches!(m.media_id, MediaID::Movie(_))
                != (kind == ferrex_core::player_prelude::LibraryType::Movies)
        }) {
            return Err("Library response contained another media type".into());
        }
        all_libraries::validate(r, &authority, &filters, Some(id))
    });
    let Some(TabState::Library(tab)) =
        state.tab_manager.get_tab_mut(TabId::Library(id))
    else {
        return Task::none();
    };
    tab.query.in_flight = None;
    tab.finish_filter_request(request);
    match result {
        Ok(value) => {
            // Promotion binds controls and Save to this exact server projection.
            tab.query.applied = Some(AcceptedQuery {
                request,
                filters,
                authority,
            });
            tab.query.error = None;
            let keys = value
                .index
                .movies
                .iter()
                .chain(&value.index.series)
                .map(|m| match m.media_id {
                    MediaID::Movie(id) => id.0,
                    MediaID::Series(id) => id.0,
                    _ => unreachable!(),
                })
                .collect::<Vec<_>>();
            tab.install_server_ids(keys);
            library_surface::retained_mut(state)
                .scoped_indices
                .insert(id, Arc::new(value));
        }
        Err(error) => tab.query.error = Some(error),
    }
    Task::none()
}
