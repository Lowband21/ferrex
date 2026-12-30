//! Exercise the desktop controls and measure the same page across input,
//! replies, selection changes, retries and Back.
use super::*;
use crate::testing::stage::Stage;

/// The stage clock lets us inspect real intermediate layouts without sleeps.
#[tokio::test]
async fn a_credit_drawer_reverses_at_its_moving_edge_and_retires_the_old_controls()
 {
    let (mut state, server) = fixture_transport(
        |_| {},
        vec![
            route(automatic(), titles(false)),
            route(person(), portrait_reply(false)),
        ],
    )
    .await;
    let size = Size::new(1440., 2100.);
    setup(&mut state, InterfaceMode::Desktop, size);
    state.domains.settings.display.reduce_poster_motion = false;
    let ready = read(&mut state).await;
    drop(update(&mut state, ready));
    let mut stage = Stage::new(size.width, size.height);
    let top = Id::from("rail-cast-cast:2:13");
    let lower = Id::from("rail-crew-Crew:0:15");
    let before = stage.find(root(&state), top.clone()).unwrap();
    let below = stage.find(root(&state), lower.clone()).unwrap();
    let frame = |stage: &mut Stage, state: &mut State, ms| {
        for elapsed in [ms, 0] {
            for event in stage.wait(root(state), elapsed) {
                if let DomainMessage::Ui(UiMessage::Connections(m)) = event {
                    drop(update(state, m));
                }
            }
        }
        assert_eq!(stage.find(root(state), top.clone()), Some(before));
        stage.find(root(state), lower.clone()).unwrap().y - below.y
    };
    let tap = |state: &mut State| {
        let choose = credits::pointer_action(
            row(state).pick(PERSON as u64).unwrap().into(),
        );
        let UiMessage::Connections(event) = choose else {
            unreachable!()
        };
        update(state, event).task
    };
    let reply = output(tap(&mut state)).await;
    assert_eq!(frame(&mut stage, &mut state, 0), 0.);
    let pending = frame(&mut stage, &mut state, 48);
    assert!(pending > 0.);
    drop(update(&mut state, reply));
    assert_eq!(frame(&mut stage, &mut state, 0), pending);
    let middle = frame(&mut stage, &mut state, 52);
    let target = row(&state).target(0);
    let poster = stage.find(root(&state), target.clone()).unwrap();
    let full = frame(&mut stage, &mut state, 240);
    let shown = stage.find(root(&state), target.clone()).unwrap();
    assert!(pending < middle && middle < full);
    assert_eq!(poster.size(), shown.size());
    let stale = row(&state).press(0);
    drop(tap(&mut state));
    assert_eq!(frame(&mut stage, &mut state, 0), full);
    assert!(stage.find(root(&state), target.clone()).is_none());
    assert!(
        iced_runtime::task::into_stream(update(&mut state, stale).task)
            .is_none()
    );
    let part = frame(&mut stage, &mut state, 90);
    assert!(0. < part && part < full);
    assert!(iced_runtime::task::into_stream(tap(&mut state)).is_none());
    assert_ne!(row(&state).target(0), target);
    assert_eq!(frame(&mut stage, &mut state, 0), part);
    let rising = frame(&mut stage, &mut state, 36);
    assert!(part < rising && rising < full);
    drop(tap(&mut state));
    assert_eq!(frame(&mut stage, &mut state, 0), rising);
    assert_eq!(frame(&mut stage, &mut state, 195), 0.);
    assert!(credits::retiring(&state).is_none());
    assert_eq!(row(&state).title, "Wes Anderson");
    server.join().unwrap();
}

#[tokio::test]
async fn closing_a_loading_drawer_ignores_the_reply_even_before_the_first_frame()
 {
    let (mut state, server) =
        fixture_transport(|_| {}, vec![route(person(), portrait_reply(false))])
            .await;
    let size = Size::new(1120., 1300.);
    setup(&mut state, InterfaceMode::Desktop, size);
    state.domains.settings.display.reduce_poster_motion = false;
    drop(synchronize(&mut state));
    let mut stage = Stage::new(size.width, size.height);
    let pick = row(&state).pick(PERSON as u64).unwrap();
    let late = output(update(&mut state, pick).task).await;
    for e in stage.point(root(&state), 120., 140.) {
        if let DomainMessage::Ui(UiMessage::Connections(m)) = e {
            drop(update(&mut state, m));
        }
    }
    let clear = row(&state).pick(PERSON as u64).unwrap();
    drop(update(&mut state, clear));
    drop(update(&mut state, late));
    for e in stage.wait(root(&state), 16) {
        if let DomainMessage::Ui(UiMessage::Connections(m)) = e {
            drop(update(&mut state, m));
        }
    }
    assert!(!row(&state).visible());
    assert!(credits::retiring(&state).is_none());
    server.join().unwrap();
}

