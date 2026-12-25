//! Search domain update integration for app-specific navigation and 10-foot UI behavior.

use super::{
    SearchService, SearchState,
    keyboard::{TenFootKeyboardAction, TenFootKeyboardKey},
    messages::SearchMessage,
    types::SEARCH_RESULTS_SCROLL_ID,
};

use crate::{
    common::{
        messages::{CrossDomainEvent, DomainMessage, DomainUpdateResult},
        task::into_iced_task,
    },
    domains::ui::{
        shell_ui::UiShellMessage, windows::focus::focus_active_search_input,
    },
    infra::constants::layout::search as search_layout,
    state::State,
};
use ferrex_player_search::update::SearchUpdateContext;

use iced::{
    Task,
    widget::{operation::snap_to, scrollable::RelativeOffset},
};

use std::sync::Arc;

impl SearchUpdateContext for State {
    type AppMessage = DomainMessage;

    fn search_state(&self) -> &SearchState {
        &self.domains.search.state
    }

    fn search_state_mut(&mut self) -> &mut SearchState {
        &mut self.domains.search.state
    }

    fn explanation_target_exists(&self, id: &str) -> bool {
        let search = &self.domains.search.state;
        let exploration = &self.domains.ui.state.exploration;
        search.results.iter().any(|result| result.group_id == id)
            || (crate::domains::ui::exploration::view::is_showing(self)
                && exploration.displayed_considered_results().iter().any(|(media_id, result)| {
                    result.group_id == id
                        && !exploration.displayed_considered_excludes(*media_id)
                        && crate::domains::search::types::SearchMediaTab::for_id(*media_id)
                            == search.media_tab
                }))
    }

    fn search_scope(&self) -> String {
        let user = match &self.domains.auth.state.auth_flow {
            ferrex_player_auth::types::AuthenticationFlow::Authenticated {
                user,
                ..
            } => Some(user.id),
            _ => None,
        };
        format!(
            "{}:{:?}:{}:{:?}:{:?}",
            self.server_url,
            user,
            self.domains.auth.state.is_authenticated,
            self.domains.auth.state.user_permissions,
            self.content_access.as_ref().map(|snapshot| (
                snapshot.server_id,
                snapshot.policy_revision,
                snapshot.corpus_revision
            ))
        )
    }

    fn search_service(&self) -> Arc<SearchService> {
        self.domains.search.service.clone()
    }

    fn search_message(message: SearchMessage) -> Self::AppMessage {
        DomainMessage::Search(message)
    }

    fn close_search_message(&self) -> Option<Self::AppMessage> {
        Some(DomainMessage::Ui(UiShellMessage::CloseSearch.into()))
    }

    fn navigate_to_media(
        &self,
        media: ferrex_player_api::api_types::Media,
    ) -> Option<Self::AppMessage> {
        Some(DomainMessage::Event(CrossDomainEvent::NavigateToMedia(
            media,
        )))
    }

    fn request_media_details(
        &self,
        media: ferrex_player_api::api_types::Media,
    ) -> Option<Self::AppMessage> {
        Some(DomainMessage::Event(CrossDomainEvent::RequestMediaDetails(
            media,
        )))
    }
}

