use super::*;
use crate::domains::ui::home_rows::runtime::layout::tests::{
    ResponseRoute, episode_reference, fixture_transport, movie_reference,
    reference_route,
};
use crate::domains::ui::shell_ui::tenfoot::{
    self, HeaderTarget, Message as ShellMessage,
};
use ferrex_core::{
    api::types::{ApiResponse, collections::CollectionId},
    player_prelude::MovieID,
};
use futures::StreamExt;

fn movie() -> MediaID {
    MediaID::Movie(MovieID(Uuid::from_u128(7)))
}
fn request() -> ConnectionRequest {
    ConnectionRequest::new(ConnectionNode::Collection(Uuid::from_u128(6)))
}
fn reply() -> ConnectionResponse {
    let mut next = request();
    next.view = ConnectionView::Choose;
    let authority = ConnectionAuthority {
        account_id: Uuid::nil(),
        server_id: Uuid::nil(),
        policy_revision: 3,
        corpus_revision: 4,
    };
    ConnectionResponse {
        title: "Patterns on my shelf".into(),
        detail: "Recurring credits".into(),
        notice: None,
        search_hint: None,
        coverage: Default::default(),
        authority: authority.clone(),
        actions: vec![ConnectionAction {
            label: "Find another title".into(),
            request: next,
        }],
        groups: vec![ConnectionGroup {
            kind: ConnectionKind::Similarity,
            title: "Director".into(),
            detail: "Two of five".into(),
            actions: vec![],
            interest: Some(InterestUpdate {
                expected: authority,
                topic: "director:9".into(),
                follow: true,
            }),
            items: vec![ConnectionCard {
                title: "A local movie".into(),
                subtitle: String::new(),
                reasons: vec!["Same director".into()],
                open: Some(ConnectionLink {
                    media_id: movie(),
                    library_id: Uuid::from_u128(5),
                    poster_iid: None,
                    series_id: None,
                    season_id: None,
                }),
                actions: vec![],
            }],
        }],
    }
}
fn route(
    expected: ConnectionRequest,
    answer: ConnectionResponse,
) -> ResponseRoute {
    Box::new(move |raw| {
        assert!(
            raw.starts_with(b"POST /api/v1/discovery/connections HTTP/1.1")
        );
        let start = raw.windows(4).position(|b| b == b"\r\n\r\n").unwrap() + 4;
        let mut wire =
            serde_json::from_slice::<ConnectionRequest>(&raw[start..]).unwrap();
        let mut answer = answer;
        answer.authority = wire.expected.take().unwrap();
        assert_eq!(wire, expected);
        for group in &mut answer.groups {
            if let Some(change) = group.interest.as_mut() {
                change.expected = answer.authority.clone();
            }
        }
        serde_json::to_vec(&ApiResponse::success(answer)).unwrap()
    })
}
fn shelf(state: &mut State) {
    let view = ViewState::CollectionDetail {
        collection_id: CollectionId(Uuid::from_u128(6)),
    };
    drop(
        crate::domains::ui::shell_ui::navigation::open(state, view, None)
            .expect("collection frame"),
    );
}
async fn output(task: Task<DomainMessage>) -> Message {
    let mut stream =
        iced_runtime::task::into_stream(task).expect("a connection read");
    while let Some(action) = stream.next().await {
        if let iced_runtime::Action::Output(DomainMessage::Ui(
            UiMessage::Connections(m),
        )) = action
        {
            return m;
        }
    }
    panic!("No response");
}
async fn start(state: &mut State) {
    shelf(state);
    assert!(
        tenfoot::header_targets(state).contains(&HeaderTarget::Connections)
    );
    let loaded = output(
        tenfoot::update(
            state,
            ShellMessage::ActivateHeader(HeaderTarget::Connections),
        )
        .task,
    )
    .await;
    drop(update(state, loaded));
}
fn panel(state: &State) -> &Panel {
    state.domains.ui.state.connections.panel.as_ref().unwrap()
}

