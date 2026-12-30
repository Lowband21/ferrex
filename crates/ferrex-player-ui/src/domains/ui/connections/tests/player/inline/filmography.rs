use super::*;

fn later() -> ConnectionRequest {
    let mut request = person();
    request.page = 1;
    request
}

fn catalog(page: u16) -> ConnectionResponse {
    let mut reply = portrait_reply(false);
    reply.profile.as_mut().unwrap().title_count = 17;
    let group = &mut reply.groups[0];
    if page != 0 {
        // Already listed, origin and a new work in the same reply.
        group.items.swap(1, 2);
        return reply;
    }
    let template = group.items[0].clone();
    group.items = (0..TITLES.len())
        .filter(|i| *i != FOX)
        .map(|i| {
            let mut card = template.clone();
            card.title = TITLES[i].1.to_string();
            card.subtitle = format!("Film · {}", TITLES[i].2);
            let link = card.open.as_mut().unwrap();
            link.media_id = id(i);
            link.poster_iid = Some(Uuid::from_u128(701 + i as u128));
            card
        })
        .collect();
    for i in 1..=8 {
        let mut card = template.clone();
        card.title = format!("Chapter {i}");
        card.subtitle = format!("S1 E{i} · 45 min");
        card.reasons = vec!["Guest star".into()];
        let link = card.open.as_mut().unwrap();
        link.media_id = MediaID::Episode(ferrex_model::EpisodeID(
            Uuid::from_u128(1000 + i),
        ));
        link.series_id = Some(Uuid::from_u128(100));
        link.season_id = Some(Uuid::from_u128(101));
        link.poster_iid = (i != 3).then_some(Uuid::from_u128(800 + i));
        group.items.push(card);
    }
    group.actions.push(ConnectionAction {
        label: "Another page".into(),
        request: later(),
    });
    reply
}

#[test]
fn only_the_next_page_of_this_credit_group_can_extend_the_row() {
    let mut reply = catalog(0);
    let group = &mut reply.groups[0];
    let batch = |g: &ConnectionGroup| {
        credits::Batch::new(g, id(HOTEL), Some(PERSON), "Willem Dafoe", 0)
    };
    assert_eq!(batch(group).next, Some(1));
    assert_eq!(batch(group).films.len(), 15);
    for request in [
        ConnectionRequest { page: 2, ..later() },
        ConnectionRequest {
            source: ConnectionNode::Person(1),
            ..later()
        },
        ConnectionRequest {
            view: ConnectionView::Profile,
            ..later()
        },
        ConnectionRequest {
            topic: Some("cast:1".into()),
            ..later()
        },
        ConnectionRequest {
            filters: ConnectionFilters {
                hide_watched: true,
                ..Default::default()
            },
            ..later()
        },
    ] {
        group.actions[0].request = request;
        assert_eq!(batch(group).next, None);
    }
}

#[tokio::test]
async fn the_remote_opens_a_later_credit_and_back_restores_the_grid_then_the_end_card()
 {
    let (mut state, server) = fixture_transport(
        |_| {},
        vec![
            route(automatic(), titles(false)),
            route(person(), catalog(0)),
            route(later(), catalog(1)),
            reference_route(id(FOX), record(FOX)),
            route(person(), catalog(0)),
            route(later(), catalog(1)),
        ],
    )
    .await;
    setup(&mut state, InterfaceMode::TenFoot, Size::new(1280., 720.));
    let start = read(&mut state).await;
    drop(update(&mut state, start));
    down(&mut state);
    down(&mut state);
    right(&mut state);
    right(&mut state);
    let pressed = output(remote(&mut state, Input::Activate).task).await;
    drop(update(&mut state, pressed));
    assert_eq!(row(&state).films.len(), 8);
    assert!(row(&state).has_all());
    at(&state, SectionKind::Recommendations, 2);
    for _ in 0..8 {
        right(&mut state);
    }
    at(&state, SectionKind::Recommendations, 10);
    drop(remote(&mut state, Input::Activate));
    let first = panel(&state);
    let grid = first.grid.as_ref().unwrap();
    assert_eq!(grid.films.len(), 15);
    assert_eq!(grid.films[0].job.as_deref(), Some("Cast"));
    assert_eq!(grid.films[7].job.as_deref(), Some("Guest star"));
    let columns = view::grid_columns(&state);
    drop(update(&mut state, Message::Move(SpatialDirection::Down)));
    assert_eq!(panel(&state).trail.focus, columns + 2);
    let stamp = panel(&state).nonce;
    let more =
        output(update(&mut state, Message::GridScroll(stamp, 800., true)).task)
            .await;
    drop(update(&mut state, more));
    assert_eq!(panel(&state).grid.as_ref().unwrap().films.len(), 16);
    assert!(panel(&state).grid.as_ref().unwrap().next.is_none());
    // The old footer and the new poster have the same index.
    drop(update(&mut state, Message::Press(stamp, 17)));
    assert!(!panel(&state).loading);
    for _ in 0..16 {
        drop(update(&mut state, Message::Move(SpatialDirection::Down)));
    }
    while panel(&state).trail.focus < 17 {
        let old = panel(&state).trail.focus;
        drop(update(&mut state, Message::Move(SpatialDirection::Right)));
        assert!(panel(&state).trail.focus > old);
    }
    assert_eq!(panel(&state).trail.focus, 17);
    // Losing access to one title must leave the rest of the grid usable.
    drop(update(&mut state, Message::Activate));
    let loading = panel(&state).nonce;
    assert!(panel(&state).loading);
    drop(update(&mut state, Message::Details(loading, None)));
    assert!(panel(&state).page.notice.is_some());
    assert!(!panel(&state).loading);
    assert_eq!(panel(&state).trail.focus, 17);
    let detail = output(update(&mut state, Message::Activate).task).await;
    drop(update(&mut state, detail));
    assert_eq!(source(&state), Some(ConnectionNode::Work(id(FOX))));
    drop(synchronize(&mut state));
    let back = crate::domains::ui::update::update_ui(
        &mut state,
        UiMessage::Shell(UiShellMessage::NavigateBack),
    );
    let fresh = output(back.task).await;
    let more = output(update(&mut state, fresh).task).await;
    drop(update(&mut state, more));
    assert_eq!(panel(&state).trail.focus, 17);
    assert_eq!(
        panel(&state).grid.as_ref().unwrap().films[15].link.media_id,
        id(FOX)
    );
    drop(update(&mut state, Message::Back));
    assert!(!state.domains.ui.state.connections.active());
    at(&state, SectionKind::Recommendations, 10);
    drop(remote(&mut state, Input::Move(SpatialDirection::Left)));
    at(&state, SectionKind::Recommendations, 9);
    server.join().unwrap();
}

