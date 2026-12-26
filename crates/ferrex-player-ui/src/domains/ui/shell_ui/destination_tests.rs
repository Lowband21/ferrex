//! Production destination sequences; no network, renderer or playback engine.
use std::sync::Arc;

use ferrex_core::player_prelude::{LibraryId, MovieID};
use ferrex_player_api::{services::api::ApiService, testing::TestApiService};
use ferrex_player_auth::{AuthenticationFlow, types::AuthenticationMode};
use futures::StreamExt;
use uuid::Uuid;

use super::{Destination, Scope, UiShellMessage, update_shell_ui};
use crate::{
    common::messages::{CrossDomainEvent, DomainMessage},
    domains::{
        player::{messages::PlayerMessage, update::update_player},
        ui::{
            channels::{self, ChannelsMessage},
            playback_ui::{PlaybackMessage, origin, update_playback_ui},
            tabs::TabId,
            types::ViewState,
        },
    },
    infra::api_types::LibraryType,
    state::State,
};

async fn fixture() -> State {
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    let user = api.fetch_current_user().await.unwrap();
    let mut state = State::new("http://127.0.0.1:9".into());
    state.api_service = api.clone();
    state.domains.media.state.api_service = Some(api);
    state.is_authenticated = true;
    state.domains.auth.state.is_authenticated = true;
    state.domains.auth.state.auth_flow = AuthenticationFlow::Authenticated {
        user,
        mode: AuthenticationMode::Online,
    };
    crate::connection::testing::bind(&mut state);
    state.domains.ui.state.channels.server_url = Some(state.server_url.clone());
    state.domains.ui.state.channels.epoch = Uuid::new_v4();
    state
}

#[tokio::test]
async fn completion_mode_from_all_keeps_open_children_then_selects_a_permitted_library_on_back()
 {
    use crate::domains::search::types::SearchPresentation;
    use ferrex_core::domain::content_access::ContentAccessSnapshot;
    use ferrex_core::player_prelude::UserScale;
    for view in [
        ViewState::MovieDetail {
            movie_id: MovieID(Uuid::new_v4()),
        },
        ViewState::UserSettings,
        ViewState::Console,
        ViewState::Search(crate::domains::ui::search_sessions::Route::Results(
            Uuid::new_v4(),
        )),
    ] {
        let mut state = fixture().await;
        state.interface_mode = crate::state::InterfaceMode::Desktop;
        let libraries = state.api_service.fetch_libraries().await.unwrap();
        let library = libraries[0].id;
        state.domains.library.state.libraries = libraries;
        state
            .tab_manager
            .set_libraries(&state.domains.library.state.libraries);
        let now = chrono::Utc::now();
        state.content_access =
            Some(ferrex_player_api::testing::stubs::api::access_receipt(
                ContentAccessSnapshot {
                    account_id:
                        crate::common::messages::ContentTaskAuthority::capture(
                            &state,
                        )
                        .unwrap()
                        .account_id,
                    server_id: Uuid::new_v4(),
                    policy_revision: 1,
                    corpus_revision: 1,
                    permitted_library_ids: vec![library],
                    verified_at: now,
                    expires_at: now + chrono::Duration::hours(1),
                },
            ));
        state.domains.ui.state.scope = Scope::BrowseAll;
        state.domains.ui.state.current_library_id = None;
        state.domains.ui.state.view = view.clone();
        let current = state.domains.ui.state.view.clone();
        crate::domains::ui::shell_ui::navigation::stack(
            &mut state,
            &[ViewState::Library, current],
        );
        state.domains.search.state.query = "Retained unsent intent".into();
        state.domains.search.state.generation = 49;
        state.domains.settings.preferences.user_scale = UserScale::Custom(1.7);
        state.domains.player.state.pending_resume_position = Some(123.0);
        drop(update_shell_ui(
            &mut state,
            UiShellMessage::ToggleInterfaceMode,
        ));
        assert_eq!(
            format!("{:?}", state.domains.ui.state.view),
            format!("{view:?}")
        );
        assert_eq!((state.domains.ui.state.navigation.depth() as usize - 1), 1);
        assert_eq!(state.domains.ui.state.scope, Scope::BrowseAll);
        assert_eq!(state.domains.search.state.query, "Retained unsent intent");
        assert_eq!(state.domains.search.state.generation, 49);
        assert_eq!(
            state.domains.settings.preferences.user_scale,
            UserScale::Custom(1.7)
        );
        assert_eq!(
            state.domains.player.state.pending_resume_position,
            Some(123.0)
        );
        if matches!(view, ViewState::UserSettings) {
            state.domains.search.state.presentation =
                SearchPresentation::Hidden;
            drop(update_shell_ui(&mut state, UiShellMessage::NavigateBack));
            assert!(matches!(state.domains.ui.state.view, ViewState::Library));
            assert_eq!(state.domains.ui.state.scope, Scope::Library(library));
            assert_eq!(
                state.domains.ui.state.current_library_id,
                Some(library)
            );
        }
    }
}

#[tokio::test]
async fn completion_playback_shell_uses_player_owner_before_header_and_keeps_save_modal_first()
 {
    use super::tenfoot::{self, HeaderTarget, Message};
    use crate::common::focus::SpatialAction;
    let mut state = fixture().await;
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    state.domains.ui.state.view = ViewState::Player;
    state.domains.ui.state.tenfoot_shell.header_focus =
        Some(HeaderTarget::Home);
    let result =
        tenfoot::update(&mut state, Message::Input(SpatialAction::Back));
    let mut output = vec![];
    if let Some(mut stream) = iced_runtime::task::into_stream(result.task) {
        while let Some(iced_runtime::Action::Output(message)) =
            stream.next().await
        {
            output.push(message);
        }
    }
    assert!(output.iter().any(|message| matches!(
        message,
        DomainMessage::Player(PlayerMessage::NavigateBack)
    )));
    state.domains.ui.state.collection_save.visible = true;
    drop(tenfoot::update(
        &mut state,
        Message::Input(SpatialAction::Back),
    ));
    assert!(!state.domains.ui.state.collection_save.visible);
    assert!(matches!(state.domains.ui.state.view, ViewState::Player));
}

#[tokio::test]
async fn completion_detail_account_and_desktop_editor_back_restore_native_scroll_without_reverting_scale()
 {
    use super::tenfoot::EditorTarget;
    use crate::domains::settings::state::SettingsSection;
    use ferrex_core::player_prelude::UserScale;
    let mut state = fixture().await;
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    let movie = MovieID(Uuid::new_v4());
    state.domains.ui.state.view = ViewState::MovieDetail { movie_id: movie };
    state.domains.ui.state.tenfoot_detail.scroll_y = 317.0;
    state.domains.ui.state.tenfoot_detail.viewport_height = 761.0;
    let id = state.domains.ui.state.tenfoot_detail.scrollable_id.clone();
    drop(update_shell_ui(&mut state, UiShellMessage::OpenAccount));
    assert!(matches!(
        state.domains.ui.state.view,
        ViewState::UserSettings
    ));
    state.domains.ui.state.tenfoot_shell.settings.scroll_y = 901.0;
    state.domains.settings.preferences.user_scale = UserScale::Custom(1.5);
    let result = update_shell_ui(&mut state, UiShellMessage::NavigateBack);
    assert!(
        matches!(state.domains.ui.state.view, ViewState::MovieDetail { movie_id, .. } if movie_id == movie)
    );
    assert_eq!(state.domains.ui.state.tenfoot_detail.scrollable_id, id);
    assert_eq!(state.domains.ui.state.tenfoot_detail.scroll_y, 317.0);
    assert_eq!(
        state.domains.settings.preferences.user_scale,
        UserScale::Custom(1.5)
    );
    let mut widgets = 0;
    if let Some(mut stream) = iced_runtime::task::into_stream(result.task) {
        while let Some(action) = stream.next().await {
            if matches!(action, iced_runtime::Action::Widget(_)) {
                widgets += 1;
            }
        }
    }
    assert!(
        widgets > 0,
        "return must restore the actual native scroll widget, not only its presentation number"
    );
    drop(update_shell_ui(
        &mut state,
        UiShellMessage::OpenDesktopEditor(EditorTarget::Settings(
            SettingsSection::Playback,
        )),
    ));
    assert!(super::tenfoot::editor_active(&state));
    state.domains.settings.preferences.user_scale = UserScale::Custom(1.7);
    drop(update_shell_ui(
        &mut state,
        UiShellMessage::ReturnFromDesktopEditor,
    ));
    assert_eq!(
        state.domains.ui.state.tenfoot_detail.scrollable_id, id,
        "the existing editor owner must retain its original native scroll target"
    );
    assert_eq!(state.domains.ui.state.tenfoot_detail.scroll_y, 317.0);
    assert_eq!(
        state.domains.settings.preferences.user_scale,
        UserScale::Custom(1.7)
    );
}

