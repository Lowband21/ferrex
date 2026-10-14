//! Foundation application of personal-channel effects. The feature reducer
//! owns presentation; captured API handles and existing playback own authority.
use super::{ChannelsMessage, ChannelsState, authoring, authoring::personal};
use crate::{
    common::messages::{ContentTaskAuthority, DomainMessage},
    domains::ui::{types::ViewState, windows::WindowKind},
    state::State,
};
use ferrex_player_auth::AuthenticationFlow;
use ferrex_player_search::SearchService;
use iced::{
    Subscription, Task,
    widget::{Id, operation::scroll_to, scrollable::AbsoluteOffset},
};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Scope {
    account: Option<Uuid>,
    authenticated: (bool, bool),
    server: String,
    api: usize,
    auth: usize,
}
impl Scope {
    fn capture(state: &State) -> Self {
        Self {
            account: match &state.domains.auth.state.auth_flow {
                AuthenticationFlow::Authenticated { user, .. } => Some(user.id),
                _ => None,
            },
            authenticated: (
                state.is_authenticated,
                state.domains.auth.state.is_authenticated,
            ),
            server: state.server_url.clone(),
            api: Arc::as_ptr(&state.api_service) as *const () as usize,
            auth: Arc::as_ptr(&state.domains.auth.state.auth_service)
                as *const () as usize,
        }
    }
}

fn authority(state: &State) -> Option<personal::model::Authority> {
    if !state.is_authenticated || !state.domains.auth.state.is_authenticated {
        return None;
    }
    if ContentTaskAuthority::capture(state)
        .is_some_and(|current| !current.is_current(state))
    {
        return None;
    }
    let AuthenticationFlow::Authenticated { user, .. } =
        &state.domains.auth.state.auth_flow
    else {
        return None;
    };
    Some(personal::model::Authority {
        epoch: state.domains.ui.state.channels.epoch,
        account_id: user.id,
        server: state.server_url.clone(),
        api_identity: Arc::as_ptr(&state.api_service) as *const () as usize,
    })
}

pub(super) fn visible(state: &State) -> bool {
    authority(state).is_some()
        && !state.domains.ui.state.channels.personal_finite
        && matches!(state.domains.ui.state.view, ViewState::Channels)
        && !state.domains.search.state.presentation.is_open()
        && state.windows.get(WindowKind::Main).is_some()
}

/// Called after every root update so logout, navigation and window closure
/// revoke reads even when they do not pass through the Channels reducer.
pub(crate) fn synchronize(state: &mut State) -> Task<DomainMessage> {
    let scope = Scope::capture(state);
    let content_changed = state
        .domains
        .ui
        .state
        .channels
        .personal_content
        .as_ref()
        .is_some_and(|old| !old.is_current(state));
    let channels = &mut state.domains.ui.state.channels;
    if content_changed
        || channels
            .personal_scope
            .as_ref()
            .is_some_and(|old| old != &scope)
    {
        *channels = ChannelsState {
            epoch: Uuid::new_v4(),
            server_url: Some(state.server_url.clone()),
            ..Default::default()
        };
    }
    if state.domains.ui.state.channels.epoch.is_nil() {
        state.domains.ui.state.channels.epoch = Uuid::new_v4();
    }
    state.domains.ui.state.channels.authoring_scope =
        Some(authoring::Scope::capture(state));
    state.domains.ui.state.channels.personal_scope = Some(scope);
    state.domains.ui.state.channels.server_url = Some(state.server_url.clone());
    let Some(authority) = authority(state) else {
        return Task::none();
    };
    let changed = state.domains.ui.state.channels.personal.authority.as_ref()
        != Some(&authority);
    if changed {
        // Capture synchronously; no task may obtain a replacement login's handle.
        let api = state.api_service.personal_channel_api();
        let content = ContentTaskAuthority::capture(state);
        let channels = &mut state.domains.ui.state.channels;
        channels.personal = personal::PersonalState::default();
        personal::update(
            &mut channels.personal,
            personal::Message::Bind(authority.clone()),
        );
        channels.personal_content = content;
        channels.personal_io = None;
        channels.personal_runtime = None;
        match api {
            Ok(api) => {
                channels.personal_playback =
                    super::personal_playback::Controller::new(api.clone());
                channels.personal_runtime =
                    Some(personal::runtime::Runtime::new(api.clone()));
                channels.personal_io = Some(personal::Io::new(
                    authority,
                    api,
                    state.api_service.clone(),
                    Arc::new(SearchService::new(
                        Some(state.api_service.clone()),
                        None,
                    )),
                ));
            }
            Err(error) => {
                channels.personal.capability_checked = true;
                channels.personal.error = Some(error.to_string());
            }
        }
    }
    let visible = visible(state);
    let effects = personal::update(
        &mut state.domains.ui.state.channels.personal,
        personal::Message::Visible(visible),
    );
    apply(state, effects)
}

