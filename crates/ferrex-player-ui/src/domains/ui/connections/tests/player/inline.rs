//! Drive the same title through the watch bar, a cast portrait, the
//! poster menu and Back. The transport checks each request in sequence.
mod desktop;
mod filmography;

use super::*;
use crate::domains::ui::views::tenfoot::detail::{
    TenFootDetailMessage as Input, update_tenfoot_detail,
};
use ferrex_presentation::{couch_detail::CouchRow, detail_page::SectionKind};

fn id(index: usize) -> MediaID {
    MediaID::Movie(MovieID(Uuid::from_u128(TITLES[index].3)))
}
const HOTEL: usize = 6;
const FOX: usize = 7;
const LIGHT: usize = 5;
const PERSON: i64 = 13;
fn record(index: usize) -> Media {
    let Media::Movie(mut film) = movie_reference() else {
        unreachable!()
    };
    let (_, name, year, key) = TITLES[index];
    film.id = MovieID(Uuid::from_u128(key));
    film.file.media_id = MediaID::Movie(film.id);
    film.title = name.to_owned().into();
    film.details.title = name.to_owned();
    film.details.overview=Some(if index==HOTEL{
        "A hotel concierge inherits a painting. When the family comes to collect it, he and his lobby boy take off across the mountains."
    }else{"Mr. Fox has one last raid in mind. The farmers have other plans."}.into());
    film.details.runtime = Some(if index == HOTEL { 100 } else { 87 });
    film.details.release_date = Some(format!("{year}-03-07"));
    film.details.primary_poster_iid =
        Some(Uuid::from_u128(701 + index as u128));
    film.details.primary_backdrop_iid =
        Some(Uuid::from_u128(801 + index as u128));
    film.details.cast=serde_json::from_value(serde_json::json!([
       {"id":11,"name":"Ralph Fiennes","character":"M. Gustave","order":0},
       {"id":12,"name":"Tony Revolori","character":"Zero","order":1},
       {"id":13,"name":"Willem Dafoe","character":"Jopling","order":2,"person_id":Uuid::from_u128(9876)},
       {"id":14,"name":"Saoirse Ronan","character":"Agatha","order":3}
    ])).unwrap();
    if index == FOX {
        film.details.cast=serde_json::from_value(serde_json::json!([
            {"id":22,"name":"George Clooney","character":"Mr. Fox","order":0},
            {"id":13,"name":"Willem Dafoe","character":"Rat","order":1,"person_id":Uuid::from_u128(9876)}
        ])).unwrap();
    }
    film.details.crew = serde_json::from_value(serde_json::json!([
       {"id":15,"name":"Wes Anderson","job":"Director","department":"Directing"}
    ]))
    .unwrap();
    Media::Movie(film)
}
fn titles(person: bool) -> ConnectionResponse {
    let mut data = cinema();
    data.title = if person {
        "Willem Dafoe"
    } else {
        TITLES[HOTEL].1
    }
    .into();
    data.groups.truncate(1);
    let group = &mut data.groups[0];
    group.title = if person {
        "In your library"
    } else {
        "Wes Anderson · Director"
    }
    .into();
    group.detail = if person { "" } else { "Shared credit" }.into();
    group.interest = None;
    group.actions.clear();
    let fill = |index: usize, minutes: u16| {
        let (_, title, year, _) = TITLES[index];
        ConnectionCard {
            title: title.into(),
            subtitle: format!("Film · {year} · {minutes} min"),
            reasons: vec![if person { "Cast" } else { "Animation" }.into()],
            evidence: vec![],
            open: Some(ConnectionLink {
                media_id: id(index),
                library_id: Uuid::from_u128(5),
                series_id: None,
                season_id: None,
                poster_iid: Some(Uuid::from_u128(701 + index as u128)),
            }),
            actions: vec![],
        }
    };
    group.items = if person {
        vec![fill(HOTEL, 100), fill(FOX, 87), fill(LIGHT, 109)]
    } else {
        vec![fill(FOX, 87)]
    };
    data
}