#[tokio::test]
async fn completion_nested_detail_back_restores_each_presentation_and_rejects_changed_authority()
 {
    use super::tenfoot;
    use ferrex_core::player_prelude::{EpisodeID, SeasonID, SeriesID};
    let mut state = fixture().await;
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    let series = SeriesID(Uuid::new_v4());
    let season = SeasonID(Uuid::new_v4());
    let episode = EpisodeID(Uuid::new_v4());
    let a = ViewState::SeriesDetail { series_id: series };
    let b = ViewState::SeasonDetail {
        series_id: series,
        season_id: season,
    };
    use crate::domains::ui::shell_ui::navigation;
    // Admission/hydration belongs to the existing metadata owner; the opens
    // go through the navigation host the openers use.
    navigation::stack(&mut state, &[ViewState::Library, a.clone()]);
    state.domains.ui.state.tenfoot_detail.scroll_y = 317.0;
    state.domains.ui.state.tenfoot_detail.viewport_height = 761.0;
    let a_scene = tenfoot::detail_scene(&a);
    drop(navigation::open(&mut state, b.clone(), None));
    assert_eq!(state.domains.ui.state.tenfoot_detail.scroll_y, 0.0);
    state.domains.ui.state.tenfoot_detail.scroll_y = 619.0;
    drop(navigation::open(
        &mut state,
        ViewState::EpisodeDetail {
            episode_id: episode,
        },
        None,
    ));
    state.domains.search.state.query = "Current unsent intent".into();
    state.domains.player.state.pending_resume_position = Some(83.0);
    drop(update_shell_ui(&mut state, UiShellMessage::NavigateBack));
    assert_eq!(
        tenfoot::detail_scene(&state.domains.ui.state.view),
        tenfoot::detail_scene(&b)
    );
    assert_eq!(state.domains.ui.state.tenfoot_detail.scroll_y, 619.0);
    drop(update_shell_ui(&mut state, UiShellMessage::NavigateBack));
    assert_eq!(tenfoot::detail_scene(&state.domains.ui.state.view), a_scene);
    assert_eq!(state.domains.ui.state.tenfoot_detail.scroll_y, 317.0);
    assert_eq!(state.domains.ui.state.tenfoot_detail.viewport_height, 761.0);
    assert_eq!(state.domains.search.state.query, "Current unsent intent");
    assert_eq!(
        state.domains.player.state.pending_resume_position,
        Some(83.0)
    );
    // A new session of the same account keeps each visit's anchor (the
    // navigation controller's identity-only return validity).
    drop(navigation::open(&mut state, b, None));
    state.api_service = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    drop(navigation::synchronize(&mut state));
    drop(update_shell_ui(&mut state, UiShellMessage::NavigateBack));
    assert_eq!(tenfoot::detail_scene(&state.domains.ui.state.view), a_scene);
    assert_eq!(state.domains.ui.state.tenfoot_detail.scroll_y, 317.0);
}

#[tokio::test]
async fn tenfoot_routes_do_not_collapse_settings_and_the_console_into_home() {
    use crate::domains::ui::views::tenfoot::{self, Route};
    let mut state = fixture().await;
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    for (view, expected) in [
        (ViewState::UserSettings, Route::Settings),
        (ViewState::Console, Route::Settings),
        (ViewState::Channels, Route::Channels),
    ] {
        state.domains.ui.state.view = view;
        assert_eq!(tenfoot::route(&state), Some(expected));
        assert!(!tenfoot::is_home(&state));
    }
}

#[tokio::test]
async fn the_console_opens_from_the_couch_for_whoever_looks_after_the_server() {
    use super::tenfoot::{EditorTarget, editor_active};
    use ferrex_core::domain::users::rbac::{UserPermissions, permissions};
    let mut state = fixture().await;
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    super::navigation::stack(
        &mut state,
        &[ViewState::Library, ViewState::UserSettings],
    );
    let open = || UiShellMessage::OpenDesktopEditor(EditorTarget::Console);
    drop(update_shell_ui(&mut state, open()));
    assert!(!editor_active(&state));
    assert!(matches!(
        state.domains.ui.state.view,
        ViewState::UserSettings
    ));

    let scan = permissions::LIBRARIES_SCAN.to_owned();
    state.domains.auth.state.user_permissions = Some(UserPermissions {
        user_id: Uuid::new_v4(),
        roles: vec![],
        permissions: [(scan, true)].into(),
        permission_details: None,
    });
    drop(update_shell_ui(&mut state, open()));
    assert!(!state.interface_mode.is_tenfoot());
    assert!(matches!(state.domains.ui.state.view, ViewState::Console));
    drop(update_shell_ui(
        &mut state,
        UiShellMessage::ReturnFromDesktopEditor,
    ));
    assert!(state.interface_mode.is_tenfoot());
    assert!(matches!(
        state.domains.ui.state.view,
        ViewState::UserSettings
    ));
}

#[tokio::test]
async fn desktop_editor_return_keeps_current_search_draft_and_controller_state()
{
    use super::tenfoot::{EditorTarget, editor_active};
    let mut state = fixture().await;
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    state.domains.search.state.query = "original draft".into();
    let scale = state.domains.ui.state.size_provider.scale;
    let _ = update_shell_ui(
        &mut state,
        UiShellMessage::OpenDesktopEditor(EditorTarget::Settings(
            crate::domains::settings::state::SettingsSection::Display,
        )),
    );
    assert!(editor_active(&state));
    assert_eq!(state.interface_mode, crate::state::InterfaceMode::Desktop);
    state.domains.search.state.query = "edited during Desktop mode".into();
    state.domains.ui.state.channels.runtime_notice =
        Some("current runtime".into());
    let _ =
        update_shell_ui(&mut state, UiShellMessage::ReturnFromDesktopEditor);
    assert_eq!(state.interface_mode, crate::state::InterfaceMode::TenFoot);
    assert!(matches!(state.domains.ui.state.view, ViewState::Library));
    assert_eq!(
        state.domains.search.state.query,
        "edited during Desktop mode"
    );
    assert_eq!(
        state.domains.ui.state.channels.runtime_notice.as_deref(),
        Some("current runtime")
    );
    assert_eq!(state.domains.ui.state.size_provider.scale, scale);
    assert!(!editor_active(&state));
}

#[tokio::test]
async fn editor_return_rejects_previous_account_and_back_hides_keyboard_first()
{
    use super::tenfoot::EditorTarget;
    let mut state = fixture().await;
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    state.domains.ui.state.view = ViewState::Channels;
    // The top-level update binds the authority after every message.
    drop(super::navigation::synchronize(&mut state));
    let _ = update_shell_ui(
        &mut state,
        UiShellMessage::OpenDesktopEditor(EditorTarget::Settings(
            crate::domains::settings::state::SettingsSection::Display,
        )),
    );
    state.server_url = "http://replacement-server.invalid".into();
    // Another server is another session of the lifecycle (D6).
    crate::connection::testing::bind(&mut state);
    drop(super::navigation::synchronize(&mut state));
    let _ =
        update_shell_ui(&mut state, UiShellMessage::ReturnFromDesktopEditor);
    assert!(matches!(state.domains.ui.state.view, ViewState::Library));
    assert_eq!(state.domains.ui.state.scope, Scope::Home);
    state.domains.search.state.presentation =
        crate::domains::search::types::SearchPresentation::Overlay;
    state.domains.search.state.tenfoot_keyboard.open();
    let _ = update_shell_ui(&mut state, UiShellMessage::NavigateBack);
    assert!(!state.domains.search.state.tenfoot_keyboard.is_open());
    assert!(state.domains.search.state.presentation.is_open());
}