pub fn update(state: &mut State, message: SearchMessage) -> DomainUpdateResult {
    use crate::domains::ui::search_sessions;
    let builder = state.domains.ui.state.search_sessions.workspace.builder();
    // A retained keyboard, debounce or native window cannot turn a lookup
    // into a draft or dispatch a title query from the description editor.
    if matches!(message, SearchMessage::Discover)
        && (!builder
            || state.domains.ui.state.exploration.pending().is_some()
            || state.domains.search.state.query.trim().is_empty())
    {
        return DomainUpdateResult::task(Task::none());
    }
    if builder {
        match &message {
            SearchMessage::SetMediaTab(_)
                if state.domains.search.state.discovery.is_none()
                    || state
                        .domains
                        .ui
                        .state
                        .exploration
                        .displayed_considered_page()
                        .is_none() =>
            {
                return DomainUpdateResult::task(Task::none());
            }
            SearchMessage::SearchDebounced(_)
            | SearchMessage::ExecuteSearch => {
                return DomainUpdateResult::task(Task::none());
            }
            SearchMessage::UpdateQuery(query) => {
                if state.domains.ui.state.exploration.pending().is_some()
                    || state.domains.search.state.query == *query
                {
                    return DomainUpdateResult::task(Task::none());
                }
                let saved = search_sessions::remember(state);
                search_sessions::before_query_edit(state, query);
                let search = &mut state.domains.search.state;
                search.generation = search.generation.wrapping_add(1);
                search.query = query.clone();
                search.error = None;
                search.escape_pending = false;
                return DomainUpdateResult::task(saved);
            }
            SearchMessage::ClearSearch => {
                return search_sessions::update(
                    state,
                    search_sessions::Message::New,
                );
            }
            _ => {}
        }
    }
    // The fresh-entry editor records explicit searches, not debounced drafts.
    if matches!(&message, SearchMessage::SearchDebounced(_))
        && matches!(state.domains.ui.state.view,crate::domains::ui::types::ViewState::Search(search_sessions::Route::Entry(id)) if id==state.domains.ui.state.search_sessions.active)
    {
        return DomainUpdateResult::task(Task::none());
    }
    let requested = matches!(&message, SearchMessage::ExecuteSearch);
    let builder_submit = matches!(&message, SearchMessage::Discover);
    let submission = if requested {
        search_sessions::sync_binding::admissions::before_search(state)
    } else {
        None
    };
    let saved = if let SearchMessage::UpdateQuery(query) = &message {
        let saved = search_sessions::remember(state);
        search_sessions::before_query_edit(state, query);
        saved
    } else {
        Task::none()
    };
    let received = matches!(&message, SearchMessage::ResultsReceived { .. });
    let tab_viewport = matches!(
        &message,
        SearchMessage::SetMediaTab(_)
            | SearchMessage::LoadMore
            | SearchMessage::PrefetchMore { .. }
            | SearchMessage::ResultsViewport { .. }
            | SearchMessage::SelectNext
    )
    .then(|| crate::domains::ui::search_surface::viewport::identity(state))
    .flatten();
    // Navigation checkpoints retain view cursors; wheel events must not add a
    // second fsync stream alongside the existing recovery journal.
    let save = received;
    let id = state.domains.ui.state.search_sessions.active;
    let mut result = update_inner(state, message);
    if let Some(previous) = tab_viewport {
        crate::domains::ui::search_surface::viewport::request_changed(
            state, previous,
        );
    }
    search_sessions::sync_binding::admissions::dispatched(state, submission);
    if received {
        search_sessions::restore_cursor(state);
    }
    let focus =
        search_sessions::result_route(state, requested || builder_submit);
    result.task = Task::batch([
        saved,
        focus.map(move |m| search_sessions::bind(id, m)),
        result.task.map(move |m| search_sessions::bind(id, m)),
        if save {
            search_sessions::persist(state)
        } else {
            Task::none()
        },
    ]);
    result
}
fn update_inner(
    state: &mut State,
    message: SearchMessage,
) -> DomainUpdateResult {
    #[cfg(any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ))]
    profiling::scope!("search_update");

    {
        use crate::domains::ui::exploration::{self, Message as Exploration};
        match &message {
            SearchMessage::Discover => {
                return exploration::update(state, Exploration::Start);
            }
            SearchMessage::CancelDiscovery
                if state.domains.ui.state.exploration.pending().is_some() =>
            {
                return exploration::update(state, Exploration::Cancel);
            }
            SearchMessage::HandleEscape
                if exploration::view::is_showing(state)
                    && !state
                        .domains
                        .search
                        .state
                        .tenfoot_keyboard
                        .is_open() =>
            {
                let e = &state.domains.ui.state.exploration;
                if e.preview.is_some() {
                    return exploration::update(state, Exploration::Cancel);
                }
                // A form that was pushed shut keeps what was entered. The
                // page closes then.
                if e.journal.as_ref().is_some_and(|j| j.save.is_some())
                    && !exploration::view::hides_save(state)
                {
                    return exploration::update(state, Exploration::CloseSave);
                }
                if e.journal.as_ref().is_some_and(|j| j.draft.is_some()) {
                    return exploration::update(
                        state,
                        Exploration::CloseRefine,
                    );
                }
            }
            _ => {}
        }
    }
    match message {
        SearchMessage::SelectResult(media) => {
            crate::domains::ui::search_surface::inspect_result(state, media)
        }
        SearchMessage::SelectPrevious => {
            if (state.interface_mode.is_tenfoot()
                && !state.domains.search.state.tenfoot_keyboard.is_open())
                || (!state.interface_mode.is_tenfoot()
                    && state.domains.search.state.presentation.is_open())
            {
                let entered = !state.domains.search.state.escape_pending
                    && !state.interface_mode.is_tenfoot();
                state.domains.search.state.escape_pending = true;
                state.domains.search.state.save_focused = false;
                if state.interface_mode.is_tenfoot() {
                    state.domains.search.state.select_previous();
                } else {
                    state.domains.search.state.select_in_media_tab(true);
                }
                let scroll_task = scroll_selected_into_view(state);
                return DomainUpdateResult::task(if entered {
                    Task::batch([
                        scroll_task,
                        crate::common::input_focus::blur_search(state),
                    ])
                } else {
                    scroll_task
                });
            }
            DomainUpdateResult::task(Task::none())
        }

        SearchMessage::SelectNext => {
            // Continue through server pages with the same result-navigation
            // gesture instead of wrapping to the first loaded result.
            let search = &state.domains.search.state;
            if search.presentation.is_open()
                && !search.tenfoot_keyboard.is_open()
                && search.next_cursor.is_some()
                && search.selected_index.is_some_and(|index| {
                    search.visible_result_indices().last() == Some(&index)
                })
            {
                return update_data_domain(state, SearchMessage::LoadMore);
            }
            if (state.interface_mode.is_tenfoot()
                && !state.domains.search.state.tenfoot_keyboard.is_open())
                || (!state.interface_mode.is_tenfoot()
                    && state.domains.search.state.presentation.is_open())
            {
                let entered = !state.domains.search.state.escape_pending
                    && !state.interface_mode.is_tenfoot();
                state.domains.search.state.escape_pending = true;
                state.domains.search.state.save_focused = false;
                if state.interface_mode.is_tenfoot() {
                    state.domains.search.state.select_next();
                } else {
                    state.domains.search.state.select_in_media_tab(false);
                }
                let search = &state.domains.search.state;
                let near_end = search.selected_index.is_some_and(|selected| {
                    search
                        .visible_result_indices()
                        .iter()
                        .rev()
                        .take(4)
                        .any(|index| *index == selected)
                });
                let prefetch =
                    search.next_cursor.clone().filter(|_| near_end).map(
                        |cursor| SearchMessage::PrefetchMore {
                            generation: search.generation,
                            cursor,
                        },
                    );
                let page = prefetch
                    .map(|message| update_data_domain(state, message).task)
                    .unwrap_or_else(Task::none);
                let scroll_task = scroll_selected_into_view(state);
                return DomainUpdateResult::task(if entered {
                    Task::batch([
                        page,
                        scroll_task,
                        crate::common::input_focus::blur_search(state),
                    ])
                } else {
                    Task::batch([page, scroll_task])
                });
            }
            DomainUpdateResult::task(Task::none())
        }

        SearchMessage::ToggleSaveFocus { backward } => {
            let search = &mut state.domains.search.state;
            if !search.presentation.is_open()
                || search.is_searching
                || search.results.is_empty()
            {
                return DomainUpdateResult::task(Task::none());
            }
            let first = if state.interface_mode.is_tenfoot() {
                Some(0)
            } else {
                search.visible_result_indices().first().copied()
            };
            let Some(first) = first else {
                return DomainUpdateResult::task(Task::none());
            };
            search.selected_index.get_or_insert(first);
            let eligible = search.get_selected().is_some_and(|r| {
                matches!(
                    r.media_ref.as_ref(),
                    Some(
                        ferrex_player_api::api_types::Media::Movie(_)
                            | ferrex_player_api::api_types::Media::Series(_)
                    )
                )
            });
            if !search.escape_pending {
                search.escape_pending = true;
                search.save_focused = backward && eligible;
                return DomainUpdateResult::task(Task::batch([
                    scroll_selected_into_view(state),
                    crate::common::input_focus::blur_search(state),
                ]));
            }
            if (backward && search.save_focused)
                || (!backward && !search.save_focused && eligible)
            {
                search.save_focused = !backward;
                return DomainUpdateResult::task(Task::none());
            }
            search.save_focused = false;
            search.escape_pending = false;
            DomainUpdateResult::task(focus_active_search_input(state))
        }
        SearchMessage::SelectCurrent => {
            if state.domains.search.state.save_focused
                && state.domains.search.state.escape_pending
            {
                return crate::domains::ui::collection_save::update(state, crate::domains::ui::collection_save::CollectionSaveMessage::OpenSelectedSearch);
            }
            let selected_media = {
                let search_state = &mut state.domains.search.state;

                let visible = if state.interface_mode.is_tenfoot() {
                    (0..search_state.results.len()).collect()
                } else {
                    search_state.visible_result_indices()
                };
                let index = search_state
                    .selected_index
                    .filter(|index| visible.contains(index))
                    .or_else(|| visible.first().copied());
                search_state.selected_index = index;
                let result = index
                    .and_then(|index| search_state.results.get(index))
                    .cloned();

                search_state.escape_pending = false;

                result.and_then(|res| res.media_ref)
            };

            if let Some(media_ref) = selected_media {
                update(state, SearchMessage::SelectResult(media_ref))
            } else {
                DomainUpdateResult::task(Task::none())
            }
        }

        SearchMessage::HandleEscape => {
            if state.interface_mode.is_tenfoot() {
                state.domains.search.state.escape_pending = false;
                if state.domains.search.state.tenfoot_keyboard.is_open() {
                    close_tenfoot_keyboard_for_results(state);
                    return DomainUpdateResult::task(Task::none());
                }
                return DomainUpdateResult::task(Task::done(
                    DomainMessage::Ui(UiShellMessage::CloseSearch.into()),
                ));
            }

            DomainUpdateResult::task(Task::done(DomainMessage::Ui(
                UiShellMessage::CloseSearch.into(),
            )))
        }

        SearchMessage::TenFootKeyboardMove(direction) => {
            if tenfoot_keyboard_available(state)
                && state.domains.search.state.tenfoot_keyboard.is_open()
            {
                state
                    .domains
                    .search
                    .state
                    .tenfoot_keyboard
                    .move_focus(direction);
            }
            DomainUpdateResult::task(Task::none())
        }

        SearchMessage::TenFootKeyboardActivate => {
            if !tenfoot_keyboard_available(state)
                || !state.domains.search.state.tenfoot_keyboard.is_open()
            {
                return DomainUpdateResult::task(Task::none());
            }

            let Some(key) =
                state.domains.search.state.tenfoot_keyboard.focused_key()
            else {
                return DomainUpdateResult::task(Task::none());
            };

            activate_tenfoot_keyboard_key(state, key)
        }

        SearchMessage::TenFootKeyboardPress(key) => {
            if !tenfoot_keyboard_available(state)
                || !state.domains.search.state.tenfoot_keyboard.is_open()
            {
                return DomainUpdateResult::task(Task::none());
            }
            if crate::domains::ui::shell_ui::search_keyboard::token(state).is_some_and(|token| token.field != crate::domains::ui::shell_ui::search_keyboard::Field::Query) {
                return DomainUpdateResult::task(Task::none());
            }

            state.domains.search.state.tenfoot_keyboard.focus_key(key);
            activate_tenfoot_keyboard_key(state, key)
        }

        SearchMessage::ShowTenFootKeyboard => {
            if tenfoot_keyboard_available(state)
                && crate::domains::ui::shell_ui::search_keyboard::value(
                    state,
                    crate::domains::ui::shell_ui::search_keyboard::Field::Query,
                )
                .is_some()
            {
                state.domains.search.state.tenfoot_keyboard.open();
                state.domains.search.state.selected_index = None;
            }
            DomainUpdateResult::task(Task::none())
        }

        SearchMessage::HideTenFootKeyboard => {
            if tenfoot_keyboard_available(state) {
                close_tenfoot_keyboard_for_results(state);
            }
            DomainUpdateResult::task(Task::none())
        }

        SearchMessage::ToggleExplanation(id) => {
            let opening = state.explanation_target_exists(&id)
                && state.domains.search.state.explanation_id.as_ref()
                    != Some(&id);
            let key = format!("search-reading:{id}");
            let result =
                update_data_domain(state, SearchMessage::ToggleExplanation(id));
            if !opening {
                return result;
            }
            // The synopsis and disclosure share a bounded reading viewport.
            // A previous synopsis offset must not hide the new reason's start.
            state.domains.search.state.card_scroll_offsets.remove(&key);
            DomainUpdateResult::task(Task::batch([
                result.task,
                snap_to(
                    iced::widget::Id::from(key),
                    RelativeOffset { x: 0.0, y: 0.0 },
                ),
            ]))
        }

        message @ SearchMessage::ResultsReceived { .. } => {
            let (identity, append) = match &message {
                SearchMessage::ResultsReceived {
                    identity, append, ..
                } => (identity, *append),
                _ => unreachable!(),
            };
            if !ferrex_player_search::update::is_current(state, identity) {
                return DomainUpdateResult::task(Task::none());
            }
            let generation = identity.generation;
            let mut result = update_data_domain(state, message);
            if append {
                return result;
            }
            result.task = Task::batch([result.task, crate::domains::ui::search_sessions::sync_binding::admissions::accepted(state, generation)]);
            if state.domains.search.state.presentation.is_open() {
                state.domains.search.state.selected_index = if state
                    .interface_mode
                    .is_tenfoot()
                    && !state.domains.search.state.tenfoot_keyboard.is_open()
                    && !state.domains.search.state.results.is_empty()
                {
                    Some(0)
                } else {
                    None
                };
            }
            result
        }

        other => update_data_domain(state, other),
    }
}

