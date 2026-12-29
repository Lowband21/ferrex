//! Context-based search update logic.

use crate::{
    SearchState,
    calibrator::SearchCalibrator,
    error::SearchError,
    messages::SearchMessage,
    types::{Attempt, SearchMode, SearchRequestIdentity, SearchStrategy},
};
use ferrex_player_foundation::domain::{DomainTask, DomainUpdateResult};
use std::sync::Arc;
use std::time::Instant;

/// App-shell hooks required by the extracted search updater.
pub trait SearchUpdateContext {
    type AppMessage: Send + 'static;

    fn search_state(&self) -> &crate::SearchState;
    fn search_state_mut(&mut self) -> &mut crate::SearchState;
    /// The UI may display additional, independently bound discovery cards.
    fn explanation_target_exists(&self, id: &str) -> bool {
        self.search_state()
            .results
            .iter()
            .any(|result| result.group_id == id)
    }
    fn search_service(&self) -> Arc<crate::SearchService>;
    fn search_message(message: SearchMessage) -> Self::AppMessage;
    fn search_scope(&self) -> String {
        String::new()
    }
    fn close_search_message(&self) -> Option<Self::AppMessage> {
        None
    }
    fn navigate_to_media(
        &self,
        _media: ferrex_player_api::api_types::Media,
    ) -> Option<Self::AppMessage> {
        None
    }
    fn request_media_details(
        &self,
        _media: ferrex_player_api::api_types::Media,
    ) -> Option<Self::AppMessage> {
        None
    }
}