#[tokio::test]
async fn browse_compatibility_destination_retains_concrete_choice_and_permission_fallback()
 {
    use ferrex_core::player_prelude::Library;
    use ferrex_model::LibraryLikeMut;
    let mut state = fixture().await;
    let movies = Library::new("Movies".into(), LibraryType::Movies, vec![]);
    let series = Library::new("Series".into(), LibraryType::Series, vec![]);
    let hidden =
        Library::new("Other account".into(), LibraryType::Movies, vec![]);
    for library in [&movies, &series, &hidden] {
        state
            .tab_manager
            .register_library(library.id, library.library_type);
    }
    state.domains.library.state.libraries =
        vec![hidden.clone(), movies.clone(), series.clone()];
    let account_id =
        crate::common::messages::ContentTaskAuthority::capture(&state)
            .unwrap()
            .account_id;
    let now = chrono::Utc::now();
    state.content_access =
        Some(ferrex_player_api::testing::stubs::api::access_receipt(
            ferrex_core::domain::content_access::ContentAccessSnapshot {
                account_id,
                server_id: Uuid::new_v4(),
                policy_revision: 1,
                corpus_revision: 1,
                permitted_library_ids: vec![movies.id, series.id],
                verified_at: now,
                expires_at: now + chrono::Duration::hours(1),
            },
        ));
    let visible = super::destinations::browse_libraries(&state)
        .map(|library| library.id)
        .collect::<Vec<_>>();
    assert_eq!(visible, vec![movies.id, series.id]);
    let _ = update_shell_ui(
        &mut state,
        UiShellMessage::SelectDestination(Destination::BrowseAll),
    );
    assert_eq!(state.domains.ui.state.scope, Scope::Library(movies.id));
    let _ = update_shell_ui(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Browse(series.id)),
    );
    let _ = crate::domains::ui::library_ui::update_library_ui(
        &mut state,
        crate::domains::ui::library_ui::LibraryUiMessage::SetFilterDecade(
            ferrex_core::player_prelude::UiDecade::Y1990s,
        ),
    );
    let _ = update_shell_ui(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Home),
    );
    assert_eq!(
        super::destinations::browse_destination(&state),
        Some(Destination::Browse(series.id))
    );
    let _ = update_shell_ui(
        &mut state,
        UiShellMessage::SelectDestination(Destination::BrowseAll),
    );
    assert_eq!(state.tab_manager.active_tab_id(), TabId::Library(series.id));
    assert_eq!(
        state.domains.ui.state.selected_decade,
        Some(ferrex_core::player_prelude::UiDecade::Y1990s)
    );
    ferrex_player_api::testing::stubs::api::edit_receipt(
        state.content_access.as_mut().unwrap(),
        |a| a.permitted_library_ids = vec![movies.id],
    );
    let _ = update_shell_ui(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Home),
    );
    let _ = update_shell_ui(
        &mut state,
        UiShellMessage::SelectDestination(Destination::BrowseAll),
    );
    assert_eq!(state.domains.ui.state.scope, Scope::Library(movies.id));
    let _ = update_shell_ui(
        &mut state,
        UiShellMessage::SelectScope(Scope::BrowseAll),
    );
    assert_eq!(
        state.domains.ui.state.scope,
        Scope::BrowseAll,
        "explicit internal All routing stays available"
    );
    let _ = update_shell_ui(
        &mut state,
        UiShellMessage::SelectDestination(Destination::BrowseAll),
    );
    assert_eq!(state.domains.ui.state.scope, Scope::Library(movies.id));
    crate::common::messages::cross_domain::clear_cached_content(&mut state);
    assert!(super::destinations::browse_destination(&state).is_none());
}

#[tokio::test]
async fn retained_library_selection_from_detail_runs_once_and_drops_stale_frames()
 {
    let mut state = fixture().await;
    let library = LibraryId(Uuid::new_v4());
    state
        .tab_manager
        .register_library(library, LibraryType::Movies);
    let _ = update_shell_ui(
        &mut state,
        UiShellMessage::SelectScope(Scope::Library(library)),
    );
    state.domains.ui.state.view = ViewState::MovieDetail {
        movie_id: MovieID(Uuid::new_v4()),
    };
    let current = state.domains.ui.state.view.clone();
    crate::domains::ui::shell_ui::navigation::stack(
        &mut state,
        &[ViewState::Library, current],
    );
    let selected = update_shell_ui(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Browse(library)),
    );
    assert!(matches!(state.domains.ui.state.view, ViewState::Library));
    assert_eq!(state.tab_manager.active_tab_id(), TabId::Library(library));
    assert_eq!(state.domains.ui.state.current_library_id, Some(library));
    // D14: the destination change drops the frames above its root.
    assert!(state.domains.ui.state.navigation.depth() == 1);
    assert_eq!(selected.events.iter().filter(|event| matches!(event, CrossDomainEvent::LibrarySelected(id) if *id == library)).count(), 1);
    let repeated = update_shell_ui(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Browse(library)),
    );
    assert!(repeated.events.is_empty());
    assert_eq!(repeated.task.units(), 0);
}

#[tokio::test]
async fn channels_and_collections_keep_authoring_identity_and_reject_stale_open()
 {
    let mut state = fixture().await;
    let _ = update_shell_ui(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Collections),
    );
    let selected = Uuid::new_v4();
    let command = Uuid::new_v4();
    let generation = Uuid::new_v4();
    let channels = &mut state.domains.ui.state.channels;
    channels.selected = Some(selected);
    channels.save_command_id = Some(command);
    channels.draft_generation = generation;
    channels.archive_request = Some(Uuid::new_v4());
    channels.busy = true;
    // Legacy Open must use the same shell commit without starting a competing read.
    let opened = channels::update(&mut state, ChannelsMessage::Open);
    assert!(matches!(state.domains.ui.state.view, ViewState::Channels));
    assert_eq!(opened.task.units(), 0);
    assert!(state.domains.ui.state.channels.refresh_request.is_none());
    assert_eq!(state.tab_manager.active_tab_id(), TabId::Collections);
    let _ = update_shell_ui(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Collections),
    );
    assert!(matches!(state.domains.ui.state.view, ViewState::Library));
    assert_eq!(state.domains.ui.state.scope, Scope::Collections);
    assert_eq!(state.domains.ui.state.channels.selected, Some(selected));
    assert_eq!(
        state.domains.ui.state.channels.save_command_id,
        Some(command)
    );
    assert_eq!(state.domains.ui.state.channels.draft_generation, generation);
    assert!(state.domains.ui.state.channels.busy);
    let rejected = channels::update(
        &mut state,
        ChannelsMessage::Scoped(
            Uuid::new_v4(),
            Box::new(ChannelsMessage::Open),
        ),
    );
    assert_eq!(rejected.task.units(), 0);
    assert!(matches!(state.domains.ui.state.view, ViewState::Library));
}