fn automatic() -> ConnectionRequest {
    ConnectionRequest::new(ConnectionNode::Work(id(HOTEL)))
}
fn person() -> ConnectionRequest {
    ConnectionRequest::new(ConnectionNode::Person(PERSON))
}
fn setup(state: &mut State, mode: InterfaceMode, size: Size) {
    state.interface_mode = mode;
    state.window_size = size;
    state
        .windows
        .set(WindowKind::Main, iced::window::Id::unique());
    state.windows.focused = state.windows.get(WindowKind::Main);
    state.domains.settings.display.reduce_poster_motion = true;
    state.tab_manager.get_or_create_tab(TabId::Home);
    state.tab_manager.set_active_tab(TabId::Home);
    crate::domains::ui::home_rows::runtime::initialize(state);
    state
        .domains
        .library
        .state
        .repo_accessor
        .upsert(record(HOTEL), &LibraryId(Uuid::from_u128(5)))
        .unwrap();
    let MediaID::Movie(title) = id(HOTEL) else {
        unreachable!()
    };
    drop(crate::domains::ui::shell_ui::update_shell_ui(
        state,
        UiShellMessage::ViewMovieDetails(title),
    ));
    if mode.is_tenfoot() {
        tenfoot::synchronize_controller(state);
    }
    input_focus::synchronize(state);
    assert_eq!(source(state), Some(automatic().source));
    assert!(
        !tenfoot::header_targets(state).contains(&HeaderTarget::Connections)
    );
}
async fn read(state: &mut State) -> Message {
    let begin = output(synchronize(state)).await;
    output(update(state, begin).task).await
}
fn row(state: &State) -> &credits::Row {
    credits::row(state).expect("title was admitted")
}
fn remote(state: &mut State, key: Input) -> DomainUpdateResult {
    update_tenfoot_detail(state, key)
}
fn down(state: &mut State) {
    drop(remote(state, Input::Move(SpatialDirection::Down)))
}
fn right(state: &mut State) {
    drop(remote(state, Input::Move(SpatialDirection::Right)))
}
fn at(state: &State, kind: SectionKind, index: u32) {
    let focus = state
        .domains
        .ui
        .state
        .tenfoot_detail
        .focus()
        .expect("focused");
    assert_eq!(
        (focus.row, focus.index),
        (CouchRow::Section { kind }, index)
    );
}

#[tokio::test]
async fn the_last_person_owns_the_row_and_a_new_grant_retires_every_action() {
    let (mut state, server) = fixture_transport(
        |_| {},
        vec![
            route(automatic(), titles(false)),
            route(
                ConnectionRequest::new(ConnectionNode::Person(11)),
                titles(true),
            ),
            route(person(), titles(true)),
            route(person(), titles(true)),
        ],
    )
    .await;
    setup(&mut state, InterfaceMode::Desktop, Size::new(480., 740.));
    let loading = read(&mut state).await;
    assert!(!row(&state).visible());
    drop(update(&mut state, loading));
    assert_eq!(row(&state).lead, "Also directed by");
    assert_eq!(row(&state).films[0].timing, "2009 · 87 min");
    assert!(row(&state).pick(9876).is_none());
    assert!(row(&state).pick(0).is_none());
    let pick = row(&state).pick(11).unwrap();
    let retired = row(&state).press(0);
    let late = output(update(&mut state, pick).task).await;
    let pick = row(&state).pick(13).unwrap();
    let current = output(update(&mut state, pick).task).await;
    drop(update(&mut state, late));
    drop(update(&mut state, retired));
    assert_eq!(row(&state).person(), Some(PERSON));
    assert!(row(&state).films.is_empty());
    let ticket = row(&state).ticket;
    let Message::Loaded(_, Some(mut wrong), false) = current else {
        panic!("person")
    };
    wrong.groups[0].items[1].open.as_mut().unwrap().library_id =
        Uuid::from_u128(523);
    drop(update(
        &mut state,
        Message::Loaded(ticket, Some(wrong), false),
    ));
    assert!(row(&state).retry());
    assert!(row(&state).films.is_empty());
    let retry = row(&state).press(0);
    let accepted = output(update(&mut state, retry).task).await;
    drop(update(&mut state, accepted));
    assert_eq!(row(&state).lead, "Also featuring");
    assert_eq!(row(&state).films.len(), 2);
    assert!(row(&state).films.iter().all(|film| film.job.is_none()));
    let delayed = row(&state).press(0);
    state.content_access = None;
    assert!(credits::row(&state).is_none());
    drop(update(&mut state, delayed));
    drop(synchronize(&mut state));
    assert_eq!(source(&state), Some(automatic().source));
    server.join().unwrap();
}

fn portrait_reply(full: bool) -> ConnectionResponse {
    let mut reply = titles(true);
    let mut about = person();
    about.view = ConnectionView::Profile;
    reply.profile=Some(ConnectionProfile {
        id:PERSON, title_count:3, department:Some("Acting".into()),
        age:Some(71),born:Some("July 22, 1955".into()),died:None,
        birthplace:Some("Appleton, Wisconsin".into()),
        biography:full.then(||"Dafoe plays Jopling in The Grand Budapest Hotel and voices Rat in Fantastic Mr. Fox.".into()),
        about:(!full).then_some(about),
    });
    reply
}

