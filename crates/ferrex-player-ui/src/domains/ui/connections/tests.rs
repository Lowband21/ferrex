mod player;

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
        related: vec![],
        profile: None,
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
            shared: vec![],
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
                evidence: vec![],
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
    route_with(move |request| {
        assert_eq!(request, &expected);
        answer
    })
}

fn route_with(
    reply: impl FnOnce(&ConnectionRequest) -> ConnectionResponse + Send + 'static,
) -> ResponseRoute {
    Box::new(move |raw| {
        assert!(
            raw.starts_with(b"POST /api/v1/discovery/connections HTTP/1.1")
        );
        let start = raw.windows(4).position(|b| b == b"\r\n\r\n").unwrap() + 4;
        let mut wire =
            serde_json::from_slice::<ConnectionRequest>(&raw[start..]).unwrap();
        let expected = wire.expected.take().unwrap();
        let mut answer = reply(&wire);
        answer.authority = expected;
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
            route(
                ConnectionRequest::new(ConnectionNode::Work(movie())),
                cinema(),
            ),
            route(request(), reply()),
        ],
    )
    .await;
    start(&mut state).await;
    assert_eq!(panel(&state).page.title, "Patterns on my shelf");
    let shelf_caller = state.domains.ui.state.navigation.caller();
    assert!(state.domains.ui.state.repo_accessor.get(&movie()).is_err());
    drop(tenfoot::update(
        &mut state,
        ShellMessage::Input(SpatialAction::Move(SpatialDirection::Down)),
    ));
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

    // Open a new search from that movie's watch bar without losing the
    // suspended collection. A tap from another frame cannot take the menu.
    use crate::domains::ui::views::tenfoot::detail::{
        TenFootDetailMessage as Input, update_tenfoot_detail,
    };
    drop(update_tenfoot_detail(
        &mut state,
        Input::Move(SpatialDirection::Right),
    ));
    let focus = state.domains.ui.state.tenfoot_detail.focus();
    assert!(focus.is_some());
    drop(update_tenfoot_detail(&mut state, Input::Menu));
    drop(update_tenfoot_detail(
        &mut state,
        Input::Connections(shelf_caller),
    ));
    assert!(!state.domains.ui.state.connections.active());
    for _ in 0..12 {
        drop(update_tenfoot_detail(
            &mut state,
            Input::Move(SpatialDirection::Down),
        ));
    }
    let nested = update_tenfoot_detail(&mut state, Input::Activate);
    let loaded = output(nested.task).await;
    drop(update(&mut state, loaded));
    assert_eq!(panel(&state).page.title, "Dune");
    drop(update(&mut state, Message::Back));
    assert!(!state.domains.ui.state.connections.active());
    assert_eq!(state.domains.ui.state.tenfoot_detail.focus(), focus);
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
    assert_eq!(panel(&state).trail.focus, 3);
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
    assert!(!panel(&state).on_current_screen(&state));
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
        output(update(&mut state, Message::Press(nonce, 4)).task).await;
    drop(update(&mut state, uncertain));
    assert!(panel(&state).page.detail.contains("confirmed"));
    assert!(!panel(&state).show_artwork());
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
    assert!(!panel(&state).show_artwork());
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
        output(update(&mut state, Message::Press(nonce, 3)).task).await;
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

#[tokio::test]
async fn home_poster_starts_at_the_selected_occurrence_without_opening_details()
{
    use crate::domains::ui::{
        home_rows::runtime::layout::{poster_key, snapshot, visit},
        menu::{self, MenuButton, PosterMenuMessage},
        tabs::TabId,
    };
    for mode in [
        crate::state::InterfaceMode::Desktop,
        crate::state::InterfaceMode::TenFoot,
    ] {
        let selected = ConnectionRequest::new(ConnectionNode::Work(movie()));
        let (mut state, server) =
            fixture_transport(|_| {}, vec![route(selected.clone(), cinema())])
                .await;
        state.interface_mode = mode;
        state.tab_manager.get_or_create_tab(TabId::Home);
        state.tab_manager.set_active_tab(TabId::Home);
        let nav = state.domains.ui.state.navigation.caller();
        let home = snapshot(&state).unwrap();
        let item = home.occurrences(&home.wire().rows[0]).nth(1).unwrap().0;
        let key = poster_key(visit(&state), &item);
        let click = || {
            PosterMenuMessage::ButtonClicked(
                key.clone(),
                MenuButton::Connections,
            )
        };
        drop(menu::update::poster_menu_update(&mut state, click()));
        assert!(!state.domains.ui.state.connections.active());
        drop(menu::update::poster_menu_update(
            &mut state,
            PosterMenuMessage::Open(key.clone()),
        ));
        let unavailable =
            state.domains.ui.state.home_rows.actions.unavailable(&key);
        assert!(!unavailable.allows(MenuButton::Play));
        assert!(unavailable.allows(MenuButton::Details));
        assert!(unavailable.allows(MenuButton::Connections));
        if mode.is_tenfoot() {
            assert_eq!(
                crate::domains::ui::views::tenfoot::home::menu_selection(
                    &state
                ),
                MenuButton::Details
            );
        } else {
            let image =
                crate::domains::ui::widgets::image_for::ImageFor::for_instance(
                    key.clone(),
                );
            let (_, menu) = image.desktop_poster(&state);
            assert_eq!(menu.appearance().selected, Some(MenuButton::Details));
        }
        let result = menu::update::poster_menu_update(&mut state, click());
        let p = panel(&state);
        assert!(p.loading);
        assert!(!p.show_artwork());
        assert_eq!(p.trail.request, selected);
        assert_eq!(p.trail.cover, Some(Uuid::from_u128(8)));
        assert!(state.domains.ui.state.poster_menu_open.is_none());
        let loaded = output(result.task).await;
        drop(update(&mut state, loaded));
        assert_eq!(panel(&state).page.title, "Dune");
        assert!(panel(&state).show_artwork());
        assert!(panel(&state).on_current_screen(&state));
        assert!(state.domains.ui.state.repo_accessor.get(&movie()).is_err());
        assert!(!state.domains.ui.state.home_rows.actions.has_pending_read());
        drop(update(&mut state, Message::Back));
        assert!(!state.domains.ui.state.connections.active());
        assert_eq!(nav, state.domains.ui.state.navigation.caller());
        assert_ne!(
            state.domains.ui.state.tenfoot_shell.header_focus,
            Some(HeaderTarget::Connections)
        );
        let stale = poster(&state, movie());
        let old_server = std::mem::replace(
            &mut state.server_url,
            "https://elsewhere.invalid".into(),
        );
        drop(update(&mut state, stale));
        assert!(!state.domains.ui.state.connections.active());
        state.server_url = old_server;
        let stale = poster(&state, movie());
        shelf(&mut state);
        drop(update(&mut state, stale));
        assert!(!state.domains.ui.state.connections.active());
        server.join().unwrap();
    }
}

fn cinema() -> ConnectionResponse {
    let mut page = reply();
    let action = |label: &str, view| {
        let mut request = request();
        request.view = view;
        ConnectionAction {
            label: label.into(),
            request,
        }
    };
    page.title = "Dune".into();
    page.detail =
        "Choose a connection to explore, or bring a second title.".into();
    page.actions = vec![
        action("Add a title or person", ConnectionView::Choose),
        action("Cast & crew", ConnectionView::Credits),
        action("Filters", ConnectionView::Filters),
        action("Following", ConnectionView::Following),
    ];
    page.coverage.movies = 80;
    page.coverage.movies_with_credits = 64;
    let group = &mut page.groups[0];
    group.kind = ConnectionKind::Credits;
    group.title = "Denis Villeneuve · Director".into();
    group.detail = "Shared credit".into();
    let mut show = action("See all matches", ConnectionView::Explore);
    show.request.topic = Some("director:9".into());
    let mut skip = action("Skip this reason", ConnectionView::Explore);
    skip.request.filters.without = show.request.topic.clone();
    group.actions = vec![show, skip];
    let card = &mut group.items[0];
    card.title = "Arrival".into();
    card.subtitle = "Film · 2016 · 116 min".into();
    card.reasons = vec!["Science Fiction".into()];
    card.actions = vec![action("Explore", ConnectionView::Explore)];
    let mut other = card.clone();
    other.title = "Blade Runner 2049".into();
    other.subtitle = "Film · 2017 · 164 min".into();
    other.reasons = vec!["Hans Zimmer · Music".into()];
    group.items.push(other);
    let mut subject = group.clone();
    subject.title = "Alien world".into();
    subject.detail = "Shared subject".into();
    subject.kind = ConnectionKind::Similarity;
    subject.items.truncate(1);
    subject.items[0].title = "Annihilation".into();
    subject.items[0].subtitle = "Film · 2018 · 115 min".into();
    subject.items[0].reasons = vec!["Oscar Isaac · Cast".into()];
    page.groups.push(subject);
    for (index, item) in page
        .groups
        .iter_mut()
        .flat_map(|g| &mut g.items)
        .enumerate()
    {
        let link = item.open.as_mut().unwrap();
        link.poster_iid = Some(Uuid::from_u128(701 + index as u128));
        link.media_id =
            MediaID::Movie(MovieID(Uuid::from_u128(31 + index as u128)));
        item.actions[0].request =
            ConnectionRequest::new(ConnectionNode::Work(link.media_id));
    }
    page
}

fn person_page(id: i64, full: bool) -> ConnectionResponse {
    let mut page = scoped_cinema();
    page.title = "Ari Shore".into();
    page.detail = "Credits".into();
    page.actions.clear();
    page.groups.truncate(1);
    let group = &mut page.groups[0];
    group.title = "Director".into();
    group.detail.clear();
    group.shared.clear();
    group.actions.clear();
    group.interest = None;
    for item in &mut group.items {
        item.reasons = vec!["Director".into()];
        item.evidence.clear();
    }
    page.profile = Some(ConnectionProfile {
        id,
        title_count: 2,
        department: Some("Directing".into()),
        birthplace: full.then(|| "Albany".into()),
        age: full.then_some(47),
        born: full.then(|| "May 2, 1960".into()),
        died: full.then(|| "April 15, 2008".into()),
        biography: full.then(|| "Ari was a filmmaker.".into()),
        about: (!full).then(|| person_request(id, true)),
    });
    page
}

fn person_request(id: i64, full: bool) -> ConnectionRequest {
    let mut query = ConnectionRequest::new(ConnectionNode::Person(id));
    if full {
        query.view = ConnectionView::Profile;
    }
    query
}

fn movie_frame(state: &mut State) {
    let view = ViewState::MovieDetail {
        movie_id: MovieID(Uuid::from_u128(7)),
    };
    drop(
        crate::domains::ui::shell_ui::navigation::open(state, view, None)
            .expect("movie frame"),
    );
}

#[tokio::test]
async fn about_holds_the_film_selection_and_ignores_a_dismissed_reply() {
    let routes = vec![
        route(person_request(42, false), person_page(42, false)),
        route(person_request(42, true), person_page(42, true)),
        route(person_request(42, true), person_page(42, true)),
    ];
    let (mut state, server) = fixture_transport(|_| {}, routes).await;
    movie_frame(&mut state);
    let nav = &state.domains.ui.state.navigation;
    let mut p = Panel::new(Trail {
        authority: ContentTaskAuthority::capture(&state).unwrap(),
        caller: nav.caller(),
        depth: nav.depth(),
        origin: source(&state),
        return_to_sidebar: false,
        section: 0,
        history: vec![],
        cover: None,
        backdrop: None,
        request: person_request(42, false),
        focus: 2,
    });
    let first = output(p.read(&state, None)).await;
    state.domains.ui.state.connections.panel = Some(p);
    drop(update(&mut state, first));
    let p = panel(&state);
    let nonce = p.nonce;
    let focus = p.trail.focus;
    assert_eq!(p.page.choices[focus].0, "About");
    assert!(p.about.is_none());
    let late = output(update(&mut state, Message::Activate).task).await;
    assert!(panel(&state).about.is_some());
    drop(update(&mut state, Message::Back));
    assert!(panel(&state).about.is_none());
    let loaded = output(update(&mut state, Message::Activate).task).await;
    drop(update(&mut state, late));
    assert!(matches!(
        panel(&state).about.as_ref().unwrap().status,
        profile::Status::Reading
    ));
    drop(update(&mut state, loaded));
    let p = panel(&state);
    assert!(
        matches!(&p.about.as_ref().unwrap().status,profile::Status::Ready(Some(bio)) if bio=="Ari was a filmmaker.")
    );
    assert_eq!(
        profile::summary(p.page.profile.as_ref().unwrap()),
        "Died aged 47 · Albany"
    );
    assert!(p.page.profile.as_ref().unwrap().biography.is_none());
    drop(update(&mut state, Message::Activate));
    let p = panel(&state);
    assert!(p.about.is_none());
    assert_eq!(p.nonce, nonce);
    assert_eq!(p.trail.focus, focus);
    assert!(p.trail.history.is_empty());
    drop(update(&mut state, Message::Back));
    assert!(!state.domains.ui.state.connections.active());
    server.join().unwrap();
}

#[test]
fn profiles_identify_both_ends_even_for_the_same_printed_name() {
    let preview = person_page(42, false);
    let complete = person_page(42, true);
    let request = person_request(42, false);
    let full = person_request(42, true);
    assert!(profile::matches(&request, preview.profile.as_ref()));
    assert!(profile::matches(&full, complete.profile.as_ref()));
    assert!(!profile::matches(&request, complete.profile.as_ref()));
    assert!(!profile::matches(&full, preview.profile.as_ref()));
    assert!(!profile::matches(
        &full,
        person_page(7, true).profile.as_ref()
    ));
    assert!(!profile::matches(&full, None));
    assert!(profile::matches(&request, None));
}

fn scoped_cinema() -> ConnectionResponse {
    let mut page = cinema();
    let block = |scope: &str, label: &str, value: &str| ConnectionEvidence {
        scope: scope.into(),
        facts: vec![ConnectionFact {
            label: label.into(),
            value: value.into(),
        }],
    };
    let (credits, subjects) = page.groups.split_at_mut(1);
    credits[0].shared = vec![block(
        "Shared by Dune and both matches",
        "Director",
        "Denis Villeneuve",
    )];
    credits[0].items[0].reasons = vec!["Denis Villeneuve · Director".into()];
    credits[0].items[1].evidence =
        vec![block("Also with Dune", "Composer", "Hans Zimmer")];
    subjects[0].shared =
        vec![block("Shared with Dune", "Subject", "Alien world")];
    subjects[0].items[0].evidence =
        vec![block("Also with Dune", "Cast", "Oscar Isaac")];
    page
}

#[test]
fn the_selected_connection_and_each_titles_own_evidence_stay_separate() {
    for tv in [false, true] {
        let reply = scoped_cinema();
        let page = Page::new(reply.clone(), tv);
        let legacy = Page::new(cinema(), tv);
        assert_eq!(page.choices.len(), legacy.choices.len());
        for (section, group) in page.sections.iter().zip(&reply.groups) {
            assert_eq!(section.shared, group.shared);
            for (card, source) in section.cards.iter().zip(&group.items) {
                assert_eq!(card.evidence, source.evidence);
                assert!(card.reasons.is_empty());
            }
        }
        assert_eq!(page.sections[0].shared[0].facts[0].label, "Director");
        assert!(page.sections[0].cards[0].evidence.is_empty());
        assert_eq!(
            page.sections[0].cards[1].evidence[0].facts[0].label,
            "Composer"
        );
        assert_eq!(page.sections[1].shared[0].facts[0].label, "Subject");
    }
}

#[test]
fn only_known_credits_and_exact_destinations_get_shorter_captions() {
    let mut response = cinema();
    let target = response.groups[0].items[0].actions[0].request.clone();
    response.groups[0].items[1].actions[0].request = target.clone();
    let mut page = Page::new(response, false);
    let section = &page.sections[0];
    assert_eq!(
        section.credit_heading(),
        Some(("Also directed by", "Denis Villeneuve"))
    );
    let first = section.cards[0].reverse.start;
    assert_eq!(page.choices[first].0, "Start from Arrival");
    assert!(
        matches!(&page.choices[first].1, Command::Read(request) if request == &target)
    );
    assert_eq!(page.choices[section.cards[1].reverse.start].0, "Explore");
    assert_eq!(
        page.choices[section.controls.start + 1].0,
        "Exclude this connection"
    );
    page.sections[0].detail = "Two of four titles".into();
    assert!(page.sections[0].credit_heading().is_none());
}

#[test]
fn two_pick_titles_end_at_the_full_action_label() {
    let mut response = cinema();
    let item = &mut response.groups[0].items[0];
    let mut choose = item.actions[0].request.clone();
    choose.other = Some(ConnectionNode::Work(movie()));
    choose.topic = Some("person:43".to_owned());
    item.actions.push(ConnectionAction {
        label: "Mira · Director".into(),
        request: choose.clone(),
    });
    let page = Page::new(response, false);
    let card = &page.sections[0].cards[0];
    assert_eq!(
        page.evidence_source(card, "The Dunes · Part I · Mira · Director"),
        Some("The Dunes · Part I")
    );
    assert_eq!(page.evidence_source(card, "Mira · Director"), None);
    assert_eq!(page.evidence_source(card, "A film · Explore"), None);
    assert_eq!(page.evidence_source(card, "A film · Director"), None);
    assert!(
        matches!(&page.choices[card.reverse.end - 1].1, Command::Read(next) if next == &choose)
    );
}

#[tokio::test]
async fn only_the_cover_turns_and_keyboard_focus_follows_the_visible_order() {
    use crate::{
        domains::ui::windows::WindowKind, state::InterfaceMode,
        testing::stage::Stage,
    };
    let (mut state, server) =
        fixture_transport(|_| {}, vec![route(request(), cinema())]).await;
    state.interface_mode = InterfaceMode::Desktop;
    state.window_size = iced::Size::new(1440., 900.);
    state
        .windows
        .set(WindowKind::Main, iced::window::Id::unique());
    state.domains.settings.display.reduce_poster_motion = true;
    seed_art(&state);
    shelf(&mut state);
    let loaded = output(update(&mut state, Message::Start).task).await;
    drop(update(&mut state, loaded));
    let panel_ref = panel(&state);
    let nonce = panel_ref.nonce;
    let films = &panel_ref.page.sections[0].cards;
    let (turn, details, other) = (
        films[0].turn.unwrap(),
        films[0].front.start,
        films[1].turn.unwrap(),
    );
    let reverse = films[0].reverse.start;
    assert_eq!(panel_ref.trail.focus, turn);
    assert_eq!(
        panel_ref.navigation(&state).rows[0],
        [turn, details, other, films[1].front.start]
    );
    let mut stage =
        Stage::new(state.window_size.width, state.window_size.height);
    let cover = stage.find(review_frame(&state), control_id(turn)).unwrap();
    let label = stage
        .find(review_frame(&state), control_id(details))
        .unwrap();
    let neighbor = stage.find(review_frame(&state), control_id(other)).unwrap();
    assert!(cover.height > cover.width && cover.y + cover.height <= label.y);
    assert!(neighbor.x > cover.x + cover.width);
    assert!((cover.x - label.x).abs() <= 10.);
    let click = |stage: &mut Stage, state: &State, x: f32, y: f32| {
        let mut messages = stage.point(review_frame(state), x, y);
        messages.extend(stage.press(review_frame(state)));
        messages.extend(stage.release(review_frame(state)));
        messages
            .into_iter()
            .filter_map(|m| match m {
                DomainMessage::Ui(UiMessage::Connections(Message::Press(
                    id,
                    target,
                ))) => {
                    assert_eq!(id, nonce);
                    Some(target)
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let y = cover.center_y();
    assert!(
        click(&mut stage, &state, cover.x + cover.width + 8., y).is_empty()
    );
    assert_eq!(click(&mut stage, &state, neighbor.center_x(), y), [other]);
    assert_eq!(
        click(&mut stage, &state, label.center_x(), label.center_y()),
        [details]
    );
    assert_eq!(click(&mut stage, &state, cover.center_x(), y), [turn]);
    drop(update(&mut state, Message::Press(nonce, turn)));
    assert_eq!(panel(&state).trail.focus, reverse);
    drop(update(&mut state, Message::Back));
    assert_eq!(panel(&state).trail.focus, turn);
    assert!(panel(&state).action(&state, nonce, reverse).is_none());
    drop(update(&mut state, Message::Tab(true)));
    assert_eq!(panel(&state).trail.focus, details);
    drop(update(&mut state, Message::Tab(true)));
    assert_eq!(panel(&state).trail.focus, other);

    state.window_size = iced::Size::new(390., 720.);
    drop(synchronize(&mut state));
    let mut small = Stage::new(390., 720.);
    let mut at = |id| {
        small
            .find(review_frame(&state), control_id(id))
            .expect("film on a narrow screen")
    };
    let cover = at(turn);
    let caption = at(details);
    let next = at(other);
    assert!(caption.x >= cover.x + cover.width);
    assert!(caption.y < cover.y + cover.height);
    assert!(next.y + next.height <= state.window_size.height);
    server.join().unwrap();
}

#[tokio::test]
async fn a_poster_turned_in_a_narrow_window_stays_reachable_after_a_resize() {
    let (mut state, server) =
        fixture_transport(|_| {}, vec![route(request(), cinema())]).await;
    state.window_size = iced::Size::new(390., 720.);
    state.domains.settings.display.reduce_poster_motion = false;
    start(&mut state).await;
    let p = panel(&state);
    let nonce = p.nonce;
    let section = &p.page.sections[1];
    let turn = section.cards[0].turn.unwrap();
    let back = section.cards[0].reverse.start;
    let selector = section.selector.unwrap();
    assert!(p.action(&state, nonce, selector).is_none());
    drop(update(&mut state, Message::Press(nonce, turn)));
    let pending = panel(&state).motion.unwrap().0;
    assert_eq!(panel(&state).trail.section, 1);
    state.window_size = iced::Size::new(1440., 900.);
    drop(synchronize(&mut state));
    assert!(panel(&state).action(&state, nonce, back).is_some());
    assert_eq!(panel(&state).trail.focus, back);
    drop(update(&mut state, Message::Back));
    drop(update(&mut state, Message::Frame(nonce, pending)));
    assert!(panel(&state).turned.is_none());
    assert_eq!(panel(&state).trail.focus, turn);
    // The poster is now the first target in the row. One step left
    // returns to the credit, one right comes back to this same film.
    drop(update(&mut state, Message::Move(SpatialDirection::Left)));
    assert_eq!(panel(&state).trail.focus, selector);
    drop(update(&mut state, Message::Move(SpatialDirection::Right)));
    assert_eq!(panel(&state).trail.focus, turn);
    drop(update(&mut state, Message::Move(SpatialDirection::Left)));
    assert_eq!(panel(&state).trail.focus, selector);
    state.window_size = iced::Size::new(390., 720.);
    drop(synchronize(&mut state));
    let p = panel(&state);
    assert_ne!(p.trail.focus, selector);
    assert!(p.action(&state, nonce, p.trail.focus).is_some());
    server.join().unwrap();
}

#[tokio::test]
async fn turn_expands_only_this_films_actions_and_back_retraces_its_chapter() {
    let explore = cinema().groups[1].items[0].actions[0].request.clone();
    let (mut state, server) = fixture_transport(
        |_| {},
        vec![
            route(request(), cinema()),
            route(explore, reply()),
            route(request(), cinema()),
        ],
    )
    .await;
    state.window_size = iced::Size::new(1440., 900.);
    state.domains.settings.display.reduce_poster_motion = true;
    start(&mut state).await;
    let p = panel(&state);
    let nonce = p.nonce;
    let group = &p.page.sections[1];
    let choose = group.selector.unwrap();
    let title = &group.cards[0];
    let turn = title.turn.unwrap();
    let explore = title.reverse.start;
    let inactive = p.page.sections[0].cards[0].turn.unwrap();
    let details = title.front.start;
    assert_eq!(title.front.len(), 1);
    assert!(matches!(p.page.choices[details].1, Command::Open(_)));
    assert_eq!(p.trail.focus, inactive);
    assert!(p.action(&state, nonce, turn).is_none());
    drop(update(&mut state, Message::Press(nonce, choose)));
    assert!(panel(&state).action(&state, nonce, inactive).is_none());
    assert_eq!(panel(&state).trail.focus, turn);
    drop(update(&mut state, Message::Move(SpatialDirection::Right)));
    assert_eq!(panel(&state).trail.focus, details);
    drop(update(&mut state, Message::Move(SpatialDirection::Left)));
    assert_eq!(panel(&state).trail.focus, turn);
    drop(update(&mut state, Message::Activate));
    assert_eq!(panel(&state).turned, Some(turn));
    assert!(panel(&state).motion.is_none());
    assert_eq!(panel(&state).trail.focus, explore);
    drop(update(&mut state, Message::Back));
    assert!(panel(&state).turned.is_none());
    assert!(panel(&state).action(&state, nonce, explore).is_none());
    assert_eq!(panel(&state).trail.focus, turn);
    drop(update(&mut state, Message::Activate));
    let next = output(update(&mut state, Message::Activate).task).await;
    drop(update(&mut state, next));
    assert_eq!(panel(&state).trail.cover, Some(Uuid::from_u128(703)));
    drop(update(&mut state, Message::Press(nonce, turn)));
    assert!(panel(&state).turned.is_none());
    let previous = output(update(&mut state, Message::Back).task).await;
    drop(update(&mut state, previous));
    assert!(panel(&state).trail.cover.is_none());
    assert_eq!(panel(&state).trail.section, 1);
    assert_eq!(panel(&state).trail.focus, turn);
    server.join().unwrap();
}

fn for_two() -> ConnectionResponse {
    let mut page = cinema();
    let mut seed = ConnectionRequest::new(ConnectionNode::Work(movie()));
    seed.other = Some(ConnectionNode::Work(MediaID::Movie(MovieID(
        Uuid::from_u128(9),
    ))));
    seed.filters.max_minutes = Some(120);
    page.title = "Dune + Nocturnal Animals".into();
    page.detail = "Each film needs a reason from both choices.".into();
    page.actions = [
        ("Change second choice", ConnectionView::Choose),
        ("Trace credits", ConnectionView::Trace),
        ("Filters · ≤ 120 min", ConnectionView::Filters),
    ]
    .into_iter()
    .map(|(label, view)| ConnectionAction {
        label: label.into(),
        request: ConnectionRequest {
            view,
            ..seed.clone()
        },
    })
    .collect();
    page.groups.truncate(1);
    let group = &mut page.groups[0];
    group.title = "Between the two".into();
    group.detail = "A different shared credit on each side".into();
    group.interest = None;
    group.actions.clear();
    group.items.truncate(1);
    let film = &mut group.items[0];
    film.reasons.clear();
    for (title, label, topic) in [
        ("Dune", "Denis Villeneuve · Director", "person:9:Director"),
        ("Nocturnal Animals", "Amy Adams · Cast", "person:2:Cast"),
    ] {
        film.reasons.push(format!("{title} · {label}"));
        film.actions.push(ConnectionAction {
            label: label.into(),
            request: ConnectionRequest {
                topic: Some(topic.into()),
                ..seed.clone()
            },
        });
    }
    page
}

#[test]
fn two_pick_actions_keep_the_running_time_and_exact_source_for_each_credit() {
    let page = Page::new(for_two(), true);
    let card = &page.sections[0].cards[0];
    assert_eq!(card.reverse.len(), 3);
    for (i, source) in ["Dune", "Nocturnal Animals"].into_iter().enumerate() {
        assert_eq!(page.evidence_source(card, &card.reasons[i]), Some(source));
        let Command::Read(request) =
            &page.choices[card.reverse.start + 1 + i].1
        else {
            panic!("credit did not keep its request");
        };
        assert_eq!(request.source, ConnectionNode::Work(movie()));
        assert!(matches!(request.other, Some(ConnectionNode::Work(_))));
        assert_eq!(request.filters.max_minutes, Some(120));
    }
}

fn shelf_pattern(follow: Option<bool>) -> ConnectionResponse {
    let mut page = cinema();
    page.title = "After dark".into();
    page.detail =
        "Patterns in 8 titles compared with the rest of your library.".into();
    page.actions.drain(0..2);
    page.groups.truncate(1);
    let group = &mut page.groups[0];
    group.items.truncate(1);
    group.detail = "3 of 8 here · 1 of 72 elsewhere. Shared by Blade Runner 2049, Prisoners and Sicario.".into();
    group.interest = follow.map(|follow| InterestUpdate {
        topic: "director:9".into(),
        follow,
        expected: page.authority.clone(),
    });
    page
}

#[tokio::test]
async fn shelf_rechecks_each_save_and_removal_and_omits_writes_for_a_read_only_reply()
 {
    let receipt = |follow: bool| -> ResponseRoute {
        Box::new(move |raw| {
            assert!(
                raw.starts_with(b"POST /api/v1/discovery/interests HTTP/1.1")
            );
            let start =
                raw.windows(4).position(|b| b == b"\r\n\r\n").unwrap() + 4;
            let sent: InterestUpdate =
                serde_json::from_slice(&raw[start..]).unwrap();
            assert_eq!(sent.topic, "director:9");
            assert_eq!(sent.follow, follow);
            serde_json::to_vec(&ApiResponse::success(sent)).unwrap()
        })
    };
    let (mut state, server) = fixture_transport(
        |_| {},
        vec![
            route(request(), shelf_pattern(Some(true))),
            receipt(true),
            route(request(), shelf_pattern(Some(false))),
            receipt(false),
            route(request(), shelf_pattern(None)),
        ],
    )
    .await;
    start(&mut state).await;
    for label in ["Follow this connection", "Unfollow"] {
        let p = panel(&state);
        let index = p.page.sections[0].controls.clone().last().unwrap();
        assert_eq!(p.page.choices[index].0, label);
        let press = Message::Press(p.nonce, index);
        let save = update(&mut state, press).task;
        assert!(panel(&state).loading);
        drop(update(&mut state, output(save).await));
    }
    assert!(
        !panel(&state)
            .page
            .choices
            .iter()
            .any(|(_, cmd)| matches!(cmd, Command::Change(_)))
    );
    assert_eq!(panel(&state).page.sections[0].cards[0].title, "Arrival");
    server.join().unwrap();
}

fn path_request() -> ConnectionRequest {
    let mut req = ConnectionRequest::new(ConnectionNode::Person(1));
    req.other = Some(ConnectionNode::Person(2));
    req.view = ConnectionView::Trace;
    req.filters.first_role = Some("Cast".into());
    req.filters.second_role = Some("Director".into());
    req
}

fn trace() -> ConnectionResponse {
    let mut page = cinema();
    page.title = "Trace credits".into();
    page.detail = "Amy Adams → Arrival → Denis Villeneuve".into();
    page.actions = [
        ("Amy Adams · Cast", ConnectionView::TraceFirstRole),
        (
            "Denis Villeneuve · Director",
            ConnectionView::TraceSecondRole,
        ),
    ]
    .into_iter()
    .map(|(label, view)| ConnectionAction {
        label: label.into(),
        request: ConnectionRequest {
            view,
            ..path_request()
        },
    })
    .collect();
    let mut work = page.groups[0].items[0].clone();
    work.reasons = vec![
        "Amy Adams · Cast".into(),
        "Denis Villeneuve · Director".into(),
    ];
    let mut skip = path_request();
    skip.omit
        .push(ConnectionNode::Work(work.open.as_ref().unwrap().media_id));
    work.actions.push(ConnectionAction {
        label: "Find a path without this".into(),
        request: skip,
    });
    let first = ConnectionCard {
        title: "Amy Adams".into(),
        subtitle: "Cast".into(),
        reasons: vec![],
        evidence: vec![],
        open: None,
        actions: vec![],
    };
    let last = ConnectionCard {
        title: "Denis Villeneuve".into(),
        subtitle: "Director".into(),
        reasons: vec![],
        evidence: vec![],
        open: None,
        actions: vec![ConnectionAction {
            label: "See credits".into(),
            request: ConnectionRequest::new(ConnectionNode::Person(2)),
        }],
    };
    page.groups = vec![ConnectionGroup {
        kind: ConnectionKind::Path,
        shared: vec![],
        title: "Shortest credit path".into(),
        detail: "Only credits on available films or individual episodes can connect two people.".into(),
        items: vec![first, work, last], interest: None, actions: vec![],
    }];
    page
}

#[tokio::test]
async fn remote_can_skip_and_restore_a_step_without_discarding_credit_roles() {
    let path = trace();
    let skipped = path.groups[0].items[1].actions[1].request.clone();
    let mut missing = path.clone();
    missing.groups.clear();
    missing.notice = Some("No path found in the available credits with these roles and exclusions.".into());
    missing.actions.push(ConnectionAction {
        label: "Restore skipped links".into(),
        request: path_request(),
    });
    let mut start_here = reply();
    start_here.actions[0] = ConnectionAction {
        label: "Trace credits".into(),
        request: path_request(),
    };
    let (mut state, server) = fixture_transport(
        |_| {},
        vec![
            route(request(), start_here),
            route(path_request(), path.clone()),
            route(skipped.clone(), missing),
            route(path_request(), path),
        ],
    )
    .await;
    state.window_size = iced::Size::new(1280., 720.);
    start(&mut state).await;
    let forward = output(update(&mut state, Message::Activate).task).await;
    drop(update(&mut state, forward));
    let step = &panel(&state).page.sections[0].cards[1];
    assert!(step.turn.is_none());
    assert_eq!(
        step.reasons,
        ["Amy Adams · Cast", "Denis Villeneuve · Director"]
    );
    for _ in 0..3 {
        drop(update(&mut state, Message::Move(SpatialDirection::Right)));
    }
    let p = panel(&state);
    assert_eq!(p.page.choices[p.trail.focus].0, "Find a path without this");
    let skip = output(update(&mut state, Message::Activate).task).await;
    drop(update(&mut state, skip));
    assert_eq!(panel(&state).trail.request, skipped);
    assert!(panel(&state).page.sections.is_empty());
    for _ in 0..2 {
        drop(update(&mut state, Message::Move(SpatialDirection::Down)));
    }
    let restore = output(update(&mut state, Message::Activate).task).await;
    drop(update(&mut state, restore));
    assert_eq!(panel(&state).trail.request, path_request());
    assert_eq!(panel(&state).page.sections[0].cards[1].title, "Arrival");
    server.join().unwrap();
}

#[test]
fn guest_credits_count_episodes() {
    let mut page = cinema();
    page.coverage.episodes = 6;
    page.coverage.episodes_with_credits = 2;
    page.coverage.episodes_with_guests = 1;
    let counts = Page::new(page, false).coverage;
    assert!(counts.contains("2/6 episodes"));
    assert!(counts.ends_with("1 with guest credits"));
}

// The live loader extracts the palette while it has the decoded pixels.
fn load_review_art(
    state: &State,
    request: &ferrex_core::player_prelude::ImageRequest,
    handle: iced::widget::image::Handle,
    bytes: u64,
) {
    use crate::domains::metadata::messages::image_loading_subscription::cache_theater_plate_analysis_from_handle;
    let service = &state.image_service;
    cache_theater_plate_analysis_from_handle(
        service,
        request,
        &handle,
        service.authority_epoch(),
    );
    service.mark_loaded(request, handle, bytes);
}

#[tokio::test]
async fn revoking_access_also_removes_the_poster_colour() {
    use ferrex_core::player_prelude::{
        ImageRequest, ImageSize, TheaterPlateColor,
    };
    let state = State::default();
    let iid = Uuid::from_u128(701);
    let size = ImageSize::Poster(
        state.domains.settings.display.library_poster_quality,
    );
    let poster = ImageRequest::new(iid, size);
    let handle = iced::widget::image::Handle::from_rgba(
        2,
        3,
        [53, 121, 221, 255].repeat(6),
    );
    load_review_art(&state, &poster, handle, 24);
    let service = &state.image_service;
    assert_eq!(
        service.theater_plate_accent(&poster),
        Some(TheaterPlateColor::rgb(53, 121, 221))
    );
    assert_eq!(
        service.theater_plate_accent(&ImageRequest::new(
            Uuid::from_u128(702),
            size
        )),
        None
    );
    service.revoke_content_access();
    assert_eq!(service.theater_plate_accent(&poster), None);
}

fn seed_art(state: &State) {
    use ferrex_core::player_prelude::{ImageRequest, ImageSize};
    let size = ImageSize::Poster(
        state.domains.settings.display.library_poster_quality,
    );
    crate::infra::service_registry::init_registry(state.image_service.clone());
    for (index, name) in ["arrival", "blade-runner-2049", "annihilation"]
        .iter()
        .enumerate()
    {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
            format!("../../design/assets/curated-cinema-001/{name}/poster.jpg"),
        );
        let art = ::image::open(path).unwrap().into_rgba8();
        let bytes = art.as_raw().len() as u64;
        let handle = iced::widget::image::Handle::from_rgba(
            art.width(),
            art.height(),
            art.into_raw(),
        );
        load_review_art(
            state,
            &ImageRequest::new(Uuid::from_u128(701 + index as u128), size),
            handle,
            bytes,
        );
    }
}

fn review_frame(state: &State) -> iced::Element<'_, DomainMessage> {
    use crate::domains::ui::windows::WindowKind;
    iced::widget::container(compose(state, iced::widget::Space::new().into()))
        .id(input_focus::scope_id(
            state.windows.get(WindowKind::Main).unwrap(),
            state.focus.input_generation(),
        ))
        .into()
}

async fn apply_reveal(
    state: &mut State,
    renderer: &mut iced::Renderer,
    cache: &mut iced_runtime::user_interface::Cache,
    task: Task<DomainMessage>,
) {
    use iced::advanced::widget::operation;
    use iced_runtime::{Action, UserInterface};
    let mut tasks = vec![task];
    while let Some(task) = tasks.pop() {
        let Some(mut stream) = iced_runtime::task::into_stream(task) else {
            continue;
        };
        while let Some(action) = stream.next().await {
            match action {
                Action::Widget(mut op) => loop {
                    let mut ui = UserInterface::build(
                        review_frame(state),
                        state.window_size,
                        std::mem::take(cache),
                        renderer,
                    );
                    ui.operate(renderer, op.as_mut());
                    *cache = ui.into_cache();
                    match op.finish() {
                        operation::Outcome::Chain(next) => op = next,
                        _ => break,
                    }
                },
                Action::Output(DomainMessage::Ui(UiMessage::Connections(
                    m,
                ))) => {
                    tasks.push(update(state, m).task);
                }
                Action::Output(DomainMessage::NoOp) => {}
                other => panic!("unexpected reveal effect {other:?}"),
            }
        }
    }
}

fn review_posters(state: &mut State) -> iced::Element<'static, DomainMessage> {
    use crate::{
        domains::ui::{
            menu::{
                MenuButton, PosterMenuMessage, Unavailable, poster_menu_update,
            },
            widgets::image_for,
        },
        infra::shader_widgets::poster::{PosterFace, PosterInstanceKey},
    };
    use ferrex_core::player_prelude::ImageSize;
    let open = PosterInstanceKey::standalone(Uuid::from_u128(31))
        .with_item_identity(Some("review-1".into()));
    drop(poster_menu_update(
        state,
        PosterMenuMessage::Open(open.clone()),
    ));
    drop(poster_menu_update(
        state,
        PosterMenuMessage::Select(open, MenuButton::Connections),
    ));
    let make = |id: usize, height: f32| {
        image_for(Uuid::from_u128(31))
            .iid(Some(Uuid::from_u128(701)))
            .request_size(ImageSize::Poster(
                state.domains.settings.display.library_poster_quality,
            ))
            .display_size(height * 2. / 3., height)
            .item_identity(format!("review-{id}"))
            .reduce_motion(true)
            .tight_bounds()
            .hover_scale_enabled(false)
    };
    let action = Some(MenuButton::Connections);
    let posters: iced::Element<'_, UiMessage> = iced::widget::row![
        make(3, 300.).is_hovered(true).desktop_poster(state).0,
        detail_art(make(0, 360.).into()),
        make(1, 300.).desktop_poster(state).0,
        make(2, 360.)
            .menu_face(PosterFace::Back)
            .rotation_y(std::f32::consts::PI)
            .selected_menu_button(action)
            .unavailable(Unavailable::default().without(MenuButton::Watched))
    ]
    .spacing(34.)
    .align_y(iced::Alignment::Center)
    .into();
    iced::widget::container(posters.map(DomainMessage::Ui))
        .center(iced::Length::Fill)
        .into()
}

fn review_wide(state: &State) -> iced::Element<'_, DomainMessage> {
    use crate::domains::ui::views::{
        library::browse_wide_actions,
        library_surface::{
            ItemKey, LibraryCard, MediaKey, SurfaceGeometry, ViewMode, view,
        },
    };
    use ferrex_core::player_prelude::LibraryId;
    use iced::widget::{container, row};
    let geometry = SurfaceGeometry::new(ViewMode::Wide, 420., 1., 0., 0.);
    let make = |n, title: &str| {
        let media = MediaKey {
            library_id: LibraryId(Uuid::from_u128(5)),
            media_id: MediaID::Movie(MovieID(Uuid::from_u128(n))),
        };
        let card = LibraryCard {
            technical: None,
            key: ItemKey(format!("review{n}")),
            media: Some(media),
            title: title.into(),
            metadata: "Science fiction".into(),
            synopsis: None,
            backdrop: None,
        };
        let poster = Some(Uuid::from_u128(700 + n));
        view::wide_card_with_poster(
            state,
            card,
            geometry,
            poster,
            browse_wide_actions(state, media),
        )
    };
    let cards =
        row![make(1, "Arrival"), make(2, "Blade Runner 2049")].spacing(20.);
    let cards: iced::Element<'_, UiMessage> =
        container(cards).center(iced::Length::Fill).into();
    cards.map(DomainMessage::Ui)
}

