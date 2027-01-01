use crate::{
    common::messages::{CrossDomainEvent, DomainMessage, DomainUpdateResult},
    domains::ui::{
        collections, search_surface,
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
use iced::Task;

use super::{Scope, UiShellMessage};

pub fn update_shell_ui(
    state: &mut State,
    message: UiShellMessage,
) -> DomainUpdateResult {
    if super::super::views::tenfoot::NATIVE_TV
        && matches!(
            message,
            UiShellMessage::ToggleInterfaceMode
                | UiShellMessage::OpenDesktopEditor(_)
                | UiShellMessage::ToggleFullscreen
        )
    {
        return DomainUpdateResult::task(Task::none());
    }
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
    let mut result = update_shell_ui_inner(state, message);
    // Legacy All is not a couch destination. Normalize only once the caller
    // actually returns to Library; a mode change must retain an open child.
    if state.interface_mode.is_tenfoot()
        && matches!(state.domains.ui.state.view, ViewState::Library)
        && state.domains.ui.state.scope == Scope::BrowseAll
        && !super::destinations::awaiting_choice(state)
    {
        let destination = super::destinations::browse_destination(state)
            .unwrap_or_else(|| {
                // Returning to a retired destination is automatic. Reserve
                // the dialog for an explicit attempt to browse below.
                let ui = &mut state.domains.ui.state;
                if ui.tenfoot_shell.notice.is_none() {
                    let warning =
                        super::super::feedback_ui::ToastNotification::warning(
                            "No libraries are available for this account.",
                        );
                    ui.toast_manager
                        .push(warning, std::time::Duration::from_secs(6));
                }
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
        if let Some(task) =
            super::super::home_rows::runtime::dismiss_row_info(state)
        {
            return DomainUpdateResult::task(task);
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
        UiShellMessage::OpenRemoteController => DomainUpdateResult::task(
            crate::remote::controller::open_from_header(state),
        ),
        UiShellMessage::PlayOn(item) => {
            let from = crate::domains::ui::views::detail::page::start_elsewhere(
                state, item,
            );
            DomainUpdateResult::task(
                crate::remote::controller::play_on_from_header(
                    state,
                    ferrex_remote_core::wire::Item {
                        id: *item.as_uuid(),
                        kind: ferrex_remote_core::wire::Kind::Video,
                    },
                    from,
                ),
            )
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
            let anchor = super::navigation::leaving(state);
            let mut result = super::destinations::select(state, destination);
            let root = super::navigation::current_root(state);
            result.task = Task::batch([
                result.task,
                super::navigation::select_destination(state, root, anchor),
                crate::domains::ui::views::tenfoot::prepare_library(state),
            ]);
            result
        }
        UiShellMessage::SelectScope(scope) => {
            let anchor = super::navigation::leaving(state);
            let mut result = super::destinations::select_scope(state, scope);
            let root = super::navigation::current_root(state);
            result.task = Task::batch([
                result.task,
                super::navigation::select_destination(state, root, anchor),
            ]);
            result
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
            // The app came back: a foreground with no suspend, for the
            // lifecycle (D6, D24). On a fresh grant its `Foregrounded` asks
            // only unresolved saves to check again; otherwise it verifies
            // access first. Iced retains the focused field and selection
            // across activation.
            crate::connection::step(
                state,
                ferrex_presentation::connection_lifecycle::ConnectionEvent::Resumed {
                    slept_us: 0,
                },
            )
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
            DomainUpdateResult::task(
                navigation_updates::handle_view_movie_details(state, movie_ref),
            )
        }
        UiShellMessage::ViewTvShow(series_id) => DomainUpdateResult::task(
            navigation_updates::handle_view_series(state, series_id),
        ),
        UiShellMessage::ViewSeason(series_id, season_id) => {
            DomainUpdateResult::task(navigation_updates::handle_view_season(
                state, series_id, season_id,
            ))
        }
        UiShellMessage::ViewEpisode(episode_id) => DomainUpdateResult::task(
            navigation_updates::handle_view_episode(state, episode_id),
        ),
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
                    .any(|library| library.indexed && library.id == library_id)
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
            let navigated = super::navigation::home(state);
            let mut result = draw_home(state);
            result.task = Task::batch([navigated, result.task]);
            result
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
            if let Some(back) =
                super::super::connections::credits::back_to_cover(state)
            {
                return super::super::connections::update(state, back);
            }
            // Rust decides where Back lands (D14, S10); the host maps the
            // frame it restores onto its own scroll and focus state.
            let home = state.domains.ui.state.navigation.view().system_back
                == ferrex_presentation::navigation::BackAction::ReturnHome;
            let navigated = super::navigation::back(
                state,
                ferrex_presentation::navigation::BackSource::System,
            );
            if home {
                let mut result = draw_home(state);
                result.task = Task::batch([navigated, result.task]);
                return result;
            }
            DomainUpdateResult::task(navigated)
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
            let sessions = &state.domains.ui.state.search_sessions;
            DomainUpdateResult::task(Task::done(
                crate::domains::ui::search_sessions::bind(
                    sessions.active,
                    DomainMessage::Search(
                        crate::domains::search::SearchMessage::ExecuteSearch,
                    ),
                ),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        domains::{
            search::SearchPresentation,
            ui::{tabs::TabId, types::ViewState},
        },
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
        drop(super::super::navigation::open(
            &mut state,
            ViewState::UserSettings,
            None,
        ));
        drop(super::super::navigation::open(
            &mut state,
            ViewState::MovieDetail {
                movie_id: MovieID(Uuid::from_u128(7)),
            },
            None,
        ));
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
        let frames_before =
            format!("{:?}", state.domains.ui.state.navigation.view());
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
            format!("{:?}", state.domains.ui.state.navigation.view()),
            frames_before
        );
        assert_eq!(state.domains.ui.state.navigation.depth(), 3);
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

/// Draw Home's root after the controller returned there.
fn draw_home(state: &mut State) -> DomainUpdateResult {
    super::super::home_rows::runtime::start_visit(state);
    state.domains.ui.state.view = ViewState::Library;
    let ui = &mut state.domains.ui.state;
    ui.background_shader_state.reset_to_library_colors();
    ui.background_shader_state.update_depth_lines(
        &ui.view,
        state.window_size.width,
        state.window_size.height,
        None,
    );
    super::destinations::select_scope(state, Scope::Home)
}