pub fn update<C>(
    context: &mut C,
    message: SearchMessage,
) -> DomainUpdateResult<DomainTask<C::AppMessage>, ()>
where
    C: SearchUpdateContext + 'static,
{
    match message {
        SearchMessage::SetMediaTab(tab) => {
            if context.search_state().media_tab == tab {
                return DomainUpdateResult::task(DomainTask::none());
            }
            if context.search_state().discovery.is_some()
                || context.search_state().is_discovering
            {
                context.search_state_mut().set_media_tab(tab);
                return DomainUpdateResult::task(DomainTask::none());
            }
            let identity = request_identity(context);
            let state = context.search_state_mut();
            state.retain_tab_pages(&identity);
            state.remember_tab_view();
            state.set_media_tab(tab);
            state.generation = state.generation.wrapping_add(1);
            if state.restore_tab_page(&identity) {
                return DomainUpdateResult::task(DomainTask::none());
            }
            state.results.clear();
            state.total_results = 0;
            state.loaded_groups = 0;
            state.displayed_results = 0;
            state.next_cursor = None;
            state.is_searching = false;
            state.error = None;
            state.reset_result_positions();
            if state.query.trim().is_empty() {
                return DomainUpdateResult::task(DomainTask::none());
            }
            execute_page(context, false, false)
        }
        SearchMessage::ToggleExplanation(id) => {
            let exists = context.explanation_target_exists(&id);
            let state = context.search_state_mut();
            state.explanation_id = if state.explanation_id.as_ref() == Some(&id)
            {
                None
            } else if exists {
                Some(id)
            } else {
                None
            };
            DomainUpdateResult::task(DomainTask::none())
        }
        SearchMessage::UpdateQuery(query) => {
            let cancel = cancel_active_discovery(context);
            let state = context.search_state_mut();
            state.generation = state.generation.wrapping_add(1);
            state.discovery = None;
            state.explanation_id = None;
            state.discovery_id = None;
            state.is_discovering = false;
            state.discovery_started = None;
            state.escape_pending = false;
            state.save_focused = false;
            state.query = query.clone();
            state.tab_pages = [None, None];
            state.selected_index = None;
            state.next_cursor = None;
            state.results.clear();
            state.reset_result_positions();
            state.total_results = 0;
            state.loaded_groups = 0;
            state.is_searching = false;
            state.error = None;
            if query.trim().is_empty() {
                state.clear();
                // Empty search semantics must not rewrite an in-progress draft.
                state.query = query;
                return DomainUpdateResult::task(cancel);
            }
            let identity = request_identity(context);
            DomainUpdateResult::task(DomainTask::batch([
                cancel,
                DomainTask::perform(
                    async move {
                        tokio::time::sleep(tokio::time::Duration::from_millis(
                            200,
                        ))
                        .await;
                        identity
                    },
                    |identity| {
                        C::search_message(SearchMessage::SearchDebounced(
                            identity,
                        ))
                    },
                ),
            ]))
        }
        SearchMessage::SearchDebounced(identity) => {
            if is_current(context, &identity) {
                execute_search(context, false)
            } else {
                DomainUpdateResult::task(DomainTask::none())
            }
        }
        SearchMessage::ExecuteSearch => execute_search(context, true),
        SearchMessage::Discover => {
            if context.search_state().query.trim().is_empty()
                || context.search_state().is_discovering
            {
                return DomainUpdateResult::task(DomainTask::none());
            }
            let state = context.search_state_mut();
            state.generation = state.generation.wrapping_add(1);
            state.discovery = None;
            state.explanation_id = None;
            state.discovery_id = None;
            state.is_discovering = true;
            state.tab_pages = [None, None];
            state.discovery_started = Some(Instant::now());
            state.is_searching = true;
            state.results.clear();
            state.reset_result_positions();
            state.next_cursor = None;
            state.total_results = 0;
            state.loaded_groups = 0;
            state.error = None;
            state.selected_index = None;
            let identity = request_identity(context);
            let service = context.search_service();
            let filters = context.search_state().filters.clone();
            let target_count = context.search_state().discovery_target_count;
            DomainUpdateResult::task(DomainTask::perform(
                async move {
                    let result = service
                        .start_discovery(
                            &identity.query,
                            identity.library_id,
                            filters,
                            target_count,
                        )
                        .await
                        .map_err(|error| error.to_string());
                    (identity, result)
                },
                |(identity, result)| {
                    C::search_message(SearchMessage::DiscoveryStarted {
                        identity,
                        result,
                    })
                },
            ))
        }
        SearchMessage::CancelDiscovery => {
            let id = context.search_state().discovery_id;
            let state = context.search_state_mut();
            state.generation = state.generation.wrapping_add(1);
            state.is_discovering = false;
            state.is_searching = false;
            state.discovery_id = None;
            state.fail(Attempt::Search, "Cancellation requested");
            DomainUpdateResult::task(
                id.map(|id| cancel_discovery_task_reporting(context, id, true))
                    .unwrap_or_else(DomainTask::none),
            )
        }
        SearchMessage::DiscoveryStarted { identity, result } => {
            if !is_current(context, &identity)
                || !context.search_state().is_discovering
            {
                return DomainUpdateResult::task(
                    result
                        .ok()
                        .map(|started| {
                            cancel_discovery_task(context, started.proposal_id)
                        })
                        .unwrap_or_else(DomainTask::none),
                );
            }
            match result {
                Ok(started) => {
                    context.search_state_mut().discovery_id =
                        Some(started.proposal_id);
                    DomainUpdateResult::task(poll_discovery(
                        context,
                        identity,
                        started.proposal_id,
                    ))
                }
                Err(error) => {
                    let state = context.search_state_mut();
                    state.is_discovering = false;
                    state.is_searching = false;
                    state.fail(Attempt::Search, error);
                    DomainUpdateResult::task(DomainTask::none())
                }
            }
        }
        SearchMessage::DiscoveryPolled {
            identity,
            proposal_id,
            result,
        } => {
            if !is_current(context, &identity)
                || !context.search_state().is_discovering
            {
                return DomainUpdateResult::task(cancel_discovery_task(
                    context,
                    proposal_id,
                ));
            }
            if context
                .search_state()
                .discovery_started
                .is_some_and(|started| {
                    started.elapsed() > std::time::Duration::from_secs(190)
                })
            {
                let cancel = cancel_discovery_task(context, proposal_id);
                let state = context.search_state_mut();
                state.is_discovering = false;
                state.is_searching = false;
                state.fail(
                    Attempt::Search,
                    "The draft timed out. Reconnect and try again.",
                );
                return DomainUpdateResult::task(cancel);
            }
            match result {
                Ok(record) => match record.status {
                    ferrex_core::api::types::lab::ProposalStatus::Queued
                    | ferrex_core::api::types::lab::ProposalStatus::Running => {
                        DomainUpdateResult::task(poll_discovery(
                            context,
                            identity,
                            proposal_id,
                        ))
                    }
                    ferrex_core::api::types::lab::ProposalStatus::Succeeded => {
                        let state = context.search_state_mut();
                        state.is_discovering = false;
                        state.is_searching = false;
                        if let Some(proposal) = record.proposal {
                            state.results =
                                crate::SearchService::discovery_results(
                                    &proposal,
                                );
                            state.total_results = state.results.len();
                            state.displayed_results = state.results.len();
                            state.loaded_groups = state.results.len();
                            state.error = None;
                            state.discovery = Some(proposal);
                        } else {
                            state.fail(
                                Attempt::Search,
                                "Couldn’t read the finished draft. Try again.",
                            );
                        }
                        DomainUpdateResult::task(DomainTask::none())
                    }
                    _ => {
                        let state = context.search_state_mut();
                        state.is_discovering = false;
                        state.is_searching = false;
                        let why = record.error.unwrap_or_else(|| {
                            "Couldn’t finish the draft. Try again.".into()
                        });
                        state.fail(Attempt::Search, why);
                        DomainUpdateResult::task(DomainTask::none())
                    }
                },
                Err(error) => {
                    let cancel = cancel_discovery_task(context, proposal_id);
                    let state = context.search_state_mut();
                    state.is_discovering = false;
                    state.is_searching = false;
                    state.fail(Attempt::Search, error);
                    DomainUpdateResult::task(cancel)
                }
            }
        }
        SearchMessage::DiscoveryCancellationFinished {
            report,
            identity,
            result,
        } => {
            if report && is_current(context, &identity) {
                let why = match result {
                    Ok(()) => "Draft cancelled.".into(),
                    Err(error) => format!(
                        "{error}. The server run may continue until its deadline. Reconnect to check its status."
                    ),
                };
                context.search_state_mut().fail(Attempt::Search, why);
            }
            DomainUpdateResult::task(DomainTask::none())
        }
        SearchMessage::ClearSearch => {
            let cancel = cancel_active_discovery(context);
            context.search_state_mut().clear();
            DomainUpdateResult::task(cancel)
        }
        SearchMessage::SelectResult(media_ref) => {
            // Navigation is temporary; the app owns exact caller restoration.
            let task = match (
                context.navigate_to_media(media_ref),
                context.close_search_message(),
            ) {
                (Some(nav), Some(close)) => DomainTask::batch(vec![
                    DomainTask::done(nav),
                    DomainTask::done(close),
                ]),
                (Some(nav), None) => DomainTask::done(nav),
                (None, Some(close)) => DomainTask::done(close),
                (None, None) => DomainTask::none(),
            };
            DomainUpdateResult::task(task)
        }
        SearchMessage::ResultsScrolled(y) => {
            if y.is_finite() && y >= 0.0 {
                context.search_state_mut().window_scroll_offset = y;
            }
            DomainUpdateResult::task(DomainTask::none())
        }
        SearchMessage::ResultsViewport {
            generation,
            cursor,
            offset,
            near_end,
        } => {
            if generation != context.search_state().generation
                || !offset.is_finite()
                || offset < 0.0
            {
                return DomainUpdateResult::task(DomainTask::none());
            }
            context.search_state_mut().window_scroll_offset = offset;
            if near_end && let Some(cursor) = cursor {
                return prefetch_page(context, generation, cursor);
            }
            DomainUpdateResult::task(DomainTask::none())
        }
        SearchMessage::PrefetchMore { generation, cursor } => {
            prefetch_page(context, generation, cursor)
        }
        SearchMessage::CardScrolled(key, y) => {
            let state = context.search_state_mut();
            if y.is_finite()
                && y >= 0.0
                && state.results.iter().any(|result| {
                    key == format!("search-reading:{}", result.group_id)
                        || key == format!("search-episodes:{}", result.group_id)
                })
            {
                state.card_scroll_offsets.insert(key, y);
            }
            DomainUpdateResult::task(DomainTask::none())
        }
        SearchMessage::QueryFocused => {
            let search = context.search_state_mut();
            search.escape_pending = false;
            search.save_focused = false;
            DomainUpdateResult::task(DomainTask::none())
        }
        SearchMessage::LoadMore => {
            if context.search_state().is_searching
                || context.search_state().next_cursor.is_none()
            {
                return DomainUpdateResult::task(DomainTask::none());
            }
            execute_page(context, true, false)
        }
        SearchMessage::ToggleMode => {
            let new_mode = match context.search_state().mode {
                SearchMode::Dropdown => SearchMode::FullScreen,
                SearchMode::FullScreen => SearchMode::Dropdown,
            };
            context.search_state_mut().set_mode(new_mode);
            DomainUpdateResult::task(DomainTask::none())
        }
        SearchMessage::SetMode(mode) => {
            context.search_state_mut().set_mode(mode);
            DomainUpdateResult::task(DomainTask::none())
        }
        SearchMessage::ResultsReceived {
            identity,
            results,
            total_count,
            next_cursor,
            append,
            group_count,
        } => {
            if is_current(context, &identity) {
                let state = context.search_state_mut();
                if append {
                    let mut groups: std::collections::HashSet<_> = state
                        .results
                        .iter()
                        .filter(|row| !row.is_episode_match)
                        .map(|row| row.group_id.as_str())
                        .collect();
                    let valid = total_count == state.total_results
                        && state.loaded_groups.saturating_add(group_count)
                            <= total_count
                        && (next_cursor.is_none()
                            || state.loaded_groups.saturating_add(group_count)
                                < total_count)
                        && (group_count > 0 || next_cursor.is_none())
                        && next_cursor.as_ref().is_none_or(|cursor| {
                            state.next_cursor.as_ref() != Some(cursor)
                                && !state.consumed_cursors.contains(cursor)
                        })
                        && results
                            .iter()
                            .filter(|row| !row.is_episode_match)
                            .all(|row| groups.insert(row.group_id.as_str()));
                    if !valid {
                        outdated(state);
                        return DomainUpdateResult::task(DomainTask::none());
                    }
                    if let Some(cursor) = &state.next_cursor {
                        state.consumed_cursors.push(cursor.clone());
                    }
                    state.results.extend(results);
                    state.loaded_groups += group_count;
                } else {
                    state.consumed_cursors.clear();
                    state.results = results;
                    state.reset_result_positions();
                    state.loaded_groups = group_count;
                    state.selected_index = None;
                    state.escape_pending = false;
                    state.window_scroll_offset = 0.0;
                }
                state.next_cursor = next_cursor;
                state.total_results = total_count;
                state.displayed_results = state.results.len();
                state.is_searching = false;
                state.error = None;
                state.capture_tab_page(identity);
            }
            DomainUpdateResult::task(DomainTask::none())
        }
        SearchMessage::SearchError { identity, error } => {
            if is_current(context, &identity) {
                let state = context.search_state_mut();
                state.is_searching = false;
                state.fail(Attempt::Search, error);
            }
            DomainUpdateResult::task(DomainTask::none())
        }
        SearchMessage::PageError { identity, error } => {
            if is_current(context, &identity) {
                let state = context.search_state_mut();
                state.is_searching = false;
                match error {
                    Some(error) => state.fail(Attempt::Page, error),
                    None => outdated(state),
                }
            }
            DomainUpdateResult::task(DomainTask::none())
        }
        SearchMessage::SetSearching(searching) => {
            context.search_state_mut().is_searching = searching;
            DomainUpdateResult::task(DomainTask::none())
        }
        SearchMessage::RecordMetrics(metric) => {
            let state = context.search_state_mut();
            state.decision_engine.record_execution(metric.clone());
            if metric.strategy == SearchStrategy::Server {
                if metric.success {
                    state
                        .decision_engine
                        .record_network_success(metric.execution_time);
                } else {
                    state.decision_engine.record_network_failure();
                }
            }
            DomainUpdateResult::task(DomainTask::none())
        }
        SearchMessage::RefreshFromMediaStore => {
            if !context.search_state().query.is_empty() {
                execute_search(context, false)
            } else {
                DomainUpdateResult::task(DomainTask::none())
            }
        }
        SearchMessage::RequestMediaDetails(media_ref) => {
            DomainUpdateResult::task(
                context
                    .request_media_details(media_ref)
                    .map(DomainTask::done)
                    .unwrap_or_else(DomainTask::none),
            )
        }
        SearchMessage::_CalibrationComplete(results) => {
            context
                .search_state_mut()
                .decision_engine
                .set_calibration(results);
            DomainUpdateResult::task(DomainTask::none())
        }
        SearchMessage::RunCalibration => {
            let service = context.search_service();
            DomainUpdateResult::task(DomainTask::perform(
                async move { SearchCalibrator::calibrate(&service).await },
                |results| {
                    C::search_message(SearchMessage::_CalibrationComplete(
                        results,
                    ))
                },
            ))
        }
        SearchMessage::SelectPrevious
        | SearchMessage::SelectNext
        | SearchMessage::ToggleSaveFocus { .. }
        | SearchMessage::SelectCurrent
        | SearchMessage::HandleEscape
        | SearchMessage::TenFootKeyboardMove(_)
        | SearchMessage::TenFootKeyboardActivate
        | SearchMessage::TenFootKeyboardPress(_)
        | SearchMessage::ShowTenFootKeyboard
        | SearchMessage::HideTenFootKeyboard => {
            DomainUpdateResult::task(DomainTask::none())
        }
    }
}