#[tokio::test]
async fn about_stays_with_the_selected_job_and_works_without_another_movie() {
    let mut preview = portrait_reply(false);
    preview.groups.clear();
    let mut complete = portrait_reply(true);
    complete.groups.clear();
    let (mut state, server) = fixture_transport(
        |_| {},
        vec![
            route(person(), preview.clone()),
            route(person_request(PERSON, true), complete),
            route(person(), preview),
        ],
    )
    .await;
    setup(&mut state, InterfaceMode::Desktop, Size::new(1280., 740.));
    let Media::Movie(mut movie) = record(HOTEL) else {
        unreachable!()
    };
    movie.details.crew.push(serde_json::from_value(serde_json::json!({
        "id":PERSON, "name":"Willem Dafoe", "job":"Producer", "department":"Production"
    })).unwrap());
    state
        .domains
        .library
        .state
        .repo_accessor
        .upsert(Media::Movie(movie), &LibraryId(Uuid::from_u128(5)))
        .unwrap();
    drop(synchronize(&mut state));
    assert!(row(&state).pick_at(13, SectionKind::Crew, 0).is_none());
    assert!(row(&state).pick_at(13, SectionKind::GuestCast, 1).is_none());
    let pick = row(&state).pick_at(13, SectionKind::Crew, 1).unwrap();
    let choose = output(update(&mut state, pick).task).await;
    drop(update(&mut state, choose));
    assert!(row(&state).films.is_empty());
    assert_eq!(row(&state).position(), Some((SectionKind::Crew, 1)));
    assert!(!row(&state).chosen_at(13, SectionKind::Cast, 2));
    let open = row(&state).about();
    let late = output(update(&mut state, open).task).await;
    assert_eq!(
        panel(&state).inline.as_ref().unwrap().role,
        "Producer in The Grand Budapest Hotel"
    );
    drop(update(&mut state, Message::Back));
    assert!(!state.domains.ui.state.connections.active());
    let other = row(&state).pick_at(13, SectionKind::Cast, 2).unwrap();
    let reply = output(update(&mut state, other).task).await;
    drop(update(&mut state, late));
    drop(update(&mut state, reply));
    assert_eq!(row(&state).position(), Some((SectionKind::Cast, 2)));
    assert_eq!(
        row(&state).summary().as_deref(),
        Some("Age 71 · Appleton, Wisconsin")
    );
    assert!(!state.domains.ui.state.connections.active());
    server.join().unwrap();
}

#[tokio::test]
async fn only_a_fact_for_the_selected_person_can_name_the_job() {
    let mut mixed = titles(true);
    let items = &mut mixed.groups[0].items;
    let facts = vec![ConnectionFact {
        label: "Editor".to_owned(),
        value: mixed.title.clone(),
    }];
    let fact = ConnectionEvidence {
        scope: String::new(),
        facts,
    };
    for card in items.iter_mut() {
        let Some(link) = &card.open else { continue };
        if link.media_id == id(LIGHT) {
            card.evidence.push(ConnectionEvidence {
                scope: "With a different film".to_owned(),
                ..fact.clone()
            });
        } else {
            card.evidence.push(fact.clone());
        }
    }
    let (mut state, server) =
        fixture_transport(|_| {}, vec![route(person(), mixed)]).await;
    setup(&mut state, InterfaceMode::Desktop, Size::new(1024., 720.));
    drop(synchronize(&mut state));
    let pick = row(&state).pick(PERSON as u64).unwrap();
    let result = output(update(&mut state, pick).task).await;
    drop(update(&mut state, result));
    let films = &row(&state).films;
    assert_eq!(films[0].job.as_deref(), Some("Editor"));
    assert_eq!(films[1].job, None);
    assert_eq!(row(&state).lead, "More credits for");
    server.join().unwrap();
}