#[tokio::test]
async fn desktop_pointer_leaves_the_portrait_and_film_under_the_cursor() {
    let (mut state, server) = fixture_transport(
        |_| {},
        vec![
            route(automatic(), titles(false)),
            route(person(), portrait_reply(false)),
            reference_route(id(FOX), record(FOX)),
        ],
    )
    .await;
    let size = Size::new(1440., 1500.);
    setup(&mut state, InterfaceMode::Desktop, size);
    let ready = read(&mut state).await;
    drop(update(&mut state, ready));
    let mut stage = Stage::new(size.width, size.height);
    let id = Id::from("rail-cast-cast:2:13");
    let portrait = |stage: &mut Stage, state: &State| {
        stage.find(root(state), id.clone()).unwrap()
    };
    let before = portrait(&mut stage, &state);
    let title = stage.find(root(&state), row(&state).target(0)).unwrap();
    let _ = stage.point(root(&state), before.x + 36., before.y + 36.);
    let mut events = stage.press(root(&state));
    assert_eq!(portrait(&mut stage, &state), before);
    events.extend(stage.release(root(&state)));
    let mut clicks = events.into_iter().filter_map(|event| match event {
        DomainMessage::Ui(UiMessage::Connections(m)) => Some(m),
        _ => None,
    });
    let read = update(&mut state, clicks.next().expect("pick a portrait")).task;
    assert!(clicks.next().is_none());
    assert_eq!(row(&state).person(), Some(PERSON));
    assert_eq!(portrait(&mut stage, &state), before, "loading");
    let reply = output(read).await;
    let follow = update(&mut state, reply).task;
    assert!(
        iced_runtime::task::into_stream(follow).is_none(),
        "mouse selection requested focus or scroll"
    );
    assert_eq!(portrait(&mut stage, &state), before, "after the reply");
    let suggestion = stage.find(root(&state), "Also directed by").unwrap();
    assert!(suggestion.y >= title.y && suggestion.y < title.y + title.height);
    let films = |stage: &mut Stage, state: &State| {
        [0, 1].map(|i| stage.find(root(state), row(state).target(i)).unwrap())
    };
    let pair = films(&mut stage, &state);
    assert!(pair[0].y > before.y + before.height);
    assert_eq!(pair[0].y, pair[1].y);
    assert_eq!(pair[0].height, pair[1].height);
    assert_eq!(pair[0].width, pair[1].width);
    let open = row(&state).press(0);
    let loading = update(&mut state, open).task;
    assert_eq!(films(&mut stage, &state), pair, "opening a film");
    let Message::Details(ticket, _) = output(loading).await else {
        panic!("film read")
    };
    drop(update(&mut state, Message::Details(ticket, None)));
    assert_eq!(films(&mut stage, &state), pair, "failed to open a film");
    let clear = row(&state).press(2);
    let task = update(&mut state, clear).task;
    assert!(
        iced_runtime::task::into_stream(task).is_none(),
        "reloaded the title on clear"
    );
    assert_eq!(portrait(&mut stage, &state), before, "clearing a portrait");
    assert_eq!(stage.find(root(&state), row(&state).target(0)), Some(title));
    server.join().unwrap();
}

