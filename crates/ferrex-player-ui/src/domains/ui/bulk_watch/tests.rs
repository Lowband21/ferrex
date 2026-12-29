//! Real desktop reducer + captured HTTP transport recovery, independent of GPU.
use super::*;
use ferrex_player_api::testing::http::{Http, Reply};
use futures::StreamExt;
use iced::{
    Event,
    advanced::{clipboard, renderer::Headless},
    keyboard::key::Named,
    mouse,
    widget::{button, text},
    window,
};
use iced_runtime::{UserInterface, user_interface::Cache};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

async fn signed_in(server: &Http) -> Box<State> {
    let mut state = Box::new(State::new(server.url.clone()));
    crate::connection::testing::sign_in(&mut state);
    state
        .companion_api
        .set_token(Some(ferrex_core::player_prelude::AuthToken {
            access_token: "bulk-desktop-fixture".into(),
            refresh_token: "fixture".into(),
            expires_in: 3600,
            session_id: None,
            device_session_id: None,
            user_id: Some(state.content_access.as_ref().unwrap().account_id),
            scope: Default::default(),
        }))
        .await;
    assert!(
        ContentTaskAuthority::capture(&state)
            .is_some_and(|a| a.is_current(&state))
    );
    state
}
fn capabilities(supported: Option<bool>) -> Reply {
    let mut value = serde_json::to_value(
        ferrex_core::api::types::channels::ChannelCapabilities::default(),
    )
    .unwrap();
    if let Some(supported) = supported {
        value["personal_channels"] = serde_json::json!({
            "version":1,"definition_schema_version":2,"session_schema_version":2,
            "source_orders":[],"turn_lengths":[],"collection_processing":[],
            "progress_policies":[],"independent_start":[],"caught_up":[],
            "follow":false,"identified_ordinary_viewings":true,"manual_watch_commands":true,
            "bulk_watch_commands":supported,"undo":true,"max_sources":50,
            "max_turn_items":50,"max_forecast_items":50,"refresh_after_ms":30000
        });
    }
    Reply::data(value)
}
fn response() -> BulkWatchResponse {
    BulkWatchResponse {
        resolved: 3,
        changed: 2,
        unchanged: 1,
        ordinary_watch_revision: 9,
    }
}
fn target() -> BulkWatchScope {
    BulkWatchScope::Season {
        id: Uuid::from_u128(0xaaaa),
    }
}
async fn output(task: Task<DomainMessage>) -> Message {
    let mut actions = iced_runtime::task::into_stream(task).expect("HTTP task");
    while let Some(action) = actions.next().await {
        if let iced_runtime::Action::Output(DomainMessage::Ui(
            UiMessage::BulkWatch(message),
        )) = action
        {
            return message;
        }
    }
    panic!("bulk task must return its fenced result");
}
async fn deliver(state: &mut State, task: Task<DomainMessage>) {
    let result = output(task).await;
    // Follow-on readback tasks are held; the command and its UI effects are real.
    drop(update(state, result));
}
async fn open(state: &mut State) {
    let task = update(state, Message::Open(target(), true)).task;
    deliver(state, task).await;
    assert!(matches!(
        state.domains.ui.state.bulk_watch.phase,
        Phase::Confirm
    ));
    assert_eq!(
        state.domains.ui.state.bulk_watch.focus, 1,
        "confirmation initially focuses Cancel"
    );
}
fn write_bodies(server: &Http) -> Vec<Vec<u8>> {
    server
        .seen()
        .into_iter()
        .filter(|r| r.target.split('?').next() == Some("/api/v1/watch/bulk"))
        .map(|r| r.body)
        .collect()
}

