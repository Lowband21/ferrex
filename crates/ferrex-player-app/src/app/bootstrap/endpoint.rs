//! Single ordinary endpoint replacement, using the same State/service factory.
use crate::{
    common::messages::DomainMessage, domains::auth::storage::AuthStorage,
    state::State,
};
use ferrex_player_ui::{
    endpoint::{self, Message},
    infra::ApiClient,
};
use iced::Task;

/// Single app coordinator. Begin closes receiver admission synchronously;
/// before_rebind destroys local presentations only after the original join.
/// Foundation routes only receiver timer/completions while Lifetime::draining.
pub fn update_staged(
    state: &mut State,
    message: Message,
    begin_drain: impl FnOnce(&mut State) -> Task<DomainMessage>,
    drain_status: impl FnOnce(&State) -> endpoint::DrainStatus,
    before_rebind: impl FnOnce(&mut State) -> Task<DomainMessage>,
    preserve_local_shell: impl FnOnce(&mut State, &mut State),
) -> Task<DomainMessage> {
    match message {
        Message::Retired { generation } => {
            if state.endpoint.generation != generation
                || !state.endpoint.retiring
                || state.endpoint.draining()
                || !state.endpoint.retirement_complete()
            {
                return Task::none();
            }
            state.endpoint.finish_retirement();
            // The picker's server is stored and served: the lifecycle ends
            // the old session and shows the login flow for this one (D6).
            let chosen = ferrex_player_ui::connection::server_chosen(state);
            endpoint::fence(
                ferrex_player_ui::connection::settle(state, chosen),
                generation,
            )
        }
        Message::DrainProgress { generation } => {
            if state.endpoint.generation != generation
                || !state.endpoint.draining()
            {
                return Task::none();
            }
            match drain_status(state) {
                endpoint::DrainStatus::Pending => return Task::none(),
                endpoint::DrainStatus::Refused => {
                    state.endpoint.error = Some(
                        "Could not close playback. Server change pending."
                            .into(),
                    );
                    return Task::none();
                }
                endpoint::DrainStatus::ExecutorDrained
                | endpoint::DrainStatus::NoExecutorJoined => {}
            }
            // The receiver status alone cannot release an old credential write.
            if !state.endpoint.retirement_complete() {
                return Task::none();
            }
            let selection = state.endpoint.take_pending_selection().unwrap();
            replace_endpoint(
                state,
                selection,
                before_rebind,
                preserve_local_shell,
            )
        }
        Message::Select(raw) => {
            let destination = match ApiClient::normalize_endpoint(&raw) {
                Ok(endpoint) => endpoint,
                Err(error) => {
                    state.endpoint.error = Some(error.to_string());
                    return Task::none();
                }
            };
            if state.design_preview.is_some() {
                state.endpoint.error = Some(
                    "Server selection is unavailable in a design preview."
                        .into(),
                );
                return Task::none();
            }
            if state.endpoint.draining() {
                // Even a return to the original URL needs a fresh factory: its
                // old API/auth publication has already been permanently retired.
                state.endpoint.retarget_selection(destination);
                return publication_progress(state);
            }
            if ApiClient::normalize_endpoint(&state.server_url)
                .ok()
                .as_ref()
                == Some(&destination)
            {
                return Task::none();
            }
            let original_endpoint = state.server_url.clone();
            let original_account = match &state.domains.auth.state.auth_flow {
                crate::domains::auth::types::AuthenticationFlow::Authenticated { user, .. } => Some(user.id),
                _ => None,
            };
            let retirement =
                match state.domains.auth.state.auth_service.retire_endpoint() {
                    Ok(retirement) => retirement,
                    Err(error) => {
                        state.endpoint.error = Some(error.to_string());
                        return Task::none();
                    }
                };
            drop(state.endpoint.chain_retirement(retirement));
            state.endpoint.stage_selection(endpoint::PendingSelection {
                destination,
                original_endpoint,
                original_account,
            });
            // No async work is polled between publication retirement and closing
            // receiver admission. The original coordinator/player stay in State.
            let drain = begin_drain(state);
            state.content_access = None;
            state.is_authenticated = false;
            state.domains.auth.state.is_authenticated = false;
            if let Some(cache) = &state.disk_media_repo_cache {
                cache.revoke();
            }
            Task::batch([
                endpoint::fence(drain, state.endpoint.generation),
                publication_progress(state),
            ])
        }
    }
}

