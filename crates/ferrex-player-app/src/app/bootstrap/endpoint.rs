//! Single ordinary endpoint replacement, using the same State/service factory.
use ferrex_player_api::ApiClient;
use ferrex_player_auth::storage::AuthStorage;
use ferrex_player_ui::endpoint::{self, Message};
use ferrex_player_ui::{
    common::messages::DomainMessage, domains::settings::persistence,
    state::State,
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
    let message = match message {
        Message::SelectForPicker {
            destination,
            picker,
            request,
        } if state.connection.picker_token() == Some(picker)
            && (ferrex_player_ui::domains::auth::server_recovery::current(state).is_some_and(|draft| draft.lookup == Some(request))
                || ferrex_player_ui::domains::ui::views::tenfoot::access::server_lookup(state) == Some(request)) => {
            Message::Select(destination)
        }
        Message::SelectForPicker { .. } => return Task::none(),
        message => message,
    };
    let restart = matches!(message, Message::RestartCurrent);
    // A completion from clearing credentials cannot replace a newer explicit
    // server choice while its publication/native-playback drain is in progress.
    if restart && state.endpoint.draining() {
        return Task::none();
    }
    let restart_preparation = if restart {
        // Replacing the route uses the lifecycle's existing same-server
        // transition too, so old effects lose their epoch after sign-out.
        let (opened, result) = ferrex_player_ui::connection::open_picker(state);
        if !opened {
            return Task::none();
        }
        ferrex_player_ui::connection::settle(state, result)
    } else {
        Task::none()
    };
    let message = if restart {
        Message::Select(state.selected_endpoint.clone())
    } else {
        message
    };
    match message {
        Message::RestartCurrent | Message::SelectForPicker { .. } => {
            unreachable!("restart resolved to current profile")
        }
        Message::DrainProgress => {
            if !state.endpoint.draining() {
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
            let destination = match ApiClient::normalize_profile(&raw) {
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
            if !restart
                && ApiClient::normalize_profile(&state.selected_endpoint)
                    .ok()
                    .as_ref()
                    == Some(&destination)
            {
                return Task::none();
            }
            // Only the lifecycle's server picker chooses a server (D6): the
            // replacement reports the choice, and that report starts the
            // epoch that fences every output of the replaced services.
            if !restart && !state.connection.picker_open() {
                state.endpoint.error =
                    Some("Open Change server to choose a server.".into());
                return Task::none();
            }
            let original_endpoint = state.server_url.clone();
            let original_account = match &state.domains.auth.state.auth_flow {
                ferrex_player_auth::types::AuthenticationFlow::Authenticated { user, .. } => Some(user.id),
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
            let closing = state.direct_connection.as_ref().map(|c| c.close());
            drop(state.endpoint.chain_retirement(Box::pin(async move {
                retirement.await;
                if let Some(closing) = closing {
                    let _ = closing.await;
                }
            })));
            state.endpoint.stage_selection(endpoint::PendingSelection {
                destination,
                restore_session: !restart,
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
                restart_preparation,
                drain,
                publication_progress(state),
            ])
        }
    }
}

/// The drain progresses once every prior publication finished. The root
/// fences it by the current epoch, which a drain never changes.
fn publication_progress(state: &State) -> Task<DomainMessage> {
    let Some(retirement) = state.endpoint.retirement_barrier() else {
        return Task::none();
    };
    Task::perform(retirement, |_| {
        DomainMessage::Endpoint(Message::DrainProgress)
    })
}

/// The existing single State/service factory, after both positive barriers.
/// The services are new, even for the address they replace, so the lifecycle
/// is told `ServerChosen` here (D6): its new epoch fences every output of the
/// replaced State before any of them can arrive.
fn replace_endpoint(
    state: &mut State,
    selection: endpoint::PendingSelection,
    before_rebind: impl FnOnce(&mut State) -> Task<DomainMessage>,
    preserve_local_shell: impl FnOnce(&mut State, &mut State),
) -> Task<DomainMessage> {
    let previous_epoch = state.connection.epoch();
    let teardown = before_rebind(state);
    let mut replacement = State::new_with_interface_mode(
        selection.destination.clone(),
        state.interface_mode,
    );
    let settings = state.domains.settings.folder.clone();
    persistence::open(&mut replacement, settings);
    replacement.skip_stored_session = !selection.restore_session;
    replacement.endpoint.error = AuthStorage::new()
        .and_then(|storage| {
            let given = super::given_address();
            storage.save_selected_endpoint(
                &selection.destination,
                given.as_deref(),
            )
        })
        .err()
        .map(|_| "Server changed. Address not saved.".into());
    ferrex_player_ui::domains::ui::views::tenfoot::access::phone::transfer(
        state,
        &mut replacement,
        &selection.destination,
    );
    replacement.wallpapers = std::mem::take(&mut state.wallpapers);
    // One lifecycle for the whole run: it learns of the new services below.
    replacement.connection = std::mem::take(&mut state.connection);
    replacement.runtime_config = std::mem::take(&mut state.runtime_config);
    replacement.window_size = state.window_size;
    replacement.window_position = state.window_position;
    replacement.is_fullscreen = state.is_fullscreen;
    if let Some(main) = state
        .windows
        .get(ferrex_player_ui::domains::ui::windows::WindowKind::Main)
    {
        replacement.windows.set(
            ferrex_player_ui::domains::ui::windows::WindowKind::Main,
            main,
        );
    }
    preserve_local_shell(state, &mut replacement);
    let mut history = std::mem::take(&mut state.endpoint);
    history.finish_retirement();
    history.error = replacement.endpoint.error.take();
    let retired = std::mem::replace(state, replacement);
    history.retain(
        selection.original_endpoint,
        selection.original_account,
        retired,
    );
    state.endpoint = history;
    ferrex_player_ui::infra::service_registry::init_registry(
        state.image_service.clone(),
    );
    // Another server ends the session and probes it; the same server starts
    // the session over from what is stored. Either way the new State's
    // login flow or sign-in follows from the lifecycle's next states.
    let chosen = ferrex_player_ui::connection::server_chosen(state);
    let chosen = ferrex_player_ui::connection::settle(state, chosen);
    Task::batch([endpoint::fence(teardown, previous_epoch), chosen])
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
        replacement.connection.epoch()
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
    use ferrex_core::{
        domain::content_access::ContentAccessSnapshot, player_prelude::User,
    };
    use ferrex_player_auth::{
        messages::AuthMessage,
        types::{AuthenticationFlow, AuthenticationMode},
    };
    use ferrex_player_ui::common::messages::ContentTaskAuthority;
    use ferrex_player_ui::connection::{self, testing};
    use ferrex_player_ui::domains::ui::{
        types::ViewState, windows::WindowKind,
    };
    use iced::futures::{FutureExt, StreamExt};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use uuid::Uuid;

    #[tokio::test]
    #[ignore = "requires FERREX_ENDPOINT_TEST_ROOT and isolated XDG paths"]
    async fn endpoint_code_choice_requires_the_unchanged_draft_until_drain_begins()
     {
        isolated_root();
        use ferrex_player_auth::messages::ServerRecoveryMessage as Edit;
        use ferrex_player_ui::domains::auth::server_recovery as editor;
        let mut state = State::new("http://127.0.0.1:9".into());
        testing::signed_out(&mut state);
        let epoch = state.connection.epoch();
        drop(editor::update(&mut state, Edit::Open { epoch }));
        let visit = editor::current(&state).unwrap().visit;
        let request = Uuid::new_v4();
        state.domains.auth.server_editor.as_mut().unwrap().lookup =
            Some(request);
        let picker = state.connection.picker_token().unwrap();
        let choice = Message::SelectForPicker {
            destination: "http://different.invalid".into(),
            picker,
            request,
        };
        let begun = AtomicUsize::new(0);
        let closed = AtomicUsize::new(0);
        drop(editor::update(
            &mut state,
            Edit::Edit {
                visit,
                value: "edited after lookup".into(),
            },
        ));
        drop(step(
            &mut state,
            choice.clone(),
            endpoint::DrainStatus::NoExecutorJoined,
            &begun,
            &closed,
        ));
        assert_eq!(begun.load(Ordering::SeqCst), 0);
        assert_eq!(state.selected_endpoint, "http://127.0.0.1:9");
        state.domains.auth.server_editor.as_mut().unwrap().lookup =
            Some(request);
        drop(step(
            &mut state,
            choice,
            endpoint::DrainStatus::NoExecutorJoined,
            &begun,
            &closed,
        ));
        assert_eq!(
            begun.load(Ordering::SeqCst),
            1,
            "a still-owned resolved choice starts ordinary retirement"
        );
    }

    #[tokio::test]
    #[ignore = "requires FERREX_ENDPOINT_TEST_ROOT and isolated XDG paths"]
    async fn endpoint_queued_code_choice_is_refused_after_picker_reopens() {
        isolated_root();
        let mut state =
            authenticated_state("http://127.0.0.1:9", Uuid::new_v4());
        pick(&mut state);
        let old = state.connection.picker_token().unwrap();
        drop(connection::picker_cancelled(&mut state));
        pick(&mut state);
        assert_ne!(state.connection.picker_token(), Some(old));
        let begun = AtomicUsize::new(0);
        let closed = AtomicUsize::new(0);
        drop(step(
            &mut state,
            Message::SelectForPicker {
                destination: "http://different.invalid".into(),
                picker: old,
                request: Uuid::new_v4(),
            },
            endpoint::DrainStatus::NoExecutorJoined,
            &begun,
            &closed,
        ));
        assert_eq!(begun.load(Ordering::SeqCst), 0);
        assert_eq!(closed.load(Ordering::SeqCst), 0);
        assert_eq!(state.selected_endpoint, "http://127.0.0.1:9");
        assert!(state.is_authenticated);
    }

    #[tokio::test]
    #[ignore = "requires FERREX_ENDPOINT_TEST_ROOT and isolated XDG paths"]
    async fn endpoint_direct_route_restart_closes_old_capability_and_preserves_pin()
     {
        isolated_root();
        let descriptor = ferrex_model::connection::ConnectionDescriptor {
            version: 1,
            server_id: Uuid::new_v4(),
            endpoint_key: "11".repeat(32),
            addresses: vec!["127.0.0.1:9".into()],
            directory_url: None,
            relay_url: None,
        };
        let link = descriptor.to_link().unwrap();
        let mut state = authenticated_state(&link, Uuid::new_v4());
        let original = state.direct_connection.as_ref().unwrap().clone();
        let route = original.base_url().to_owned();
        let scope = state.server_url.clone();
        let api = state.api_service.clone();
        assert_eq!(scope, descriptor.identity_key().unwrap());
        assert_eq!(state.selected_endpoint, link);
        let begun = AtomicUsize::new(0);
        let closed = AtomicUsize::new(0);
        let epoch = state.connection.epoch();
        let task = step(
            &mut state,
            Message::RestartCurrent,
            endpoint::DrainStatus::NoExecutorJoined,
            &begun,
            &closed,
        );
        assert_eq!(format!("{:?}", original.status()), "Closed");
        let progress = output(task, epoch).await;
        drop(step(
            &mut state,
            progress,
            endpoint::DrainStatus::NoExecutorJoined,
            &begun,
            &closed,
        ));
        assert_eq!(state.server_url, scope);
        assert_eq!(state.selected_endpoint, link);
        assert_ne!(state.direct_connection.as_ref().unwrap().base_url(), route);
        assert!(!state.is_authenticated);
        assert!(!Arc::ptr_eq(&api, &state.api_service));
        assert!(state.connection.epoch() > epoch);
        assert_eq!(state.endpoint.retained_count(), 1);
        assert_eq!(begun.load(Ordering::SeqCst), 1);
        assert_eq!(closed.load(Ordering::SeqCst), 1);
        state
            .direct_connection
            .as_ref()
            .unwrap()
            .close()
            .await
            .unwrap();
    }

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

    async fn output(task: Task<DomainMessage>, epoch: u64) -> Message {
        let mut stream = iced_runtime::task::into_stream(task)
            .expect("endpoint output Task");
        while let Some(action) = stream.next().await {
            if let iced_runtime::Action::Output(message) = action
                && let Some(DomainMessage::Endpoint(message)) =
                    endpoint::admit(message, epoch)
            {
                return message;
            }
        }
        panic!("typed endpoint output");
    }

    /// The server editor is the lifecycle's server picker (D6): open it.
    fn pick(state: &mut State) {
        let (opened, result) = connection::open_picker(state);
        assert!(opened, "the lifecycle offers Change server");
        drop(connection::settle(state, result));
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
            Some(ferrex_player_ui::infra::preset_stubs::api::access_receipt(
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
        testing::bind(&mut state);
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
        let settings = state.domains.settings.folder.clone();
        let original_epoch = state.connection.epoch();
        let original_api = state.api_service.clone();
        let begun = AtomicUsize::new(0);
        let closed = AtomicUsize::new(0);
        // Only the lifecycle's picker chooses a server: its report is what
        // starts the epoch that fences the replaced services.
        assert_eq!(
            step(
                &mut state,
                Message::Select("127.0.0.1:10/api/v1".into()),
                endpoint::DrainStatus::NoExecutorJoined,
                &begun,
                &closed,
            )
            .units(),
            0
        );
        assert!(!state.endpoint.draining());
        pick(&mut state);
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
        let progress = output(progress, original_epoch).await;
        drop(step(
            &mut state,
            progress,
            endpoint::DrainStatus::NoExecutorJoined,
            &begun,
            &closed,
        ));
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
        assert_eq!(state.domains.settings.folder, settings);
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
        // The new services started a new epoch: the old ones' completions
        // are dropped, the session ended and the new server is probed.
        assert!(state.connection.epoch() > original_epoch);
        let stale = DomainMessage::EndpointScoped {
            epoch: original_epoch,
            message: Box::new(DomainMessage::Auth(AuthMessage::LogoutComplete)),
        };
        assert!(endpoint::admit(stale, state.connection.epoch()).is_none());
        assert!(state.connection.authority().is_none());
        assert_eq!(testing::requested(&state), Some("probe"));
        let replacement_epoch = state.connection.epoch();
        pick(&mut state);
        let next = step(
            &mut state,
            Message::Select("127.0.0.1:11".into()),
            endpoint::DrainStatus::NoExecutorJoined,
            &begun,
            &closed,
        );
        let progress = output(next, replacement_epoch).await;
        drop(step(
            &mut state,
            progress,
            endpoint::DrainStatus::NoExecutorJoined,
            &begun,
            &closed,
        ));
        assert_eq!(state.endpoint.retained_count(), 2);
        assert!(state.connection.epoch() > replacement_epoch);
        // A finished drain's late progress changes nothing.
        assert_eq!(
            step(
                &mut state,
                Message::DrainProgress,
                endpoint::DrainStatus::NoExecutorJoined,
                &begun,
                &closed
            )
            .units(),
            0
        );
        let before = state.connection.epoch();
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
        assert_eq!(state.connection.epoch(), before);
        assert_eq!(state.server_url, "http://127.0.0.1:11");
    }

    #[tokio::test]
    #[ignore = "requires FERREX_ENDPOINT_TEST_ROOT and isolated XDG paths"]
    async fn endpoint_reentry_waits_for_all_prior_auth_publications() {
        isolated_root();
        let original = "http://127.0.0.1:9";
        let mut state = State::new(original.into());
        testing::signed_out(&mut state);
        pick(&mut state);
        let epoch = state.connection.epoch();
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
        assert_eq!(state.connection.epoch(), epoch);
        assert!(Arc::ptr_eq(&original_api, &state.api_service));
        let mut stream = iced_runtime::task::into_stream(latest).unwrap();
        assert!(stream.next().now_or_never().is_none());
        assert!(!witness.exists());
        assert_eq!(
            step(
                &mut state,
                Message::DrainProgress,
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
            endpoint::admit(progress, epoch)
        else {
            panic!("typed progress");
        };
        drop(step(
            &mut state,
            progress,
            endpoint::DrainStatus::NoExecutorJoined,
            &begun,
            &closed,
        ));
        assert!(state.connection.epoch() > epoch);
        assert_eq!(state.server_url, original);
        assert!(!Arc::ptr_eq(&original_api, &state.api_service));
        // B was never constructed or archived; only the actual original A was retired.
        assert_eq!(state.endpoint.retained_count(), 1);
        assert_eq!(begun.load(Ordering::SeqCst), 1);
        assert_eq!(closed.load(Ordering::SeqCst), 1);
        // New services for the original address: the lifecycle starts the
        // session over from what is stored, on the new State.
        assert_eq!(testing::requested(&state), Some("read"));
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
        let epoch = state.connection.epoch();
        let original_api = state.api_service.clone();
        let begun = AtomicUsize::new(0);
        let closed = AtomicUsize::new(0);
        pick(&mut state);
        let first = step(
            &mut state,
            Message::Select("127.0.0.1:10".into()),
            endpoint::DrainStatus::Pending,
            &begun,
            &closed,
        );
        let progress = output(first, epoch).await;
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
            DomainMessage::Library(ferrex_player_library::messages::LibraryMessage::LibrariesLoaded(Err("stale-catalog".into())))] {
            let stale = DomainMessage::EndpointScoped { epoch, message: Box::new(message) };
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
                Message::DrainProgress,
                endpoint::DrainStatus::Refused,
                &begun,
                &closed
            )
            .units(),
            0
        );
        assert!(state.endpoint.error.is_some());
        assert_eq!(state.connection.epoch(), epoch);
        assert!(Arc::ptr_eq(&original_api, &state.api_service));
        assert_eq!(state.domains.player.state.current_media_id, Some(media));
        assert_eq!(begun.load(Ordering::SeqCst), 1);
        assert_eq!(closed.load(Ordering::SeqCst), 0);
        drop(step(
            &mut state,
            Message::DrainProgress,
            endpoint::DrainStatus::ExecutorDrained,
            &begun,
            &closed,
        ));
        assert!(state.connection.epoch() > epoch);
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
        assert_eq!(
            step(
                &mut state,
                Message::DrainProgress,
                endpoint::DrainStatus::ExecutorDrained,
                &begun,
                &closed
            )
            .units(),
            0
        );
    }

    /// Stage C's live bug (D6): a drain retargeted back to the original
    /// address builds fresh services for it, unauthenticated. The host
    /// reports `ServerChosen` for the same server, so the lifecycle starts
    /// the session over under a new epoch: nothing of the old State lands,
    /// and the new State restores the stored session, or starts the login
    /// flow when none is stored.
    #[tokio::test]
    #[ignore = "requires FERREX_ENDPOINT_TEST_ROOT and isolated XDG paths"]
    async fn endpoint_retarget_to_the_original_starts_the_session_over_on_the_new_services()
     {
        use ferrex_player_library::messages::LibraryMessage;
        isolated_root();
        let original = "http://127.0.0.1:9";
        for stored in [true, false] {
            let owner = Uuid::new_v4();
            let mut state = authenticated_state(original, owner);
            let epoch = state.connection.epoch();
            let authority = ContentTaskAuthority::capture(&state).unwrap();
            let snapshot = state.content_access.as_deref().cloned().unwrap();
            let original_api = state.api_service.clone();
            let begun = AtomicUsize::new(0);
            let closed = AtomicUsize::new(0);
            pick(&mut state);
            let first = step(
                &mut state,
                Message::Select("127.0.0.1:10".into()),
                endpoint::DrainStatus::Pending,
                &begun,
                &closed,
            );
            let progress = output(first, epoch).await;
            drop(step(
                &mut state,
                Message::Select(original.into()),
                endpoint::DrainStatus::Pending,
                &begun,
                &closed,
            ));
            drop(step(
                &mut state,
                progress,
                endpoint::DrainStatus::ExecutorDrained,
                &begun,
                &closed,
            ));
            // Fresh services for the same address, and a new epoch.
            assert_eq!(state.server_url, original);
            assert!(!Arc::ptr_eq(&original_api, &state.api_service));
            assert!(state.connection.epoch() > epoch);
            assert!(state.connection.authority().is_none());
            assert!(!authority.is_current(&state));
            assert_eq!(testing::requested(&state), Some("read"));
            // The old State's outputs, endpoint- or content-scoped, are dropped.
            let stale = |name: &str| {
                DomainMessage::Library(LibraryMessage::LibrariesLoaded(Err(
                    name.into(),
                )))
            };
            let content = |message| DomainMessage::ContentScoped {
                authority: authority.clone(),
                message: Box::new(message),
            };
            let before = format!("{:?}", state.domains.library.state);
            for message in [
                DomainMessage::EndpointScoped {
                    epoch,
                    message: Box::new(DomainMessage::Auth(
                        AuthMessage::LogoutComplete,
                    )),
                },
                content(stale("content-scoped")),
                DomainMessage::EndpointScoped {
                    epoch,
                    message: Box::new(content(stale("both"))),
                },
            ] {
                assert_eq!(
                    crate::update::update(&mut state, message).units(),
                    0
                );
            }
            assert_eq!(before, format!("{:?}", state.domains.library.state));
            if stored {
                // A usable stored session: probed, validated, verified, Ready.
                let server = connection::server_key(original).unwrap();
                let account = authority.authority.account.clone();
                drop(testing::answer_pending(
                    &mut state,
                    &server,
                    &account,
                    Ok(snapshot),
                ));
                let Some(connection::presentation::connection_lifecycle::ConnectionState::Ready {
                    authority: restored,
                    ..
                }) = state.connection.state().cloned()
                else {
                    panic!("Ready: {:?}", state.connection.state());
                };
                assert_eq!(restored.epoch, state.connection.epoch());
                assert_eq!(restored.account, account);
                assert!(state.is_authenticated);
                assert!(matches!(
                    state.domains.auth.state.auth_flow,
                    AuthenticationFlow::Authenticated { .. }
                ));
            } else {
                // None stored: the server is probed, then the login flow
                // starts on the new State.
                testing::signed_out(&mut state);
                assert!(matches!(
                    state.connection.state(),
                    Some(connection::presentation::connection_lifecycle::ConnectionState::SignedOut { .. })
                ));
                assert!(!state.is_authenticated);
                assert!(matches!(
                    state.domains.auth.state.auth_flow,
                    AuthenticationFlow::LoadingUsers
                ));
            }
        }
    }
}