#[tokio::test]
async fn desktop_bulk_lost_ack_then_rejected_retry_retains_original_command_and_body()
 {
    let count = Arc::new(AtomicUsize::new(0));
    let writes = count.clone();
    let server = Http::new(move |request| {
        if request.target == "/api/v1/channels/capabilities" {
            return capabilities(Some(true));
        }
        if request.target == "/api/v1/watch/bulk/preview" {
            return Reply::data(response());
        }
        assert_eq!(
            request.target.split('?').next(),
            Some("/api/v1/watch/bulk")
        );
        match writes.fetch_add(1, Ordering::SeqCst) {
            0 => Reply::hang_up(),
            1 => Reply::raw(403, serde_json::json!({"error":{"code":"watch_target_unavailable","status":403,"delivery":"rejected"}}).to_string()),
            _ => Reply::data(response()),
        }
    });
    let mut state = signed_in(&server).await;
    open(&mut state).await;
    let task = update(&mut state, Message::Confirm).task;
    deliver(&mut state, task).await;
    assert!(matches!(
        state.domains.ui.state.bulk_watch.phase,
        Phase::Unknown
    ));
    let original = state.domains.ui.state.bulk_watch.request.clone().unwrap();
    drop(update(&mut state, Message::MarkSelection(false)));
    assert!(matches!(
        state.domains.ui.state.bulk_watch.phase,
        Phase::Unknown
    ));
    assert_eq!(
        state.domains.ui.state.bulk_watch.request.as_ref(),
        Some(&original)
    );
    drop(update(
        &mut state,
        Message::Open(
            BulkWatchScope::Series {
                id: Uuid::from_u128(0xbbbb),
            },
            false,
        ),
    ));
    assert_eq!(
        state.domains.ui.state.bulk_watch.request.as_ref(),
        Some(&original)
    );
    let task = update(&mut state, Message::Retry).task;
    deliver(&mut state, task).await;
    assert!(
        matches!(state.domains.ui.state.bulk_watch.phase, Phase::Unknown),
        "a later rejection cannot settle the first uncertain attempt"
    );
    let task = update(&mut state, Message::Retry).task;
    deliver(&mut state, task).await;
    assert!(matches!(
        state.domains.ui.state.bulk_watch.phase,
        Phase::Result
    ));
    let bodies = write_bodies(&server);
    assert_eq!(bodies.len(), 3);
    assert!(bodies.iter().all(|body| *body == bodies[0]));
    let request: BulkWatchRequest = serde_json::from_slice(&bodies[0]).unwrap();
    assert_eq!(request, original);
    assert_eq!(request.expected_resolved, Some(3));
}

#[tokio::test]
async fn desktop_bulk_known_rollback_is_retryable_and_reuses_the_original_id() {
    let count = AtomicUsize::new(0);
    let server = Http::new(move |request| {
        if request.target == "/api/v1/channels/capabilities" {
            return capabilities(Some(true));
        }
        if request.target == "/api/v1/watch/bulk/preview" {
            return Reply::data(response());
        }
        if count.fetch_add(1, Ordering::SeqCst) == 0 {
            Reply::raw(503, serde_json::json!({"error":{"code":"watch_retry","message":"busy","status":503,"delivery":"rejected"}}).to_string())
        } else {
            Reply::data(response())
        }
    });
    let mut state = signed_in(&server).await;
    open(&mut state).await;
    let task = update(&mut state, Message::Confirm).task;
    deliver(&mut state, task).await;
    assert!(matches!(
        state.domains.ui.state.bulk_watch.phase,
        Phase::Retryable
    ));
    let task = update(&mut state, Message::Retry).task;
    deliver(&mut state, task).await;
    assert!(matches!(
        state.domains.ui.state.bulk_watch.phase,
        Phase::Result
    ));
    let bodies = write_bodies(&server);
    assert_eq!(bodies.len(), 2);
    assert_eq!(bodies[0], bodies[1]);
}