fn draw_frame(
    renderer: &mut iced::Renderer,
    content: iced::Element<'_, DomainMessage>,
    size: iced::Size,
    cache: iced_runtime::user_interface::Cache,
    name: &str,
    visible: &[usize],
) -> iced_runtime::user_interface::Cache {
    use iced::{
        Event, Size,
        advanced::{
            renderer::Headless,
            widget::{Operation, operation},
        },
        mouse,
    };
    let mut ui =
        iced_runtime::UserInterface::build(content, size, cache, renderer);
    let mut rgba = vec![];
    // The native poster atlas uploads a limited number of textures per
    // redraw. A whole shelf needs more than a single result pair.
    let frames = if name == "desktop"
        || name.ends_with("-home")
        || name.ends_with("-collection")
    {
        9
    } else {
        3
    };
    for _ in 0..frames {
        let _ = ui.update(
            &[Event::Window(iced::window::Event::RedrawRequested(
                iced::time::Instant::now(),
            ))],
            mouse::Cursor::Unavailable,
            renderer,
            &mut iced::advanced::clipboard::Null,
            &mut vec![],
        );
        ui.draw(
            renderer,
            &crate::domains::ui::theme::MediaServerTheme::theme(),
            &iced::advanced::renderer::Style {
                text_color: iced::Color::WHITE,
            },
            mouse::Cursor::Unavailable,
        );
        rgba = <iced::Renderer as Headless>::screenshot(
            renderer,
            Size::new(size.width as u32, size.height as u32),
            1.0,
            iced::Color::from_rgb8(10, 17, 23),
        );
    }
    assert!(rgba.chunks_exact(4).any(|px| px[1] > 160));
    if let Some(dir) = std::env::var_os("FERREX_DESIGN_CAPTURE_DIR") {
        if name.starts_with("root-") || name.starts_with("couch-hd") {
            let file = std::fs::File::create(
                std::path::PathBuf::from(dir)
                    .join(format!("design-{name}.jpg")),
            )
            .unwrap();
            let pixels: Vec<_> = rgba
                .chunks_exact(4)
                .flat_map(|pixel| pixel[..3].iter().copied())
                .collect();
            ::image::codecs::jpeg::JpegEncoder::new_with_quality(
                std::io::BufWriter::new(file),
                94,
            )
            .encode(
                &pixels,
                size.width as u32,
                size.height as u32,
                ::image::ColorType::Rgb8.into(),
            )
            .unwrap();
        } else {
            ::image::save_buffer_with_format(
                std::path::PathBuf::from(dir)
                    .join(format!("design-{name}.png")),
                &rgba,
                size.width as u32,
                size.height as u32,
                ::image::ColorType::Rgba8,
                ::image::ImageFormat::Png,
            )
            .unwrap();
        }
    }
    let heading = match name {
        "desktop" | "couch" | "couch-team" | "couch-all" | "couch-hd"
        | "desktop-section-0" | "couch-section-0" => {
            Some("Shared by Dune and both matches")
        }
        "desktop-section-1" | "couch-section-1" => Some("Shared with Dune"),
        _ => None,
    };
    if let Some(label) = heading {
        let mut selector = iced_test::Selector::find(label);
        ui.operate(renderer, &mut operation::black_box(&mut selector));
        let operation::Outcome::Some(Some(target)) = selector.finish() else {
            panic!("missing heading {name}/{label}");
        };
        let rect = target
            .visible_bounds()
            .unwrap_or_else(|| panic!("offscreen heading {name}/{label}"));
        assert!(
            (rect.height - target.bounds().height).abs() < 0.1,
            "clipped heading {name}/{label} {rect:?}"
        );
    }
    for &index in visible {
        let mut selector = iced_test::Selector::find(control_id(index));
        ui.operate(renderer, &mut operation::black_box(&mut selector));
        let operation::Outcome::Some(Some(target)) = selector.finish() else {
            panic!("missing control {name}/{index}");
        };
        let rect = target
            .visible_bounds()
            .unwrap_or_else(|| panic!("offscreen focus {name}/{index}"));
        assert!(
            rect.width >= 20.
                && rect.height
                    >= if name.starts_with("couch") { 42. } else { 20. },
            "{name}/{index} {rect:?}"
        );
    }
    ui.into_cache()
}