/// The results have changed on the server since the first page, so none of the
/// further pages can be had any more. Only a new search helps.
fn outdated(state: &mut SearchState) {
    state.is_searching = false;
    state.next_cursor = None;
    state.tab_pages[state.media_tab.index()] = None;
    state.fail(
        Attempt::Search,
        "The search page changed. Run Search again to refresh these results.",
    );
}

fn prefetch_page<C: SearchUpdateContext + 'static>(
    context: &mut C,
    generation: u64,
    cursor: String,
) -> DomainUpdateResult<DomainTask<C::AppMessage>, ()> {
    let state = context.search_state();
    if state.generation != generation
        || state.next_cursor.as_ref() != Some(&cursor)
        || state.is_searching
        || state.error.is_some()
        || state.discovery.is_some()
        || state.is_discovering
        || state.results.is_empty()
        || !state.presentation.is_open()
    {
        return DomainUpdateResult::task(DomainTask::none());
    }
    execute_page(context, true, true)
}

fn cancel_discovery_task<C: SearchUpdateContext + 'static>(
    context: &C,
    id: uuid::Uuid,
) -> DomainTask<C::AppMessage> {
    cancel_discovery_task_reporting(context, id, false)
}
fn cancel_discovery_task_reporting<C: SearchUpdateContext + 'static>(
    context: &C,
    id: uuid::Uuid,
    report: bool,
) -> DomainTask<C::AppMessage> {
    let service = context.search_service();
    let identity = request_identity(context);
    DomainTask::perform(
        async move {
            (
                identity,
                service
                    .cancel_discovery(id)
                    .await
                    .map_err(|error| error.to_string()),
            )
        },
        move |(identity, result)| {
            C::search_message(SearchMessage::DiscoveryCancellationFinished {
                report,
                identity,
                result,
            })
        },
    )
}
fn cancel_active_discovery<C: SearchUpdateContext + 'static>(
    context: &C,
) -> DomainTask<C::AppMessage> {
    if context.search_state().is_discovering {
        context
            .search_state()
            .discovery_id
            .map(|id| cancel_discovery_task(context, id))
            .unwrap_or_else(DomainTask::none)
    } else {
        DomainTask::none()
    }
}
fn poll_discovery<C: SearchUpdateContext + 'static>(
    context: &C,
    identity: SearchRequestIdentity,
    proposal_id: uuid::Uuid,
) -> DomainTask<C::AppMessage> {
    let service = context.search_service();
    DomainTask::perform(
        async move {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            let result = service
                .read_discovery(proposal_id)
                .await
                .map_err(|error| error.to_string());
            (identity, proposal_id, result)
        },
        |(identity, proposal_id, result)| {
            C::search_message(SearchMessage::DiscoveryPolled {
                identity,
                proposal_id,
                result,
            })
        },
    )
}