fn publication_progress(state: &State) -> Task<DomainMessage> {
    let Some(retirement) = state.endpoint.retirement_barrier() else {
        return Task::none();
    };
    let generation = state.endpoint.generation;
    endpoint::fence(
        Task::perform(retirement, move |_| {
            DomainMessage::Endpoint(Message::DrainProgress { generation })
        }),
        generation,
    )
}

/// The existing single State/service factory, after both positive barriers.
fn replace_endpoint(
    state: &mut State,
    selection: endpoint::PendingSelection,
    before_rebind: impl FnOnce(&mut State) -> Task<DomainMessage>,
    preserve_local_shell: impl FnOnce(&mut State, &mut State),
) -> Task<DomainMessage> {
    let previous_generation = state.endpoint.generation;
    let teardown = before_rebind(state);
    let mut replacement = State::new_with_interface_mode(
        selection.destination.clone(),
        state.interface_mode,
    );
    replacement.endpoint.error = AuthStorage::new()
        .and_then(|storage| {
            storage.save_selected_endpoint(&selection.destination)
        })
        .err()
        .map(|_| "Server changed. Address not saved.".into());
    replacement.endpoint.retiring = true;
    replacement.background = std::mem::take(&mut state.background);
    // One lifecycle for the whole run: it learns of the new server next.
    replacement.connection = std::mem::take(&mut state.connection);
    replacement.runtime_config = std::mem::take(&mut state.runtime_config);
    replacement.window_size = state.window_size;
    replacement.window_position = state.window_position;
    replacement.is_fullscreen = state.is_fullscreen;
    if let Some(main) = state
        .windows
        .get(crate::domains::ui::windows::WindowKind::Main)
    {
        replacement
            .windows
            .set(crate::domains::ui::windows::WindowKind::Main, main);
    }
    preserve_local_shell(state, &mut replacement);
    let generation = replacement.endpoint.generation;
    let mut history = std::mem::take(&mut state.endpoint);
    history.generation = generation;
    history.retiring = true;
    history.error = replacement.endpoint.error.take();
    let retired = std::mem::replace(state, replacement);
    history.retain(
        selection.original_endpoint,
        selection.original_account,
        retired,
    );
    state.endpoint = history;
    crate::infra::service_registry::init_registry(state.image_service.clone());
    Task::batch([
        endpoint::fence(teardown, previous_generation),
        endpoint::fence(
            Task::done(DomainMessage::Endpoint(Message::Retired {
                generation,
            })),
            generation,
        ),
    ])
}