#[tokio::test]
async fn desktop_bulk_account_retirement_drops_a_late_preview_and_its_confirm()
{
    let seen = Arc::new(tokio::sync::Notify::new());
    let notification = seen.clone();
    let (release, receiver) = std::sync::mpsc::channel();
    let receiver = std::sync::Mutex::new(Some(receiver));
    let server = Http::new(move |request| {
        if request.target == "/api/v1/channels/capabilities" {
            return capabilities(Some(true));
        }
        assert_eq!(request.target, "/api/v1/watch/bulk/preview");
        Reply {
            body_gate: Some((
                notification.clone(),
                receiver.lock().unwrap().take().unwrap(),
            )),
            ..Reply::data(response())
        }
    });
    let mut state = signed_in(&server).await;
    let task = update(&mut state, Message::Open(target(), true)).task;
    let result = tokio::spawn(output(task));
    tokio::time::timeout(std::time::Duration::from_secs(3), seen.notified())
        .await
        .unwrap();
    crate::connection::testing::unbind(&mut state);
    synchronize(&mut state);
    release.send(()).unwrap();
    drop(update(&mut state, result.await.unwrap()));
    assert!(matches!(
        state.domains.ui.state.bulk_watch.phase,
        Phase::Idle
    ));
    drop(update(&mut state, Message::Confirm));
    assert!(write_bodies(&server).is_empty());
}

#[tokio::test]
async fn desktop_bulk_unsupported_capability_never_previews_or_mutates() {
    for supported in [None, Some(false)] {
        let server = Http::new(move |request| {
            assert_eq!(request.target, "/api/v1/channels/capabilities");
            capabilities(supported)
        });
        let mut state = signed_in(&server).await;
        let task = update(&mut state, Message::Open(target(), false)).task;
        deliver(&mut state, task).await;
        assert!(matches!(
            state.domains.ui.state.bulk_watch.phase,
            Phase::Error
        ));
        assert!(
            state
                .domains
                .ui
                .state
                .bulk_watch
                .error
                .as_deref()
                .unwrap()
                .contains("unavailable")
        );
        drop(update(&mut state, Message::Confirm));
        assert_eq!(server.seen().len(), 1);
        assert!(write_bodies(&server).is_empty());
    }
}

#[tokio::test]
async fn tenfoot_unknown_footer_focus_can_return_to_content_and_retry_the_original_body()
 {
    use crate::common::focus::{SpatialAction, SpatialDirection};
    use crate::domains::ui::shell_ui::tenfoot::{
        self, HeaderTarget, Message as Shell,
    };
    let writes = AtomicUsize::new(0);
    let server = Http::new(move |request| {
        if request.target == "/api/v1/channels/capabilities" {
            return capabilities(Some(true));
        }
        if request.target == "/api/v1/watch/bulk/preview" {
            return Reply::data(response());
        }
        assert_eq!(
            request.target.split('?').next(),
            Some("/api/v1/watch/bulk")
        );
        if writes.fetch_add(1, Ordering::SeqCst) == 0 {
            Reply::hang_up()
        } else {
            Reply::data(response())
        }
    });
    let mut state = signed_in(&server).await;
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    open(&mut state).await;
    let task = update(&mut state, Message::Confirm).task;
    deliver(&mut state, task).await;
    let original = state.domains.ui.state.bulk_watch.request.clone().unwrap();
    let view = format!("{:?}", state.domains.ui.state.view);
    drop(tenfoot::update(
        &mut state,
        Shell::Input(SpatialAction::Back),
    ));
    assert!(recovery_footer_visible(&state));
    assert_eq!(
        state.domains.ui.state.tenfoot_shell.header_focus,
        Some(HeaderTarget::WatchRecovery)
    );
    let size = iced::Size::new(1280.0, 720.0);
    let mut native = iced_test::Simulator::with_size(
        iced::Settings::default(),
        size,
        compose(
            &state,
            button("Underlying action")
                .on_press(DomainMessage::NoOp)
                .into(),
        ),
    );
    let retry = native
        .find("Watch update unconfirmed · Retry same action")
        .unwrap()
        .bounds();
    assert!(
        retry.y >= 0.0
            && retry.y + retry.height <= size.height
            && retry.width > 0.0
    );
    assert!(native.find("Back or Right to return to the page").is_ok());
    drop(native);
    drop(tenfoot::update(
        &mut state,
        Shell::Input(SpatialAction::Move(SpatialDirection::Right)),
    ));
    assert_eq!(state.domains.ui.state.tenfoot_shell.header_focus, None);
    assert_eq!(format!("{:?}", state.domains.ui.state.view), view);
    // In the bar on the left, the retained footer follows Account.
    state.domains.ui.state.tenfoot_shell.header_focus =
        Some(HeaderTarget::Account);
    drop(tenfoot::update(
        &mut state,
        Shell::Input(SpatialAction::Move(SpatialDirection::Down)),
    ));
    assert_eq!(
        state.domains.ui.state.tenfoot_shell.header_focus,
        Some(HeaderTarget::WatchRecovery)
    );
    let task =
        tenfoot::update(&mut state, Shell::Input(SpatialAction::Activate)).task;
    deliver(&mut state, task).await;
    assert!(matches!(
        state.domains.ui.state.bulk_watch.phase,
        Phase::Result
    ));
    assert_eq!(
        state.domains.ui.state.bulk_watch.request.as_ref(),
        Some(&original)
    );
    assert_eq!(
        format!("{:?}", state.domains.ui.state.view),
        view,
        "recovery Activate must not fire the underlying owner"
    );
    let bodies = write_bodies(&server);
    assert_eq!(bodies.len(), 2);
    assert_eq!(bodies[0], bodies[1]);
    assert_eq!(
        server
            .seen()
            .iter()
            .filter(|r| r.target == "/api/v1/watch/bulk/preview")
            .count(),
        1
    );
}