fn request_identity<C: SearchUpdateContext>(
    context: &C,
) -> SearchRequestIdentity {
    let state = context.search_state();
    SearchRequestIdentity {
        generation: state.generation,
        scope: context.search_scope(),
        query: state.query.clone(),
        fields: state.search_fields.clone(),
        library_id: state.library_id,
        fuzzy: state.fuzzy_matching,
        filters_identity: format!("{:?}", state.filters),
    }
}

pub fn is_current<C: SearchUpdateContext>(
    context: &C,
    identity: &SearchRequestIdentity,
) -> bool {
    request_identity(context) == *identity
}

fn execute_search<C: SearchUpdateContext + 'static>(
    context: &mut C,
    switch_to_fullscreen: bool,
) -> DomainUpdateResult<DomainTask<C::AppMessage>, ()> {
    if context.search_state().query.trim().is_empty() {
        return DomainUpdateResult::task(DomainTask::none());
    }
    if switch_to_fullscreen {
        context.search_state_mut().set_mode(SearchMode::FullScreen);
    }
    context.search_state_mut().tab_pages = [None, None];
    execute_page(context, false, !switch_to_fullscreen)
}
fn execute_page<C: SearchUpdateContext + 'static>(
    context: &mut C,
    append: bool,
    background: bool,
) -> DomainUpdateResult<DomainTask<C::AppMessage>, ()> {
    let cursor = if append {
        context.search_state().next_cursor.clone()
    } else {
        None
    };
    let cancel = cancel_active_discovery(context);
    let state = context.search_state_mut();
    state.discovery = None;
    state.explanation_id = None;
    state.discovery_id = None;
    state.is_discovering = false;
    state.discovery_started = None;
    state.generation = state.generation.wrapping_add(1);
    state.current_strategy = Some(SearchStrategy::Server);
    state.background_request = background;
    state.is_searching = true;
    state.error = None;
    state.last_search_time = Some(Instant::now());
    let identity = request_identity(context);
    let page_size = context.search_state().page_size;
    let group_type = Some(context.search_state().media_tab.group_type());
    let filters = context.search_state().filters.clone();
    let service = context.search_service();
    DomainUpdateResult::task(DomainTask::batch([
        cancel,
        DomainTask::perform(
            async move {
                let result = service
                    .search_page_for_group(
                        &identity.query,
                        &identity.fields,
                        identity.library_id,
                        filters,
                        identity.fuzzy,
                        page_size,
                        cursor,
                        group_type,
                    )
                    .await;
                (identity, result)
            },
            move |(identity, result)| match result {
                Ok(page) => {
                    let group_count = page
                        .results
                        .iter()
                        .filter(|r| !r.is_episode_match)
                        .count();
                    C::search_message(SearchMessage::ResultsReceived {
                        identity,
                        results: page.results,
                        total_count: page.total_groups,
                        next_cursor: page.next_cursor,
                        append,
                        group_count,
                    })
                }
                Err(error) => C::search_message(if append {
                    let refused = matches!(error, SearchError::Outdated);
                    SearchMessage::PageError {
                        identity,
                        error: (!refused).then(|| error.to_string()),
                    }
                } else {
                    SearchMessage::SearchError {
                        identity,
                        error: error.to_string(),
                    }
                }),
            },
        ),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Context {
        state: crate::SearchState,
        service: Arc<crate::SearchService>,
    }

    impl SearchUpdateContext for Context {
        type AppMessage = SearchMessage;

        fn search_state(&self) -> &crate::SearchState {
            &self.state
        }
        fn search_state_mut(&mut self) -> &mut crate::SearchState {
            &mut self.state
        }
        fn search_service(&self) -> Arc<crate::SearchService> {
            Arc::clone(&self.service)
        }
        fn search_message(message: SearchMessage) -> Self::AppMessage {
            message
        }
    }

    #[test]
    fn execute_search_requests_the_full_screen_page_size() {
        let mut context = Context {
            state: crate::SearchState {
                query: "x".into(),
                ..Default::default()
            },
            service: Arc::new(crate::SearchService::new(None, None)),
        };

        let _ = update(&mut context, SearchMessage::ExecuteSearch);

        assert_eq!(context.state.mode, SearchMode::FullScreen);
        assert_eq!(context.state.page_size, 50);
    }
}
