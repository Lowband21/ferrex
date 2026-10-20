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
    let mut library =
        Library::new("Own scan QA".into(), LibraryType::Movies, vec![]);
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
