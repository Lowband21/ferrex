use super::*;
use ferrex_model::LibraryLikeMut;

async fn request(visit: u64, kind: Kind) -> Request {
    let client = ferrex_player_api::ApiClient::new("http://127.0.0.1:9".into());
    client
        .set_token(Some(ferrex_core::player_prelude::AuthToken {
            access_token: "fixture".into(),
            refresh_token: "fixture".into(),
            expires_in: 3600,
            session_id: None,
            device_session_id: None,
            user_id: None,
            scope: Default::default(),
        }))
        .await;
    Request {
        id: Uuid::new_v4(),
        target: Target {
            library: LibraryId::new(),
            correlation: Some(Uuid::new_v4()),
            visit,
        },
        kind,
        consent: None,
        previous: None,
        session: client.admin_session().unwrap(),
    }
}
#[tokio::test]
async fn cancel_invalidates_preparation_and_late_completion_cannot_reopen_it() {
    let request = request(3, Kind::Prepare).await;
    let mut controls = Controls {
        visit: Some(3),
        pending: Some(request.clone()),
        ..Default::default()
    };
    controls.cancel(&request.target, request.id);
    assert!(!controls.accept(&request, true));
    assert!(controls.confirmation.is_none());
    assert!(controls.entries.is_empty());
}
#[tokio::test]
async fn obsolete_cancel_and_completion_do_not_retire_replacement_preview() {
    let old = request(3, Kind::Prepare).await;
    let mut current = old.clone();
    current.id = Uuid::new_v4();
    let mut controls = Controls {
        visit: Some(3),
        pending: Some(current.clone()),
        ..Default::default()
    };
    controls.cancel(&old.target, old.id);
    assert!(!controls.accept(&old, true));
    assert_eq!(controls.pending.as_ref().unwrap().id, current.id);
    assert!(controls.accept(&current, true));
}
#[tokio::test]
async fn changed_visit_or_denied_authority_discards_completion_without_publishing()
 {
    for (visit, authority_current) in [(4, true), (3, false)] {
        let request = request(3, Kind::Check).await;
        let mut controls = Controls {
            visit: Some(visit),
            pending: Some(request.clone()),
            ..Default::default()
        };
        assert!(!controls.accept(&request, authority_current));
        assert!(controls.entries.is_empty());
        assert!(controls.confirmation.is_none());
        assert!(controls.pending.is_none());
    }
}

async fn admitted() -> (State, Target) {
    use ferrex_core::player_prelude::{Library, LibraryType, UserPermissions};
    let mut state = State::new("http://127.0.0.1:9".into());
    let mut library = Library::new(
        "Own scan QA".into(),
        LibraryType::Movies,
        vec![std::env::temp_dir().join("ferrex-synthetic-scan-fixture")],
    );
    library.enabled = true;
    let id = library.id;
    *state.media_repo.write() = Some(
        crate::infra::repository::media_repo::MediaRepo::new(
            rkyv::to_bytes::<rkyv::rancor::Error>(&vec![library]).unwrap(),
        )
        .unwrap(),
    );
    let account = Uuid::new_v4();
    state.is_authenticated = true;
    state.domains.auth.state.is_authenticated = true;
    state.domains.auth.state.user_permissions = Some(UserPermissions {
        user_id: account,
        permissions: std::collections::HashMap::from([(
            "libraries:scan".into(),
            true,
        )]),
        ..Default::default()
    });
    state
        .companion_api
        .set_token(Some(ferrex_core::player_prelude::AuthToken {
            access_token: "fixture".into(),
            refresh_token: "fixture".into(),
            expires_in: 3600,
            session_id: None,
            device_session_id: None,
            user_id: Some(account),
            scope: Default::default(),
        }))
        .await;
    state.domains.settings.workspace.identity = Some(account);
    state.domains.settings.workspace.session =
        Some(state.companion_api.admin_session().unwrap());
    state.domains.settings.current_section = SettingsSection::Libraries;
    state.domains.ui.state.view = ViewState::UserSettings;
    let _ = workspace::begin_viewport(&mut state, 0.0);
    state.domains.settings.workspace.scans.visit = epoch(&state);
    let target = target(&state, id).unwrap();
    assert!(enabled(&state, &target, Kind::Start));
    (state, target)
}