#[tokio::test]
async fn root_authority_retirement_clears_unknown_bulk_state_before_another_ui_message()
 {
    let server = Http::new(move |request| {
        if request.target == "/api/v1/channels/capabilities" {
            return capabilities(Some(true));
        }
        if request.target == "/api/v1/watch/bulk/preview" {
            return Reply::data(response());
        }
        assert_eq!(
            request.target.split('?').next(),
            Some("/api/v1/watch/bulk")
        );
        Reply::hang_up()
    });
    let mut state = signed_in(&server).await;
    state.interface_mode = crate::state::InterfaceMode::TenFoot;
    open(&mut state).await;
    let task = update(&mut state, Message::Confirm).task;
    deliver(&mut state, task).await;
    assert!(matches!(
        state.domains.ui.state.bulk_watch.phase,
        Phase::Unknown
    ));
    drop(update(&mut state, Message::Close));
    drop(update(
        &mut state,
        Message::Select(ferrex_model::MediaID::Episode(
            ferrex_model::EpisodeID(Uuid::from_u128(44)),
        )),
    ));
    assert!(state.domains.ui.state.bulk_watch.request.is_some());
    assert!(
        !state
            .domains
            .ui
            .state
            .bulk_watch
            .selection
            .view()
            .keys
            .is_empty()
    );
    // This production root event has no UiMessage and does not call H's reducer.
    drop(crate::update::update(
        &mut state,
        DomainMessage::Event(
            crate::common::messages::CrossDomainEvent::UserLoggedOut,
        ),
    ));
    assert!(matches!(
        state.domains.ui.state.bulk_watch.phase,
        Phase::Idle
    ));
    assert!(state.domains.ui.state.bulk_watch.request.is_none());
    assert!(
        state
            .domains
            .ui
            .state
            .bulk_watch
            .selection
            .view()
            .keys
            .is_empty()
    );
    assert!(!recovery_footer_visible(&state));
    assert_eq!(state.domains.ui.state.tenfoot_shell.header_focus, None);
}

/// The question over a page, whose widgets stay from one step to the next.
struct Page {
    renderer: iced::Renderer,
    cache: Cache,
}

impl Page {
    async fn new() -> Self {
        let renderer = <iced::Renderer as Headless>::new(
            iced::Font::with_name("Inter"),
            iced::Pixels(16.0),
            None,
        );
        Self {
            renderer: renderer.await.expect("a graphics driver"),
            cache: Cache::default(),
        }
    }