#[tokio::test]
async fn remote_selects_a_suggestion_and_hydrates_only_that_title() {
    let (mut state, server) = fixture_transport(
        |_| {},
        vec![
            route(request(), reply()),
            reference_route(movie(), movie_reference()),
            route(request(), reply()),
        ],
    )
    .await;
    start(&mut state).await;
    assert_eq!(panel(&state).page.title, "Patterns on my shelf");
    assert!(state.domains.ui.state.repo_accessor.get(&movie()).is_err());
    for _ in 0..2 {
        drop(tenfoot::update(
            &mut state,
            ShellMessage::Input(SpatialAction::Move(SpatialDirection::Down)),
        ));
    }
    let details = output(
        tenfoot::update(
            &mut state,
            ShellMessage::Input(SpatialAction::Activate),
        )
        .task,
    )
    .await;
    drop(update(&mut state, details));
    assert!(state.domains.ui.state.repo_accessor.get(&movie()).is_ok());
    assert_eq!(source(&state), Some(ConnectionNode::Work(movie())));
    assert!(!state.domains.ui.state.connections.active());
    let returning = crate::domains::ui::update::update_ui(
        &mut state,
        UiMessage::Shell(UiShellMessage::NavigateBack),
    );
    assert_eq!(source(&state), Some(request().source));
    assert!(
        state.domains.ui.state.connections.active(),
        "Back restores the panel associated with the collection frame"
    );
    let fresh = output(returning.task).await;
    drop(update(&mut state, fresh));
    assert_eq!(panel(&state).page.title, "Patterns on my shelf");
    assert_eq!(panel(&state).trail.focus, 4);
    drop(tenfoot::update(
        &mut state,
        ShellMessage::Input(SpatialAction::Back),
    ));
    assert_eq!(
        state.domains.ui.state.tenfoot_shell.header_focus,
        Some(HeaderTarget::Connections)
    );
    assert_eq!(
        tenfoot::header_targets(&state).last(),
        Some(&HeaderTarget::Connections)
    );
    server.join().unwrap();
}

#[tokio::test]
async fn search_keyboard_back_and_dismissal_fence_delayed_reads() {
    let mut pick = request();
    pick.view = ConnectionView::Choose;
    let mut picker = reply();
    picker.search_hint = Some("Find a title".into());
    let mut query = pick.clone();
    query.text = "A".into();
    let (mut state, server) = fixture_transport(
        |_| {},
        vec![
            route(request(), reply()),
            route(pick.clone(), picker.clone()),
            route(query, reply()),
            route(request(), reply()),
        ],
    )
    .await;
    start(&mut state).await;
    let old = panel(&state).nonce;
    let choose = output(update(&mut state, Message::Activate).task).await;
    drop(update(&mut state, choose));
    drop(update(&mut state, Message::Press(old, 3)));
    assert!(!panel(&state).loading);
    drop(update(&mut state, Message::Activate));
    assert_eq!(panel(&state).key, Some(0));
    drop(update(&mut state, Message::Activate));
    drop(update(&mut state, Message::Move(SpatialDirection::Up)));
    drop(update(&mut state, Message::Move(SpatialDirection::Left)));
    assert_eq!(panel(&state).key, Some(39));
    let late = output(update(&mut state, Message::Activate).task).await;
    drop(update(&mut state, Message::Back));
    assert_eq!(panel(&state).trail.request, pick);
    let home = output(update(&mut state, Message::Back).task).await;
    drop(update(&mut state, late));
    assert!(panel(&state).loading);
    drop(update(&mut state, Message::Back));
    drop(update(&mut state, home));
    assert!(!state.domains.ui.state.connections.active());
    server.join().unwrap();
}

#[tokio::test]
async fn account_changes_retire_all_controls_and_cannot_reveal_delayed_data() {
    let (mut state, server) =
        fixture_transport(|_| {}, vec![route(request(), reply())]).await;
    shelf(&mut state);
    let loaded = output(update(&mut state, Message::Start).task).await;
    server.join().unwrap();
    state.content_access = None;
    drop(update(&mut state, loaded));
    assert!(!state.domains.ui.state.connections.active());
}

#[tokio::test]
async fn uncertain_follow_is_only_refreshed_never_replayed() {
    let mutation: ResponseRoute = Box::new(|raw| {
        assert!(raw.starts_with(b"POST /api/v1/discovery/interests HTTP/1.1"));
        b"{}".to_vec()
    });
    let (mut state, server) = fixture_transport(
        |_| {},
        vec![
            route(request(), reply()),
            mutation,
            route(request(), reply()),
        ],
    )
    .await;
    start(&mut state).await;
    let nonce = panel(&state).nonce;
    let uncertain =
        output(update(&mut state, Message::Press(nonce, 3)).task).await;
    drop(update(&mut state, uncertain));
    assert!(panel(&state).page.detail.contains("confirmed"));
    let refreshed = output(update(&mut state, Message::Activate).task).await;
    drop(update(&mut state, refreshed));
    assert_eq!(panel(&state).page.title, "Patterns on my shelf");
    server.join().unwrap();
}