#[tokio::test]
async fn a_remote_can_turn_a_film_or_return_to_the_chosen_cast_member() {
    let (mut state, server) = fixture_transport(
        |_| {},
        vec![
            route(automatic(), titles(false)),
            route(person(), titles(true)),
            route(
                ConnectionRequest::new(ConnectionNode::Work(id(LIGHT))),
                cinema(),
            ),
            reference_route(id(FOX), record(FOX)),
            route(person(), titles(true)),
            route(automatic(), titles(false)),
        ],
    )
    .await;
    setup(&mut state, InterfaceMode::TenFoot, Size::new(1280., 720.));
    let start = read(&mut state).await;
    drop(update(&mut state, start));
    let parent = state.domains.ui.state.navigation.caller();
    down(&mut state);
    at(&state, SectionKind::Recommendations, 0);
    down(&mut state);
    right(&mut state);
    right(&mut state);
    at(&state, SectionKind::Cast, 2);
    let selected = output(remote(&mut state, Input::Activate).task).await;
    drop(update(&mut state, selected));
    at(&state, SectionKind::Recommendations, 0);
    right(&mut state);
    drop(remote(&mut state, Input::Menu));
    down(&mut state);
    assert_eq!(row(&state).selected(1), Some(credits::Side::Connections));
    drop(remote(&mut state, Input::Back));
    assert!(row(&state).selected(1).is_none());
    at(&state, SectionKind::Recommendations, 1);
    drop(remote(&mut state, Input::Menu));
    drop(remote(&mut state, Input::Move(SpatialDirection::Left)));
    at(&state, SectionKind::Recommendations, 0);
    assert!(row(&state).selected(1).is_none());
    right(&mut state);
    drop(remote(&mut state, Input::Menu));
    down(&mut state);
    let extra = output(remote(&mut state, Input::Activate).task).await;
    drop(update(&mut state, extra));
    assert_eq!(
        panel(&state).trail.request.source,
        ConnectionNode::Work(id(LIGHT))
    );
    drop(update(&mut state, Message::Back));
    at(&state, SectionKind::Recommendations, 1);
    drop(remote(&mut state, Input::Move(SpatialDirection::Left)));
    let detail = output(remote(&mut state, Input::Activate).task).await;
    drop(update(&mut state, detail));
    assert_eq!(source(&state), Some(ConnectionNode::Work(id(FOX))));
    drop(synchronize(&mut state));
    let returning = crate::domains::ui::update::update_ui(
        &mut state,
        UiMessage::Shell(UiShellMessage::NavigateBack),
    );
    assert_eq!(state.domains.ui.state.navigation.caller(), parent);
    assert!(row(&state).films.is_empty());
    let refreshed = output(returning.task).await;
    drop(update(&mut state, refreshed));
    at(&state, SectionKind::Recommendations, 0);
    assert_eq!(row(&state).person(), Some(PERSON));
    right(&mut state);
    right(&mut state);
    let reset = output(remote(&mut state, Input::Activate).task).await;
    drop(update(&mut state, reset));
    assert_eq!(row(&state).person(), None);
    assert_eq!(row(&state).title, "Wes Anderson");
    at(&state, SectionKind::Cast, 2);
    server.join().unwrap();
}