    /// Draws the page as it is now, presses the keys one after the other and
    /// returns what that led to.
    fn press(&mut self, state: &State, keys: &[Named]) -> Vec<Message> {
        let mut ui = UserInterface::build(
            compose(state, text("A season").into()),
            iced::Size::new(1280.0, 720.0),
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        let now = iced::time::Instant::now();
        let mut events =
            vec![Event::Window(window::Event::RedrawRequested(now))];
        for key in keys {
            events.extend(iced_test::simulator::tap_key(*key, None));
        }
        let mut said = Vec::new();
        ui.update(
            &events,
            mouse::Cursor::Unavailable,
            &mut self.renderer,
            &mut clipboard::Null,
            &mut said,
        );
        self.cache = ui.into_cache();
        let said = said.into_iter().map(|said| match said {
            DomainMessage::Ui(UiMessage::BulkWatch(said)) => said,
            _ => panic!("only the question can be reached"),
        });
        said.collect()
    }
}

#[tokio::test]
async fn the_question_is_answered_with_the_keyboard_alone() {
    let server = Http::new(|request| {
        if request.target == "/api/v1/channels/capabilities" {
            return capabilities(Some(true));
        }
        Reply::data(response())
    });
    let mut state = signed_in(&server).await;
    let mut page = Page::new().await;
    let season = MediaID::Season(SeasonID(Uuid::from_u128(0xaaaa)));
    drop(update(&mut state, Message::Choose(season)));

    let said = page.press(&state, &[Named::Enter]);
    assert!(
        matches!(said.as_slice(), [Message::Open(_, true)]),
        "{said:?}"
    );
    let task = update(&mut state, said[0].clone()).task;
    let waits = page.press(&state, &[Named::Enter]);
    assert!(waits.is_empty(), "there is nothing to press meanwhile");
    deliver(&mut state, task).await;

    // It starts on "Cancel".
    let said = page.press(&state, &[Named::ArrowRight, Named::Enter]);
    assert!(matches!(said.as_slice(), [Message::Confirm]), "{said:?}");
    let task = update(&mut state, Message::Confirm).task;
    assert!(page.press(&state, &[Named::Enter]).is_empty());
    deliver(&mut state, task).await;

    assert!(matches!(
        state.domains.ui.state.bulk_watch.phase,
        Phase::Result
    ));
    let said = page.press(&state, &[Named::Enter]);
    assert!(matches!(said.as_slice(), [Message::Close]), "{said:?}");
}

#[tokio::test]
async fn a_collection_range_ends_at_the_selected_copy_in_the_current_order() {
    use crate::domains::ui::collections::{self, CollectionsMessage};
    let (mut state, id, _) = collections::hydration::tests::fixture(4).await;
    let workspace = collections::collections_tab_mut(&mut state)
        .workspaces
        .get_mut(&id)
        .unwrap();
    let members = &mut workspace.published.as_mut().unwrap().members;
    members[3].media_id = members[0].media_id;
    let keys = members
        .iter()
        .map(|m| m.item_key.clone())
        .collect::<Vec<_>>();
    workspace.source_changed();
    let select = |state: &mut State, index: usize, modifier| {
        drop(update(state, Message::Modifiers(modifier)));
        let action = CollectionsMessage::MemberAction {
            collection_id: id,
            item_key: keys[index].clone(),
            play: false,
        };
        let message = intercept(state, &action.into()).unwrap();
        drop(update(state, message));
    };
    select(&mut state, 2, keyboard::Modifiers::CTRL);
    select(&mut state, 3, keyboard::Modifiers::SHIFT);
    assert_eq!(
        keys.iter()
            .map(|k| member_selected(&state, k))
            .collect::<Vec<_>>(),
        [false, false, true, true]
    );
    select(&mut state, 0, keyboard::Modifiers::CTRL);
    assert!(
        member_selected(&state, &keys[0]) && member_selected(&state, &keys[3])
    );
    let targets = &state.domains.ui.state.bulk_watch.targets;
    assert_eq!(targets.len(), 3);
    assert_eq!(targets[keys[0].as_str()], targets[keys[3].as_str()]);
}