#[tokio::test]
async fn desktop_discards_a_reply_from_another_server_even_with_the_same_revision()
 {
    let (mut state, server) =
        fixture_transport(|_| {}, vec![route(request(), reply())]).await;
    state.interface_mode = crate::state::InterfaceMode::Desktop;
    shelf(&mut state);
    let mut loaded = output(update(&mut state, Message::Start).task).await;
    let Message::Loaded(_, Some(data), _) = &mut loaded else {
        panic!("expected successful read")
    };
    data.authority.server_id = Uuid::new_v4();
    drop(update(&mut state, loaded));
    let page = &panel(&state).page;
    assert_eq!(page.title, "Connections unavailable");
    assert!(page.choices.iter().all(|(_, c)| matches!(
        c,
        Command::Refresh | Command::Back | Command::Close
    )));
    server.join().unwrap();
}

#[tokio::test]
async fn changed_episode_parent_is_rejected_before_fetching_or_installing_the_series()
 {
    let episode =
        MediaID::Episode(ferrex_model::EpisodeID(Uuid::from_u128(21)));
    let mut page = reply();
    let link = page.groups[0].items[0].open.as_mut().unwrap();
    link.media_id = episode;
    link.series_id = Some(Uuid::from_u128(20));
    link.season_id = Some(Uuid::from_u128(23));
    let (mut state, server) = fixture_transport(
        |_| {},
        vec![
            route(request(), page),
            reference_route(episode, episode_reference(22)),
        ],
    )
    .await;
    start(&mut state).await;
    let nonce = panel(&state).nonce;
    let refused =
        output(update(&mut state, Message::Press(nonce, 4)).task).await;
    drop(update(&mut state, refused));
    server.join().unwrap();
    assert!(state.domains.ui.state.repo_accessor.get(&episode).is_err());
    assert!(panel(&state).page.notice.is_some());
    assert_eq!(source(&state), Some(request().source));
}

/// A native layout test. A pointer on the primary control must never activate
/// the collection behind the sheet, even with a compact viewport.
#[tokio::test]
#[ignore = "requires a headless WGPU renderer"]
async fn native_connections_pointer_and_keyboard_stay_in_the_sheet() {
    use crate::domains::ui::home_rows::runtime::layout::tests::headless_renderer;
    use crate::state::InterfaceMode;
    use iced::{
        Event, Size,
        advanced::widget::{Operation, operation},
        keyboard, mouse,
    };
    use iced_runtime::{UserInterface, user_interface};
    let mut renderer = headless_renderer();
    for (mode, size) in [
        (InterfaceMode::Desktop, Size::new(366., 390.)),
        (InterfaceMode::TenFoot, Size::new(1280., 720.)),
    ] {
        let (mut state, server) =
            fixture_transport(|_| {}, vec![route(request(), reply())]).await;
        state.interface_mode = mode;
        state.window_size = size;
        shelf(&mut state);
        let loaded = output(update(&mut state, Message::Start).task).await;
        drop(update(&mut state, loaded));
        server.join().unwrap();
        let nonce = panel(&state).nonce;
        let background = iced::widget::button("Background")
            .on_press(DomainMessage::NoOp)
            .width(iced::Length::Fill)
            .height(iced::Length::Fill);
        let mut surface = UserInterface::build(
            compose(&state, background.into()),
            size,
            user_interface::Cache::default(),
            &mut renderer,
        );
        let mut primary = None;
        for i in 0..3 {
            let mut selector = iced_test::Selector::find(control_id(i));
            surface
                .operate(&renderer, &mut operation::black_box(&mut selector));
            let operation::Outcome::Some(Some(target)) = selector.finish()
            else {
                panic!("missing control {i}")
            };
            let rect = target.visible_bounds().expect("controls are visible");
            assert!(
                rect.width > 10.
                    && rect.height > 10.
                    && rect.x >= 0.
                    && rect.x + rect.width <= size.width + 1.,
                "{i} {rect:?}"
            );
            if i == 2 {
                primary = Some(rect.center());
            }
        }
        let key = keyboard::Key::Named(keyboard::key::Named::Escape);
        let mut messages = vec![];
        let _ = surface.update(
            &[
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                Event::Keyboard(keyboard::Event::KeyPressed {
                    key: key.clone(),
                    modified_key: key,
                    physical_key: keyboard::key::Physical::Unidentified(
                        keyboard::key::NativeCode::Unidentified,
                    ),
                    location: keyboard::Location::Standard,
                    modifiers: keyboard::Modifiers::empty(),
                    text: None,
                    repeat: false,
                }),
            ],
            mouse::Cursor::Available(primary.unwrap()),
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        assert!(
            matches!(messages.as_slice(),[
            DomainMessage::Ui(UiMessage::Connections(Message::Press(n,2))),
            DomainMessage::Ui(UiMessage::Connections(Message::Back))
        ] if *n==nonce),
            "{messages:?}"
        );
    }
}