fn load_fonts() {
    let mut fonts = iced::advanced::graphics::text::font_system()
        .write()
        .unwrap();
    fonts.load_font(
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../design/assets/fonts/Inter.ttf"
        ))
        .into(),
    );
    fonts.load_font(lucide_icons::lucide_font_bytes().into());
}

#[tokio::test]
#[ignore = "native WGPU review at desktop, couch and narrow sizes"]
async fn connections_native_layout() {
    use crate::{domains::ui::windows::WindowKind, state::InterfaceMode};
    use iced::{Size, advanced::renderer::Headless};
    use iced_runtime::user_interface::Cache;
    load_fonts();
    let mut renderer = <iced::Renderer as Headless>::new(
        iced::Font::with_name("Inter"),
        iced::Pixels(16.0),
        None,
    )
    .await
    .unwrap();
    for (name, mode, size) in [
        ("desktop", InterfaceMode::Desktop, Size::new(1440., 900.)),
        ("couch", InterfaceMode::TenFoot, Size::new(1280., 720.)),
        ("couch-hd", InterfaceMode::TenFoot, Size::new(1920., 1080.)),
        ("couch-team", InterfaceMode::TenFoot, Size::new(1280., 720.)),
        ("narrow", InterfaceMode::Desktop, Size::new(390., 720.)),
        ("couch-path", InterfaceMode::TenFoot, Size::new(1280., 720.)),
        ("couch-pair", InterfaceMode::TenFoot, Size::new(1280., 720.)),
        (
            "desktop-shelf",
            InterfaceMode::Desktop,
            Size::new(1120., 740.),
        ),
    ] {
        let path = name == "couch-path";
        let response = match name {
            "couch-path" => trace(),
            "couch-pair" => for_two(),
            "couch-team" => {
                let mut page = scoped_cinema();
                let group = &mut page.groups[0];
                group.detail =
                    "Recurring team · 3 titles in your library".into();
                group.shared[0].facts.push(ConnectionFact {
                    label: "Editor".into(),
                    value: "Joe Walker".into(),
                });
                group.items[1].evidence[0].facts.push(ConnectionFact {
                    label: "Cast".into(),
                    value: "Dave Bautista".into(),
                });
                page
            }
            "desktop-shelf" => shelf_pattern(Some(true)),
            _ => scoped_cinema(),
        };
        let expanded = (name == "couch-team").then(|| {
            let mut matches = response.clone();
            matches.groups.truncate(1);
            matches.detail = "All matches".into();
            route(matches.groups[0].actions[0].request.clone(), matches)
        });
        let mut routes = vec![route(request(), response)];
        routes.extend(expanded);
        if name == "desktop" {
            let mut again = cinema();
            let start = again.groups[0].items.remove(0);
            again.title = start.title;
            again.groups[0].items[0].reasons = vec!["Science Fiction".into()];
            routes.push(route(start.actions[0].request.clone(), again));
        }
        let (mut state, server) = fixture_transport(|_| {}, routes).await;
        state.interface_mode = mode;
        state.window_size = size;
        state
            .windows
            .set(WindowKind::Main, iced::window::Id::unique());
        state.domains.settings.display.reduce_poster_motion = true;
        seed_art(&state);
        shelf(&mut state);
        let loaded = output(update(&mut state, Message::Start).task).await;
        let effect = update(&mut state, loaded).task;
        let mut cache = Cache::default();
        apply_reveal(&mut state, &mut renderer, &mut cache, effect).await;
        let p = panel(&state);
        let mut visible = vec![p.trail.focus];
        if matches!(name, "couch" | "couch-hd" | "couch-team") {
            visible.push(p.page.sections[1].selector.unwrap());
            for card in &p.page.sections[0].cards {
                visible.extend(card.turn);
                visible.extend(card.front.clone());
            }
        } else if path {
            visible.extend(p.page.sections[0].cards[2].front.clone());
        }
        cache = draw_frame(
            &mut renderer,
            review_frame(&state),
            size,
            cache,
            name,
            &visible,
        );
        if name == "couch-team" {
            // Open all matches from below the fold. Resolve before another
            // draw so the new page inherits the previous scrollable.
            let p = panel(&state);
            let all =
                Message::Press(p.nonce, p.page.sections[0].controls.start);
            let scroll = iced::widget::operation::scroll_to(
                Id::from(SCROLL),
                iced::widget::scrollable::AbsoluteOffset {
                    x: 0.,
                    y: size.height,
                },
            );
            apply_reveal(&mut state, &mut renderer, &mut cache, scroll).await;
            let loaded = output(update(&mut state, all).task).await;
            let effect = update(&mut state, loaded).task;
            apply_reveal(&mut state, &mut renderer, &mut cache, effect).await;
            let p = panel(&state);
            assert_eq!(p.page.detail, "All matches");
            cache = draw_frame(
                &mut renderer,
                review_frame(&state),
                size,
                cache,
                "couch-all",
                &[p.trail.focus, p.page.sections[0].cards[0].front.start],
            );
        }
        if matches!(name, "desktop" | "couch") {
            for index in [1, 0] {
                let p = panel(&state);
                let press = Message::Press(
                    p.nonce,
                    p.page.sections[index].selector.unwrap(),
                );
                let effect = update(&mut state, press).task;
                apply_reveal(&mut state, &mut renderer, &mut cache, effect)
                    .await;
                let p = panel(&state);
                assert_eq!(p.trail.section, index);
                let selected = &p.page.sections[index].shared[0].facts[0];
                assert_eq!(
                    selected.label,
                    if index == 1 { "Subject" } else { "Director" }
                );
                cache = draw_frame(
                    &mut renderer,
                    review_frame(&state),
                    size,
                    cache,
                    &format!("{name}-section-{index}"),
                    &[p.trail.focus],
                );
            }
        }
        if !path && name != "desktop-shelf" {
            let p = panel(&state);
            let press = Message::Press(
                p.nonce,
                p.page.sections[0].cards[0].turn.unwrap(),
            );
            let animate = name == "desktop";
            state.domains.settings.display.reduce_poster_motion = !animate;
            let turn = update(&mut state, press).task;
            if animate {
                assert!(matches!(
                    panel(&state).motion,
                    Some((_, Motion::Turn { opening: true, .. }))
                ));
                tokio::time::sleep(Duration::from_millis(94)).await;
                cache = draw_frame(
                    &mut renderer,
                    review_frame(&state),
                    size,
                    cache,
                    "desktop-turn",
                    &[],
                );
            }
            apply_reveal(&mut state, &mut renderer, &mut cache, turn).await;
            assert!(panel(&state).turned.is_some());
            assert!(panel(&state).motion.is_none());
            draw_frame(
                &mut renderer,
                review_frame(&state),
                size,
                cache,
                &format!("{name}-reverse"),
                &[panel(&state).trail.focus],
            );
        }
        if name == "desktop" {
            state.domains.settings.display.reduce_poster_motion = true;
            let next = output(update(&mut state, Message::Activate).task).await;
            drop(update(&mut state, next));
            assert_eq!(panel(&state).page.title, "Arrival");
            assert_eq!(panel(&state).trail.cover, Some(Uuid::from_u128(701)));
            draw_frame(
                &mut renderer,
                review_frame(&state),
                size,
                Cache::default(),
                "desktop-explore",
                &[panel(&state).trail.focus],
            );
            draw_frame(
                &mut renderer,
                review_posters(&mut state),
                Size::new(1090., 420.),
                Cache::default(),
                "menu",
                &[],
            );
            draw_frame(
                &mut renderer,
                review_wide(&state),
                Size::new(930., 530.),
                Cache::default(),
                "wide",
                &[],
            );
        }
        server.join().unwrap();
    }
}