/// Preserve device-local presentation/performance values, never account settings
/// or another origin's API/auth adapters, draft, navigation or playback state.
pub fn preserve_local_shell(old: &mut State, replacement: &mut State) {
    replacement.domains.ui.state.size_provider =
        old.domains.ui.state.size_provider.clone();
    replacement.domains.ui.state.scaled_layout =
        old.domains.ui.state.scaled_layout;
    replacement.focus = std::mem::take(&mut old.focus);
    replacement.focus.clear();
    replacement.focus.synchronize_input_scene(format!(
        "endpoint:{}",
        replacement.endpoint.generation
    ));
    #[cfg(feature = "mpv-vulkan-composited")]
    {
        replacement.domains.player.state.mpv_vulkan_compositor =
            old.domains.player.state.mpv_vulkan_compositor.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::auth::{
        messages::AuthMessage,
        types::{AuthenticationFlow, AuthenticationMode},
    };
    use crate::domains::ui::{types::ViewState, windows::WindowKind};
    use ferrex_core::{
        domain::content_access::ContentAccessSnapshot, player_prelude::User,
    };
    use iced::futures::{FutureExt, StreamExt};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use uuid::Uuid;

    fn isolated_root() -> String {
        let root = std::env::var("FERREX_ENDPOINT_TEST_ROOT")
            .expect("isolated endpoint test root");
        for key in [
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "XDG_CACHE_HOME",
        ] {
            assert!(
                std::path::Path::new(&std::env::var(key).unwrap())
                    .starts_with(&root)
            );
        }
        root
    }

    /// Controlled receiver classifications qualify the factory contract only.
    /// This fixture has no installed receiver and does not fabricate native proof.
    fn step(
        state: &mut State,
        message: Message,
        status: endpoint::DrainStatus,
        begun: &AtomicUsize,
        closed: &AtomicUsize,
    ) -> Task<DomainMessage> {
        update_staged(
            state,
            message,
            |_| {
                begun.fetch_add(1, Ordering::SeqCst);
                Task::none()
            },
            |_| status,
            |state| {
                closed.fetch_add(1, Ordering::SeqCst);
                endpoint::close_local_presentations(state)
            },
            preserve_local_shell,
        )
    }

    async fn output(task: Task<DomainMessage>, generation: Uuid) -> Message {
        let mut stream = iced_runtime::task::into_stream(task)
            .expect("endpoint output Task");
        while let Some(action) = stream.next().await {
            if let iced_runtime::Action::Output(message) = action
                && let Some(DomainMessage::Endpoint(message)) =
                    endpoint::admit(message, generation)
            {
                return message;
            }
        }
        panic!("typed endpoint output");
    }

    fn authenticated_state(origin: &str, owner: Uuid) -> State {
        let mut state = State::new(origin.into());
        let now = chrono::Utc::now();
        let user = User {
            id: owner,
            username: "fixture".into(),
            display_name: "Fixture".into(),
            avatar_url: None,
            created_at: now,
            updated_at: now,
            last_login: None,
            is_active: true,
            email: None,
            preferences: Default::default(),
        };
        state.is_authenticated = true;
        state.domains.auth.state.is_authenticated = true;
        state.domains.auth.state.auth_flow =
            AuthenticationFlow::Authenticated {
                user,
                mode: AuthenticationMode::Online,
            };
        state.content_access =
            Some(crate::infra::preset_stubs::api::access_receipt(
                ContentAccessSnapshot {
                    account_id: owner,
                    server_id: Uuid::new_v4(),
                    policy_revision: 1,
                    corpus_revision: 1,
                    permitted_library_ids: vec![],
                    verified_at: now,
                    expires_at: now + chrono::Duration::hours(1),
                },
            ));
        ferrex_player_ui::connection::testing::bind(&mut state);
        state
    }

    #[tokio::test]
    #[ignore = "requires FERREX_ENDPOINT_TEST_ROOT and isolated XDG paths"]
    async fn endpoint_factory_swap_rejects_old_auth_and_preserves_operation_recovery()
     {
        isolated_root();
        let owner = Uuid::new_v4();
        let mut state = authenticated_state("http://127.0.0.1:9", owner);
        let operation = Uuid::new_v4();
        state.domains.ui.state.channels.save_command_id = Some(operation);
        state.domains.ui.state.view = ViewState::Player;
        let media =
            ferrex_model::MediaID::Movie(ferrex_model::MovieID::new_uuid());
        state.domains.player.state.current_media_id = Some(media);
        let main = iced::window::Id::unique();
        state.windows.set(WindowKind::Main, main);
        state.domains.ui.state.size_provider.scale = 1.5;
        let original_generation = state.endpoint.generation;
        let original_api = state.api_service.clone();
        let begun = AtomicUsize::new(0);
        let closed = AtomicUsize::new(0);
        let progress = step(
            &mut state,
            Message::Select("127.0.0.1:10/api/v1".into()),
            endpoint::DrainStatus::NoExecutorJoined,
            &begun,
            &closed,
        );
        assert_eq!(state.server_url, "http://127.0.0.1:9");
        assert_eq!(state.domains.player.state.current_media_id, Some(media));
        assert!(Arc::ptr_eq(&original_api, &state.api_service));
        assert!(!state.is_authenticated);
        assert!(state.content_access.is_none());
        let progress = output(progress, original_generation).await;
        let ready = step(
            &mut state,
            progress,
            endpoint::DrainStatus::NoExecutorJoined,
            &begun,
            &closed,
        );
        assert_eq!(state.server_url, "http://127.0.0.1:10");
        assert!(!state.domains.auth.state.is_authenticated);
        assert!(!state.endpoint.draining());
        assert!(state.domains.player.state.current_media_id.is_none());
        assert!(!Arc::ptr_eq(&original_api, &state.api_service));
        assert!(Arc::ptr_eq(
            &state.api_service,
            &state.domains.auth.state.api_service
        ));
        assert!(Arc::ptr_eq(
            &state.api_service,
            &state.domains.settings.api_service
        ));
        assert_eq!(state.windows.get(WindowKind::Main), Some(main));
        assert_eq!(state.domains.ui.state.size_provider.scale, 1.5);
        assert_eq!(
            state
                .endpoint
                .recoveries("http://127.0.0.1:9", owner)
                .next()
                .unwrap()
                .retained_state()
                .domains
                .ui
                .state
                .channels
                .save_command_id,
            Some(operation)
        );
        assert_eq!(begun.load(Ordering::SeqCst), 1);
        assert_eq!(closed.load(Ordering::SeqCst), 1);
        let stale = DomainMessage::EndpointScoped {
            generation: original_generation,
            message: Box::new(DomainMessage::Auth(AuthMessage::LogoutComplete)),
        };
        assert!(endpoint::admit(stale, state.endpoint.generation).is_none());
        let replacement_generation = state.endpoint.generation;
        let ready = output(ready, replacement_generation).await;
        let old_ready = ready.clone();
        let next = step(
            &mut state,
            Message::Select("127.0.0.1:11".into()),
            endpoint::DrainStatus::NoExecutorJoined,
            &begun,
            &closed,
        );
        // Even a queued same-generation Retired cannot bootstrap a bundle now draining.
        assert_eq!(
            step(
                &mut state,
                old_ready.clone(),
                endpoint::DrainStatus::NoExecutorJoined,
                &begun,
                &closed
            )
            .units(),
            0
        );
        let progress = output(next, replacement_generation).await;
        drop(step(
            &mut state,
            progress,
            endpoint::DrainStatus::NoExecutorJoined,
            &begun,
            &closed,
        ));
        assert_eq!(state.endpoint.retained_count(), 2);
        assert_ne!(replacement_generation, state.endpoint.generation);
        assert_eq!(
            step(
                &mut state,
                old_ready,
                endpoint::DrainStatus::NoExecutorJoined,
                &begun,
                &closed
            )
            .units(),
            0
        );
        let before = state.endpoint.generation;
        assert_eq!(
            step(
                &mut state,
                Message::Select("https://user:secret@server".into()),
                endpoint::DrainStatus::NoExecutorJoined,
                &begun,
                &closed
            )
            .units(),
            0
        );
        assert_eq!(state.endpoint.generation, before);
        assert_eq!(state.server_url, "http://127.0.0.1:11");
    }

    #[tokio::test]
    #[ignore = "requires FERREX_ENDPOINT_TEST_ROOT and isolated XDG paths"]
    async fn endpoint_reentry_waits_for_all_prior_auth_publications() {
        isolated_root();
        let original = "http://127.0.0.1:9";
        let mut state = State::new(original.into());
        let generation = state.endpoint.generation;
        let original_api = state.api_service.clone();
        let begun = AtomicUsize::new(0);
        let closed = AtomicUsize::new(0);
        let first = step(
            &mut state,
            Message::Select("127.0.0.1:10".into()),
            endpoint::DrainStatus::NoExecutorJoined,
            &begun,
            &closed,
        );
        let store = AuthStorage::new().unwrap().for_endpoint(original);
        let witness = store
            .cache_path()
            .parent()
            .unwrap()
            .join("pending-commit-witness");
        let _ = std::fs::remove_file(&witness);
        let (release, pending) = tokio::sync::oneshot::channel::<()>();
        let target = witness.clone();
        drop(state.endpoint.chain_retirement(Box::pin(async move {
            pending.await.expect("publication release");
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::write(target, b"original A commit finished").unwrap();
        })));
        drop(first);
        let latest = step(
            &mut state,
            Message::Select(original.into()),
            endpoint::DrainStatus::NoExecutorJoined,
            &begun,
            &closed,
        );
        assert_eq!(
            state.endpoint.pending_selection().unwrap().destination,
            original
        );
        assert_eq!(state.endpoint.generation, generation);
        assert!(Arc::ptr_eq(&original_api, &state.api_service));
        let mut stream = iced_runtime::task::into_stream(latest).unwrap();
        assert!(stream.next().now_or_never().is_none());
        assert!(!witness.exists());
        assert_eq!(
            step(
                &mut state,
                Message::DrainProgress { generation },
                endpoint::DrainStatus::NoExecutorJoined,
                &begun,
                &closed
            )
            .units(),
            0
        );
        assert_eq!(
            step(
                &mut state,
                Message::Retired { generation },
                endpoint::DrainStatus::NoExecutorJoined,
                &begun,
                &closed
            )
            .units(),
            0
        );
        assert_eq!(closed.load(Ordering::SeqCst), 0);
        release.send(()).unwrap();
        let Some(iced_runtime::Action::Output(progress)) = stream.next().await
        else {
            panic!("shared publication progress");
        };
        assert_eq!(
            std::fs::read(witness).unwrap(),
            b"original A commit finished"
        );
        let Some(DomainMessage::Endpoint(progress)) =
            endpoint::admit(progress, generation)
        else {
            panic!("typed progress");
        };
        let ready = step(
            &mut state,
            progress,
            endpoint::DrainStatus::NoExecutorJoined,
            &begun,
            &closed,
        );
        assert_ne!(state.endpoint.generation, generation);
        assert_eq!(state.server_url, original);
        assert!(!Arc::ptr_eq(&original_api, &state.api_service));
        // B was never constructed or archived; only the actual original A was retired.
        assert_eq!(state.endpoint.retained_count(), 1);
        assert_eq!(begun.load(Ordering::SeqCst), 1);
        assert_eq!(closed.load(Ordering::SeqCst), 1);
        let ready = output(ready, state.endpoint.generation).await;
        let bootstrap = step(
            &mut state,
            ready,
            endpoint::DrainStatus::NoExecutorJoined,
            &begun,
            &closed,
        );
        assert!(!state.endpoint.retiring);
        assert!(bootstrap.units() > 0);
        drop(bootstrap); // No new authentication/network task is executed.
        assert!(stream.next().await.is_none());
    }

    #[tokio::test]
    #[ignore = "requires FERREX_ENDPOINT_TEST_ROOT and isolated XDG paths"]
    async fn endpoint_staged_drain_retains_original_state_and_blocks_old_reducers()
     {
        isolated_root();
        let owner = Uuid::new_v4();
        let original = "http://127.0.0.1:9";
        let mut state = authenticated_state(original, owner);
        let media =
            ferrex_model::MediaID::Movie(ferrex_model::MovieID::new_uuid());
        state.domains.player.state.current_media_id = Some(media);
        let operation = Uuid::new_v4();
        state.domains.ui.state.channels.save_command_id = Some(operation);
        let generation = state.endpoint.generation;
        let original_api = state.api_service.clone();
        let begun = AtomicUsize::new(0);
        let closed = AtomicUsize::new(0);
        let first = step(
            &mut state,
            Message::Select("127.0.0.1:10".into()),
            endpoint::DrainStatus::Pending,
            &begun,
            &closed,
        );
        let progress = output(first, generation).await;
        assert_eq!(
            step(
                &mut state,
                progress,
                endpoint::DrainStatus::Pending,
                &begun,
                &closed
            )
            .units(),
            0
        );
        assert!(state.endpoint.retirement_complete());
        assert!(state.endpoint.draining());
        assert_eq!(state.endpoint.retained_count(), 0);
        assert!(Arc::ptr_eq(&original_api, &state.api_service));
        assert_eq!(state.domains.player.state.current_media_id, Some(media));
        let auth_before = format!("{:?}", state.domains.auth.state.auth_flow);
        let library_before = format!("{:?}", state.domains.library.state);
        for message in [DomainMessage::Auth(AuthMessage::LogoutComplete),
            DomainMessage::Library(crate::domains::library::messages::LibraryMessage::UpdateLibraryFormName("stale-catalog".into()))] {
            let stale = DomainMessage::EndpointScoped { generation, message: Box::new(message) };
            assert_eq!(crate::update::update(&mut state, stale).units(), 0);
        }
        assert_eq!(
            auth_before,
            format!("{:?}", state.domains.auth.state.auth_flow)
        );
        assert_eq!(
            library_before,
            format!("{:?}", state.domains.library.state)
        );
        for destination in ["127.0.0.1:11", original] {
            drop(step(
                &mut state,
                Message::Select(destination.into()),
                endpoint::DrainStatus::Pending,
                &begun,
                &closed,
            ));
        }
        drop(step(
            &mut state,
            Message::Select("https://user:secret@server".into()),
            endpoint::DrainStatus::Pending,
            &begun,
            &closed,
        ));
        assert_eq!(
            state.endpoint.pending_selection().unwrap().destination,
            original
        );
        assert_eq!(
            step(
                &mut state,
                Message::DrainProgress { generation },
                endpoint::DrainStatus::Refused,
                &begun,
                &closed
            )
            .units(),
            0
        );
        assert!(state.endpoint.error.is_some());
        assert_eq!(state.endpoint.generation, generation);
        assert!(Arc::ptr_eq(&original_api, &state.api_service));
        assert_eq!(state.domains.player.state.current_media_id, Some(media));
        assert_eq!(begun.load(Ordering::SeqCst), 1);
        assert_eq!(closed.load(Ordering::SeqCst), 0);
        assert_eq!(
            step(
                &mut state,
                Message::Retired { generation },
                endpoint::DrainStatus::ExecutorDrained,
                &begun,
                &closed
            )
            .units(),
            0
        );
        let ready = step(
            &mut state,
            Message::DrainProgress { generation },
            endpoint::DrainStatus::ExecutorDrained,
            &begun,
            &closed,
        );
        assert_ne!(state.endpoint.generation, generation);
        assert!(!Arc::ptr_eq(&original_api, &state.api_service));
        assert_eq!(state.endpoint.retained_count(), 1);
        assert_eq!(
            state
                .endpoint
                .recoveries(original, owner)
                .next()
                .unwrap()
                .retained_state()
                .domains
                .ui
                .state
                .channels
                .save_command_id,
            Some(operation)
        );
        assert_eq!(begun.load(Ordering::SeqCst), 1);
        assert_eq!(closed.load(Ordering::SeqCst), 1);
        let ready = output(ready, state.endpoint.generation).await;
        drop(step(
            &mut state,
            ready,
            endpoint::DrainStatus::ExecutorDrained,
            &begun,
            &closed,
        ));
        assert!(!state.endpoint.retiring);
        assert_eq!(
            step(
                &mut state,
                Message::DrainProgress { generation },
                endpoint::DrainStatus::ExecutorDrained,
                &begun,
                &closed
            )
            .units(),
            0
        );
    }
}