pub(crate) async fn completed_fixture() -> (State, Target) {
    let (mut state, old) = admitted().await;
    use ferrex_player_api::services::api::ApiService;
    let mut user =
        ferrex_player_api::testing::TestApiService::new("http://127.0.0.1:9")
            .fetch_current_user()
            .await
            .unwrap();
    user.id = state
        .domains
        .auth
        .state
        .user_permissions
        .as_ref()
        .unwrap()
        .user_id;
    state.domains.auth.state.auth_flow =
        crate::domains::auth::types::AuthenticationFlow::Authenticated {
            user: user.clone(),
            mode: crate::domains::auth::types::AuthenticationMode::Online,
        };
    let now = chrono::Utc::now();
    state.content_access =
        Some(ferrex_player_api::testing::stubs::api::access_receipt(
            ferrex_core::domain::content_access::ContentAccessSnapshot {
                account_id: user.id,
                server_id: Uuid::new_v4(),
                policy_revision: 1,
                corpus_revision: 1,
                permitted_library_ids: vec![old.library],
                verified_at: now,
                expires_at: now + chrono::Duration::hours(1),
            },
        ));
    crate::connection::testing::bind(&mut state);
    let mut intent = Intent::new(vec![]);
    intent.dispatched = true;
    let scan = Uuid::new_v4();
    let canonical = Some(Uuid::new_v4());
    intent.accepted = Some(scan);
    intent.canonical = canonical;
    intent.terminal = Some(super::super::TerminalFact {
        scan_id: scan,
        canonical,
        status: ferrex_core::player_prelude::ScanLifecycleStatus::Completed,
        sequence: 3,
        observed_at: chrono::Utc::now(),
    });
    let mut observation = Observation::local(Some(intent));
    observation.checked = true;
    observation.active_manual = Some(false);
    state
        .domains
        .settings
        .workspace
        .scans
        .entries
        .insert(old.library, observation);
    let target = target(&state, old.library).unwrap();
    (state, target)
}

/// Return the actual pending read callback with an explicit completed fixture;
/// the native layout case never polls a transport or creates a scan command.
pub(crate) fn completed_preparation(state: &State) -> Message {
    let request = state
        .domains
        .settings
        .workspace
        .scans
        .pending
        .clone()
        .expect("current native preparation");
    let observation = state.domains.settings.workspace.scans.entries
        [&request.target.library]
        .clone();
    Message::Finished(request, Ok(observation))
}

#[tokio::test]
async fn copy_uses_exact_current_or_original_ids_and_rejects_stale_targets() {
    use super::super::{Previous, Status};
    use ferrex_core::player_prelude::ScanLifecycleStatus;
    use futures::StreamExt;
    async fn copied(task: Task<DomainMessage>) -> Vec<String> {
        let Some(mut stream) = iced_runtime::task::into_stream(task) else {
            return vec![];
        };
        let mut copied = vec![];
        while let Some(action) = stream.next().await {
            match action {
                iced_runtime::Action::Clipboard(
                    iced_runtime::clipboard::Action::Write { contents, .. },
                ) => copied.push(contents),
                other => panic!(
                    "Copy must have only a local clipboard effect: {other:?}"
                ),
            }
        }
        copied
    }
    let (mut state, mut target) = admitted().await;
    let current = Uuid::from_u128(11);
    let original = Uuid::from_u128(12);
    let current_scan = Uuid::from_u128(21);
    let original_scan = Uuid::from_u128(22);
    let current_run = Uuid::from_u128(31);
    let original_run = Uuid::from_u128(32);
    let mut intent = Intent::new(vec![Previous {
        correlation: original,
        dispatched: true,
        scan_id: Some(original_scan),
        canonical: None,
        disposition: None,
        terminal: None,
        status: None,
    }]);
    intent.correlation = current;
    intent.dispatched = true;
    let mut observation = Observation::local(Some(intent.clone()));
    observation.scan = Some(Status {
        scan_id: current_scan,
        correlation_id: Some(current_run),
        status: ScanLifecycleStatus::Completed,
        sequence: 3,
    });
    observation.previous.insert(
        original,
        Status {
            scan_id: original_scan,
            correlation_id: Some(original_run),
            status: ScanLifecycleStatus::Completed,
            sequence: 2,
        },
    );
    state
        .domains
        .settings
        .workspace
        .scans
        .entries
        .insert(target.library, observation);
    target.correlation = Some(current);
    for (request, scan, run) in [
        (current, current_scan, current_run),
        (original, original_scan, original_run),
    ] {
        let task =
            update(&mut state, Message::CopyDetails(target.clone(), request))
                .task;
        assert_eq!(
            copied(task).await,
            vec![format!(
                "Request {request}\nScan {scan}\nRun correlation {run}"
            )]
        );
    }
    let mut old_visit = target.clone();
    old_visit.visit = old_visit.visit.wrapping_sub(1);
    let mut wrong_library = target.clone();
    wrong_library.library = LibraryId::new();
    let mut old_request = target.clone();
    old_request.correlation = Some(original);
    for (target, request) in [
        (old_visit, current),
        (wrong_library, current),
        (old_request, current),
        (target.clone(), Uuid::new_v4()),
    ] {
        assert!(
            copied(
                update(&mut state, Message::CopyDetails(target, request)).task
            )
            .await
            .is_empty()
        );
    }
    state
        .domains
        .auth
        .state
        .user_permissions
        .as_mut()
        .unwrap()
        .permissions
        .clear();
    assert!(
        copied(
            update(&mut state, Message::CopyDetails(target.clone(), current))
                .task
        )
        .await
        .is_empty()
    );
    state
        .domains
        .auth
        .state
        .user_permissions
        .as_mut()
        .unwrap()
        .permissions
        .insert("libraries:scan".into(), true);
    state.companion_api.set_token(None).await;
    assert!(
        copied(
            update(&mut state, Message::CopyDetails(target.clone(), current))
                .task
        )
        .await
        .is_empty()
    );
    assert_eq!(
        state.domains.settings.workspace.scans.entries[&target.library]
            .intent
            .as_ref(),
        Some(&intent)
    );
    assert!(state.domains.settings.workspace.scans.pending.is_none());
}

