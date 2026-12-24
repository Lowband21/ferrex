//! Bounded preparing retries retain original query/session ownership.
use super::{LibraryUiMessage, all_libraries, query_state::AcceptedQuery};
use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        shell_ui::Scope,
        tabs::{TabId, TabState},
        types::ViewState,
    },
    state::State,
};
use ferrex_core::{
    api::types::catalog_indices::{
        ALL_LIBRARY_INDEX_VERSION, AllLibraryIndicesRequest,
    },
    player_prelude::LibraryId,
};
use ferrex_player_api::media_cards::CardSessionFence;
use iced::Task;
pub(crate) const MAX_RETRIES: u8 = 8;
#[derive(Debug, Clone)]
pub struct Retry {
    library: Option<LibraryId>,
    pending: AcceptedQuery,
    fence: CardSessionFence,
}
pub(crate) fn schedule(
    library: Option<LibraryId>,
    pending: AcceptedQuery,
    attempt: u8,
    retry_after: u64,
    fence: CardSessionFence,
) -> Task<DomainMessage> {
    let delay = retry_after
        .clamp(1, 8)
        .saturating_mul(1 << attempt.saturating_sub(1).min(3))
        .min(8);
    let retry = Retry {
        library,
        pending,
        fence,
    };
    Task::perform(
        async move {
            tokio::time::sleep(std::time::Duration::from_secs(delay)).await
        },
        move |_| {
            DomainMessage::Ui(
                LibraryUiMessage::IndexRetry(retry.clone()).into(),
            )
        },
    )
}
pub(crate) fn ready(state: &mut State, retry: Retry) -> Task<DomainMessage> {
    let current = match retry.library {
        None => all_libraries::preparing_current(state, retry.pending.request),
        Some(id) => {
            matches!(state.tab_manager.get_tab(TabId::Library(id)), Some(TabState::Library(tab)) if tab.query.in_flight.as_ref().is_some_and(|p| p.request == retry.pending.request && p.authority.is_current(state)))
        }
    };
    if !current {
        if retry.library.is_none() {
            all_libraries::cancel_pending(state, retry.pending.request);
        }
        return Task::none();
    }
    let scope = retry.library.map_or(Scope::BrowseAll, Scope::Library);
    if !matches!(state.domains.ui.state.view, ViewState::Library)
        || state.domains.ui.state.scope != scope
    {
        if let Some(id) = retry.library {
            if let Some(TabState::Library(tab)) =
                state.tab_manager.get_tab_mut(TabId::Library(id))
            {
                tab.query.in_flight = None;
                tab.query.needs_reapply = true;
            }
        } else {
            all_libraries::cancel_pending(state, retry.pending.request);
        }
        return Task::none();
    }
    let request = retry.pending.request;
    let authority = retry.pending.authority;
    if !retry.fence.is_current() {
        let result = Err(
            ferrex_player_api::catalog_indices::IndexReadError::from(
                "The session changed while preparing titles. Retry loading titles.",
            ),
        );
        return Task::done(DomainMessage::Ui(
            match retry.library {
                Some(id) => LibraryUiMessage::ScopedIndexLoaded(
                    id, request, authority, result,
                ),
                None => LibraryUiMessage::AllLibrariesLoaded(
                    request, authority, result,
                ),
            }
            .into(),
        ));
    }
    let read = state.api_service.browse_page(
        AllLibraryIndicesRequest {
            schema_version: ALL_LIBRARY_INDEX_VERSION,
            request_id: request,
            library_id: retry.library,
            filters: retry.pending.filters,
            expected: None,
        },
        crate::domains::ui::views::library_surface::card_summaries::first_cards(
            state,
        ),
    );
    Task::perform(read, move |result| {
        DomainMessage::Ui(
            match retry.library {
                Some(id) => LibraryUiMessage::ScopedIndexLoaded(
                    id,
                    request,
                    authority.clone(),
                    result,
                ),
                None => LibraryUiMessage::AllLibrariesLoaded(
                    request,
                    authority.clone(),
                    result,
                ),
            }
            .into(),
        )
    })
}
