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