#[tokio::test]
async fn channels_selection_fences_pending_playback_and_queued_terminals() {
    for legacy_open in [false, true] {
        let mut state = fixture().await;
        let current = state.domains.ui.state.view.clone();
        crate::domains::ui::shell_ui::navigation::stack(
            &mut state,
            &[ViewState::Library, ViewState::UserSettings, current],
        );
        origin::capture(&mut state);
        let launch =
            state.domains.player.state.begin_playback_attempt().unwrap();
        state.domains.player.state.pending_source_attempt = Some(launch);
        state.domains.player.state.is_resolving_stream_url = true;
        state.domains.media.state.pending_resume_position = Some(123.0);
        state.domains.ui.state.view = ViewState::LoadingVideo {
            url: "fixture".into(),
        };
        // Keep activation local and verify a pending authoring operation survives navigation.
        let archive = Uuid::new_v4();
        state.domains.ui.state.channels.archive_request = Some(archive);
        let result = if legacy_open {
            channels::update(&mut state, ChannelsMessage::Open)
        } else {
            update_shell_ui(
                &mut state,
                UiShellMessage::SelectDestination(Destination::Channels),
            )
        };
        let cancelled = state.domains.player.state.playback_attempt;
        assert!(cancelled > launch);
        assert!(!state.domains.ui.state.navigation.playing());
        assert_eq!(state.domains.player.state.pending_source_attempt, None);
        assert!(!state.domains.player.state.is_resolving_stream_url);
        assert_eq!(state.domains.media.state.pending_resume_position, None);
        assert!(matches!(state.domains.ui.state.view, ViewState::Channels));
        assert_eq!(
            state.domains.ui.state.channels.archive_request,
            Some(archive)
        );
        // Execute the queued reset; it must not navigate away from the explicit destination.
        let mut outputs = iced_runtime::task::into_stream(result.task).unwrap();
        let mut resets = 0;
        while let Some(action) = outputs.next().await {
            if let iced_runtime::Action::Output(DomainMessage::Player(
                PlayerMessage::ResetAttempt(attempt),
            )) = action
            {
                assert_eq!(attempt, cancelled);
                let _ = update_player(
                    &mut state,
                    PlayerMessage::ResetAttempt(attempt),
                );
                resets += 1;
            }
        }
        assert_eq!(resets, 1);
        for home in [false, true] {
            let late = update_playback_ui(
                &mut state,
                PlaybackMessage::NavigateAfterPlayback {
                    attempt: launch,
                    home,
                },
            );
            assert!(late.events.is_empty());
            assert_eq!(late.task.units(), 0);
            assert!(matches!(state.domains.ui.state.view, ViewState::Channels));
        }
        // D14: the explicit destination dropped the frames above its root,
        // and no late terminal restored one.
        assert!(state.domains.ui.state.navigation.depth() == 1);
    }
}

#[tokio::test]
async fn library_query_drafts_submissions_and_scroll_survive_cross_library_return()
 {
    use crate::domains::ui::{
        library_ui::{LibraryUiMessage as L, query_state, update_library_ui},
        scroll_manager::ScrollState,
        tabs::TabState,
    };
    use ferrex_core::player_prelude::{SortBy, UiDecade};
    let mut state = fixture().await;
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    state.api_service = api.clone();
    let a = LibraryId::new();
    let b = LibraryId::new();
    let ferrex_player_auth::AuthenticationFlow::Authenticated { user, .. } =
        &state.domains.auth.state.auth_flow
    else {
        panic!()
    };
    let now = chrono::Utc::now();
    state.content_access =
        Some(ferrex_player_api::testing::stubs::api::access_receipt(
            ferrex_core::domain::content_access::ContentAccessSnapshot {
                account_id: user.id,
                server_id: Uuid::new_v4(),
                policy_revision: 1,
                corpus_revision: 1,
                permitted_library_ids: vec![a, b],
                verified_at: now,
                expires_at: now + chrono::Duration::hours(1),
            },
        ));
    state.tab_manager.register_library(a, LibraryType::Movies);
    state.tab_manager.register_library(b, LibraryType::Series);
    let _ = update_shell_ui(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Browse(a)),
    );
    let _ = update_library_ui(&mut state, L::ToggleSortOrder);
    let _ = update_library_ui(&mut state, L::SetFilterDecade(UiDecade::Y1980s));
    let a_task = update_library_ui(&mut state, L::ApplyFilters).task;
    // Keep a different unsubmitted draft alongside the 1980s applied spec.
    let _ = update_library_ui(&mut state, L::SetFilterDecade(UiDecade::Y1990s));
    if let TabState::Library(tab) = state.tab_manager.get_active_tab() {
        tab.grid_state.total_items = 100;
        tab.grid_state.scroll_position = 315.0;
    }
    state
        .domains
        .ui
        .state
        .scroll_manager
        .save_tab_scroll(&TabId::Library(a), ScrollState::from_position(315.0));
    let _ = update_shell_ui(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Browse(b)),
    );
    assert!(state.domains.ui.state.selected_decade.is_none());
    assert_eq!(
        state.domains.ui.state.sort_order,
        ferrex_core::player_prelude::SortOrder::Ascending
    );
    let _ = update_library_ui(&mut state, L::SetFilterDecade(UiDecade::Y2000s));
    let b_task = update_library_ui(&mut state, L::ApplyFilters).task;
    state.domains.search.state.query = "must not narrow Browse".into();
    // Poll real API tasks after switching. Their responses and specs remain library-specific.
    for task in [b_task, a_task] {
        let mut stream = iced_runtime::task::into_stream(task).unwrap();
        while let Some(action) = stream.next().await {
            if let iced_runtime::Action::Output(
                DomainMessage::ContentScoped { authority, message },
            ) = action
            {
                assert!(authority.is_current(&state));
                if let DomainMessage::Ui(
                    crate::domains::ui::messages::UiMessage::Library(message),
                ) = *message
                {
                    let _ = update_library_ui(&mut state, message);
                }
            }
        }
    }
    assert_eq!(
        state.domains.ui.state.selected_decade,
        Some(UiDecade::Y2000s)
    );
    let _ = update_shell_ui(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Home),
    );
    let _ = update_shell_ui(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Browse(a)),
    );
    assert_eq!(state.domains.ui.state.sort_by, SortBy::Title);
    assert_eq!(
        state.domains.ui.state.sort_order,
        ferrex_core::player_prelude::SortOrder::Descending
    );
    assert_eq!(
        state.domains.ui.state.selected_decade,
        Some(UiDecade::Y1990s)
    );
    let TabState::Library(tab) = state.tab_manager.active_tab() else {
        panic!()
    };
    assert_eq!(tab.grid_state.scroll_position, 315.0);
    assert_eq!(
        tab.query.submitted.as_ref().unwrap().year_range,
        Some(ferrex_core::api::types::ScalarRange::new(1980, 1989))
    );
    let repeated = update_shell_ui(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Browse(a)),
    );
    assert_eq!(repeated.task.units(), 0);
    // Simulate the reapply flag raised by a successful repository refresh.
    if let TabState::Library(tab) = state.tab_manager.get_active_tab() {
        tab.query.needs_reapply = true;
    }
    let task = query_state::reapply(&mut state, a);
    let mut stream = iced_runtime::task::into_stream(task).unwrap();
    while stream.next().await.is_some() {}
    let requests = api.filtered_indices_requests();
    let (id, spec) = requests.last().unwrap();
    assert_eq!(*id, a.to_uuid());
    assert_eq!(
        spec.year_range,
        Some(ferrex_core::api::types::ScalarRange::new(1980, 1989))
    );
    assert!(requests.iter().all(|(_, spec)| spec.search.is_none()));
    assert_eq!(state.domains.search.state.query, "must not narrow Browse");
}