#[tokio::test]
async fn the_desktop_end_action_retries_without_losing_the_first_page_and_denies_late_work()
 {
    let (mut state, server) = fixture_transport(
        |_| {},
        vec![route(person(), catalog(0)), route(later(), catalog(1))],
    )
    .await;
    setup(&mut state, InterfaceMode::Desktop, Size::new(1380., 1200.));
    drop(synchronize(&mut state));
    let pick = row(&state).pick(13).unwrap();
    let selected = output(update(&mut state, pick).task).await;
    drop(update(&mut state, selected));
    let action = row(&state).press(8);
    drop(update(&mut state, action));
    let stamp = panel(&state).nonce;
    let pending = update(&mut state, Message::GridScroll(stamp, 800., true));
    let ticket = panel(&state).grid.as_ref().unwrap().pending.unwrap();
    drop(pending);
    drop(update(&mut state, Message::Loaded(ticket, None, false)));
    assert!(panel(&state).grid.as_ref().unwrap().failed);
    assert_eq!(panel(&state).grid.as_ref().unwrap().films.len(), 15);
    drop(update(&mut state, Message::GridScroll(stamp, 800., true)));
    assert!(panel(&state).grid.as_ref().unwrap().pending.is_none());
    let retry =
        output(update(&mut state, Message::Press(stamp, 17)).task).await;
    state.content_access = None;
    drop(update(&mut state, retry));
    drop(synchronize(&mut state));
    assert!(!state.domains.ui.state.connections.active());
    assert!(credits::row(&state).is_none());
    server.join().unwrap();
}

#[tokio::test]
async fn a_large_filmography_keeps_server_order_beyond_the_second_page() {
    let mut routes = vec![route(person(), catalog(0))];
    for number in 1u16..=8 {
        let mut response = catalog(1);
        let group = &mut response.groups[0];
        let base = group.items[0].clone();
        group.items = (0..16)
            .map(|offset| {
                let mut card = base.clone();
                let index = 16 * (number - 1) + offset;
                card.title = format!("Film {index}");
                let link = card.open.as_mut().unwrap();
                link.media_id = MediaID::Movie(MovieID(Uuid::from_u128(
                    5000 + u128::from(index),
                )));
                link.poster_iid = None;
                card
            })
            .collect();
        if number < 8 {
            group.actions.push(ConnectionAction {
                label: "Next page".into(),
                request: ConnectionRequest {
                    page: number + 1,
                    ..person()
                },
            });
        }
        routes.push(route(
            ConnectionRequest {
                page: number,
                ..person()
            },
            response,
        ));
    }
    let (mut state, server) = fixture_transport(|_| {}, routes).await;
    setup(&mut state, InterfaceMode::Desktop, Size::new(1280., 720.));
    drop(synchronize(&mut state));
    let pick = row(&state).pick(13).unwrap();
    let selected = output(update(&mut state, pick).task).await;
    drop(update(&mut state, selected));
    let action = row(&state).press(8);
    drop(update(&mut state, action));
    for page in 1..=8 {
        let current = panel(&state);
        let stamp = current.nonce;
        let next = current.page.choices.len() - 1;
        let task = update(&mut state, Message::Press(stamp, next)).task;
        let ticket = panel(&state).grid.as_ref().unwrap().pending.unwrap();
        drop(update(&mut state, Message::GridScroll(stamp, 900., true)));
        assert_eq!(panel(&state).grid.as_ref().unwrap().pending, Some(ticket));
        let incoming = output(task).await;
        drop(update(&mut state, incoming));
        let loaded = panel(&state).grid.as_ref().unwrap();
        assert_eq!(loaded.films.len(), 15 + 16 * page);
        assert_eq!(
            loaded.films.last().unwrap().title,
            format!("Film {}", 16 * page - 1)
        );
        assert_eq!(panel(&state).trail.focus, next);
        assert_eq!(row(&state).films.len(), 8);
    }
    let current = panel(&state);
    assert!(current.grid.as_ref().unwrap().next.is_none());
    let nav = current.navigation(&state);
    assert_eq!(
        nav.rows.iter().flatten().copied().collect::<Vec<_>>(),
        (2..145).collect::<Vec<_>>()
    );
    drop(update(&mut state, Message::Back));
    assert!(!state.domains.ui.state.connections.active());
    server.join().unwrap();
}
