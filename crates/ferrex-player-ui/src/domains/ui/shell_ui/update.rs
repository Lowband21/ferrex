use crate::{
    common::messages::{CrossDomainEvent, DomainMessage, DomainUpdateResult},
    domains::ui::{
        collections, search_surface,
        tabs::TabId,
        types::ViewState,
        update_handlers::{
            home_tab::{
                emit_initial_all_tab_snapshots_combined, init_all_tab_view,
            },
            navigation_updates, search_updates,
        },
        utils::bump_keep_alive,
        windows,
    },
    state::State,
};
use iced::{
    Task,
    widget::{operation::scroll_to, scrollable::AbsoluteOffset},
};

use super::{Scope, UiShellMessage};

pub fn update_shell_ui(
    state: &mut State,
    message: UiShellMessage,
) -> DomainUpdateResult {
    if matches!(
        message,
        UiShellMessage::NavigateBack | UiShellMessage::SelectDestination(_)
    ) && let Some(result) =
        super::super::home_rows::runtime::channels::before_navigation(
            state,
            &message.clone().into(),
        )
    {
        return result;
    }
    let editor_transition = matches!(
        message,
        UiShellMessage::OpenDesktopEditor(_)
            | UiShellMessage::ReturnFromDesktopEditor
    );
    let detail = super::tenfoot::capture_detail_navigation(state, &message);
    let back = matches!(message, UiShellMessage::NavigateBack);
    let previous_detail =
        super::tenfoot::detail_scene(&state.domains.ui.state.view);
    let mut result = update_shell_ui_inner(state, message);
    let restored = if editor_transition {
        Task::none()
    } else {
        super::tenfoot::complete_detail_navigation(
            state,
            previous_detail,
            detail,
            back,
        )
    };
    result.task = Task::batch([result.task, restored]);
    // Legacy All is not a couch destination. Normalize only once the caller
    // actually returns to Library; a mode change must retain an open child.
    if state.interface_mode.is_tenfoot()
        && matches!(state.domains.ui.state.view, ViewState::Library)
        && state.domains.ui.state.scope == Scope::BrowseAll
    {
        let destination = super::destinations::browse_destination(state)
            .unwrap_or_else(|| {
                state.domains.ui.state.tenfoot_shell.notice =
                    Some("No libraries are available for this account.".into());
                super::Destination::Home
            });
        let normalized = update_shell_ui_inner(
            state,
            UiShellMessage::SelectDestination(destination),
        );
        result.task = Task::batch([result.task, normalized.task]);
        result.events.extend(normalized.events);
    }
    result
}