#[tokio::test]
async fn clearing_a_fast_pick_restores_the_page_that_was_under_the_pointer() {
    let (mut state, server) = fixture_transport(
        |_| {},
        vec![
            route(automatic(), titles(false)),
            route(person(), portrait_reply(false)),
        ],
    )
    .await;
    let size = Size::new(1120., 1500.);
    setup(&mut state, InterfaceMode::Desktop, size);
    let late = read(&mut state).await;
    let mut stage = Stage::new(size.width, size.height);
    let tile = |stage: &mut Stage, state: &State| {
        stage
            .find(root(state), Id::from("rail-cast-cast:2:13"))
            .unwrap()
    };
    let before = tile(&mut stage, &state);
    let pick = row(&state).pick(13).unwrap();
    let UiMessage::Connections(pick) = credits::pointer_action(pick.into())
    else {
        panic!("portrait click")
    };
    let person = output(update(&mut state, pick).task).await;
    drop(update(&mut state, late));
    drop(update(&mut state, person));
    assert_eq!(tile(&mut stage, &state), before);
    let clear = row(&state).pick(13).unwrap();
    let dismissed = update(&mut state, clear).task;
    assert!(
        iced_runtime::task::into_stream(dismissed).is_none(),
        "a fresh suggestion would arrive above the pointer"
    );
    assert!(!row(&state).visible());
    assert_eq!(tile(&mut stage, &state), before);
    server.join().unwrap();
}

fn more_films(data: &mut ConnectionResponse) {
    let items = &mut data.groups[0].items;
    for i in [0, 1, 2, 3, 4, 8] {
        let mut card = items[1].clone();
        card.open.as_mut().unwrap().media_id = id(i);
        card.title = TITLES[i].1.into();
        items.push(card);
    }
}

#[tokio::test]
async fn wrapped_titles_and_episode_stills_share_the_cover_and_caption_lines() {
    let mut data = titles(true);
    let films = &mut data.groups[0].items;
    films[1].title =
        "An unusually long title that takes at least two lines".into();
    films[1].reasons = vec!["Executive Producer".into()];
    let mut guest = films[2].clone();
    let link = guest.open.as_mut().unwrap();
    link.media_id =
        MediaID::Episode(ferrex_model::EpisodeID(Uuid::from_u128(21)));
    link.series_id = Some(Uuid::from_u128(22));
    link.season_id = Some(Uuid::from_u128(23));
    guest.title = "Another episode".into();
    guest.subtitle = "S1 E3".into();
    films.push(guest);
    more_films(&mut data);
    let (mut state, server) =
        fixture_transport(|_| {}, vec![route(person(), data)]).await;
    let size = Size::new(1440., 1500.);
    setup(&mut state, InterfaceMode::Desktop, size);
    drop(synchronize(&mut state));
    let pick = row(&state).pick(13).unwrap();
    let incoming = output(update(&mut state, pick).task).await;
    drop(update(&mut state, incoming));
    let mut stage = Stage::new(size.width, size.height);
    let [first, second, episode] = [0, 1, 2]
        .map(|i| stage.find(root(&state), row(&state).target(i)).unwrap());
    assert_eq!(first.y, second.y);
    assert_eq!(first.y, episode.y);
    assert!((episode.width * 3. / 8. - first.width).abs() < 1.);
    for i in 3..row(&state).films.len() {
        if let Some(cover) = stage.find(root(&state), row(&state).target(i)) {
            assert_eq!(cover.y, first.y);
            assert!(
                (cover.width - first.width).abs() < 1.,
                "partial poster {i}: {cover:?}"
            );
        }
    }
    let times = ["2009 · 87 min", "2019 · 109 min", "S1 E3"]
        .map(|s| stage.find(root(&state), s).unwrap().y);
    assert!(
        (times[0] - times[1]).abs() < 0.5 && (times[0] - times[2]).abs() < 0.5,
        "{times:?}"
    );
    server.join().unwrap();
}

#[tokio::test]
async fn switching_from_cast_to_crew_anchors_the_pressed_portrait_at_the_end_of_the_page()
 {
    switch_at_page_end(Size::new(1120., 770.), 1., false).await;
}

#[tokio::test]
async fn switching_to_crew_midway_through_the_cast_drawer_keeps_the_clicked_job_still()
 {
    switch_at_page_end(Size::new(1120., 770.), 1., true).await;
}

#[tokio::test]
async fn switching_to_crew_at_fractional_scale_keeps_the_row_still() {
    // At 125% a half logical pixel moves the text a full pixel at 2x.
    switch_at_page_end(Size::new(1600., 1000.), 1.25, false).await;
}