fn update_data_domain(
    state: &mut State,
    message: SearchMessage,
) -> DomainUpdateResult {
    let leaving = matches!(
        message,
        SearchMessage::UpdateQuery(_)
            | SearchMessage::ExecuteSearch
            | SearchMessage::ClearSearch
    );
    let view_change = matches!(
        message,
        SearchMessage::ResultsScrolled(_)
            | SearchMessage::ResultsViewport { .. }
            | SearchMessage::SetMediaTab(_)
            | SearchMessage::CardScrolled(..)
    );
    let before = if leaving {
        crate::domains::ui::exploration::remember_view(state)
    } else {
        Task::none()
    };
    if leaving {
        crate::domains::ui::exploration::leave_results(state);
    }
    let result = ferrex_player_search::update::update(state, message);
    let mut tasks = vec![before, into_iced_task(result.task)];
    if view_change {
        tasks.push(crate::domains::ui::exploration::remember_view(state));
    }

    DomainUpdateResult::task(Task::batch(tasks))
}

fn tenfoot_keyboard_available(state: &State) -> bool {
    state.interface_mode.is_tenfoot()
        && state.domains.search.state.presentation.is_open()
        && !matches!(
            state.domains.ui.state.view,
            crate::domains::ui::types::ViewState::Search(
                crate::domains::ui::search_sessions::Route::History
            )
        )
        && !state.domains.ui.state.search_sessions.confirm_clear
        && !state.domains.ui.state.collection_save.visible
        && !state.domains.ui.state.tenfoot_shell.confirm_sign_out
}