#[tokio::test]
async fn remote_activation_ignores_key_repeat_and_events_from_other_windows() {
    use super::tenfoot::{HeaderTarget, Message};
    use crate::domains::ui::windows::WindowKind;
    let mut state = fixture().await;
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    let main = iced::window::Id::unique();
    state.windows.set(WindowKind::Main, main);
    state.domains.ui.state.tenfoot_shell.header_focus =
        Some(HeaderTarget::Channels);
    for (window, repeat) in [(iced::window::Id::unique(), false), (main, true)]
    {
        let _ = update_shell_ui(
            &mut state,
            UiShellMessage::TenFoot(Message::WindowInput {
                window,
                action: crate::common::focus::SpatialAction::Activate,
                repeat,
            }),
        );
        assert!(matches!(state.domains.ui.state.view, ViewState::Library));
    }
    let _ = update_shell_ui(
        &mut state,
        UiShellMessage::TenFoot(Message::WindowInput {
            window: main,
            action: crate::common::focus::SpatialAction::Activate,
            repeat: false,
        }),
    );
    assert!(matches!(state.domains.ui.state.view, ViewState::Channels));
}

#[tokio::test]
async fn back_dismisses_search_before_consuming_a_captured_playback_return() {
    let mut state = fixture().await;
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    origin::capture(&mut state);
    assert!(state.domains.ui.state.navigation.playing());
    state.domains.ui.state.view = ViewState::Player;
    state.domains.search.state.presentation =
        crate::domains::search::types::SearchPresentation::Overlay;
    state.domains.search.state.tenfoot_keyboard.open();
    let _ = update_shell_ui(&mut state, UiShellMessage::NavigateBack);
    assert!(matches!(state.domains.ui.state.view, ViewState::Player));
    assert!(state.domains.ui.state.navigation.playing());
    assert!(state.domains.search.state.presentation.is_open());
    assert!(!state.domains.search.state.tenfoot_keyboard.is_open());
}

#[tokio::test]
async fn desktop_return_uses_a_replacement_search_session_instead_of_the_old_route()
 {
    use super::tenfoot::EditorTarget;
    use crate::domains::{
        search::types::SearchPresentation, ui::search_sessions::Route,
    };
    let mut state = fixture().await;
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    state.domains.search.state.presentation = SearchPresentation::Overlay;
    let _ = update_shell_ui(
        &mut state,
        UiShellMessage::OpenDesktopEditor(EditorTarget::Settings(
            crate::domains::settings::state::SettingsSection::Display,
        )),
    );
    let current = Uuid::new_v4();
    state.domains.ui.state.search_sessions.active = current;
    state.domains.search.state.generation += 1;
    state.domains.search.state.query = "new current intention".into();
    state.domains.ui.state.view = ViewState::Search(Route::Entry(current));
    state.domains.search.state.presentation = SearchPresentation::Page;
    let _ =
        update_shell_ui(&mut state, UiShellMessage::ReturnFromDesktopEditor);
    assert!(
        matches!(state.domains.ui.state.view, ViewState::Search(Route::Entry(id)) if id == current)
    );
    assert_eq!(state.domains.ui.state.search_sessions.active, current);
    assert_eq!(state.domains.search.state.query, "new current intention");
}

async fn retained_channel_fixture() -> (State, Uuid, Uuid, Uuid) {
    use crate::domains::ui::{
        channels::{authoring::personal::model::*, personal_root},
        windows::WindowKind,
    };
    let mut state = fixture().await;
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    state.domains.ui.state.view = ViewState::Channels;
    state
        .windows
        .set(WindowKind::Main, iced::window::Id::unique());
    let _ = personal_root::synchronize(&mut state);
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    let source = Uuid::new_v4();
    let personal = &mut state.domains.ui.state.channels.personal;
    personal.limits = Some(Limits {
        max_sources: 50,
        max_turn_items: 50,
        max_forecast_items: 50,
        processing: vec![Processing::AfterTurn],
        source_orders: vec![SourceOrder::Ordered],
        turn_kinds: vec![TurnKind::OneItem],
        caught_up: vec![CaughtUp::Wait],
        refresh_seconds: 30,
        manual_watch: false,
        undo: false,
        follow: false,
    });
    for id in [a, b] {
        personal.channels.push(ChannelRow {
            id,
            title: id.to_string(),
            personal: true,
            archived: false,
        });
        personal.boards.insert(
            id,
            Board {
                channel_id: id,
                definition_revision: 1,
                session_revision: 1,
                title: id.to_string(),
                sources: vec![DraftSource {
                    id: source,
                    target: SourceTarget::Series(
                        ferrex_core::player_prelude::SeriesID(Uuid::new_v4()),
                    ),
                    title: "Current series".into(),
                    progress: Progress::Ordinary,
                    start: None,
                    processing: Processing::AfterTurn,
                    caught_up: CaughtUp::Wait,
                }],
                source_order: SourceOrder::Ordered,
                turn_size: TurnSize::OneItem,
                status: PlaybackStatus::Ready,
                has_started: false,
                replaying: false,
                current: None,
                item_index: 0,
                future: ForecastView::default(),
            },
        );
    }
    personal.presentation.route = Route::Board(a);
    (state, a, b, source)
}

#[tokio::test]
async fn completion_finite_native_back_reaches_directory_without_rolling_back_a_retained_draft()
 {
    use super::tenfoot::{self, EditorTarget, Message};
    use crate::common::focus::SpatialAction;
    use crate::domains::ui::{
        shell_ui::remote_scope, views::tenfoot::channels as view,
    };
    let (mut state, a, b, _) = retained_channel_fixture().await;
    drop(update_shell_ui(
        &mut state,
        UiShellMessage::OpenDesktopEditor(EditorTarget::Channel(a)),
    ));
    state
        .domains
        .ui
        .state
        .channels
        .personal
        .draft
        .as_mut()
        .unwrap()
        .title = "Retained editor intention".into();
    drop(update_shell_ui(
        &mut state,
        UiShellMessage::ReturnFromDesktopEditor,
    ));
    drop(channels::update(
        &mut state,
        ChannelsMessage::Personal(
            channels::authoring::personal::Message::Edit(a),
        ),
    ));
    drop(channels::update(
        &mut state,
        ChannelsMessage::Personal(
            channels::authoring::personal::Message::OpenTurnSettings,
        ),
    ));
    drop(channels::update(
        &mut state,
        ChannelsMessage::Personal(
            channels::authoring::personal::Message::NameChanged(
                "Current setting intention".into(),
            ),
        ),
    ));
    let current = state.domains.ui.state.view.clone();
    crate::domains::ui::shell_ui::navigation::stack(
        &mut state,
        &[ViewState::Library, current],
    );
    let draft = state
        .domains
        .ui
        .state
        .channels
        .personal
        .draft
        .as_ref()
        .unwrap()
        .id;
    state.domains.ui.state.channels.selected = Some(b);
    state.domains.ui.state.channels.personal_finite = true;
    let pending_id = Uuid::new_v4();
    state
        .domains
        .ui
        .state
        .channels
        .commands
        .begin(ferrex_core::api::types::channels::ChannelCommandRequest {
            command_id: pending_id,
            expected_mode_revision: 0,
            expected_session_revision: Some(4),
            expected_definition_revision: None,
            device_id: Uuid::new_v4(),
            command:
                ferrex_core::api::types::channels::ChannelCommand::Resume {
                    channel_id: b,
                },
        })
        .unwrap();
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        iced::Size::new(1920.0, 1080.0),
        remote_scope::channels(&state, view::view(&state)),
    );
    ui.tap_key(iced::keyboard::key::Named::Escape);
    let messages = ui.into_messages().collect::<Vec<_>>();
    assert!(messages.iter().any(|message| matches!(
        message,
        DomainMessage::Ui(crate::domains::ui::messages::UiMessage::Shell(
            UiShellMessage::TenFoot(Message::Input(SpatialAction::Back))
        ))
    )));
    for message in messages {
        drop(crate::update::update(&mut state, message));
    }
    assert!(!state.domains.ui.state.channels.personal_finite);
    assert_eq!(
        state.domains.ui.state.channels.personal.presentation.route,
        channels::authoring::personal::model::Route::Directory
    );
    let current = state
        .domains
        .ui
        .state
        .channels
        .personal
        .draft
        .as_ref()
        .unwrap();
    assert_eq!(current.id, draft);
    assert_eq!(
        current.title, "Current setting intention",
        "finite Back must not restore the pre-settings snapshot"
    );
    drop(tenfoot::update(
        &mut state,
        Message::Input(SpatialAction::Back),
    ));
    assert!(!state.domains.ui.state.channels.personal_finite);
    assert!(
        matches!(state.domains.ui.state.view, ViewState::Library),
        "the genuine second Back must leave Directory via its external caller, not reopen private editor history"
    );
    assert_eq!(
        state
            .domains
            .ui
            .state
            .channels
            .personal
            .draft
            .as_ref()
            .unwrap()
            .id,
        draft
    );

    assert_eq!(
        state
            .domains
            .ui
            .state
            .channels
            .commands
            .pending
            .as_ref()
            .unwrap()
            .command_id,
        pending_id,
        "both Back steps retain the original unresolved finite command"
    );
}