async fn switch_at_page_end(size: Size, scale: f32, animate: bool) {
    let mut director = titles(true);
    director.title = "Wes Anderson".into();
    director.groups[0].items.truncate(2);
    director.groups[0].items[1].reasons = vec!["Director".into()];
    let (mut state, server) = fixture_transport(
        |_| {},
        vec![
            route(automatic(), titles(false)),
            route(person(), portrait_reply(false)),
            route(ConnectionRequest::new(ConnectionNode::Person(15)), director),
        ],
    )
    .await;
    setup(&mut state, InterfaceMode::Desktop, size);
    state.domains.ui.state.scaling_context.set_user_scale(scale);
    crate::domains::settings::update::refresh_scaled_runtime(&mut state);
    state.domains.settings.display.reduce_poster_motion = !animate;
    let ready = read(&mut state).await;
    drop(update(&mut state, ready));
    let mut stage = Stage::new(size.width, size.height);
    for (id, person) in
        [("rail-cast-cast:2:13", PERSON), ("rail-crew-Crew:0:15", 15)]
    {
        // Use the native scrollbar's real limit, including an open row above
        // the next choice. Route layout and wheel events as the shell does.
        for e in stage
            .wait(root(&state), 16)
            .into_iter()
            .chain(stage.wait(root(&state), 55))
            .chain(stage.point(root(&state), 12., 140.))
            .chain(stage.wheel(root(&state), 300.))
        {
            if let DomainMessage::Ui(m) = e {
                drop(crate::domains::ui::update::update_ui(&mut state, m));
            }
        }
        let rect = |stage: &mut Stage, state: &State| {
            stage
                .find(root(state), Id::from(id))
                .expect("portrait in view")
        };
        let before = rect(&mut stage, &state);
        assert!(before.height > 48.);
        let events = stage
            .point(root(&state), before.x + 36., before.y + 36.)
            .into_iter()
            .chain(stage.press(root(&state)))
            .chain(stage.release(root(&state)));
        let mut read = None;
        for event in events {
            if let DomainMessage::Ui(UiMessage::Connections(m)) = event
                && let Some(stream) =
                    iced_runtime::task::into_stream(update(&mut state, m).task)
            {
                assert!(read.replace(stream).is_none());
            }
        }
        assert_eq!(row(&state).person(), Some(person));
        let mut reply = None;
        let mut stream = read.expect("one person request");
        while let Some(action) = stream.next().await {
            match action {
                iced_runtime::Action::Widget(mut op) => {
                    stage.with(root(&state), |ui, renderer, _| {
                        ui.operate(renderer, op.as_mut());
                        let _ = op.finish();
                    })
                }
                iced_runtime::Action::Output(DomainMessage::Ui(
                    UiMessage::Connections(m),
                )) => reply = Some(m),
                _ => {}
            }
        }
        let stationary = |after: iced::Rectangle| {
            assert_eq!(before.x, after.x);
            assert!(
                (before.y - after.y).abs() < 0.01,
                "{id} {before:?} → {after:?}"
            );
        };
        stationary(rect(&mut stage, &state));
        let follow = update(&mut state, reply.expect("person response")).task;
        assert!(iced_runtime::task::into_stream(follow).is_none());
        stationary(rect(&mut stage, &state));
        if person == 15 {
            let same = row(&state).pick(15).unwrap();
            drop(update(&mut state, same));
            stationary(rect(&mut stage, &state));
        }
    }
    server.join().unwrap();
}

#[tokio::test]
async fn a_long_film_strip_opens_on_whole_covers_at_laptop_and_desktop_widths()
{
    let mut data = titles(true);
    more_films(&mut data);
    let (mut state, server) =
        fixture_transport(|_| {}, vec![route(person(), data)]).await;
    setup(&mut state, InterfaceMode::Desktop, Size::new(1120., 1550.));
    drop(synchronize(&mut state));
    let pick = row(&state).pick(13).unwrap();
    let response = output(update(&mut state, pick).task).await;
    drop(update(&mut state, response));
    assert_eq!(row(&state).films.len(), 8);
    for width in [1120., 1440.] {
        state.window_size.width = width;
        let mut stage = Stage::new(width, state.window_size.height);
        let visible = (0..8)
            .filter_map(|i| stage.find(root(&state), row(&state).target(i)))
            .collect::<Vec<_>>();
        assert!(visible.len() >= 5);
        let first = visible[0];
        for cover in &visible[1..] {
            assert_eq!(cover.y, first.y);
            assert!(
                (cover.width - first.width).abs() < 1.,
                "{width}: {visible:?}"
            );
        }
    }
    server.join().unwrap();
}