fn update_shell_ui_inner(
    state: &mut State,
    message: UiShellMessage,
) -> DomainUpdateResult {
    if matches!(message, UiShellMessage::NavigateBack) {
        if state.domains.ui.state.tenfoot_shell.confirm_sign_out {
            return super::tenfoot::update(
                state,
                super::tenfoot::Message::CancelSignOut,
            );
        }
        if state.domains.ui.state.collection_save.visible {
            return crate::domains::ui::collection_save::update(state, crate::domains::ui::collection_save::CollectionSaveMessage::Dismiss);
        }
        if crate::domains::ui::collections::authoring::browse_save_visible(
            state,
        ) {
            return collections::update_collections_ui(
                state,
                collections::CollectionsMessage::CancelBrowseSave,
            );
        }
        if state.domains.search.state.presentation.is_open() {
            if state.domains.search.state.tenfoot_keyboard.is_open() {
                state.domains.search.state.tenfoot_keyboard.close();
                return DomainUpdateResult::task(Task::none());
            }
            return search_surface::close(state);
        }
    }
    if state.domains.ui.state.playback_origin.is_some() {
        use crate::domains::player::{
            messages::PlayerMessage, update::update_player,
        };
        match &message {
            UiShellMessage::NavigateBack => {
                return update_player(state, PlayerMessage::NavigateBack);
            }
            UiShellMessage::NavigateHome => {
                return update_player(state, PlayerMessage::NavigateHome);
            }
            UiShellMessage::SelectDestination(_)
            | UiShellMessage::SelectScope(_)
            | UiShellMessage::SelectLibraryAndMode(_)
            | UiShellMessage::ViewMovieDetails(_)
            | UiShellMessage::ViewTvShow(_)
            | UiShellMessage::ViewSeason(_, _)
            | UiShellMessage::ViewEpisode(_)
            | UiShellMessage::ViewCollection(_)
            | UiShellMessage::OpenAccount
            | UiShellMessage::OpenDesktopEditor(_) => {
                crate::domains::ui::playback_ui::origin::abandon(state);
                let mut stopped =
                    update_player(state, PlayerMessage::StopForNavigation);
                let mut navigated = update_shell_ui(state, message);
                navigated.task = Task::batch([navigated.task, stopped.task]);
                navigated.events.append(&mut stopped.events);
                return navigated;
            }
            _ => {}
        }
    }
    match message {
        UiShellMessage::TenFoot(message) => {
            super::tenfoot::update(state, message)
        }
        UiShellMessage::OpenDesktopEditor(target) => {
            super::tenfoot::enter_editor(state, target)
        }
        UiShellMessage::ReturnFromDesktopEditor => {
            super::tenfoot::return_from_editor(state)
        }
        UiShellMessage::OpenAccount => {
            if matches!(state.domains.ui.state.view, ViewState::UserSettings) {
                return DomainUpdateResult::task(Task::none());
            }
            crate::domains::ui::settings_ui::update_settings_ui(state, crate::domains::ui::settings_ui::SettingsUiMessage::ShowSettings)
        }
        UiShellMessage::SelectDestination(destination) => {
            if destination == super::Destination::BrowseAll
                && state.interface_mode.is_tenfoot()
                && super::destinations::browse_destination(state).is_none()
            {
                state.domains.ui.state.tenfoot_shell.notice =
                    Some("No libraries are available for this account.".into());
                return DomainUpdateResult::task(Task::none());
            }
            // D14: choosing a destination drops the frames above its root,
            // so a later Back cannot land on another destination's frame.
            state.domains.ui.state.navigation_history.clear();
            let mut result = super::destinations::select(state, destination);
            result.task = Task::batch([
                result.task,
                crate::domains::ui::views::tenfoot::prepare_library(state),
            ]);
            result
        }
        UiShellMessage::SelectScope(scope) => {
            super::destinations::select_scope(state, scope)
        }
        UiShellMessage::OpenSearchOverlay => {
            search_surface::open_overlay(state, None)
        }
        UiShellMessage::OpenSearchOverlayWithSeed(seed) => {
            search_surface::open_overlay(state, Some(seed))
        }
        UiShellMessage::PopOutSearch => search_surface::pop_out(state),
        UiShellMessage::CloseSearch => search_surface::close(state),
        UiShellMessage::SearchDetachedOpened(id) => {
            // Creation already registered the ID and presentation. A late
            // callback must not resurrect a closed surface or replace its ID.
            windows::controller::on_search_opened(state, id)
        }
        UiShellMessage::MainWindowOpened(id) => {
            state.windows.set(windows::WindowKind::Main, id);
            DomainUpdateResult::task(Task::none())
        }
        UiShellMessage::MainWindowFocused => {
            // When regaining focus, re-emit initial snapshots to ensure images load
            init_all_tab_view(state);
            emit_initial_all_tab_snapshots_combined(state);
            bump_keep_alive(state);
            // Iced retains the focused field and selection across activation.
            DomainUpdateResult::task(Task::none())
        }
        UiShellMessage::MainWindowUnfocused => {
            // No special handling currently; keep behavior simple
            DomainUpdateResult::task(Task::none())
        }
        UiShellMessage::OpenPlayerOverlay => {
            windows::controller::open_player_overlay(state)
        }
        UiShellMessage::PlayerOverlayOpened(id) => {
            windows::controller::on_player_overlay_opened(state, id)
        }
        UiShellMessage::PlayerOverlayResized(id, size) => {
            state.windows.set_player_overlay_size(id, size);
            DomainUpdateResult::task(Task::none())
        }
        UiShellMessage::ActivatePlayerOverlay => {
            windows::controller::activate_player_overlay(state)
        }
        UiShellMessage::PlayerOverlayHandoffReady => {
            windows::controller::finish_player_overlay_activation(state)
        }
        UiShellMessage::PlayerOverlayFocused => {
            windows::controller::on_player_overlay_focused(state)
        }
        UiShellMessage::ClosePlayerOverlay => {
            windows::controller::close_player_overlay(state)
        }
        UiShellMessage::RawWindowClosed(id) => {
            windows::controller::on_raw_window_closed(state, id)
        }
        UiShellMessage::FocusSearchInput => {
            windows::controller::focus_search_input(state)
        }
        UiShellMessage::ToggleFullscreen => DomainUpdateResult::with_events(
            Task::none(),
            vec![CrossDomainEvent::MediaToggleFullscreen],
        ),
        UiShellMessage::ToggleInterfaceMode => {
            if !state.interface_mode.is_tenfoot()
                && super::tenfoot::editor_active(state)
            {
                return super::tenfoot::return_from_editor(state);
            }
            state.interface_mode = state.interface_mode.toggled();
            if state.interface_mode.is_tenfoot()
                && state.domains.ui.state.scope == Scope::BrowseAll
                && matches!(state.domains.ui.state.view, ViewState::Library)
            {
                return update_shell_ui(
                    state,
                    UiShellMessage::SelectDestination(
                        super::Destination::BrowseAll,
                    ),
                );
            }
            DomainUpdateResult::task(
                crate::domains::ui::views::tenfoot::prepare_library(state),
            )
        }
        UiShellMessage::SelectLibraryAndMode(library_id) => {
            log::warn!(
                "Legacy SelectLibraryAndMode called - migrating to SelectScope"
            );
            update_shell_ui(
                state,
                UiShellMessage::SelectScope(Scope::Library(library_id)),
            )
        }
        UiShellMessage::ViewMovieDetails(movie_ref) => {
            let task =
                navigation_updates::handle_view_movie_details(state, movie_ref);
            DomainUpdateResult::task(task.map(DomainMessage::Ui))
        }
        UiShellMessage::ViewTvShow(series_id) => {
            let task = navigation_updates::handle_view_series(state, series_id);
            DomainUpdateResult::task(task.map(DomainMessage::Ui))
        }
        UiShellMessage::ViewSeason(series_id, season_id) => {
            let task = navigation_updates::handle_view_season(
                state, series_id, season_id,
            );
            DomainUpdateResult::task(task.map(DomainMessage::Ui))
        }
        UiShellMessage::ViewEpisode(episode_id) => {
            let task =
                navigation_updates::handle_view_episode(state, episode_id);
            DomainUpdateResult::task(task.map(DomainMessage::Ui))
        }
        UiShellMessage::ViewCollection(collection_id) => {
            let mut result =
                super::return_point::open_collection(state, collection_id);
            result.task = Task::batch([
                result.task,
                crate::domains::ui::views::tenfoot::prepare_library(state),
            ]);
            result
        }
        UiShellMessage::RetryBrowseQuery(library_id) => {
            if !matches!(state.domains.ui.state.view, ViewState::Library)
                || state.domains.ui.state.scope != Scope::Library(library_id)
                || !super::destinations::browse_libraries(state)
                    .any(|library| library.id == library_id)
            {
                return DomainUpdateResult::task(Task::none());
            }
            DomainUpdateResult::task(
                super::super::library_ui::query_state::submit(state, false),
            )
        }
        UiShellMessage::RetryCollectionDefinition(collection_id) => {
            if !matches!(state.domains.ui.state.view, ViewState::CollectionDetail { collection_id: current } if current == collection_id)
                || !crate::common::messages::ContentTaskAuthority::capture(state).is_some_and(|authority| authority.is_current(state))
                || !collections::collections_tab(state).is_some_and(|tab| matches!(tab.detail_state(collection_id), crate::domains::ui::tabs::CollectionDetailLoadState::NotLoaded | crate::domains::ui::tabs::CollectionDetailLoadState::Error(_)))
            {
                return DomainUpdateResult::task(Task::none());
            }
            DomainUpdateResult::task(collections::start_collection_detail_load(
                state,
                collection_id,
            ))
        }
        UiShellMessage::NavigateHome => {
            super::super::home_rows::runtime::start_visit(state);
            // Clear navigation history when going home
            state.domains.ui.state.navigation_history.clear();

            // Reset UI state to library view
            state.domains.ui.state.view = ViewState::Library;

            // Reset theme colors to library defaults
            state
                .domains
                .ui
                .state
                .background_shader_state
                .reset_to_library_colors();

            // Update background shader depth regions for library view
            state
                .domains
                .ui
                .state
                .background_shader_state
                .update_depth_lines(
                    &state.domains.ui.state.view,
                    state.window_size.width,
                    state.window_size.height,
                    None, // Curated view has no specific library
                );

            // Delegate all scope change logic to SelectScope
            update_shell_ui(state, UiShellMessage::SelectScope(Scope::Home))
        }
        UiShellMessage::NavigateBack => {
            if state.domains.ui.state.collection_save.visible {
                return crate::domains::ui::collection_save::update(state, crate::domains::ui::collection_save::CollectionSaveMessage::Dismiss);
            }
            if state.domains.search.state.presentation.is_open() {
                if state.domains.search.state.tenfoot_keyboard.is_open() {
                    return super::search_keyboard::close(state);
                }
                if let Some(result) = super::search_keyboard::back_child(state)
                {
                    return result;
                }
                if matches!(
                    state.domains.ui.state.view,
                    ViewState::Search(
                        super::super::search_sessions::Route::History
                    )
                ) {
                    return super::super::search_sessions::back(state);
                }
                return search_surface::close(state);
            }
            if !state.interface_mode.is_tenfoot()
                && matches!(
                    state.domains.ui.state.view,
                    ViewState::UserSettings
                )
                && state.domains.settings.current_section
                    == crate::domains::settings::SettingsSection::Libraries
                && state.domains.library.state.library_form_data.is_some()
            {
                return crate::domains::library::update::update_library(
                    state,
                    crate::domains::library::messages::LibraryMessage::HideLibraryForm,
                );
            }
            if let Some(result) =
                super::return_point::return_from_collection(state)
            {
                return result;
            }
            if let Some(result) =
                crate::domains::ui::collection_save::return_from_collection(
                    state,
                )
            {
                return result;
            }
            if let Some(result) =
                crate::domains::ui::search_surface::return_from_detail(state)
            {
                return result;
            }
            // Navigate to the previous view in history
            let library_id =
                state.domains.ui.state.scope.lib_id().map(|id| id.to_uuid());

            match state.domains.ui.state.navigation_history.pop() {
                Some(ref previous_view) => {
                    let _current_view = state.domains.ui.state.view.clone();
                    if matches!(previous_view, _current_view) {
                        log::warn!(
                            "NavigateBack popped the same view as current: {:?}",
                            previous_view
                        );
                    }
                    state.domains.ui.state.view = previous_view.clone();

                    // Restore scroll state when returning to views
                    match &previous_view {
                        ViewState::Library => {
                            // Determine library context based on display mode
                            let library_id =
                                state.domains.ui.state.scope.lib_id();

                            // Restore scroll state through TabManager with ScrollPositionManager
                            let tab_id =
                                state.domains.ui.state.scope.to_tab_id();

                            // Use the scroll-aware tab switching which automatically restores position
                            let scaled_layout =
                                &state.domains.ui.state.scaled_layout;
                            state.tab_manager.set_active_tab_with_scroll(
                                tab_id,
                                &mut state.domains.ui.state.scroll_manager,
                                state.window_size.width,
                                scaled_layout,
                            );
                            state.tab_manager.set_active_sort(
                                state.domains.ui.state.sort_by,
                                state.domains.ui.state.sort_order,
                            );

                            state.tab_manager.refresh_active_tab();

                            // Explicitly restore scroll position after tab switch
                            let scroll_task = if tab_id == TabId::Collections {
                                collections::restore_collections_scroll(state)
                            } else if let Some(tab) =
                                state.tab_manager.get_tab(tab_id)
                            {
                                if let Some(grid_state) = tab.grid_state() {
                                    let scroll_position =
                                        grid_state.scroll_position;
                                    let scrollable_id =
                                        grid_state.scrollable_id.clone();
                                    log::debug!(
                                        "NavigateBack: Restoring scroll position {} for tab {:?}",
                                        scroll_position,
                                        tab_id
                                    );
                                    scroll_to::<DomainMessage>(
                                        scrollable_id,
                                        AbsoluteOffset {
                                            x: 0.0,
                                            y: scroll_position,
                                        },
                                    )
                                } else {
                                    Task::none()
                                }
                            } else {
                                Task::none()
                            };

                            log::debug!(
                                "NavigateBack: Restored tab state for library {:?}",
                                library_id
                            );

                            // Reset colors and update depth regions for library view
                            state
                                .domains
                                .ui
                                .state
                                .background_shader_state
                                .reset_to_view_colors(previous_view);

                            let library_id = state
                                .domains
                                .ui
                                .state
                                .scope
                                .lib_id()
                                .map(|id| id.to_uuid());

                            state
                                .domains
                                .ui
                                .state
                                .background_shader_state
                                .update_depth_lines(
                                    &state.domains.ui.state.view,
                                    state.window_size.width,
                                    state.window_size.height,
                                    library_id,
                                );

                            return DomainUpdateResult::task(Task::batch([scroll_task, crate::domains::ui::views::library_surface::restore_scroll(state),crate::domains::ui::views::tenfoot::prepare_library(state)]));
                        }
                        _ => {
                            // Desktop detail viewport restoration follows the background update.
                            log::debug!(
                                "Navigated back to view: {:?}",
                                previous_view
                            );
                        }
                    }

                    // Reset colors if returning to a non-detail view
                    state
                        .domains
                        .ui
                        .state
                        .background_shader_state
                        .reset_to_view_colors(previous_view);

                    // Update background shader depth regions for the restored view
                    state
                        .domains
                        .ui
                        .state
                        .background_shader_state
                        .update_depth_lines(
                            &state.domains.ui.state.view,
                            state.window_size.width,
                            state.window_size.height,
                            library_id,
                        );

                    if let Some(restored) =
                        super::return_point::restore_collection_child(state)
                    {
                        return restored;
                    }
                    DomainUpdateResult::task(
                        crate::domains::ui::update_handlers::scroll_updates::desktop_detail_scroll(state, false)
                            .map(DomainMessage::Ui),
                    )
                }
                _ => {
                    // D14: Back at a root other than Home goes Home on every
                    // form factor; at Home it does nothing on desktop.
                    if let Some(destination) = root_destination(state) {
                        use ferrex_presentation::navigation::{
                            BackAction, BackContext, BackSource, FormFactor,
                            back_action,
                        };
                        let form = if state.interface_mode.is_tenfoot() {
                            FormFactor::DesktopTenFoot
                        } else {
                            FormFactor::Desktop
                        };
                        match back_action(
                            form,
                            BackSource::System,
                            BackContext::default(),
                            false,
                            1,
                            destination,
                        ) {
                            BackAction::ReturnHome => {
                                return update_shell_ui(
                                    state,
                                    UiShellMessage::NavigateHome,
                                );
                            }
                            BackAction::StayOnSurface => {
                                return DomainUpdateResult::task(Task::none());
                            }
                            _ => {}
                        }
                    }
                    // No history - return to library view preserving current display mode
                    // This handles the case where a user plays a video directly from a library grid
                    // and then exits - we want to return to that library grid, not the home carousel
                    state.domains.ui.state.view = ViewState::Library;

                    // Preserve the current display mode and library context
                    let library_id = state.domains.ui.state.scope.lib_id();

                    log::debug!(
                        "NavigateBack with no history: preserving display mode {:?}",
                        state.domains.ui.state.scope
                    );

                    // Reset colors and update depth regions for library view
                    state
                        .domains
                        .ui
                        .state
                        .background_shader_state
                        .reset_to_library_colors();

                    let library_id = library_id.map(|id| id.to_uuid());

                    state
                        .domains
                        .ui
                        .state
                        .background_shader_state
                        .update_depth_lines(
                            &state.domains.ui.state.view,
                            state.window_size.width,
                            state.window_size.height,
                            library_id,
                        );

                    DomainUpdateResult::task(Task::none())
                }
            }
        }
        UiShellMessage::ApplySearchEdit { generation, edit } => {
            if generation != state.focus.input_generation()
                || edit.previous != state.domains.search.state.query
                || !state.domains.search.state.presentation.is_open()
            {
                return DomainUpdateResult::task(Task::none());
            }
            search_updates::update_search_query(state, edit.value)
        }
        UiShellMessage::UpdateSearchQuery(query) => {
            let mut result = search_updates::update_search_query(state, query);

            if !state.domains.search.state.presentation.is_open() {
                let open = search_surface::open_overlay(state, None);
                result.task = Task::batch([result.task, open.task]);
                result.events.extend(open.events);
            }

            result
        }
        UiShellMessage::ExecuteSearch => {
            // Forward directly to search domain
            DomainUpdateResult::task(Task::done(DomainMessage::Search(
                crate::domains::search::messages::SearchMessage::ExecuteSearch,
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        domains::{search::SearchPresentation, ui::types::ViewState},
        state::InterfaceMode,
    };
    use ferrex_core::player_prelude::{
        Library, LibraryId, LibraryType, MovieID,
    };
    use ferrex_model::MovieReferenceBatchSize;
    use uuid::Uuid;

    #[test]
    fn test_scope_to_tab_id() {
        assert_eq!(Scope::Home.to_tab_id(), TabId::Home);

        let lib_id = LibraryId(Uuid::new_v4());
        assert_eq!(Scope::Library(lib_id).to_tab_id(), TabId::Library(lib_id));
    }

    #[test]
    fn test_scope_equality() {
        // Test Home equality
        let home1 = Scope::Home;
        let home2 = Scope::Home;
        assert_eq!(home1, home2);

        // Test Library equality with same ID
        let lib_id = LibraryId(Uuid::new_v4());
        let library1 = Scope::Library(lib_id);
        let library2 = Scope::Library(lib_id);
        assert_eq!(library1, library2);

        // Test inequality with different IDs
        let lib_id2 = LibraryId(Uuid::new_v4());
        let library3 = Scope::Library(lib_id2);
        assert_ne!(library1, library3);

        // Test inequality between Home and Library
        assert_ne!(home1, library1);
    }

    #[test]
    fn test_scope_debug_format() {
        let home = Scope::Home;
        assert_eq!(format!("{:?}", home), "Home");

        let lib_id = LibraryId(Uuid::new_v4());
        let library = Scope::Library(lib_id);
        let debug_str = format!("{:?}", library);
        assert!(debug_str.starts_with("Library("));
        assert!(debug_str.contains(&lib_id.to_string()));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn collections_tab_leaves_channels_without_discarding_authoring_identity()
     {
        let mut state = State::new("http://127.0.0.1:9".to_string());
        state.domains.ui.state.scope = Scope::Collections;
        state.domains.ui.state.view = ViewState::Channels;
        let selected = Uuid::new_v4();
        let command = Uuid::new_v4();
        let generation = Uuid::new_v4();
        let channels = &mut state.domains.ui.state.channels;
        channels.selected = Some(selected);
        channels.save_command_id = Some(command);
        channels.draft_generation = generation;
        channels.preview_notice = Some("Save result unknown".into());

        let _ = update_shell_ui(
            &mut state,
            UiShellMessage::SelectScope(Scope::Collections),
        );

        assert!(matches!(state.domains.ui.state.view, ViewState::Library));
        assert_eq!(state.domains.ui.state.scope, Scope::Collections);
        assert_eq!(state.domains.ui.state.current_library_id, None);
        let channels = &state.domains.ui.state.channels;
        assert_eq!(channels.selected, Some(selected));
        assert_eq!(channels.save_command_id, Some(command));
        assert_eq!(channels.draft_generation, generation);
        assert_eq!(
            channels.preview_notice.as_deref(),
            Some("Save result unknown")
        );
    }

    fn test_library(id: LibraryId) -> Library {
        Library {
            id,
            name: "Runtime toggle library".to_string(),
            library_type: LibraryType::Movies,
            paths: Vec::new(),
            scan_interval_minutes: 60,
            last_scan: None,
            enabled: true,
            auto_scan: false,
            watch_for_changes: false,
            analyze_on_scan: false,
            max_retry_attempts: 3,
            movie_ref_batch_size: MovieReferenceBatchSize::default(),
            created_at: ferrex_model::chrono::Utc::now(),
            updated_at: ferrex_model::chrono::Utc::now(),
            media: None,
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn toggle_interface_mode_switches_between_desktop_and_tenfoot() {
        let mut state = State::new("http://localhost:3000".to_string());

        assert_eq!(state.interface_mode, InterfaceMode::Desktop);
        let result =
            update_shell_ui(&mut state, UiShellMessage::ToggleInterfaceMode);
        assert!(result.events.is_empty());
        assert_eq!(state.interface_mode, InterfaceMode::TenFoot);

        let result =
            update_shell_ui(&mut state, UiShellMessage::ToggleInterfaceMode);
        assert!(result.events.is_empty());
        assert_eq!(state.interface_mode, InterfaceMode::Desktop);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn toggle_interface_mode_preserves_session_state() {
        let library_id = LibraryId(Uuid::from_u128(42));
        let mut state = State::new_with_interface_mode(
            "http://localhost:3000".to_string(),
            InterfaceMode::Desktop,
        );
        state.is_authenticated = true;
        state.domains.auth.state.is_authenticated = true;
        state.loading = false;
        state.domains.library.state.libraries = vec![test_library(library_id)];
        state
            .tab_manager
            .set_libraries(&state.domains.library.state.libraries);
        assert!(state.tab_manager.set_active_tab(TabId::Library(library_id)));
        state.domains.ui.state.scope = Scope::Library(library_id);
        state.domains.ui.state.current_library_id = Some(library_id);
        state.domains.ui.state.view = ViewState::MovieDetail {
            movie_id: MovieID(Uuid::from_u128(7)),
            backdrop_handle: None,
        };
        state.domains.ui.state.navigation_history =
            vec![ViewState::Library, ViewState::UserSettings];
        state.domains.search.state.query = "space opera".to_string();
        state.domains.search.state.query = "space opera".to_string();
        state.domains.search.state.presentation = SearchPresentation::Overlay;
        state.domains.player.state.current_url =
            Some("https://ferrex.invalid/stream/movie.m3u8".parse().unwrap());
        state.domains.player.state.pending_resume_position = Some(123.0);
        state.domains.player.state.last_valid_position = 456.0;
        state.domains.player.state.last_valid_duration = 7_200.0;
        state.domains.player.state.controls = false;

        let view_before = format!("{:?}", state.domains.ui.state.view);
        let history_before = state
            .domains
            .ui
            .state
            .navigation_history
            .iter()
            .map(|view| format!("{view:?}"))
            .collect::<Vec<_>>();
        let library_count = state.domains.library.state.libraries.len();
        let active_tab = state.tab_manager.active_tab_id();
        let player_url = state.domains.player.state.current_url.clone();

        let result =
            update_shell_ui(&mut state, UiShellMessage::ToggleInterfaceMode);

        assert!(result.events.is_empty());
        assert_eq!(state.interface_mode, InterfaceMode::TenFoot);
        assert!(state.is_authenticated);
        assert!(state.domains.auth.state.is_authenticated);
        assert!(!state.loading);
        assert_eq!(state.domains.library.state.libraries.len(), library_count);
        assert_eq!(state.domains.ui.state.scope, Scope::Library(library_id));
        assert_eq!(state.domains.ui.state.current_library_id, Some(library_id));
        assert_eq!(state.tab_manager.active_tab_id(), active_tab);
        assert_eq!(format!("{:?}", state.domains.ui.state.view), view_before);
        assert_eq!(
            state
                .domains
                .ui
                .state
                .navigation_history
                .iter()
                .map(|view| format!("{view:?}"))
                .collect::<Vec<_>>(),
            history_before
        );
        assert_eq!(state.domains.search.state.query, "space opera");
        assert_eq!(state.domains.search.state.query, "space opera");
        assert_eq!(
            state.domains.search.state.presentation,
            SearchPresentation::Overlay
        );
        assert_eq!(state.domains.player.state.current_url, player_url);
        assert_eq!(
            state.domains.player.state.pending_resume_position,
            Some(123.0)
        );
        assert_eq!(state.domains.player.state.last_valid_position, 456.0);
        assert_eq!(state.domains.player.state.last_valid_duration, 7_200.0);
        assert!(!state.domains.player.state.controls);
    }
}

/// The destination whose root is shown, when the view is a root surface.
fn root_destination(
    state: &State,
) -> Option<ferrex_presentation::navigation::NavDestination> {
    use ferrex_presentation::navigation::NavDestination;
    match state.domains.ui.state.view {
        ViewState::Channels => Some(NavDestination::Channels),
        ViewState::Library => Some(match state.domains.ui.state.scope {
            Scope::Home => NavDestination::Home,
            Scope::Collections => NavDestination::Collections,
            Scope::BrowseAll | Scope::Library(_) => NavDestination::Libraries,
        }),
        _ => None,
    }
}