#[tokio::test]
async fn permission_busy_destructive_and_old_visit_refuse_native_start_messages()
 {
    let (mut state, target) = admitted().await;
    state
        .domains
        .auth
        .state
        .user_permissions
        .as_mut()
        .unwrap()
        .permissions
        .clear();
    let _ = update(&mut state, Message::Start(target.clone()));
    assert!(state.domains.settings.workspace.scans.pending.is_none());
    state
        .domains
        .auth
        .state
        .user_permissions
        .as_mut()
        .unwrap()
        .permissions
        .insert("libraries:scan".into(), true);
    state.domains.settings.workspace.busy = true;
    let _ = update(&mut state, Message::Start(target.clone()));
    assert!(state.domains.settings.workspace.scans.pending.is_none());
    state.domains.settings.workspace.busy = false;
    state.domains.ui.state.library_maintenance_in_flight =
        Some(crate::domains::ui::LibraryMaintenanceAction::ClearAllData);
    let _ = update(&mut state, Message::Start(target.clone()));
    assert!(state.domains.settings.workspace.scans.pending.is_none());
    state.domains.ui.state.library_maintenance_in_flight = None;
    assert!(enabled(&state, &target, Kind::Start));
    let _ = workspace::begin_viewport(&mut state, 0.0);
    let _ = update(&mut state, Message::Start(target));
    assert!(state.domains.settings.workspace.scans.pending.is_none());
}

#[tokio::test]
async fn canceled_preview_and_permission_loss_cannot_confirm_new_scan() {
    let (mut state, target) = admitted().await;
    let preview = Uuid::new_v4();
    let observation = {
        let mut observation = Observation::local(None);
        observation.checked = true;
        observation.active_manual = Some(false);
        observation
    };
    state.domains.settings.workspace.scans.confirmation = Some(Preview {
        id: preview,
        target: target.clone(),
        observation: observation.clone(),
    });
    state
        .domains
        .auth
        .state
        .user_permissions
        .as_mut()
        .unwrap()
        .permissions
        .clear();
    let _ = update(
        &mut state,
        Message::ConfirmPrepareScan(target.clone(), preview),
    );
    assert!(state.domains.settings.workspace.scans.pending.is_none());
    state
        .domains
        .auth
        .state
        .user_permissions
        .as_mut()
        .unwrap()
        .permissions
        .insert("libraries:scan".into(), true);
    let _ = update(
        &mut state,
        Message::CancelPrepareScan(target.clone(), preview),
    );
    let _ = update(
        &mut state,
        Message::ConfirmPrepareScan(target.clone(), preview),
    );
    assert!(state.domains.settings.workspace.scans.pending.is_none());
    let new_preview = Uuid::new_v4();
    state.domains.settings.workspace.scans.confirmation = Some(Preview {
        id: new_preview,
        target: target.clone(),
        observation,
    });
    let _ = update(
        &mut state,
        Message::ConfirmPrepareScan(target.clone(), preview),
    );
    assert!(state.domains.settings.workspace.scans.pending.is_none());
    let _ =
        update(&mut state, Message::ConfirmPrepareScan(target, new_preview));
    assert_eq!(
        state
            .domains
            .settings
            .workspace
            .scans
            .pending
            .as_ref()
            .unwrap()
            .kind,
        Kind::New
    );
    // Task is intentionally not polled: only the admitted confirmation schedules work.
}

#[tokio::test]
async fn permission_loss_or_replacement_login_discards_preparation_completion()
{
    for replace_login in [false, true] {
        let (mut state, target) = admitted().await;
        let request = Request {
            id: Uuid::new_v4(),
            target,
            kind: Kind::Prepare,
            consent: None,
            previous: None,
            session: state.domains.settings.workspace.session.clone().unwrap(),
        };
        state.domains.settings.workspace.scans.pending = Some(request.clone());
        if replace_login {
            state.companion_api.set_token(None).await;
        } else {
            state
                .domains
                .auth
                .state
                .user_permissions
                .as_mut()
                .unwrap()
                .permissions
                .clear();
        }
        let result = {
            let mut observation = Observation::local(None);
            observation.checked = true;
            observation.active_manual = Some(false);
            observation
        };
        let _ = update(&mut state, Message::Finished(request, Ok(result)));
        assert!(
            state
                .domains
                .settings
                .workspace
                .scans
                .confirmation
                .is_none()
        );
        assert!(state.domains.settings.workspace.scans.entries.is_empty());
    }
}
