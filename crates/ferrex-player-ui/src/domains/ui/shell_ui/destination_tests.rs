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
    state.domains.ui.state.channels.server_url = Some(state.server_url.clone());
    state.domains.ui.state.channels.epoch = Uuid::new_v4();
    state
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
        Some(ferrex_core::domain::content_access::ContentAccessSnapshot {
            account_id,
            server_id: Uuid::new_v4(),
            policy_revision: 1,
            corpus_revision: 1,
            permitted_library_ids: vec![movies.id, series.id],
            verified_at: now,
            expires_at: now + chrono::Duration::hours(1),
        });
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
    state.content_access.as_mut().unwrap().permitted_library_ids =
        vec![movies.id];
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
async fn retained_library_selection_from_detail_runs_once_without_consuming_history()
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
        backdrop_handle: None,
    };
    state.domains.ui.state.navigation_history = vec![ViewState::Library];
    let selected = update_shell_ui(
        &mut state,
        UiShellMessage::SelectDestination(Destination::Browse(library)),
    );
    assert!(matches!(state.domains.ui.state.view, ViewState::Library));
    assert_eq!(state.tab_manager.active_tab_id(), TabId::Library(library));
    assert_eq!(state.domains.ui.state.current_library_id, Some(library));
    assert!(matches!(
        state.domains.ui.state.navigation_history.as_slice(),
        [ViewState::Library]
    ));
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
        state.domains.ui.state.navigation_history =
            vec![ViewState::UserSettings];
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
        assert!(state.domains.ui.state.playback_origin.is_none());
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
        assert!(matches!(
            state.domains.ui.state.navigation_history.as_slice(),
            [ViewState::UserSettings]
        ));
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
        Some(ferrex_core::domain::content_access::ContentAccessSnapshot {
            account_id: user.id,
            server_id: Uuid::new_v4(),
            policy_revision: 1,
            corpus_revision: 1,
            permitted_library_ids: vec![a, b],
            verified_at: now,
            expires_at: now + chrono::Duration::hours(1),
        });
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