#[tokio::test]
async fn retained_personal_draft_survives_return_and_blocks_other_channel_entry()
 {
    use super::tenfoot::{self, EditorTarget};
    let (mut state, a, b, source) = retained_channel_fixture().await;
    let _ = update_shell_ui(
        &mut state,
        UiShellMessage::OpenDesktopEditor(EditorTarget::Channel(a)),
    );
    assert!(tenfoot::editor_active(&state));
    let draft = state
        .domains
        .ui
        .state
        .channels
        .personal
        .draft
        .as_mut()
        .unwrap();
    draft.title = "Changed A, still unsaved".into();
    draft.changed();
    let before = (
        draft.id,
        draft.generation,
        draft.title.clone(),
        draft.sources.len(),
    );
    let _ =
        update_shell_ui(&mut state, UiShellMessage::ReturnFromDesktopEditor);
    for target in [
        EditorTarget::Channel(b),
        EditorTarget::ChannelSettings(b),
        EditorTarget::ChannelSource {
            channel_id: b,
            source_id: source,
        },
    ] {
        assert!(!tenfoot::editor_available(&state, target));
        assert!(tenfoot::editor_blocked_reason(&state, target).is_some());
        let _ = update_shell_ui(
            &mut state,
            UiShellMessage::OpenDesktopEditor(target),
        );
        assert_eq!(state.interface_mode, crate::state::InterfaceMode::TenFoot);
        assert!(matches!(state.domains.ui.state.view, ViewState::Channels));
        assert!(!tenfoot::editor_active(&state));
        let draft = state
            .domains
            .ui
            .state
            .channels
            .personal
            .draft
            .as_ref()
            .unwrap();
        assert_eq!(
            (
                draft.id,
                draft.generation,
                draft.title.clone(),
                draft.sources.len()
            ),
            before
        );
    }
    assert!(tenfoot::editor_available(
        &state,
        EditorTarget::RetainedChannelDraft
    ));
    assert!(tenfoot::editor_available(
        &state,
        EditorTarget::Settings(
            crate::domains::settings::state::SettingsSection::Display
        )
    ));
    for target in [
        EditorTarget::Channel(a),
        EditorTarget::ChannelSettings(a),
        EditorTarget::ChannelSource {
            channel_id: a,
            source_id: source,
        },
    ] {
        assert!(tenfoot::editor_available(&state, target));
        let _ = update_shell_ui(
            &mut state,
            UiShellMessage::OpenDesktopEditor(target),
        );
        assert_eq!(state.interface_mode, crate::state::InterfaceMode::Desktop);
        let draft = state
            .domains
            .ui
            .state
            .channels
            .personal
            .draft
            .as_ref()
            .unwrap();
        assert_eq!(
            (
                draft.id,
                draft.generation,
                draft.title.clone(),
                draft.sources.len()
            ),
            before
        );
        let _ = update_shell_ui(
            &mut state,
            UiShellMessage::ReturnFromDesktopEditor,
        );
    }
}

#[tokio::test]
async fn new_unsaved_personal_draft_blocks_stale_channel_targets_without_losing_caller()
 {
    use super::tenfoot::{self, EditorTarget};
    use crate::domains::ui::channels::authoring::personal::model::Draft;
    let (mut state, _, b, source) = retained_channel_fixture().await;
    assert!(tenfoot::editor_available(&state, EditorTarget::Channel(b)));
    let mut draft = Draft::new();
    draft.title = "New unsaved intention".into();
    let before = (draft.id, draft.generation, draft.title.clone());
    state.domains.ui.state.channels.personal.draft = Some(draft);
    let depth = (state.domains.ui.state.navigation.depth() as usize - 1);
    for target in [
        EditorTarget::Channel(b),
        EditorTarget::ChannelSettings(b),
        EditorTarget::ChannelSource {
            channel_id: b,
            source_id: source,
        },
        EditorTarget::NewPersonalChannel,
    ] {
        let _ = update_shell_ui(
            &mut state,
            UiShellMessage::OpenDesktopEditor(target),
        );
        assert_eq!(state.interface_mode, crate::state::InterfaceMode::TenFoot);
        assert!(matches!(state.domains.ui.state.view, ViewState::Channels));
        assert_eq!(
            (state.domains.ui.state.navigation.depth() as usize - 1),
            depth
        );
        assert!(!tenfoot::editor_active(&state));
        let draft = state
            .domains
            .ui
            .state
            .channels
            .personal
            .draft
            .as_ref()
            .unwrap();
        assert_eq!((draft.id, draft.generation, draft.title.clone()), before);
    }
    let _ = update_shell_ui(
        &mut state,
        UiShellMessage::OpenDesktopEditor(EditorTarget::RetainedChannelDraft),
    );
    assert_eq!(state.interface_mode, crate::state::InterfaceMode::Desktop);
    let draft = state
        .domains
        .ui
        .state
        .channels
        .personal
        .draft
        .as_ref()
        .unwrap();
    assert_eq!((draft.id, draft.generation, draft.title.clone()), before);
}

#[tokio::test]
async fn editor_parent_prefix_survives_repeated_board_editor_cycles_and_real_back()
 {
    use super::tenfoot::{self, EditorTarget};
    use crate::domains::ui::channels::authoring::personal::{self, model::*};
    let (mut state, a, b, source) = retained_channel_fixture().await;
    {
        let p = &mut state.domains.ui.state.channels.personal;
        p.presentation = Presentation {
            route: Route::Directory,
            focus: Some(FocusKey::Channel(b)),
            board_scroll: 239.5,
            ..Default::default()
        };
        personal::update(p, personal::Message::Open(a));
    }
    let pending = Uuid::new_v4();
    let write = Uuid::new_v4();
    for cycle in 0..2 {
        for target in [
            EditorTarget::Channel(a),
            EditorTarget::ChannelSettings(a),
            EditorTarget::ChannelSource {
                channel_id: a,
                source_id: source,
            },
        ] {
            state
                .domains
                .ui
                .state
                .channels
                .personal
                .presentation
                .board_scroll = 147.5;
            let _ = update_shell_ui(
                &mut state,
                UiShellMessage::OpenDesktopEditor(target),
            );
            assert!(tenfoot::editor_active(&state));
            assert_eq!(
                state.interface_mode,
                crate::state::InterfaceMode::Desktop
            );
            let p = &mut state.domains.ui.state.channels.personal;
            personal::update(
                p,
                personal::Message::NameChanged(format!(
                    "Retained intention {cycle}"
                )),
            );
            p.boards.get_mut(&a).unwrap().session_revision += 1;
            let revision = p.boards[&a].session_revision;
            p.playback_pending =
                Some((pending, personal::PlaybackIntent::Resume(a)));
            let mut attempt = WriteAttempt::new(
                p.authority.clone().unwrap(),
                write,
                personal::WritePayload::Follow {
                    series_id: ferrex_core::player_prelude::SeriesID(
                        Uuid::new_v4(),
                    ),
                    expected_channel_revision: None,
                },
            );
            attempt.failed(
                ferrex_player_api::channels::PersonalChannelError::protocol(
                    ferrex_player_api::channels::PersonalDelivery::Uncertain,
                ),
            );
            p.writes.insert(write, attempt);
            let draft = p.draft.as_ref().unwrap();
            let saved_draft = (
                draft.id,
                draft.generation,
                draft.title.clone(),
                draft.sources.len(),
            );
            let _ = update_shell_ui(
                &mut state,
                UiShellMessage::ReturnFromDesktopEditor,
            );
            assert_eq!(
                state.interface_mode,
                crate::state::InterfaceMode::TenFoot
            );
            let p = &mut state.domains.ui.state.channels.personal;
            assert_eq!(p.presentation.route, Route::Board(a));
            assert_eq!(p.presentation.board_scroll, 147.5);
            let draft = p.draft.as_ref().unwrap();
            assert_eq!(
                (
                    draft.id,
                    draft.generation,
                    draft.title.clone(),
                    draft.sources.len()
                ),
                saved_draft
            );
            assert_eq!(p.boards[&a].session_revision, revision);
            assert_eq!(p.playback_pending.as_ref().map(|p| p.0), Some(pending));
            assert_eq!(p.writes[&write].phase, WritePhase::Uncertain);
            personal::update(p, personal::Message::Back);
            assert_eq!(
                p.presentation.route,
                Route::Directory,
                "Editor-added frames must not return to the same Board"
            );
            // The opener is A even if the directory's last model focus was B.
            assert_eq!(p.presentation.focus, Some(FocusKey::Channel(a)));
            assert_eq!(p.presentation.board_scroll, 239.5);
            personal::update(p, personal::Message::Open(a));
        }
    }
}