pub(super) fn update(
    state: &mut State,
    message: personal::Message,
) -> Task<DomainMessage> {
    let bound = synchronize(state);
    if authority(state).as_ref()
        != state.domains.ui.state.channels.personal.authority.as_ref()
        || state.domains.ui.state.channels.personal.authority.is_none()
    {
        return bound;
    }
    if matches!(message, personal::Message::Back)
        && state
            .domains
            .ui
            .state
            .channels
            .personal_parent
            .as_ref()
            .is_some_and(|(authority, id, _, _)| {
                Some(authority)
                    == state
                        .domains
                        .ui
                        .state
                        .channels
                        .personal
                        .authority
                        .as_ref()
                    && state
                        .domains
                        .ui
                        .state
                        .channels
                        .personal
                        .presentation
                        .route
                        == personal::model::Route::Board(*id)
            })
    {
        let (_, _, parent, detail) = state
            .domains
            .ui
            .state
            .channels
            .personal_parent
            .take()
            .unwrap();
        parent.restore(&mut state.domains.ui.state, &mut state.tab_manager);
        let detail = detail.map(|saved| {
            crate::domains::ui::shell_ui::tenfoot::restore_personal_detail_return(state, saved)
        }).unwrap_or_else(Task::none);
        return Task::batch([bound, synchronize(state), detail]);
    }
    // Bind is a foundation event, never a way for a delayed task to rebind itself.
    if matches!(&message, personal::Message::Bind(a) if Some(a) != authority(state).as_ref())
    {
        return bound;
    }
    let effects = personal::update(
        &mut state.domains.ui.state.channels.personal,
        message,
    );
    Task::batch([bound, apply(state, effects)])
}

fn mapped(task: Task<personal::Message>) -> Task<DomainMessage> {
    task.map(|message| {
        DomainMessage::Ui(ChannelsMessage::Personal(message).into())
    })
}