#[tokio::test]
async fn closing_a_portrait_keeps_the_remote_in_cast_as_the_suggestion_returns()
{
    for move_left in [false, true] {
        let (mut state, server) = fixture_transport(
            |_| {},
            vec![
                route(automatic(), titles(false)),
                route(person(), titles(true)),
                route(automatic(), titles(false)),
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
        let selected = output(remote(&mut state, Input::Activate).task).await;
        drop(update(&mut state, selected));
        at(&state, SectionKind::Recommendations, 0);
        drop(remote(&mut state, Input::Move(SpatialDirection::Up)));
        at(&state, SectionKind::Cast, 2);
        let restored = output(remote(&mut state, Input::Activate).task).await;
        at(&state, SectionKind::Cast, 2);
        if move_left {
            drop(remote(&mut state, Input::Move(SpatialDirection::Left)));
        }
        drop(update(&mut state, restored));
        assert_eq!(row(&state).title, "Wes Anderson");
        at(&state, SectionKind::Cast, if move_left { 1 } else { 2 });
        server.join().unwrap();
    }
}

#[tokio::test]
async fn a_slow_credit_can_fill_the_rail_without_taking_the_remote_back() {
    let (mut state, server) = fixture_transport(
        |_| {},
        vec![
            route(automatic(), titles(false)),
            route(person(), titles(true)),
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
    at(&state, SectionKind::Cast, 2);
    let selected = output(remote(&mut state, Input::Activate).task).await;
    drop(remote(&mut state, Input::Move(SpatialDirection::Left)));
    at(&state, SectionKind::Cast, 1);
    drop(update(&mut state, selected));
    assert_eq!(row(&state).films.len(), 2);
    at(&state, SectionKind::Cast, 1);
    server.join().unwrap();
}

#[tokio::test]
async fn from_a_cast_portrait_to_a_neighboring_cover_by_keyboard() {
    use crate::{common::focus::FocusMessage, testing::stage::Stage};
    use iced::keyboard::{Modifiers, key::Named};
    async fn focused(task: Task<DomainMessage>) -> Id {
        let mut stream =
            iced_runtime::task::into_stream(task).expect("focus request");
        while let Some(action) = stream.next().await {
            if let iced_runtime::Action::Output(DomainMessage::Focus(
                FocusMessage::Request {
                    action: input_focus::Action::Focus { target, .. },
                    ..
                },
            )) = action
            {
                return target;
            }
        }
        panic!("Missing focus transfer")
    }
    fn enter(
        stage: &mut Stage,
        state: &mut State,
        id: Id,
        key: Named,
    ) -> Message {
        // Let the new row report its layout before delivering the next key.
        for e in stage.wait(root(state), 16) {
            if let DomainMessage::Ui(UiMessage::Connections(m)) = e {
                assert!(
                    iced_runtime::task::into_stream(update(state, m).task)
                        .is_none()
                );
            }
        }
        stage.operate(
            root(state),
            input_focus::ensure(id, input_focus::Placement::Preserve),
        );
        let mut commands = stage
            .key(root(state), key, Modifiers::empty())
            .into_iter()
            .filter_map(|event| match event {
                DomainMessage::Ui(UiMessage::Connections(event)) => Some(event),
                _ => None,
            });
        let command = commands.next().expect("one keyboard action");
        assert!(commands.next().is_none());
        command
    }
    let (mut state, server) = fixture_transport(
        |_| {},
        vec![
            route(automatic(), titles(false)),
            route(person(), titles(true)),
        ],
    )
    .await;
    let size = Size::new(1460., 1450.);
    setup(&mut state, InterfaceMode::Desktop, size);
    let start = read(&mut state).await;
    drop(update(&mut state, start));
    let mut stage = Stage::new(size.width, size.height);
    let cast = Id::from("rail-cast-cast:2:13");
    assert!(stage.find(root(&state), cast.clone()).is_some());
    let portrait = enter(&mut stage, &mut state, cast, Named::Enter);
    let selected = output(update(&mut state, portrait).task).await;
    let first = focused(update(&mut state, selected).task).await;
    assert_eq!(first, row(&state).target(0));
    let right = enter(&mut stage, &mut state, first, Named::ArrowRight);
    let second = focused(update(&mut state, right).task).await;
    assert_eq!(second, row(&state).target(1));
    let turn = enter(&mut stage, &mut state, second, Named::ContextMenu);
    drop(update(&mut state, turn));
    assert_eq!(row(&state).selected(1), Some(credits::Side::Details));
    assert!(row(&state).selected(0).is_none());
    let caller = state.domains.ui.state.navigation.caller();
    assert_eq!(
        crate::domains::ui::shell_ui::navigation::back_label(&state),
        "Back to poster"
    );
    drop(crate::domains::ui::update::update_ui(
        &mut state,
        UiMessage::Shell(UiShellMessage::NavigateBack),
    ));
    assert!(row(&state).selected(1).is_none());
    assert_eq!(state.domains.ui.state.navigation.caller(), caller);
    assert_eq!(row(&state).person(), Some(PERSON));
    server.join().unwrap();
}

#[tokio::test]
async fn keyboard_and_pointer_act_on_the_film_that_is_still_on_screen() {
    use crate::testing::stage::Stage;
    use iced::keyboard::{Modifiers, key::Named};
    let (mut state, server) = fixture_transport(
        |_| {},
        vec![
            route(automatic(), titles(false)),
            reference_route(id(FOX), record(FOX)),
        ],
    )
    .await;
    let size = Size::new(1440., 920.);
    setup(&mut state, InterfaceMode::Desktop, size);
    let page = read(&mut state).await;
    drop(update(&mut state, page));
    let mut stage = Stage::new(size.width, size.height);
    let target = row(&state).target(0);
    assert!(
        stage
            .find(root(&state), Id::from("global-Connections"))
            .is_none()
    );
    let art = Id::from("detail-poster");
    assert!(stage.find(root(&state), art.clone()).is_some());
    stage.operate(
        root(&state),
        input_focus::ensure(art, input_focus::Placement::Preserve),
    );
    let enter = stage.key(root(&state), Named::Enter, Modifiers::empty());
    assert_eq!(
        enter
            .iter()
            .filter(|e| matches!(
                e,
                DomainMessage::Ui(UiMessage::Connections(Message::Start))
            ))
            .count(),
        1
    );
    let rect = stage
        .find(root(&state), target.clone())
        .expect("film and title");
    assert!(rect.width > 100. && rect.height > 110., "{rect:?}");
    stage.operate(
        root(&state),
        input_focus::ensure(target, input_focus::Placement::Preserve),
    );
    let send = |state: &mut State, events: Vec<DomainMessage>| {
        let mut inputs = events.into_iter().filter_map(|e| match e {
            DomainMessage::Ui(UiMessage::Connections(m)) => Some(m),
            _ => None,
        });
        let action = inputs.next().expect("poster input");
        assert!(inputs.next().is_none());
        update(state, action).task
    };
    for (key, choice) in [
        (Named::ContextMenu, Some(credits::Side::Details)),
        (Named::ArrowDown, Some(credits::Side::Connections)),
        (Named::ArrowDown, Some(credits::Side::Back)),
        (Named::ArrowUp, Some(credits::Side::Connections)),
        (Named::Escape, None),
        (Named::ContextMenu, Some(credits::Side::Details)),
        (Named::ArrowDown, Some(credits::Side::Connections)),
        (Named::ArrowDown, Some(credits::Side::Back)),
        (Named::Enter, None),
    ] {
        let events = stage.key(root(&state), key, Modifiers::empty());
        drop(send(&mut state, events));
        assert_eq!(row(&state).selected(0), choice);
    }
    // Moving to the film reveals its ordinary menu. Only the click opens it.
    let hover = stage.point(root(&state), rect.x + 50., rect.y + 64.);
    drop(send(&mut state, hover));
    // Press the 44-unit menu sign on the poster itself.
    let menu = stage.point(
        root(&state),
        rect.x + rect.height * 0.56,
        rect.y + rect.height * 0.88,
    );
    for input in menu {
        if let DomainMessage::Ui(UiMessage::Connections(m)) = input {
            drop(update(&mut state, m))
        }
    }
    let mut open_menu = stage.press(root(&state));
    open_menu.extend(stage.release(root(&state)));
    drop(send(&mut state, open_menu));
    assert_eq!(row(&state).selected(0), Some(credits::Side::Details));
    let close = row(&state).turn(0);
    drop(update(&mut state, close));
    let _ = stage.point(root(&state), rect.x + 50., rect.y + 64.);
    let mut events = stage.press(root(&state));
    events.extend(stage.release(root(&state)));
    let details = output(send(&mut state, events)).await;
    let pick = row(&state).pick(13).unwrap();
    drop(update(&mut state, pick));
    assert!(row(&state).films.is_empty());
    drop(update(&mut state, details));
    assert_eq!(
        source(&state),
        Some(automatic().source),
        "an old click cannot replace the new selection"
    );
    assert!(state.domains.ui.state.repo_accessor.get(&id(FOX)).is_err());
    server.join().unwrap();
}

#[tokio::test]
async fn automatic_failures_are_quiet_and_unfamiliar_evidence_keeps_its_wording()
 {
    let mut data = titles(false);
    data.groups[0].title = "Wes Anderson · Story".into();
    let original = data.groups[0].items[0].clone();
    data.groups[0].items.push(original);
    let (mut state, server) =
        fixture_transport(|_| {}, vec![route(automatic(), data)]).await;
    setup(&mut state, InterfaceMode::Desktop, Size::new(360., 680.));
    let page = read(&mut state).await;
    let ticket = row(&state).ticket;
    let stale = page.clone();
    drop(update(&mut state, page));
    assert_eq!(row(&state).lead, "Shared credit");
    assert_eq!(row(&state).title, "Wes Anderson · Story");
    assert_eq!(row(&state).films.len(), 1);
    drop(update(&mut state, Message::Loaded(ticket, None, false)));
    assert!(row(&state).visible());
    let old = state.server_url.clone();
    state.server_url = "https://another.invalid".into();
    drop(synchronize(&mut state));
    state.server_url = old;
    let begin = output(synchronize(&mut state)).await;
    drop(update(&mut state, begin));
    let second = row(&state).ticket;
    assert_ne!(ticket, second);
    drop(update(&mut state, Message::Loaded(second, None, false)));
    drop(update(&mut state, stale));
    assert!(!row(&state).visible());
    assert!(row(&state).films.is_empty());
    server.join().unwrap();
}

async fn layout(
    state: &mut State,
    renderer: &mut iced::Renderer,
    cache: &mut Cache,
    task: Task<DomainMessage>,
) {
    use iced::{Event, advanced::widget::operation, mouse};
    use iced_runtime::{Action, UserInterface};
    let mut stack = vec![task];
    for _ in 0..4 {
        let mut ui = UserInterface::build(
            root(state),
            state.window_size,
            std::mem::take(cache),
            renderer,
        );
        let mut events = vec![];
        let _ = ui.update(
            &[Event::Window(iced::window::Event::RedrawRequested(
                iced::time::Instant::now(),
            ))],
            mouse::Cursor::Unavailable,
            renderer,
            &mut iced::advanced::clipboard::Null,
            &mut events,
        );
        *cache = ui.into_cache();
        for e in events {
            match e {
                DomainMessage::Ui(UiMessage::TenFootDetail(m)) => {
                    stack.push(remote(state, m).task)
                }
                DomainMessage::Ui(UiMessage::Connections(m)) => {
                    stack.push(update(state, m).task)
                }
                _ => {}
            }
        }
        while let Some(task) = stack.pop() {
            let Some(mut stream) = iced_runtime::task::into_stream(task) else {
                continue;
            };
            while let Some(action) = stream.next().await {
                let mut op = match action {
                    Action::Output(DomainMessage::Focus(
                        crate::common::focus::FocusMessage::Request {
                            window: WindowKind::Main,
                            action,
                        },
                    )) => action.operation(),
                    Action::Widget(op) => op,
                    Action::Output(DomainMessage::Ui(
                        UiMessage::Connections(m),
                    )) => {
                        stack.push(update(state, m).task);
                        continue;
                    }
                    Action::Output(DomainMessage::Ui(
                        UiMessage::TenFootDetail(m),
                    )) => {
                        stack.push(remote(state, m).task);
                        continue;
                    }
                    _ => continue,
                };
                // Ensuring focus first locates a live target, then chains a
                // transfer. Rendering before the transfer hides the ring.
                loop {
                    let mut ui = UserInterface::build(
                        root(state),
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
                }
            }
        }
    }
}

/// The desktop restores two independent reads. Accept either arrival order,
/// but never substitute the selected person's films for the title suggestion.
fn restored_credit() -> ResponseRoute {
    route_with(|request| {
        if request == &automatic() {
            titles(false)
        } else {
            assert_eq!(request, &person());
            portrait_reply(false)
        }
    })
}

#[tokio::test]
#[ignore = "production title pages and focus, with software Vulkan"]
async fn credit_in_the_full_title_page() {
    super::load_fonts();
    let mut renderer = <iced::Renderer as Headless>::new(
        iced::Font::with_name("Inter"),
        iced::Pixels(16.),
        None,
    )
    .await
    .unwrap();
    for (name, mode, w, h) in [
        ("desktop", InterfaceMode::Desktop, 1440., 900.),
        ("laptop", InterfaceMode::Desktop, 1120., 690.),
        ("narrow", InterfaceMode::Desktop, 430., 770.),
        ("remote", InterfaceMode::TenFoot, 1280., 720.),
        ("living", InterfaceMode::TenFoot, 1920., 1080.),
    ] {
        let size = Size::new(w, h);
        let mut hotel = titles(false);
        hotel.title = TITLES[FOX].1.to_owned();
        let mut card = titles(true).groups[0].items[0].clone();
        card.reasons = vec!["Comedy".into()];
        hotel.groups[0].items = vec![card];
        let (mut state, server) = fixture_transport(
            |_| {},
            vec![
                route(automatic(), titles(false)),
                route(person(), portrait_reply(false)),
                route(person_request(PERSON, true), portrait_reply(true)),
                reference_route(id(FOX), record(FOX)),
                route(
                    ConnectionRequest::new(ConnectionNode::Work(id(FOX))),
                    hotel,
                ),
                restored_credit(),
                restored_credit(),
            ],
        )
        .await;
        setup(&mut state, mode, size);
        seed(&state);
        let mut cache = Cache::default();
        let incoming = read(&mut state).await;
        let task = update(&mut state, incoming).task;
        layout(&mut state, &mut renderer, &mut cache, task).await;
        let shoot = |state: &State,
                     renderer: &mut iced::Renderer,
                     cache: &mut Cache,
                     kind: &str| {
            *cache = draw_frame(
                renderer,
                root(state),
                state.window_size,
                std::mem::take(cache),
                &format!("root-inline-{name}-{kind}"),
                &[],
            );
        };
        shoot(&state, &mut renderer, &mut cache, "open");
        let loading = if mode.is_tenfoot() {
            down(&mut state);
            at(&state, SectionKind::Recommendations, 0);
            layout(&mut state, &mut renderer, &mut cache, Task::none()).await;
            shoot(&state, &mut renderer, &mut cache, "focus");
            down(&mut state);
            right(&mut state);
            right(&mut state);
            at(&state, SectionKind::Cast, 2);
            layout(&mut state, &mut renderer, &mut cache, Task::none()).await;
            shoot(&state, &mut renderer, &mut cache, "cast");
            remote(&mut state, Input::Activate).task
        } else {
            use iced::widget::{
                operation::scroll_to, scrollable::AbsoluteOffset,
            };
            let target = Id::from("rail-cast-cast:2:13");
            let scroll =
                crate::domains::ui::views::detail::desktop_detail_scrollable_id(
                );
            // The headless scroll operation has no wheel event. Give the
            // backdrop the same measured position as a user scroll would.
            let (sender, mut position) = tokio::sync::mpsc::unbounded_channel();
            let show = input_focus::measure_reveal(
                &state,
                target.clone(),
                scroll.clone(),
            )
            .then(move |m| {
                sender.send(m.y).unwrap();
                scroll_to(scroll.clone(), AbsoluteOffset { x: 0., y: m.y })
            });
            layout(
                &mut state,
                &mut renderer,
                &mut cache,
                Task::batch([show, input_focus::main(target)]),
            )
            .await;
            state
                .domains
                .ui
                .state
                .background_shader_state
                .set_vertical_scroll_px(
                    position.try_recv().expect("cast scroll"),
                );
            shoot(&state, &mut renderer, &mut cache, "cast");
            let pick = row(&state).pick(13).unwrap();
            update(&mut state, pick).task
        };
        let current = output(loading).await;
        let task = update(&mut state, current).task;
        layout(&mut state, &mut renderer, &mut cache, task).await;
        let reading =
            state.domains.ui.state.background_shader_state.scroll_offset;
        let cast_offset = |state: &State| {
            use crate::domains::ui::views::virtual_carousel::{
                CarouselKey, DetailCarouselOwnerKind,
            };
            state
                .domains
                .ui
                .state
                .carousel_registry
                .get(&CarouselKey::DetailCast {
                    owner_kind: DetailCarouselOwnerKind::Movie,
                    owner_id: *id(HOTEL).as_uuid(),
                })
                .map(|rail| rail.scroll_x)
        };
        let portrait_offset = cast_offset(&state);
        if name == "narrow" {
            assert!(
                portrait_offset.is_some_and(|x| x > 0.),
                "partly hidden cast card stayed clipped: {portrait_offset:?}"
            );
        }
        shoot(&state, &mut renderer, &mut cache, "person");
        let ticket = row(&state).ticket;
        let about = if mode.is_tenfoot() {
            at(&state, SectionKind::Recommendations, 1);
            drop(remote(&mut state, Input::Move(SpatialDirection::Up)));
            at(&state, SectionKind::Cast, 2);
            down(&mut state);
            at(&state, SectionKind::Recommendations, 1);
            drop(remote(&mut state, Input::Move(SpatialDirection::Left)));
            at(&state, SectionKind::Recommendations, 0);
            remote(&mut state, Input::Activate).task
        } else {
            let open = row(&state).about();
            update(&mut state, open).task
        };
        let full = output(about).await;
        drop(update(&mut state, full));
        assert!(matches!(
            panel(&state).about.as_ref().unwrap().status,
            profile::Status::Ready(Some(_))
        ));
        assert_eq!(panel(&state).about.as_ref().unwrap().titles.len(), 3);
        assert_eq!(
            panel(&state).inline.as_ref().unwrap().role,
            "Jopling in The Grand Budapest Hotel"
        );
        shoot(&state, &mut renderer, &mut cache, "about");
        drop(update(&mut state, Message::Back));
        assert!(!state.domains.ui.state.connections.active());
        assert_eq!(row(&state).ticket, ticket);
        assert_eq!(
            state.domains.ui.state.background_shader_state.scroll_offset,
            reading
        );
        if mode.is_tenfoot() {
            right(&mut state);
            at(&state, SectionKind::Recommendations, 1);
            drop(remote(&mut state, Input::Menu));
            down(&mut state);
        } else {
            let turn = row(&state).turn(0);
            drop(update(&mut state, turn));
        }
        shoot(&state, &mut renderer, &mut cache, "hold");
        if mode.is_tenfoot() {
            right(&mut state);
            at(&state, SectionKind::Recommendations, 2);
            assert!(row(&state).selected(0).is_none());
            layout(&mut state, &mut renderer, &mut cache, Task::none()).await;
            shoot(&state, &mut renderer, &mut cache, "right");
            drop(remote(&mut state, Input::Move(SpatialDirection::Left)));
            drop(remote(&mut state, Input::Menu));
            down(&mut state);
        }
        let parent = state.domains.ui.state.navigation.caller();
        let title = if mode.is_tenfoot() {
            drop(remote(&mut state, Input::Move(SpatialDirection::Up)));
            remote(&mut state, Input::Activate).task
        } else {
            let open = row(&state).press(0);
            update(&mut state, open).task
        };
        let loaded = output(title).await;
        drop(update(&mut state, loaded));
        assert_eq!(source(&state), Some(ConnectionNode::Work(id(FOX))));
        let new_page = read(&mut state).await;
        let ready = update(&mut state, new_page).task;
        cache = Cache::default();
        layout(&mut state, &mut renderer, &mut cache, ready).await;
        assert_eq!(row(&state).films[0].link.media_id, id(HOTEL));
        shoot(&state, &mut renderer, &mut cache, "next");

        let back = crate::domains::ui::update::update_ui(
            &mut state,
            UiMessage::Shell(UiShellMessage::NavigateBack),
        );
        assert_eq!(state.domains.ui.state.navigation.caller(), parent);
        cache = Cache::default();
        layout(&mut state, &mut renderer, &mut cache, back.task).await;
        assert_eq!(row(&state).person(), Some(PERSON));
        assert!(row(&state).selected(0).is_none());
        if !mode.is_tenfoot() {
            assert_eq!(
                state.domains.ui.state.background_shader_state.scroll_offset,
                reading,
                "{name} returned to a different part of the page"
            );
        }
        if !mode.is_tenfoot() {
            assert_eq!(
                cast_offset(&state),
                portrait_offset,
                "cast offset after Back on {name}"
            );
        }
        shoot(&state, &mut renderer, &mut cache, "back");
        let clear = row(&state).press(2);
        let task = update(&mut state, clear).task;
        layout(&mut state, &mut renderer, &mut cache, task).await;
        assert_eq!(row(&state).title, "Wes Anderson");
        shoot(&state, &mut renderer, &mut cache, "clear");
        server.join().unwrap();
    }
}