#[tokio::test]
async fn editor_parent_prefix_keeps_new_and_retained_nested_draft_and_ancestors()
 {
    use super::tenfoot::{self, EditorTarget};
    use crate::domains::ui::channels::authoring::personal::{self, model::*};
    let (mut state, a, b, _) = retained_channel_fixture().await;
    {
        let p = &mut state.domains.ui.state.channels.personal;
        p.presentation = Presentation {
            route: Route::Directory,
            focus: Some(FocusKey::Channel(b)),
            board_scroll: 213.0,
            ..Default::default()
        };
        personal::update(p, personal::Message::Open(a));
    }
    let mut stable_id = None;
    for target in [
        EditorTarget::NewPersonalChannel,
        EditorTarget::RetainedChannelDraft,
    ] {
        let _ = update_shell_ui(
            &mut state,
            UiShellMessage::OpenDesktopEditor(target),
        );
        assert!(tenfoot::editor_active(&state));
        let p = &mut state.domains.ui.state.channels.personal;
        let source = p.boards[&a].sources[0].clone();
        let draft = p.draft.as_mut().unwrap();
        assert!(draft.editing.is_none());
        if let Some(id) = stable_id {
            assert_eq!(draft.id, id);
        }
        stable_id = Some(draft.id);
        if draft.sources.is_empty() {
            draft.sources.push(source);
            draft.changed();
        }
        personal::update(p, personal::Message::AddSource);
        personal::update(p, personal::Message::OpenTurnSettings);
        personal::update(
            p,
            personal::Message::NameChanged(
                "Changed inside nested editor".into(),
            ),
        );
        let draft = p.draft.as_ref().unwrap();
        let saved = (
            draft.id,
            draft.generation,
            draft.title.clone(),
            draft.sources[0].id,
        );
        assert!(matches!(p.presentation.route, Route::TurnSettings(_)));
        let _ = update_shell_ui(
            &mut state,
            UiShellMessage::ReturnFromDesktopEditor,
        );
        let p = &mut state.domains.ui.state.channels.personal;
        assert_eq!(p.presentation.route, Route::Board(a));
        let draft = p.draft.as_ref().unwrap();
        assert_eq!(
            (
                draft.id,
                draft.generation,
                draft.title.clone(),
                draft.sources[0].id
            ),
            saved
        );
        personal::update(p, personal::Message::Back);
        assert_eq!(p.presentation.route, Route::Directory);
        assert_eq!(p.presentation.focus, Some(FocusKey::Channel(a)));
        assert_eq!(p.presentation.board_scroll, 213.0);
        let draft = p.draft.as_ref().unwrap();
        assert_eq!(
            (
                draft.id,
                draft.generation,
                draft.title.clone(),
                draft.sources[0].id
            ),
            saved,
            "Return and later Back must not roll back the current settings snapshot"
        );
        personal::update(p, personal::Message::Open(a));
    }
}

#[tokio::test]
async fn editor_parent_prefix_after_committed_save_does_not_pop_directory_twice()
 {
    use super::tenfoot::{self, EditorTarget};
    use crate::domains::ui::channels::authoring::personal::{self, model::*};
    let (mut state, a, b, _) = retained_channel_fixture().await;
    {
        let p = &mut state.domains.ui.state.channels.personal;
        p.presentation = Presentation {
            route: Route::Directory,
            focus: Some(FocusKey::Channel(b)),
            board_scroll: 198.0,
            ..Default::default()
        };
        let board = p.boards.get_mut(&a).unwrap();
        board.session_revision = 8;
        board.has_started = true;
        board.status = PlaybackStatus::Playing;
        personal::update(p, personal::Message::Open(a));
    }
    let _ = update_shell_ui(
        &mut state,
        UiShellMessage::OpenDesktopEditor(EditorTarget::Channel(a)),
    );
    assert!(tenfoot::editor_active(&state));
    let p = &mut state.domains.ui.state.channels.personal;
    let draft = p.draft.clone().unwrap();
    // The test API can't dispatch the editor's initial preview. Refresh
    // through the reducer and deliver a matching response before saving.
    let target = ReadTarget::Preview(draft.id);
    assert!(!p.save_enabled());
    let key = personal::update(p, personal::Message::Refresh)
        .into_iter()
        .find_map(|effect| match effect {
            personal::Effect::Read { key, .. } if key.target == target => {
                Some(key)
            }
            _ => None,
        })
        .expect("current editor preview");
    assert!(p.reads.in_flight(&target));
    assert!(!p.save_enabled());
    let preview = Preview {
        id: Uuid::new_v4(),
        expires_at: i64::MAX,
        content_hash: "accepted".into(),
        draft_id: draft.id,
        generation: draft.generation,
        initialization: Default::default(),
        forecast: ForecastView::default(),
    };
    personal::update(
        p,
        personal::Message::ReadCompleted {
            key,
            result: Ok(personal::ReadResponse::Preview(preview)),
        },
    );
    assert_eq!(p.save_blocked_reason(), None);
    let save = personal::update(p, personal::Message::Save);
    let [
        personal::Effect::Write {
            authority,
            command_id,
            ..
        },
    ] = save.as_slice()
    else {
        panic!("Expected admitted Save");
    };
    let command = *command_id;
    let mut board = p.boards[&a].clone();
    board.definition_revision = 2;
    personal::update(
        p,
        personal::Message::WriteCompleted {
            authority: authority.clone(),
            command_id: command,
            result: Ok(personal::WriteResponse::Saved { board }),
        },
    );
    assert!(p.draft.is_none());
    assert_eq!(p.presentation.route, Route::Board(a));
    let _ =
        update_shell_ui(&mut state, UiShellMessage::ReturnFromDesktopEditor);
    let p = &mut state.domains.ui.state.channels.personal;
    assert!(p.draft.is_none());
    assert_eq!(p.boards[&a].definition_revision, 2);
    assert_eq!(p.boards[&a].session_revision, 8);
    assert_eq!(p.boards[&a].status, PlaybackStatus::Playing);
    assert!(p.boards[&a].has_started);
    assert_eq!(p.writes[&command].phase, WritePhase::Committed);
    personal::update(p, personal::Message::Back);
    assert_eq!(p.presentation.route, Route::Directory);
    assert_eq!(p.presentation.focus, Some(FocusKey::Channel(a)));
    assert_eq!(p.presentation.board_scroll, 198.0);
}