fn apply(
    state: &mut State,
    effects: Vec<personal::Effect>,
) -> Task<DomainMessage> {
    let mut tasks = Vec::new();
    for effect in effects {
        let effect = match state.domains.ui.state.channels.personal_io.as_mut()
        {
            Some(io) => match io.dispatch(effect) {
                Ok(task) => {
                    tasks.push(mapped(task));
                    continue;
                }
                Err(effect) => effect,
            },
            None => effect,
        };
        match effect {
            personal::Effect::Focus(key) => tasks.push(
                crate::common::input_focus::main(personal::focus_id(&key)),
            ),
            personal::Effect::Restore(token) => tasks.push(restore(&token)),
            personal::Effect::OpenFinite(id) => {
                state.domains.ui.state.channels.personal_finite = true;
                state.domains.ui.state.channels.selected = Some(id);
                tasks.push(super::refresh(state));
            }
            personal::Effect::OpenPersonal(id) => {
                let parent = crate::domains::ui::shell_ui::return_point::NavigationReturnPoint::capture(&state.domains.ui.state, &state.tab_manager);
                let detail = crate::domains::ui::shell_ui::tenfoot::capture_personal_detail_return(state);
                let authority =
                    state.domains.ui.state.channels.personal.authority.clone();
                tasks.push(crate::domains::ui::shell_ui::update_shell_ui(state,
                    crate::domains::ui::shell_ui::UiShellMessage::SelectDestination(crate::domains::ui::shell_ui::Destination::Channels)).task);
                if let Some(authority) = authority {
                    state.domains.ui.state.channels.personal_parent =
                        Some((authority, id, parent, detail));
                    tasks.push(update(state, personal::Message::Open(id)));
                }
            }
            personal::Effect::InvalidateGlobal(_) => {
                // Invalidate projections only. Ordinary Resume/Next Up state is
                // never reconstructed from global watched/count responses.
                crate::domains::ui::library_ui::all_libraries::invalidate(
                    state,
                );
                crate::domains::ui::views::library_surface::card_summaries::invalidate_content(state);
                state
                    .tab_manager
                    .mark_tab_needs_refresh(state.tab_manager.active_tab_id());
                tasks.push(
                    super::super::playback_ui::ordinary::refresh_projection(
                        state,
                    ),
                );
            }
            personal::Effect::Playback {
                authority,
                intent_id,
                intent,
            } => {
                tasks.push(super::personal_playback::control(
                    state, authority, intent_id, intent,
                ));
            }
            personal::Effect::Read { .. } | personal::Effect::Write { .. } => {}
        }
    }
    let channels = &mut state.domains.ui.state.channels;
    if let Some(io) = &mut channels.personal_io {
        io.settled(&channels.personal);
    }
    Task::batch(tasks)
}

pub(crate) fn subscription(state: &State) -> Subscription<DomainMessage> {
    if !visible(state)
        || authority(state).as_ref()
            != state.domains.ui.state.channels.personal.authority.as_ref()
    {
        return Subscription::none();
    }
    personal::subscription(&state.domains.ui.state.channels.personal).map(
        |message| DomainMessage::Ui(ChannelsMessage::Personal(message).into()),
    )
}

pub(crate) fn invalidate(state: &mut State) -> Task<DomainMessage> {
    if visible(state) {
        update(state, personal::Message::Refresh)
    } else {
        Task::none()
    }
}