fn close_tenfoot_keyboard_for_results(state: &mut State) {
    crate::domains::ui::shell_ui::search_keyboard::invalidate(state);
    let search_state = &mut state.domains.search.state;
    search_state.tenfoot_keyboard.close();
    search_state.escape_pending = false;

    if search_state.selected_index.is_none() && !search_state.results.is_empty()
    {
        search_state.selected_index = Some(0);
    }
}

fn activate_tenfoot_keyboard_key(
    state: &mut State,
    key: TenFootKeyboardKey,
) -> DomainUpdateResult {
    if crate::domains::ui::shell_ui::search_keyboard::token(state).is_some_and(
        |token| {
            token.field
                != crate::domains::ui::shell_ui::search_keyboard::Field::Query
        },
    ) {
        return DomainUpdateResult::task(Task::none());
    }
    match crate::domains::search::keyboard::TenFootKeyboardState::action_for_key(
        key,
    ) {
        TenFootKeyboardAction::Edit(edit) => {
            use crate::common::{editable_input, input_focus};
            let Some(window) =
                state.windows.get(input_focus::search_window(state))
            else {
                return DomainUpdateResult::task(Task::none());
            };
            let generation = state.focus.input_generation();
            DomainUpdateResult::task(iced::advanced::widget::operate(
                iced::advanced::widget::operation::scope(
                    input_focus::scope_id(window, state.focus.input_generation()),
                    editable_input::edit(iced::widget::Id::from(crate::domains::ui::windows::focus::SEARCH_WINDOW_INPUT_ID), edit),
                )
            ).map(move |edit| DomainMessage::Ui(UiShellMessage::ApplySearchEdit { generation, edit }.into())))
        }
        TenFootKeyboardAction::ExecuteSearch => {
            use crate::domains::ui::search_sessions;
            close_tenfoot_keyboard_for_results(state);
            let Some(command) = search_sessions::editor_submit(state) else {
                return DomainUpdateResult::task(Task::none());
            };
            DomainUpdateResult::task(Task::done(search_sessions::bind(
                state.domains.ui.state.search_sessions.active,
                DomainMessage::Search(command),
            )))
        }
        TenFootKeyboardAction::CloseKeyboard => {
            close_tenfoot_keyboard_for_results(state);
            DomainUpdateResult::task(Task::none())
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct ResultScrollMetrics {
    viewport_height: f32,
    row_height: f32,
    row_spacing: f32,
    footer_height: f32,
    half_step: f32,
}

impl ResultScrollMetrics {
    fn desktop() -> Self {
        Self {
            viewport_height: search_layout::RESULTS_VIEWPORT_HEIGHT,
            row_height: search_layout::RESULT_ROW_HEIGHT,
            row_spacing: search_layout::RESULT_ROW_SPACING,
            footer_height: search_layout::RESULTS_FOOTER_HEIGHT,
            half_step: search_layout::RESULTS_HALF_STEP,
        }
    }

    fn tenfoot(window_height: f32, keyboard_open: bool) -> Self {
        let scale = (window_height / 1080.0).clamp(0.8, 1.8);
        let reserved_height = if keyboard_open { 492.0 } else { 318.0 } * scale;
        let viewport_height = (window_height - reserved_height)
            .clamp(240.0 * scale, 760.0 * scale);
        Self {
            viewport_height,
            row_height: 128.0 * scale,
            row_spacing: 12.0 * scale,
            footer_height: 36.0 * scale,
            half_step: (viewport_height / 2.0).max(1.0),
        }
    }
}

fn result_scroll_metrics(state: &State) -> ResultScrollMetrics {
    let mut metrics = if state.interface_mode.is_tenfoot() {
        ResultScrollMetrics::tenfoot(
            state.window_size.height,
            state.domains.search.state.tenfoot_keyboard.is_open(),
        )
    } else {
        ResultScrollMetrics::desktop()
    };
    if state.domains.search.state.discovery.is_some() {
        metrics.row_height = if state.interface_mode.is_tenfoot() {
            420.0 * (state.window_size.height / 1080.0).clamp(0.8, 1.8)
        } else {
            320.0
        };
    }
    metrics
}

fn result_content_height(
    total: usize,
    total_results: usize,
    metrics: ResultScrollMetrics,
) -> f32 {
    if total == 0 {
        return 0.0;
    }

    let mut content_height = metrics.row_height * (total as f32)
        + metrics.row_spacing * (total.saturating_sub(1) as f32);

    if total_results > 0 {
        content_height += metrics.row_spacing + metrics.footer_height;
    }

    content_height
}

fn result_max_scroll_offset(
    total: usize,
    total_results: usize,
    metrics: ResultScrollMetrics,
) -> f32 {
    (result_content_height(total, total_results, metrics)
        - metrics.viewport_height)
        .max(0.0)
}

fn selected_result_scroll_offset(
    current_offset: f32,
    selected_index: usize,
    total: usize,
    total_results: usize,
    metrics: ResultScrollMetrics,
) -> f32 {
    if total == 0
        || metrics.viewport_height <= 0.0
        || metrics.row_height <= 0.0
        || metrics.half_step <= 0.0
    {
        return 0.0;
    }

    let max_offset = result_max_scroll_offset(total, total_results, metrics);
    if max_offset <= f32::EPSILON {
        return 0.0;
    }

    let row_pitch = metrics.row_height + metrics.row_spacing;
    let selected_index = selected_index.min(total - 1);
    let mut offset = current_offset.clamp(0.0, max_offset);

    let row_top = (selected_index as f32) * row_pitch;
    let row_bottom = row_top + metrics.row_height;

    let viewport_top = offset;
    let viewport_bottom = offset + metrics.viewport_height;

    if row_top < viewport_top {
        let needed = viewport_top - row_top;
        let steps = (needed / metrics.half_step).ceil().max(1.0);
        offset = (offset - steps * metrics.half_step).max(0.0);
    } else if row_bottom > viewport_bottom {
        let needed = row_bottom - viewport_bottom;
        let steps = (needed / metrics.half_step).ceil().max(1.0);
        offset = (offset + steps * metrics.half_step).min(max_offset);
    }

    offset = (offset / metrics.half_step).round() * metrics.half_step;
    offset.clamp(0.0, max_offset)
}

fn scroll_selected_into_view(state: &mut State) -> Task<DomainMessage> {
    if state.domains.search.state.presentation.is_open()
        && !state.interface_mode.is_tenfoot()
    {
        // The desktop overlay reveals measured widget geometry and reports its
        // actual absolute offset. Do not race that owner with estimated rows.
        return Task::none();
    }
    if !state.domains.search.state.presentation.is_open() {
        return Task::none();
    }

    let metrics = result_scroll_metrics(state);
    let search_state = &mut state.domains.search.state;
    let Some(selected_index) = search_state.selected_index else {
        return Task::none();
    };

    let total = search_state.results.len();
    if total == 0 {
        search_state.window_scroll_offset = 0.0;
        return Task::none();
    }

    let offset = selected_result_scroll_offset(
        search_state.window_scroll_offset,
        selected_index,
        total,
        search_state.total_results,
        metrics,
    );

    if (offset - search_state.window_scroll_offset).abs() <= f32::EPSILON {
        return Task::none();
    }

    search_state.window_scroll_offset = offset;

    let max_offset =
        result_max_scroll_offset(total, search_state.total_results, metrics);
    if max_offset <= f32::EPSILON {
        return Task::none();
    }

    let y = (offset / max_offset).clamp(0.0, 1.0);

    snap_to(SEARCH_RESULTS_SCROLL_ID, RelativeOffset { x: 0.0, y })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tenfoot_test_metrics() -> ResultScrollMetrics {
        ResultScrollMetrics {
            viewport_height: 300.0,
            row_height: 120.0,
            row_spacing: 12.0,
            footer_height: 36.0,
            half_step: 150.0,
        }
    }

    #[test]
    fn selected_result_scroll_offset_keeps_large_rows_visible() {
        let offset =
            selected_result_scroll_offset(0.0, 4, 8, 8, tenfoot_test_metrics());

        assert!((offset - 450.0).abs() <= f32::EPSILON);
    }

    #[test]
    fn selected_result_scroll_offset_moves_near_content_end() {
        let offset = selected_result_scroll_offset(
            0.0,
            9,
            10,
            10,
            tenfoot_test_metrics(),
        );

        assert!((offset - 1050.0).abs() <= f32::EPSILON);
    }

    #[test]
    fn selected_result_scroll_offset_resets_when_results_fit() {
        let offset = selected_result_scroll_offset(
            240.0,
            1,
            2,
            2,
            tenfoot_test_metrics(),
        );

        assert!((offset - 0.0).abs() <= f32::EPSILON);
    }

    #[test]
    fn tenfoot_metrics_use_larger_rows_than_desktop() {
        let desktop = ResultScrollMetrics::desktop();
        let tenfoot = ResultScrollMetrics::tenfoot(1080.0, false);

        assert!(tenfoot.row_height > desktop.row_height);
        assert!(tenfoot.row_spacing > desktop.row_spacing);
        assert!(tenfoot.viewport_height > tenfoot.row_height);
    }
}