/// D14 on desktop: Back at the Collections or a library root goes Home, in
/// pointer and ten-foot modes; at Home it does nothing.
#[tokio::test]
async fn d14_back_at_a_non_home_root_goes_home_and_stays_at_home() {
    for tenfoot in [false, true] {
        let mut state = fixture().await;
        if tenfoot != state.interface_mode.is_tenfoot() {
            state.interface_mode = state.interface_mode.toggled();
        }
        let library = LibraryId(Uuid::new_v4());
        state
            .tab_manager
            .register_library(library, LibraryType::Movies);
        for scope in [Scope::Collections, Scope::Library(library)] {
            let _ =
                update_shell_ui(&mut state, UiShellMessage::SelectScope(scope));
            assert!(matches!(state.domains.ui.state.view, ViewState::Library));
            assert_eq!(state.domains.ui.state.scope, scope);
            let _ = update_shell_ui(&mut state, UiShellMessage::NavigateBack);
            assert_eq!(
                state.domains.ui.state.scope,
                Scope::Home,
                "tenfoot={tenfoot} {scope:?}"
            );
            assert!(matches!(state.domains.ui.state.view, ViewState::Library));
        }
        let home = update_shell_ui(&mut state, UiShellMessage::NavigateBack);
        assert_eq!(state.domains.ui.state.scope, Scope::Home);
        assert!(home.events.is_empty());
        assert_eq!(home.task.units(), 0);
    }
}

/// The arrows of the remote do not reach the notice above a page in couch
/// mode. Back closes it after what is open on the page and before the page,
/// and it is not for whoever signs in next.
#[tokio::test]
async fn back_closes_the_notice_of_couch_mode_before_it_leaves_the_page() {
    use super::tenfoot::{self, Message};
    use crate::common::focus::SpatialAction;
    use crate::domains::ui::{
        menu::PosterMenuMessage as Menu, messages::UiMessage as Ui,
    };
    use crate::infra::shader_widgets::poster::PosterInstanceKey;
    use iced_runtime::Action::Output;
    let mut state = fixture().await;
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    let select = |state: &mut State, destination| {
        let message = UiShellMessage::SelectDestination(destination);
        drop(update_shell_ui(state, message));
    };
    let shown = |state: &State| {
        let shell = &state.domains.ui.state.tenfoot_shell;
        (shell.notice.is_some(), state.domains.ui.state.scope)
    };
    let menu = PosterInstanceKey::standalone(Uuid::from_u128(1));
    select(&mut state, Destination::Home);
    select(&mut state, Destination::BrowseAll);
    assert_eq!(shown(&state), (true, Scope::Home));
    for open in [true, false] {
        let ui = &mut state.domains.ui.state;
        ui.poster_menu_open = open.then(|| menu.clone());
        let back = Message::Input(SpatialAction::Back);
        let task = tenfoot::update(&mut state, back).task;
        let mut asked = iced_runtime::task::into_stream(task).unwrap();
        let mut closes = [false, false];
        while let Some(action) = asked.next().await {
            match action {
                Output(DomainMessage::Ui(Ui::PosterMenu(Menu::Close(_)))) => {
                    closes[0] = true;
                }
                Output(DomainMessage::Ui(Ui::Shell(
                    UiShellMessage::TenFoot(Message::DismissNotice),
                ))) => closes[1] = true,
                _ => {}
            }
        }
        assert_eq!(closes, [open, !open]);
        assert_eq!(shown(&state), (true, Scope::Home));
    }

    select(&mut state, Destination::Collections);
    select(&mut state, Destination::BrowseAll);
    state.domains.ui.state.poster_menu_open = Some(menu);
    let pages = [
        (true, Scope::Collections),
        (false, Scope::Collections),
        (false, Scope::Home),
    ];
    for left in pages {
        let back = Message::Input(SpatialAction::Back);
        drop(tenfoot::update(&mut state, back));
        assert_eq!(shown(&state), left);
        assert!(state.domains.ui.state.poster_menu_open.is_none());
    }

    select(&mut state, Destination::BrowseAll);
    assert!(shown(&state).0);
    drop(crate::update::update(
        &mut state,
        DomainMessage::Event(CrossDomainEvent::UserLoggedOut),
    ));
    assert!(!shown(&state).0);
}

/// F2: a corpus change of the same account keeps the navigation frames. The
/// read-back waits for the emptied repository to reload, so no detail frame
/// is dropped as missing, and the frame on top stays on screen with the
/// controller's top.
#[tokio::test]
async fn corpus_change_keeps_the_detail_frame_on_screen_and_on_the_stack() {
    use ferrex_core::domain::content_access::ContentAccessSnapshot;
    use ferrex_presentation::navigation::Surface;
    let mut state = fixture().await;
    let now = chrono::Utc::now();
    let session =
        crate::domains::library::startup::SessionScope::capture(&state)
            .expect("an authenticated session");
    let grant = ContentAccessSnapshot {
        account_id: session.account_id,
        server_id: Uuid::new_v4(),
        policy_revision: 1,
        corpus_revision: 1,
        permitted_library_ids: Vec::new(),
        verified_at: now,
        expires_at: now + chrono::Duration::hours(1),
    };
    drop(crate::connection::testing::reverify(
        &mut state,
        Ok(grant.clone()),
    ));
    let movie = MovieID(Uuid::new_v4());
    super::navigation::stack(
        &mut state,
        &[
            ViewState::Library,
            ViewState::MovieDetail { movie_id: movie },
        ],
    );
    assert_eq!(state.domains.ui.state.navigation.depth(), 2);
    // The same session, verified against a new corpus (D6).
    drop(crate::connection::testing::reverify(
        &mut state,
        Ok(ContentAccessSnapshot {
            corpus_revision: 2,
            ..grant
        }),
    ));
    drop(crate::update::update(&mut state, DomainMessage::NoOp));
    let host = &state.domains.ui.state.navigation;
    assert_eq!(
        host.depth(),
        2,
        "the detail frame is not dropped as missing"
    );
    assert!(matches!(host.view().top.surface, Surface::Detail { .. }));
    assert!(
        matches!(state.domains.ui.state.view, ViewState::MovieDetail { movie_id } if movie_id == movie),
        "the host shows the controller's top frame"
    );
    // The kept detail draws while the emptied repository reloads.
    drop(crate::domains::ui::views::movies::view_movie_detail(
        &state, movie,
    ));
}

/// An access change within the login (the admin changed the account's
/// policy) starts a new epoch, but it is not a new login: the detail page
/// stays on screen and on the stack while the catalogue reloads under the
/// new access.
#[tokio::test]
async fn an_access_change_of_the_same_login_keeps_the_detail_page_and_reloads()
{
    use crate::domains::library::LibrariesLoadState;
    use ferrex_presentation::navigation::Surface;
    let mut state = fixture().await;
    let movie = MovieID(Uuid::new_v4());
    super::navigation::stack(
        &mut state,
        &[
            ViewState::Library,
            ViewState::MovieDetail { movie_id: movie },
        ],
    );
    // The catalogue owner takes the session.
    drop(crate::update::update(&mut state, DomainMessage::NoOp));
    let epoch = state.connection.epoch();
    let mut changed = state.content_access.as_deref().cloned().unwrap();
    changed.policy_revision += 1;
    drop(crate::connection::testing::reverify(
        &mut state,
        Ok(changed),
    ));
    assert!(state.connection.epoch() > epoch, "access changed");
    drop(crate::update::update(&mut state, DomainMessage::NoOp));
    let host = &state.domains.ui.state.navigation;
    assert_eq!(host.depth(), 2);
    assert!(matches!(host.view().top.surface, Surface::Detail { .. }));
    assert!(
        matches!(state.domains.ui.state.view, ViewState::MovieDetail { movie_id } if movie_id == movie),
        "the page is kept, not sent Home"
    );
    assert!(matches!(
        state.domains.library.state.load_state,
        LibrariesLoadState::InProgress
    ));
}