pub(crate) fn restore(
    token: &personal::model::ReturnToken,
) -> Task<DomainMessage> {
    use personal::model::Route;
    let p = &token.presentation;
    let scroll = match p.route {
        Route::Board(id) => {
            Some((Id::from(format!("personal-board:{id}")), p.board_scroll))
        }
        Route::Sources(id) => Some((
            Id::from(format!("personal-sources:{id:?}")),
            p.sources_scroll,
        )),
        Route::Picker(id) => Some((
            Id::from(format!("personal-picker-list:{id:?}:{:?}", p.picker_tab)),
            match p.picker_tab {
                personal::model::PickerTab::Series => p.series_scroll,
                personal::model::PickerTab::Collections => p.collections_scroll,
            },
        )),
        _ => None,
    };
    let scroll = scroll.map_or_else(Task::none, |(id, y)| {
        scroll_to(id, AbsoluteOffset { x: 0.0, y })
    });
    let focus = p.focus.as_ref().map_or_else(Task::none, |key| {
        crate::common::input_focus::main(personal::focus_id(key))
    });
    Task::batch([scroll, focus])
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_player_api::{
        services::api::ApiService, testing::TestApiService,
    };

    async fn fixture() -> State {
        let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
        let user = api.fetch_current_user().await.unwrap();
        let mut state = State::new("http://127.0.0.1:9".into());
        state.api_service = api;
        state.interface_mode = crate::state::InterfaceMode::Desktop;
        state.is_authenticated = true;
        state.domains.auth.state.is_authenticated = true;
        state.domains.auth.state.auth_flow =
            AuthenticationFlow::Authenticated {
                user: user.clone(),
                mode: ferrex_player_auth::types::AuthenticationMode::Online,
            };
        let now = chrono::Utc::now();
        state.content_access =
            Some(ferrex_core::domain::content_access::ContentAccessSnapshot {
                account_id: user.id,
                server_id: Uuid::new_v4(),
                policy_revision: 1,
                corpus_revision: 1,
                permitted_library_ids: vec![],
                verified_at: now,
                expires_at: now + chrono::Duration::hours(1),
            });
        state
            .windows
            .set(WindowKind::Main, iced::window::Id::unique());
        state.domains.ui.state.view = ViewState::Channels;
        let _ = synchronize(&mut state);
        state
    }

    #[tokio::test]
    async fn personal_root_replacement_and_policy_revision_revoke_old_return_and_callbacks()
     {
        let mut state = fixture().await;
        // Reuse this authority fixture for the real canonical OpenFollowing
        // effect and personal_parent Back owner. Membership is an acknowledged
        // fixture row; no HTTP/read/write/native task is polled in this case.
        use crate::domains::ui::{
            shell_ui::{remote_scope, tenfoot},
            views::tenfoot::detail::TenFootDetailFocusId,
        };
        use ferrex_core::player_prelude::{MediaID, SeriesID};
        let series = SeriesID(Uuid::new_v4());
        let media = MediaID::Series(series);
        let channel = Uuid::new_v4();
        let canonical = ferrex_model::channels::CanonicalSeriesKey {
            provider: ferrex_model::channels::CanonicalProvider::Tmdb,
            series_id: 42,
        };
        state.interface_mode = crate::state::InterfaceMode::TenFoot;
        state.domains.ui.state.view = ViewState::SeriesDetail {
            series_id: series,
            backdrop_handle: None,
        };
        state.domains.ui.state.navigation_history = vec![ViewState::Library];
        state.domains.ui.state.tenfoot_detail.focus_id =
            Some(TenFootDetailFocusId::ChannelControls(media));
        state.domains.ui.state.tenfoot_detail.scroll_y = 237.5;
        let scroll =
            state.domains.ui.state.tenfoot_detail.scrollable_id.clone();
        let native_scene = remote_scope::detail_scene_key(&state, media);
        let action =
            personal::action_id(&personal::Message::OpenFollowing(series));
        state.domains.ui.state.tenfoot_shell.remote.insert(
            native_scene.clone(),
            tenfoot::RemotePoint {
                focus: Some(action.clone()),
                offsets: Default::default(),
            },
        );
        state
            .domains
            .ui
            .state
            .channels
            .personal
            .following
            .bind_alias(series, canonical);
        assert!(state.domains.ui.state.channels.personal.following.replace(
            vec![personal::model::FollowMembership {
                canonical_series_key: canonical,
                channel_id: channel,
                source_id: Uuid::new_v4(),
            }]
        ));
        crate::common::input_focus::synchronize(&mut state);
        let old_input = state.focus.input_generation();
        drop(update(&mut state, personal::Message::OpenFollowing(series)));
        assert!(matches!(state.domains.ui.state.view, ViewState::Channels));
        assert_eq!(
            state.domains.ui.state.channels.personal.presentation.route,
            personal::model::Route::Board(channel)
        );
        assert!(
            state
                .domains
                .ui
                .state
                .channels
                .personal_parent
                .as_ref()
                .unwrap()
                .3
                .is_some()
        );
        // Destroy the old widget/presentation model as the actual channel view
        // does. The return owner, not its previous tree, restores the caller.
        state.domains.ui.state.tenfoot_detail = Default::default();
        state
            .domains
            .ui
            .state
            .tenfoot_shell
            .remote
            .remove(&native_scene);
        crate::common::input_focus::synchronize(&mut state);
        drop(update(&mut state, personal::Message::Back));
        assert!(
            matches!(state.domains.ui.state.view, ViewState::SeriesDetail { series_id, .. } if series_id == series)
        );
        assert_eq!(state.domains.ui.state.navigation_history.len(), 1);
        assert!(matches!(
            state.domains.ui.state.navigation_history[0],
            ViewState::Library
        ));
        assert_eq!(
            state.domains.ui.state.tenfoot_detail.focus_id,
            Some(TenFootDetailFocusId::ChannelControls(media))
        );
        assert_eq!(state.domains.ui.state.tenfoot_detail.scrollable_id, scroll);
        assert_eq!(state.domains.ui.state.tenfoot_detail.scroll_y, 237.5);
        assert_eq!(
            state.domains.ui.state.tenfoot_shell.remote[&native_scene].focus,
            Some(action)
        );
        assert!(
            state.focus.input_generation() > old_input,
            "restored native focus binds a fresh current caller scope"
        );
        assert_eq!(
            state
                .domains
                .ui
                .state
                .channels
                .personal
                .following
                .get(series)
                .unwrap()
                .channel_id,
            channel,
            "navigation restores presentation, never overwrites current membership/runtime"
        );

        drop(update(&mut state, personal::Message::OpenFollowing(series)));
        assert!(state.domains.ui.state.channels.personal_parent.is_some());
        state.content_access.as_mut().unwrap().policy_revision += 1;
        drop(update(&mut state, personal::Message::Back));
        assert!(
            matches!(state.domains.ui.state.view, ViewState::Channels),
            "a changed current authority refuses the saved Detail caller"
        );
        assert!(state.domains.ui.state.channels.personal_parent.is_none());

        let old = state
            .domains
            .ui
            .state
            .channels
            .personal
            .presentation_return()
            .unwrap();
        state.content_access.as_mut().unwrap().policy_revision += 1;
        let _ = synchronize(&mut state);
        assert!(
            !state
                .domains
                .ui
                .state
                .channels
                .personal
                .restore_presentation(&old)
        );
        assert_ne!(
            state.domains.ui.state.channels.personal.authority,
            Some(old.authority.clone())
        );
        let _ = update(&mut state, personal::Message::Bind(old.authority));
        assert_eq!(
            state.domains.ui.state.channels.personal.authority,
            authority(&state)
        );
        let returned = state
            .domains
            .ui
            .state
            .channels
            .personal
            .presentation_return()
            .unwrap();
        state.api_service = Arc::new(TestApiService::new("http://127.0.0.1:9"));
        let _ = synchronize(&mut state);
        assert!(
            !state
                .domains
                .ui
                .state
                .channels
                .personal
                .restore_presentation(&returned)
        );
    }

    #[tokio::test]
    async fn personal_root_hide_revokes_scene_without_discarding_draft_or_refocusing_edits()
     {
        let mut state = fixture().await;
        let draft = personal::model::Draft::new();
        state.domains.ui.state.channels.personal.presentation.route =
            personal::model::Route::Sources(draft.id);
        state.domains.ui.state.channels.personal.draft = Some(draft);
        crate::common::input_focus::synchronize(&mut state);
        let focus = state.focus.input_generation();
        let scene = state.domains.ui.state.channels.personal.scene;
        let _ = update(
            &mut state,
            personal::Message::NameChanged("Edited channel".into()),
        );
        crate::common::input_focus::synchronize(&mut state);
        assert_eq!(state.focus.input_generation(), focus);
        assert_eq!(state.domains.ui.state.channels.personal.scene, scene);
        state.domains.ui.state.view = ViewState::Player;
        let _ = synchronize(&mut state);
        assert!(!state.domains.ui.state.channels.personal.visible);
        assert_ne!(state.domains.ui.state.channels.personal.scene, scene);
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
                .title,
            "Edited channel"
        );
        state.interface_mode = crate::state::InterfaceMode::TenFoot;
        state.domains.ui.state.view = ViewState::Channels;
        let _ = synchronize(&mut state);
        assert!(!state.domains.ui.state.channels.personal.visible);
    }

    #[tokio::test]
    async fn personal_root_finite_delivery_epoch_preserves_its_selected_definition_and_draft()
     {
        let mut state = fixture().await;
        let id = Uuid::new_v4();
        let channels = &mut state.domains.ui.state.channels;
        channels.personal_finite = true;
        channels.selected = Some(id);
        channels.picker_query = "Retained finite edit".into();
        channels.epoch = Uuid::new_v4();
        let _ = synchronize(&mut state);
        let channels = &state.domains.ui.state.channels;
        assert!(channels.personal_finite);
        assert_eq!(channels.selected, Some(id));
        assert_eq!(channels.picker_query, "Retained finite edit");
        assert!(!channels.personal.visible);
    }
}