#[tokio::test]
async fn paired_films_keep_equal_covers_and_metadata_when_only_one_caption_wraps()
 {
    let mut data = titles(true);
    let items = &mut data.groups[0].items;
    items[2].title = "A very long name for a film that wraps".into();
    items[2].reasons = vec!["Executive Producer".into()];
    let (mut state, server) =
        fixture_transport(|_| {}, vec![route(person(), data)]).await;
    let size = Size::new(1120., 1560.);
    setup(&mut state, InterfaceMode::Desktop, size);
    drop(synchronize(&mut state));
    let pick = row(&state).pick(13).unwrap();
    let response = output(update(&mut state, pick).task).await;
    drop(update(&mut state, response));
    let mut stage = Stage::new(size.width, size.height);
    let [left, right] = [0, 1]
        .map(|i| stage.find(root(&state), row(&state).target(i)).unwrap());
    assert_eq!(left.y, right.y);
    assert_eq!(left.height, right.height);
    let year = ["2009 · 87 min", "2019 · 109 min"]
        .map(|text| stage.find(root(&state), text).unwrap());
    assert_eq!(year[0].y, year[1].y);
    assert!(year[1].x > year[0].x);
    server.join().unwrap();
}

#[tokio::test]
async fn back_distinguishes_the_same_film_in_the_title_and_person_rows() {
    use crate::domains::ui::views::detail::{
        DetailContentKind, DetailPageModel,
    };
    fn suggestion(state: &State) -> Box<credits::Row> {
        let mut page =
            DetailPageModel::new(DetailContentKind::Movie, TITLES[HOTEL].1);
        row(state).attach(state, &mut page);
        page.credits.unwrap().title.expect("title suggestion")
    }

    let (mut state, server) = fixture_transport(
        |_| {},
        vec![
            route(automatic(), titles(false)),
            route(person(), portrait_reply(false)),
            reference_route(id(FOX), record(FOX)),
            restored_credit(),
            restored_credit(),
        ],
    )
    .await;
    setup(&mut state, InterfaceMode::Desktop, Size::new(1440., 900.));
    let ready = read(&mut state).await;
    drop(update(&mut state, ready));
    let pick = row(&state).pick(13).unwrap();
    let ready = output(update(&mut state, pick).task).await;
    drop(update(&mut state, ready));

    let top = suggestion(&state);
    assert_eq!(top.films[0].link, row(&state).films[0].link);
    let turn = row(&state).turn(0);
    drop(update(&mut state, turn));
    drop(update(&mut state, top.turn(0)));
    assert!(row(&state).selected(0).is_none());
    assert_eq!(suggestion(&state).selected(0), Some(credits::Side::Details));
    let close = credits::back_to_cover(&state).unwrap();
    drop(update(&mut state, close));
    assert!(credits::back_to_cover(&state).is_none());

    let open = output(update(&mut state, top.press(0)).task).await;
    drop(update(&mut state, open));
    assert_eq!(source(&state), Some(ConnectionNode::Work(id(FOX))));
    drop(synchronize(&mut state));
    let back = crate::domains::ui::update::update_ui(
        &mut state,
        UiMessage::Shell(UiShellMessage::NavigateBack),
    );
    super::load_fonts();
    let mut renderer = <iced::Renderer as Headless>::new(
        iced::Font::with_name("Inter"),
        iced::Pixels(16.),
        None,
    )
    .await
    .unwrap();
    layout(&mut state, &mut renderer, &mut Cache::default(), back.task).await;
    assert_eq!(row(&state).person(), Some(PERSON));
    assert_eq!(suggestion(&state).films[0].link.media_id, id(FOX));
    assert_eq!(
        state.domains.ui.state.background_shader_state.scroll_offset, 0.,
        "Back should restore the director's film above Cast"
    );
    // A click captured before navigation cannot open the old row's menu.
    drop(update(&mut state, top.turn(0)));
    assert!(credits::back_to_cover(&state).is_none());
    server.join().unwrap();
}
