//! What the page of a title shows, reads and starts. The answers are those of
//! a server, written down here.
use super::rows::Line;
use super::*;
use crate::testing::{connection, tour::Tour};
use ferrex_player_api::testing::stubs::api::access_receipt;
use iced::Settings;
use iced_test::Simulator;
use serde_json::{Value, json};

const MUSIC: Uuid = Uuid::from_u128(3);
const ANIME: Uuid = Uuid::from_u128(4);
const FAMILY: Uuid = Uuid::from_u128(5);

fn id(n: u128) -> Uuid {
    Uuid::from_u128(1000 + n)
}

fn surface(state: &State) -> &Surface {
    state.catalog.surface.as_ref().expect("a catalogue")
}

/// Somebody with music, anime and videos of their own, in one of them.
fn inside(library: Uuid) -> State {
    let mut state = State::new("http://127.0.0.1:1".to_owned());
    let mut access = connection::snapshot_for(Uuid::nil());
    access.permitted_library_ids = [MUSIC, ANIME, FAMILY].map(LibraryId).into();
    state.content_access = Some(access_receipt(access));
    connection::sign_in(&mut state);
    state.window_size = Size::new(1440.0, 900.0);
    drop(synchronize(&mut state));
    let folder = |id: Uuid, name: &str, family: &str| {
        json!({
            "id": id, "name": name, "family": family,
            "enabled": true, "private": family == "personal_videos",
        })
    };
    let directory = json!({
        "access": state.content_access.as_deref().expect("some access"),
        "libraries": [
            folder(MUSIC, "Records", "music"),
            folder(ANIME, "Animation", "mixed_video"),
            folder(FAMILY, "Family", "personal_videos"),
        ],
        "controls": {"create": false, "scan": false, "owned": [FAMILY],"edit_music_covers":true,"video_watch":true},
    });
    answer(&mut state, directory);
    state.domains.ui.state.view = ViewState::Library;
    drop(choose(&mut state, LibraryId(library)));
    // This fixture supplies ordinary Page replies. Keep it valid for
    // servers which predate the optional random-access Browse route.
    if library != FAMILY {
        let s = state.catalog.surface.as_mut().unwrap();
        s.browser.legacy = true;
        drop(s.on_route());
    }
    state
}

fn decoded(s: &Surface, call: &CatalogCall, value: Value) -> CatalogAnswer {
    let data = json!({
        "version": "1",
        "scope": {
            "account_id": s.grant.account_id,
            "server_id": s.grant.server_id,
            "policy_revision": s.grant.policy_revision,
            "corpus_revision": s.grant.corpus_revision,
        },
        "value": value,
    });
    let body = json!({"status": "success", "data": data}).to_string();
    call.decode(&s.grant, 1, 200, None, body.as_bytes())
        .expect("an answer that the app understands")
}

/// The server answers what the page asked last.
fn answer(state: &mut State, value: Value) {
    let s = surface(state);
    let call = s.previous.last().expect("a question");
    let reply = decoded(s, call, value);
    let reply = Message::Reply(s.token(), Box::new(Ok(reply)));
    drop(update(state, reply).task);
}

fn send(state: &mut State, action: Action) {
    let message = Message::Click(surface(state).token(), action);
    drop(update(state, message).task);
}

fn title(library: Uuid, item: Uuid, kind: &str, name: &str) -> Value {
    json!({
        "target": {"library": library, "item": item},
        "kind": kind, "title": name, "revision": 1,
        "available": true, "cover_revision": 1,
    })
}

fn track(n: u128, name: &str, byline: &str) -> Value {
    let mut track = title(MUSIC, id(n), "music.recording", name);
    track["byline"] = byline.into();
    track
}

fn detail(summary: Value, orderings: &[&str], media: Value) -> Value {
    json!({
        "summary": summary, "media": media, "orderings": orderings,
        "renditions": [], "credits": [], "more_credits": false,
        "artwork": [
            {"slot": "cover", "width": 600, "height": 600, "revision": 1},
        ],
        "uploaded": null, "published_on": null, "album": null,
    })
}

fn viewer() -> Value {
    json!({
        "revision": 1, "favorite": false, "rating": 0, "plays": 0,
        "position_ms": null, "finished": false, "lyric_offset_ms": 0,
    })
}

/// Opens a title from the grid, as far as its page.
fn open(state: &mut State, library: Uuid, item: Uuid, page: Value) {
    let grid = json!({
        "library": library, "revision": 1,
        "entries": [page["summary"]], "next": null,
    });
    answer(state, grid);
    send(state, Action::Detail(item.to_string()));
    answer(state, page);
}

/// The server answers a list of the page.
fn children(
    state: &mut State,
    window: fn(&Inline) -> &inline::Window,
    parent: Uuid,
    scheme: &str,
    titles: &[Value],
) {
    let ticket =
        Ticket(surface(state).id, window(&surface(state).inline).ticket);
    answer_list(state, ticket, parent, scheme, titles);
}

fn answer_list(
    state: &mut State,
    ticket: Ticket,
    parent: Uuid,
    scheme: &str,
    titles: &[Value],
) {
    let s = surface(state);
    let library = &s.selected().expect("a library").id;
    let target = CatalogTarget {
        library: library.clone(),
        item: parent.to_string(),
    };
    let session = s.session().expect("a session");
    let call = session
        .children(&target, scheme.into())
        .expect("a question");
    let parent = json!({"library": library, "item": parent});
    let entries = titles.iter().enumerate().map(|(at, title)| {
        json!({
            "id": Uuid::from_u128(9000 + at as u128), "parent": parent,
            "child": title["target"], "edition": null, "scheme": scheme,
            "position": at,
        })
    });
    let value = json!({
        "parent": parent, "revision": 1,
        "entries": entries.collect::<Vec<_>>(), "titles": titles, "next": null,
    });
    let reply = decoded(s, &call, value);
    let event = Event::Read(Box::new(Ok(reply)));
    drop(update(state, Message::Inline(ticket, event)).task);
}

fn album(state: &mut State) {
    let media = json!({
        "viewer": viewer(),
        "music": {"album_artists": ["The Lamps"], "year": 1998},
    });
    let summary = title(MUSIC, id(1), "music.release", "Harbour");
    open(state, MUSIC, id(1), detail(summary, &["album"], media));
}

fn tracks(state: &mut State) {
    let tracks = [
        track(11, "Low Tide", "1.1 · 4:05 · The Lamps · Harbour"),
        track(12, "Beacon", "1.2 · 3:10 · The Lamps, Ada · Harbour"),
        track(13, "Undertow", "2.1 · 6:00 · The Lamps · Harbour"),
    ];
    children(state, |inline| &inline.rows, id(1), "album", &tracks);
}

fn simulator(state: &State) -> Simulator<'_, UiMessage> {
    let view = library_content(state);
    Simulator::with_size(Settings::default(), Size::new(1440.0, 2400.0), view)
}

fn shows_words(state: &State, words: &str) -> bool {
    simulator(state).find(words).is_ok()
}

#[test]
fn a_line_of_a_recording_is_read_part_by_part() {
    let line = Line::read("Video · 2.10 · 61:07 · Ada, Ben · 4:44");
    assert!(line.video);
    assert_eq!((line.disc, line.track), (Some(2), Some(10)));
    assert_eq!(line.length, Some("61:07"));
    assert_eq!(line.words, "Ada, Ben · 4:44");

    let line = Line::read("#3 · Ada");
    assert_eq!((line.disc, line.track), (None, Some(3)));
    assert_eq!((line.length, line.words), (None, "Ada"));

    // What is written another way stays as it is.
    for words in ["Ada · Harbour", "#one · Ada", "1.x · Ada", "Ada", ""] {
        let plain = Line {
            words,
            ..Line::default()
        };
        assert_eq!(Line::read(words), plain);
    }
}

#[tokio::test]
async fn an_album_lists_its_tracks_under_a_short_row_of_controls() {
    let mut state = inside(MUSIC);
    album(&mut state);
    assert!(shows(&state, surface(&state)));
    for words in ["Harbour", "Play album", "Favorite", "More"] {
        assert!(shows_words(&state, words), "{words}");
    }
    let add_album = "Add album to playlist…";
    assert!(
        controls(&state, surface(&state))
            .iter()
            .any(|control| control.label == add_album
                && matches!(control.action, Action::Lists(ListInput::Group)))
    );
    for words in [
        "Playlists",
        add_album,
        "Refresh",
        "Original quality",
        "Spectrum off",
    ] {
        assert!(!shows_words(&state, words), "{words} belongs behind More");
    }
    state.domains.ui.state.navigation.detail_menu = Some("more".into());
    for words in [add_album, "Refresh", "Audio · Original quality"] {
        assert!(shows_words(&state, words), "{words}");
    }
    state.domains.ui.state.navigation.detail_menu = None;
    assert!(shows_words(&state, "Loading…"), "the tracks have a place");

    tracks(&mut state);
    for words in ["Low Tide", "4:05", "Disc 1", "Disc 2", "The Lamps, Ada"] {
        assert!(shows_words(&state, words), "{words}");
    }
    assert!(!shows_words(&state, "The Lamps · Harbour"), "said on top");
}

/// Nothing that could be done before got lost on the way to its new place.
#[tokio::test]
async fn every_control_has_a_place() {
    let mut state = inside(MUSIC);
    album(&mut state);
    let s = surface(&state);
    let detail = s.detail.as_ref().expect("a page");
    let all: Vec<_> = controls(&state, s).iter().map(|c| c.id).collect();
    let placed = place(controls(&state, s), Some(detail), 2);
    let compact = place(controls(&state, s), Some(detail), 1);
    assert!(
        compact
            .more
            .iter()
            .any(|control| control.label == "Shuffle album")
    );
    if placed.lead.as_ref().is_some_and(|lead| lead.enabled) {
        assert!(
            placed
                .side
                .iter()
                .any(|control| control.label == "Shuffle album")
        );
    }
    let found: Vec<_> = placed
        .lead
        .iter()
        .chain(&placed.side)
        .chain(&placed.more)
        .chain(&placed.save)
        .map(|control| control.id)
        .collect();
    for id in all {
        // The order has tabs, and the rating has stars.
        let elsewhere = id == "album"
            || id == "rate" && placed.rates
            || id == "back"
                && handles_back(&state)
                && desktop::contextual(&state);
        assert!(elsewhere || found.contains(&id), "{id} is gone");
    }
}

/// One file that can be played.
fn file(content: &str) -> Value {
    json!([{
        "edition": id(90), "rendition": id(91), "label": null,
        "content": content, "available": true, "whole_file": true,
    }])
}

#[tokio::test]
async fn an_episode_offers_to_go_on_only_once_it_has_begun() {
    for (position, there, away) in [
        (Value::Null, "Play", "From start"),
        (json!(754_000), "From start", "Play"),
    ] {
        let mut state = inside(ANIME);
        let mut watch = viewer();
        watch["position_ms"] = position.clone();
        let media = json!({
            "viewer": watch,
            "anime": {"series": "Tideline", "season": 1, "episode": "3"},
        });
        let summary = title(ANIME, id(33), "tv.episode", "Fog");
        let mut page = detail(summary, &[], media);
        page["renditions"] = file("audio_video");
        open(&mut state, ANIME, id(33), page);
        for words in ["Season 1 · Episode 3", "Tideline", there] {
            assert!(shows_words(&state, words), "{words}");
        }
        assert!(!shows_words(&state, away), "{away}");
        assert_eq!(shows_words(&state, "Resume"), !position.is_null());
        if position.is_null() {
            state.domains.ui.state.navigation.detail_menu = Some("more".into());
            assert!(!shows_words(&state, "From start"));
        }
    }
}

#[tokio::test]
async fn a_track_starts_the_album_from_there() {
    let mut state = inside(MUSIC);
    album(&mut state);
    tracks(&mut state);
    let second = id(12).to_string();
    send(&mut state, Action::Inline(Input::Play(1, second.clone())));
    let s = surface(&state);
    let current = s.sequence.lineup.current().expect("a queue");
    assert_eq!(current.title.target.item, second);
    assert!(s.sequence.lineup.upcoming().is_some());
    // The request starts on the album. A detached player will receive
    // the track detail without ever replacing this page.
    assert!(s.busy && s.play_on_open.is_none());
    assert_eq!(
        s.detail.as_ref().unwrap().summary.target.item,
        id(1).to_string()
    );
    assert!(shows_words(&state, "Harbour"));
    assert!(shows_words(&state, "Beacon"));
}

#[tokio::test]
async fn back_restores_the_browse_order_after_inspecting_an_album() {
    let mut state = sample("music.recording");
    let s = state.catalog.surface.as_mut().unwrap();
    let mut titles = s.inline.rows.titles.clone();
    titles.swap(1, 2);
    // Opening the grid fixture already selected the first recording.
    assert_eq!(
        s.sequence.lineup.current().unwrap().title.target,
        titles[0].target
    );
    let call = s
        .session()
        .unwrap()
        .sibling_window(s.detail.as_ref().unwrap())
        .unwrap();
    s.sequence.following =
        Some(following::Following::cursor(call, titles.len()));
    assert!(s.sequence.lineup.insert(titles.split_off(1), false));
    assert_eq!(s.sequence.lineup.window(0, 0).total, 3);

    send(&mut state, Action::Inline(Input::Open(id(1).to_string())));
    let s = surface(&state);
    assert!(s.sequence.lineup.current().is_none());
    assert!(s.sequence.following.is_none());

    send(&mut state, Action::Back);
    let s = surface(&state);
    assert_eq!(s.sequence.lineup.current().unwrap().title.title, "Low Tide");
    assert_eq!(
        s.sequence.lineup.upcoming().unwrap().title.title,
        "Undertow"
    );
    assert!(s.sequence.following.is_some());
    assert!(s.play_on_open.is_none());
}

#[tokio::test]
async fn inspecting_a_track_keeps_the_album_order_for_listen() {
    let mut state = inside(MUSIC);
    album(&mut state);
    tracks(&mut state);
    send(&mut state, Action::Inline(Input::Open(id(12).to_string())));
    let s = surface(&state);
    assert_eq!(s.sequence.lineup.current().unwrap().title.title, "Beacon");
    assert_eq!(
        s.sequence.lineup.upcoming().unwrap().title.title,
        "Undertow"
    );
    assert!(s.play_on_open.is_none() && state.catalog.pending.is_none());

    send(&mut state, Action::Back);
    assert!(surface(&state).sequence.lineup.current().is_none());
}

#[tokio::test]
async fn back_finds_the_album_as_it_was() {
    let mut state = inside(MUSIC);
    album(&mut state);
    tracks(&mut state);
    send(&mut state, Action::Inline(Input::Open(id(13).to_string())));
    assert!(shows_words(&state, "Undertow"));
    assert!(surface(&state).detail.is_none());

    send(&mut state, Action::Back);
    let s = surface(&state);
    assert!(s.busy, "the server is asked again");
    assert_eq!(s.inline.rows.titles.len(), 3);
    assert!(shows_words(&state, "Low Tide"));

    // Leaving for the grid ends the way back.
    send(&mut state, Action::Back);
    let s = surface(&state);
    assert!(matches!(s.nav.visit().route, CatalogRoute::Titles { .. }));
    assert!(s.inline.rows.titles.is_empty());
}

fn series_page() -> Value {
    let media = json!({
        "viewer": viewer(),
        "anime": {"genres": ["Drama"], "synopsis": "A town by the sea."},
    });
    let summary = title(ANIME, id(20), "tv.series", "Tideline");
    detail(summary, &["season", "story"], media)
}

fn series(state: &mut State) {
    open(state, ANIME, id(20), series_page());
}

fn seasons(state: &mut State) {
    let season = |n, name| title(ANIME, id(n), "tv.season", name);
    let seasons = [season(21, "Specials"), season(22, "Season 1")];
    children(state, |inline| &inline.seasons, id(20), "season", &seasons);
}

#[tokio::test]
async fn a_series_opens_with_its_first_season_and_changes_order_in_place() {
    let mut state = inside(ANIME);
    series(&mut state);
    seasons(&mut state);
    let s = surface(&state);
    assert_eq!(
        s.inline.season,
        Some(id(22).to_string()),
        "not the specials"
    );
    let late = Ticket(s.id, s.inline.rows.ticket);
    let episode = |n, name| title(ANIME, id(n), "tv.episode", name);
    let first = [episode(31, "Arrival")];
    children(&mut state, |inline| &inline.rows, id(22), "episode", &first);
    for words in ["A town by the sea.", "Season 1", "Specials", "Arrival"] {
        assert!(shows_words(&state, words), "{words}");
    }

    // The page comes again with another revision. The chosen season stays.
    send(
        &mut state,
        Action::Inline(Input::Season(id(21).to_string())),
    );
    let mut again = series_page();
    again["summary"]["revision"] = 2.into();
    send(&mut state, Action::Refresh);
    answer(&mut state, again);
    assert!(shows_words(&state, "Arrival"), "the list stays meanwhile");
    seasons(&mut state);
    assert_eq!(surface(&state).inline.season, Some(id(21).to_string()));
    children(&mut state, |inline| &inline.rows, id(21), "episode", &first);

    let serial = surface(&state).nav.visit().serial;
    send(&mut state, Action::Inline(Input::Order("story")));
    let s = surface(&state);
    assert_eq!(s.nav.visit().serial, serial, "the page stays");
    assert!(!s.busy, "its controls stay as well");
    assert!(
        shows_words(&state, "Arrival"),
        "until the new order is here"
    );

    // An answer for the order before changes nothing.
    let wrong = [episode(39, "Wrong")];
    answer_list(&mut state, late, id(22), "episode", &wrong);
    assert!(!shows_words(&state, "Wrong"));
    let story = [episode(32, "Prologue"), episode(31, "Arrival")];
    children(&mut state, |inline| &inline.rows, id(20), "story", &story);
    assert!(shows_words(&state, "Prologue"));
}

/// The server answers a name that was pressed.
fn matches_of(state: &mut State, titles: &[Value]) {
    let s = surface(state);
    let (topic, window) = s.inline.topic.as_ref().expect("a name");
    let ticket = Ticket(s.id, window.ticket);
    let library = &s.selected().expect("a library").id;
    let session = s.session().expect("a session");
    let call = session
        .browse(library, topic.axis, &topic.name)
        .expect("a question");
    let value = json!({
        "library": library, "revision": 1, "entries": titles, "next": null,
    });
    let reply = decoded(s, &call, value);
    let event = Event::Read(Box::new(Ok(reply)));
    drop(update(state, Message::Inline(ticket, event)).task);
}

#[tokio::test]
async fn a_name_opens_its_item_and_a_tag_shows_what_shares_it() {
    let mut state = inside(MUSIC);
    album(&mut state);
    let artist = item("artists", "The Lamps", "music.artist");
    let press = Action::Inline(Input::Topic(artist));
    let person = |n, name| title(MUSIC, id(n), "music.artist", name);
    // Two of the same name stay to choose from.
    send(&mut state, press.clone());
    let two = [person(41, "The Lamps"), person(42, "the lamps")];
    matches_of(&mut state, &two);
    assert!(surface(&state).inline.topic.is_some());
    send(&mut state, press.clone());
    assert!(surface(&state).inline.topic.is_none(), "pressed shut");

    send(&mut state, press);
    let one = [person(41, "The Lamps"), person(43, "The Lamps Revival")];
    matches_of(&mut state, &one);
    let CatalogRoute::Detail { item, .. } = surface(&state).nav.visit().route
    else {
        panic!("a page")
    };
    assert_eq!(item, id(41).to_string());

    let mut state = inside(ANIME);
    series(&mut state);
    send(
        &mut state,
        Action::Inline(Input::Topic(topic("genres", "Drama"))),
    );
    let titles = [
        title(ANIME, id(20), "tv.series", "Tideline"),
        title(ANIME, id(51), "tv.series", "Lanterns"),
    ];
    matches_of(&mut state, &titles);
    let s = surface(&state);
    assert_eq!(s.detail.as_ref().unwrap().summary.title, "Tideline");
    assert!(shows_words(&state, "Lanterns"));
}

#[tokio::test]
async fn a_list_that_failed_can_be_read_again() {
    let mut state = inside(MUSIC);
    album(&mut state);
    let s = surface(&state);
    let ticket = Ticket(s.id, s.inline.rows.ticket);
    let error = HistoryError {
        failure: HistoryFailure::Unavailable,
        delivery: ferrex_player_api::history::Delivery::ReadOnly,
        status: None,
        conflict: None,
    };
    let event = Event::Read(Box::new(Err(error)));
    drop(update(&mut state, Message::Inline(ticket, event)).task);
    assert!(shows_words(&state, "This list could not be read."));
    assert!(shows_words(&state, "Play album"), "the page itself stays");
    send(&mut state, Action::Inline(Input::Again));
    tracks(&mut state);
    assert!(shows_words(&state, "Low Tide"));
}

#[tokio::test]
async fn a_page_that_failed_keeps_its_name_and_can_be_read_again() {
    let mut state = inside(MUSIC);
    let summary = title(MUSIC, id(1), "music.release", "Harbour");
    let grid = json!({
        "library": MUSIC, "revision": 1, "entries": [summary], "next": null,
    });
    answer(&mut state, grid);
    send(&mut state, Action::Detail(id(1).to_string()));
    assert!(shows_words(&state, "Harbour"), "before the server answers");
    assert!(!shows_words(&state, "Refresh"));

    let error = HistoryError {
        failure: HistoryFailure::Unavailable,
        delivery: ferrex_player_api::history::Delivery::ReadOnly,
        status: None,
        conflict: None,
    };
    let reply = Message::Reply(surface(&state).token(), Box::new(Err(error)));
    drop(update(&mut state, reply).task);
    assert!(handles_back(&state));
    assert!(
        !shows_words(&state, "Back"),
        "the header is the only way back on the page"
    );
    for words in ["Harbour", "Refresh"] {
        assert!(shows_words(&state, words), "{words}");
    }
}

#[tokio::test]
async fn videos_of_ones_own_keep_their_page() {
    let mut state = inside(FAMILY);
    let summary = title(FAMILY, id(60), "personal.video", "Lake");
    open(
        &mut state,
        FAMILY,
        id(60),
        detail(summary, &[], Value::Null),
    );
    assert!(!shows(&state, surface(&state)));
    assert!(shows_words(&state, "Lake"));
}

#[tokio::test]
async fn the_page_can_be_used_with_the_keyboard_alone() {
    let mut state = inside(MUSIC);
    album(&mut state);
    tracks(&mut state);
    let mut tour = Tour::new();
    tour.visit(&mut state, "Harbour");
    tour.end();
}

fn season_titles(state: &mut State) {
    let titles = [
        "Arrival",
        "Crescent",
        "Fog",
        "The Letter",
        "Fireworks",
        "Horizon",
    ]
    .into_iter()
    .enumerate()
    .map(|(i, name)| title(ANIME, id(31 + i as u128), "tv.episode", name))
    .collect::<Vec<_>>();
    children(state, |inline| &inline.rows, id(22), "episode", &titles);
    state.catalog.surface.as_mut().unwrap().inline.rows.cards = titles.iter().enumerate()
    .map(|(n,_)|CatalogCard{
        still:(n!=5).then(||serde_json::from_value(json!({"slot":"thumbnail","revision":8,"width":640,"height":360})).unwrap()),
        season:Some(1),episode:Some((n+1).to_string()),
        duration_ms:Some(1_440_000),position_ms:(n==1).then_some(502_000),finished:n==0,
        ..Default::default()}).collect();
}

pub(in crate::domains::ui::catalog) fn sample(kind: &str) -> Box<State> {
    let music = kind.starts_with("music.");
    let mut state = Box::new(inside(if music { MUSIC } else { ANIME }));
    match kind {
        "music.release" => {
            album(&mut state);
            tracks(&mut state);
        }
        "music.artist" => {
            let person = title(MUSIC, id(2), kind, "The Lamps");
            open(
                &mut state,
                MUSIC,
                id(2),
                detail(
                    person,
                    &["albums", "songs", "music_videos"],
                    json!({"viewer":viewer()}),
                ),
            );
            let albums =
                ["Harbour", "After the Rain", "Wharf Light", "Lost in Summer"]
                    .into_iter()
                    .enumerate()
                    .map(|(i, name)| {
                        let mut row = title(
                            MUSIC,
                            id(56 + i as u128),
                            "music.release",
                            name,
                        );
                        row["byline"] =
                            format!("The Lamps · {}", 1998 + i * 2).into();
                        row
                    })
                    .collect::<Vec<_>>();
            children(
                &mut state,
                |inline| &inline.rows,
                id(2),
                "albums",
                &albums,
            );
        }
        "music.recording-video" => {
            let summary =
                track(12, "Beacon", "Video · 3:10 · The Lamps · Harbour");
            let media = json!({"viewer":viewer(),"music":{"artists":["The Lamps"],"year":1998,"video":true}});
            let mut page = detail(summary, &[], media);
            page["album"] = "Harbour".into();
            page["renditions"] = file("audio_video");
            open(&mut state, MUSIC, id(12), page);
        }
        "music.recording" => {
            let summary =
                track(11, "Low Tide", "1.1 · 4:05 · The Lamps · Harbour");
            let media = json!({"viewer":viewer(),"music":{"album_artists":["The Lamps"],"artists":["The Lamps"],"year":1998,"track":1,"disc":1}});
            let mut page = detail(summary, &[], media);
            page["album"] = "Harbour".into();
            page["renditions"] = file("audio");
            open(&mut state, MUSIC, id(11), page);
        }
        "tv.series" | "tv.season" => {
            if kind == "tv.series" {
                series(&mut state);
                seasons(&mut state);
            } else {
                let summary = title(ANIME, id(22), kind, "Season 1");
                let page =
                    detail(summary, &["episode"], json!({"viewer":viewer()}));
                open(&mut state, ANIME, id(22), page);
            }
            season_titles(&mut state);
        }
        "tv.episode" | "film.movie" => {
            let mut watched = viewer();
            watched["position_ms"] = json!(754_000);
            let anime = if kind == "tv.episode" {
                json!({"series":"Tideline","season":1,"episode":"3"})
            } else {
                json!({"genres":["Drama"],"synopsis":"An unexpected visitor arrives on a fogbound island as the last train of the year pulls into the station."})
            };
            let summary = title(
                ANIME,
                id(33),
                kind,
                if kind == "tv.episode" {
                    "Fog"
                } else {
                    "The Last Train"
                },
            );
            let mut page =
                detail(summary, &[], json!({"viewer":watched,"anime":anime}));
            if kind == "tv.episode" {
                page["artwork"].as_array_mut().unwrap().push(json!({"slot":"thumbnail","revision":8,"width":640,"height":360}));
            }
            page["renditions"] = file("audio_video");
            open(&mut state, ANIME, id(33), page);
        }
        _ => unreachable!(),
    }
    let guide = match kind {
        "tv.series" => {
            json!({"episodes":6,"watched":1,"seasons":2,"following":{
                "item":id(32),"revision":1,"scheme":"story","position":1,"season_item":id(22),
                "season":1,"episode":"2","title":"Crescent","position_ms":502_000,"gap":false,
            }})
        }
        "tv.season" => {
            json!({"parents":[title(ANIME,id(20),"tv.series","Tideline")],"episodes":6,"watched":1,"following":{
                "item":id(32),"revision":1,"scheme":"episode","position":1,"season_item":id(22),
                "season":1,"episode":"2","title":"Crescent","position_ms":502_000,"gap":false,
            }})
        }
        "tv.episode" => json!({"duration_ms":1_440_000,
            "siblings":{"parent":id(22),"position":2,"revision":1},"parents":[
            title(ANIME,id(20),"tv.series","Tideline"),title(ANIME,id(22),"tv.season","Season 1")]}),
        "music.recording-video" => json!({"duration_ms":190_000,
            "parents":[title(MUSIC,id(1),"music.release","Harbour"),
            title(MUSIC,id(2),"music.artist","The Lamps")]}),
        "music.recording" => {
            json!({"siblings":{"parent":id(1),"position":0,"revision":1},
            "parents":[title(MUSIC,id(1),"music.release","Harbour"),
            title(MUSIC,id(2),"music.artist","The Lamps")]})
        }
        "film.movie" => json!({"duration_ms":6_640_000}),
        "music.release" => json!({"tracks":3,"discs":2,"duration_ms":795_000}),
        "music.artist" => json!({"albums":4,"tracks":42}),
        _ => Value::Null,
    };
    state
        .catalog
        .surface
        .as_mut()
        .unwrap()
        .detail
        .as_mut()
        .unwrap()
        .overview = serde_json::from_value(guide).unwrap();
    if matches!(kind, "tv.episode" | "music.recording") {
        drop(opened(state.catalog.surface.as_mut().unwrap()));
        if kind == "tv.episode" {
            season_titles(&mut state);
        } else {
            tracks(&mut state);
        }
    }
    state
}

#[tokio::test]
async fn artist_discography_and_video_actions_follow_the_selected_recordings() {
    let mut state = sample("music.artist");
    for words in ["Play songs", "Albums", "Songs", "Music videos", "Harbour"] {
        assert!(shows_words(&state, words), "{words}");
    }
    assert_eq!(
        playlists::group::label(surface(&state)),
        Some("Add songs to playlist…")
    );
    send(&mut state, Action::Inline(Input::Order("music_videos")));
    let clip = [track(71, "Beacon in concert", "Video · 4:36 · The Lamps")];
    children(
        &mut state,
        |inline| &inline.rows,
        id(2),
        "music_videos",
        &clip,
    );
    assert!(shows_words(&state, "Play videos"));
    assert!(
        controls(&state, surface(&state))
            .iter()
            .any(|control| control.label == "Shuffle videos"
                && matches!(
                    control.action,
                    Action::ShuffleOrder("music_videos")
                ))
    );
    assert_eq!(sequence::shuffle_label(surface(&state), "songs"), None);
    assert!(shows_words(&state, "Beacon in concert"));
    assert_eq!(
        playlists::group::label(surface(&state)),
        Some("Add videos to playlist…")
    );
    send(&mut state, Action::Inline(Input::Order("songs")));
    let songs = [track(11, "Low Tide", "1.1 · 4:05 · The Lamps · Harbour")];
    children(&mut state, |inline| &inline.rows, id(2), "songs", &songs);
    assert!(shows_words(&state, "Play songs"));
    assert!(
        controls(&state, surface(&state))
            .iter()
            .any(|control| control.label == "Shuffle songs"
                && matches!(control.action, Action::ShuffleOrder("songs")))
    );
    assert_eq!(
        sequence::shuffle_label(surface(&state), "music_videos"),
        None
    );
    assert!(shows_words(&state, "Low Tide"));
    assert_eq!(
        playlists::group::label(surface(&state)),
        Some("Add songs to playlist…")
    );
    assert!(!shows_words(&state, "Beacon in concert"));
}

#[tokio::test]
async fn album_and_series_use_typed_credits_and_refresh_at_the_retained_position()
 {
    let mut state = inside(MUSIC);
    album(&mut state);
    tracks(&mut state);
    state.catalog.surface.as_mut().unwrap().inline.rows.cards = (0..3)
        .map(|n| CatalogCard {
            track: Some(n + 4),
            disc: Some(n / 2 + 1),
            duration_ms: Some(362_000),
            artist: Some(
                if n == 1 {
                    "The Lamps, Mari · Ada"
                } else {
                    "The Lamps"
                }
                .into(),
            ),
            album: Some("Harbour".into()),
            ..Default::default()
        })
        .collect();
    for text in ["6:02", "Disc 1", "Disc 2", "The Lamps, Mari · Ada"] {
        assert!(shows_words(&state, text), "{text}");
    }
    assert!(!shows_words(&state, "4:05"));
    let mut state = sample("tv.series");
    let s = surface(&state);
    let old = s.inline.rows.ticket;
    let selected = s.inline.season.clone();
    let scroll = Ticket(s.id, 0);
    drop(
        update(&mut state, Message::Inline(scroll, Event::Scrolled(271.))).task,
    );
    send(&mut state, Action::Inline(Input::Open(id(32).to_string())));
    send(&mut state, Action::Back);
    answer(&mut state, series_page());
    let s = surface(&state);
    assert_ne!(s.inline.rows.ticket, old);
    assert_eq!(s.inline.season, selected);
    assert!(s.inline.rows.waits());
    assert_eq!(s.inline.rows.cards.len(), 6);
    assert_eq!(s.inline.rows.cards[1].position_ms, Some(502_000));
    let new = [title(ANIME, id(32), "tv.episode", "Crescent")];
    children(&mut state, |inline| &inline.rows, id(22), "episode", &new);
    let s = surface(&state);
    assert!(s.inline.rows.cards.is_empty());
    assert_eq!(s.inline.rows.titles.len(), 1);
    assert_eq!(s.inline.rows.titles[0].title, "Crescent");
}

#[tokio::test]
async fn series_header_uses_the_exact_occurrence_and_season_in_the_suggested_order()
 {
    let mut state = inside(ANIME);
    let mut page = series_page();
    page["overview"] = json!({
        "episodes":126,"watched":119,"seasons":4,
        "following":{"item":id(129),"position":121,"revision":87,"season_item":id(23),
            "season":2,"episode":"9","title":"An Unexpected Visitor","position_ms":502000,"scheme":"story","gap":false}
    });
    open(&mut state, ANIME, id(20), page);
    let seasons = [
        title(ANIME, id(22), "tv.season", "Season 1"),
        title(ANIME, id(23), "tv.season", "Season 2"),
    ];
    children(
        &mut state,
        |inline| &inline.seasons,
        id(20),
        "season",
        &seasons,
    );
    let s = surface(&state);
    assert_eq!(s.inline.season, Some(id(23).to_string()));
    let detail = s.detail.as_ref().unwrap();
    assert_eq!(
        episode_action(detail),
        Some(("Resume S2 E9".into(), "From 8:22".into()))
    );
    assert!(shows_words(&state, "An Unexpected Visitor"));
    let first = s.session().unwrap().episode_window(detail).unwrap();
    let body = first.request(&s.grant).unwrap().body.unwrap();
    let request: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(request["parent"]["item"], json!(id(20)));
    assert_eq!(request["scheme"], "story");
    assert_eq!(request["cursor"]["after"], 120);
    assert_eq!(request["cursor"]["revision"], 87);
    send(&mut state, Action::PlaySuggested);
    assert!(surface(&state).busy);
}

#[tokio::test]
async fn closing_the_cover_editor_retires_its_file_and_confirmation() {
    use cover_editor::{Event as Reply, Input as Edit};
    let mut state = inside(MUSIC);
    album(&mut state);
    assert!(cover_editor::allowed(surface(&state)));
    send(&mut state, Action::EditCover(Edit::Show));
    let visit = surface(&state).token();
    let options = MusicCovers {
        source: MusicCoverSource::Manual,
        hint: None,
        candidates: Vec::new(),
    };
    let event =
        Message::EditCover(visit, Arc::new(Reply::Options(Ok(options))));
    drop(update(&mut state, event).task);
    assert!(shows_words(&state, "Restore automatic…"));
    send(&mut state, Action::EditCover(Edit::Automatic));
    assert!(shows_words(&state, "Confirm restore"));
    assert!(!surface(&state).changing);
    send(&mut state, Action::Back);
    assert!(!surface(&state).editor.visible);
    assert!(surface(&state).detail.is_some());
    send(&mut state, Action::EditCover(Edit::Show));
    let old = Message::EditCover(
        visit,
        Arc::new(Reply::Picked(Err("Old image".into()))),
    );
    drop(update(&mut state, old).task);
    assert!(surface(&state).busy);
    assert!(!shows_words(&state, "Old image"));
    send(&mut state, Action::Back);
    assert!(!surface(&state).busy);
    let mut movie = sample("film.movie");
    send(&mut movie, Action::EditCover(Edit::Show));
    assert!(!surface(&movie).editor.visible);
}

#[tokio::test]
async fn cancelling_an_episode_preview_retires_the_request_and_preserves_the_series()
 {
    use watch::Input;
    let mut state = inside(ANIME);
    series(&mut state);
    let s = surface(&state);
    assert!(watch::allowed(s, &s.detail.as_ref().unwrap().summary));
    send(&mut state, Action::Mark(Input::Set(true)));
    assert!(!surface(&state).watch.visible());
    send(&mut state, Action::Mark(Input::Choose));
    assert!(matches!(surface(&state).watch, watch::Panel::Choice));
    let mut dialog = simulator(&state);
    dialog.click(iced_test::selector::id("mark-off")).unwrap();
    let choose = dialog
        .into_messages()
        .find_map(|message| match message {
            UiMessage::Catalog(
                input @ Message::Click(_, Action::Mark(Input::Set(false))),
            ) => Some(input),
            _ => None,
        })
        .expect("Mark unwatched in the live dialog");
    drop(update(&mut state, choose).task);
    let ticket = surface(&state).token();
    assert!(matches!(
        surface(&state).watch,
        watch::Panel::Reading(false)
    ));
    assert!(surface(&state).busy && !surface(&state).changing);
    send(&mut state, Action::Mark(Input::Close));
    assert!(!surface(&state).watch.visible() && !surface(&state).busy);
    send(&mut state, Action::Mark(Input::Choose));
    send(&mut state, Action::Mark(Input::Set(true)));
    drop(
        update(
            &mut state,
            Message::Marked(
                ticket,
                Box::new(Err(HistoryError {
                    failure: HistoryFailure::Conflict,
                    delivery: ferrex_player_api::history::Delivery::ReadOnly,
                    status: Some(409),
                    conflict: None,
                })),
            ),
        )
        .task,
    );
    assert!(matches!(surface(&state).watch, watch::Panel::Reading(true)));
    send(&mut state, Action::Back);
    assert!(!surface(&state).watch.visible());
    assert_eq!(
        surface(&state).detail.as_ref().unwrap().summary.title,
        "Tideline"
    );
    let mut music = inside(MUSIC);
    album(&mut music);
    assert!(watch::action_for(surface(&music)).is_none());
}

#[tokio::test]
async fn opening_the_selected_season_scopes_its_playlist_and_watch_actions_and_keeps_the_series()
 {
    let mut state = sample("tv.series");
    assert!(shows_words(&state, "Season details"));
    let serial = surface(&state).token();
    let pick = |n| Action::Inline(Input::SeasonDetails(id(n).to_string()));
    send(&mut state, pick(21));
    assert_eq!(surface(&state).token(), serial);
    send(&mut state, pick(22));
    let summary = title(ANIME, id(22), "tv.season", "Season 1");
    answer(
        &mut state,
        detail(summary, &["episode"], json!({"viewer":viewer()})),
    );
    let s = surface(&state);
    assert_eq!(s.detail.as_ref().unwrap().summary.kind, "tv.season");
    assert_eq!(playlists::group::label(s), Some("Add season to playlist…"));
    assert!(watch::action_for(s).is_some());
    send(&mut state, Action::Back);
    let s = surface(&state);
    assert_eq!(s.inline.season, Some(id(22).to_string()));
    assert_eq!(s.detail.as_ref().unwrap().summary.title, "Tideline");
}

#[tokio::test]
async fn parent_links_stay_with_the_exact_edition_show_or_season() {
    for (kind, label, parent) in [
        ("music.recording", "Harbour", 1),
        ("music.recording", "The Lamps", 2),
        ("tv.episode", "Tideline", 20),
        ("tv.episode", "Season 1", 22),
        ("tv.season", "Tideline", 20),
    ] {
        let mut state = sample(kind);
        let page = surface(&state).detail.as_ref().unwrap();
        let (_, _, open) = owner_links(page)
            .into_iter()
            .find(|(name, _, _)| name == label)
            .unwrap();
        assert!(
            matches!(&open,Input::Open(item) if item==&id(parent).to_string())
        );
        send(&mut state, Action::Inline(open));
        assert!(matches!(surface(&state).nav.visit().route,
            CatalogRoute::Detail{item,..} if item==id(parent).to_string()));
        assert!(surface(&state).inline.topic.is_none());
    }
}

#[tokio::test]
async fn parent_links_survive_missing_text_credits() {
    for (kind, expected) in [
        ("tv.episode", 20),
        ("tv.season", 20),
        ("music.recording", 1),
    ] {
        let state = sample(kind);
        let mut page = surface(&state).detail.clone().unwrap();
        page.media = None;
        page.album = None;
        if kind == "music.recording" {
            assert!(owner_links(&page).iter().any(|(word,_,link)|
                word=="The Lamps"&&matches!(link,Input::Open(item) if *item==id(2).to_string())));
        }
        assert!(
            matches!(owner_links(&page).first(),Some((_,_,Input::Open(p))) if p==&id(expected).to_string())
        );
        let links = &mut page.overview.as_mut().unwrap().parents;
        let parent = links
            .iter()
            .find(|p| p.target.item.0 == id(expected))
            .unwrap()
            .clone();
        links.push(parent);
        assert!(!owner_links(&page).iter().any(|(_,_,op)|matches!(op,Input::Open(p) if p==&id(expected).to_string())));
    }
}

#[tokio::test]
async fn personal_album_progress_offers_resume_and_keeps_a_clean_start() {
    let mut state = sample("music.release");
    let target=serde_json::from_value(json!({
        "item":id(12),"title":"Beacon","position":1,"revision":27,"position_ms":61000
    })).unwrap();
    let s = state.catalog.surface.as_mut().unwrap();
    let detail = s.detail.as_mut().unwrap();
    detail.overview.as_mut().unwrap().listening = Some(target);
    let s = surface(&state);
    let detail = s.detail.as_ref().unwrap();
    let window = s.session().unwrap().album_window(detail).unwrap();
    let body = window.request(&s.grant).unwrap().body.unwrap();
    let sent: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(sent["parent"]["item"], json!(id(1)));
    assert_eq!(sent["scheme"], "album");
    assert_eq!(sent["cursor"]["after"], 0);
    assert_eq!(sent["cursor"]["revision"], 27);
    assert!(shows_words(&state, "Resume album"));
    state.domains.ui.state.navigation.detail_menu = Some("more".into());
    assert!(shows_words(&state, "Play album from start"));
    state.domains.ui.state.navigation.detail_menu = None;
    let s = state.catalog.surface.as_mut().unwrap();
    let progress = s
        .detail
        .as_mut()
        .unwrap()
        .overview
        .as_mut()
        .unwrap()
        .listening
        .as_mut()
        .unwrap();
    progress.position_ms = None;
    assert!(shows_words(&state, "Continue album"));
}

#[tokio::test]
async fn sibling_lists_use_the_exact_season_or_album_and_keep_the_focused_page()
{
    for (kind, heading, child, owner, slot, scheme) in [
        ("tv.episode", "This season", 34, 22, 2, "episode"),
        ("music.recording", "On this album", 12, 1, 0, "album"),
    ] {
        let mut state = sample(kind);
        assert!(shows_words(&state, heading));
        let s = surface(&state);
        let detail = s.detail.as_ref().unwrap();
        let mut on_disc = detail.clone();
        let location = on_disc
            .overview
            .as_mut()
            .unwrap()
            .siblings
            .as_mut()
            .unwrap();
        assert_eq!(location.position, slot);
        location.position = 220;
        let session = s.session().unwrap();
        let call = session.sibling_window(&on_disc).unwrap();
        let request = call.request(&s.grant).unwrap();
        let body: Value =
            serde_json::from_slice(request.body.as_deref().unwrap()).unwrap();
        assert_eq!(body["parent"]["item"], json!(id(owner)));
        assert_eq!(body["scheme"], scheme);
        assert_eq!(body["cursor"]["after"], 217);
        assert_eq!(body["cursor"]["revision"], 1);
        assert_eq!(body["limit"], 6);
        let current = detail.summary.target.item.clone();
        let serial = s.nav.visit().serial;
        send(&mut state, Action::Inline(Input::Open(current)));
        assert_eq!(surface(&state).nav.visit().serial, serial);
        send(
            &mut state,
            Action::Inline(Input::Open(id(child).to_string())),
        );
        let s = surface(&state);
        assert!(
            matches!(s.nav.visit().route,CatalogRoute::Detail{item,..} if item==id(child).to_string())
        );
        assert!(s.play_on_open.is_none());
        send(&mut state, Action::Back);
        assert!(shows_words(&state, heading));
    }
}

pub(in crate::domains::ui::catalog) fn only_episode_poster(state: &mut State) {
    let s = state.catalog.surface.as_mut().unwrap();
    s.detail
        .as_mut()
        .unwrap()
        .artwork
        .retain(|a| a.slot != "thumbnail");
    s.inline.rows.cards[2].still = None;
}

#[tokio::test]
async fn without_a_still_the_episode_and_music_video_keep_their_full_covers() {
    let mut state = sample("tv.episode");
    let subject = |s: &Surface| shape(s, &s.detail.as_ref().unwrap().summary);
    assert!(subject(surface(&state)) == Shape::Still);
    only_episode_poster(&mut state);
    assert!(subject(surface(&state)) == Shape::Poster);
    let state = sample("music.recording-video");
    let s = surface(&state);
    assert!(shows_words(&state, "Music video"));
    let facts = pills(s.detail.as_ref().unwrap());
    assert_eq!(facts.iter().filter(|fact| fact.label == "3:10").count(), 1);
    assert!(!facts.iter().any(|fact| fact.label == "3 min"));
    assert!(subject(s) == Shape::Square);
    assert!(
        controls(&state, s)
            .iter()
            .any(|c| matches!(c.action, Action::Play(false)))
    );
}

#[tokio::test]
async fn an_unloaded_still_reserves_the_same_shape_during_navigation() {
    let mut state = sample("tv.series");
    send(&mut state, Action::Inline(Input::Open(id(33).to_string())));
    let s = surface(&state);
    let t = s.inline.opening.as_ref().unwrap();
    assert!(shape(s, t) == Shape::Still);
    assert!(shown_art(s, t).is_none());
    let mut changed = t.clone();
    changed.revision += 1;
    assert!(front(s, &changed).is_none());
}

fn shown_art(s: &Surface, title: &CatalogTitle) -> Option<image::Handle> {
    let DetailArtwork::Cover { handle, .. } = picture_of(s, title) else {
        panic!("scoped picture required")
    };
    handle
}

#[tokio::test]
async fn episode_art_prefers_the_still_and_drops_it_when_the_viewer_hides_titles()
 {
    let mut state = sample("tv.episode");
    let s = state.catalog.surface.as_mut().unwrap();
    let detail = s.detail.as_mut().unwrap();
    let poster = detail.summary.cover_path.clone().unwrap();
    let frame = artwork::Picture::frame(detail).unwrap().clone();
    let mut background = frame.clone();
    background.slot = "backdrop".into();
    background.path = "other-backdrop".into();
    detail.artwork.push(background);
    assert_eq!(artwork::Picture::scene(detail).unwrap().slot, "backdrop");
    s.inline.rows = Default::default();
    drop(s.art());
    assert!(s.pictures.waiting_for(&frame.path));
    assert!(s.pictures.waiting_for("other-backdrop"));
    let portrait = image::Handle::from_rgba(1, 1, vec![0, 0, 1, 255]);
    let landscape = image::Handle::from_rgba(1, 1, vec![1, 0, 0, 255]);
    s.covers.insert(poster, portrait.clone());
    let title = &s.detail.as_ref().unwrap().summary;
    assert_eq!(shown_art(s, title).unwrap().id(), portrait.id());
    s.covers.insert(frame.path.clone(), landscape.clone());
    assert_eq!(shown_art(s, title).unwrap().id(), landscape.id());
    // Even with the old bytes in memory, a masked detail has no usable art.
    let detail = s.detail.as_mut().unwrap();
    detail.artwork.clear();
    detail.summary.cover_path = None;
    assert!(s.covers.contains_key(&frame.path));
    assert!(shown_art(s, &s.detail.as_ref().unwrap().summary).is_none());
}

#[tokio::test]
async fn opening_an_episode_keeps_its_own_authorized_still_during_the_read() {
    let mut state = sample("tv.series");
    let s = state.catalog.surface.as_mut().unwrap();
    let rows = &s.inline.rows;
    let frame =
        CatalogImage::episode_still(&rows.titles[2], &rows.cards[2]).unwrap();
    let landscape = image::Handle::from_rgba(1, 1, vec![1, 2, 3, 255]);
    s.covers.insert(frame.path.clone(), landscape.clone());
    send(&mut state, Action::Inline(Input::Open(id(33).to_string())));
    let s = surface(&state);
    assert!(s.detail.is_none() && s.busy);
    let title = s.inline.opening.as_ref().unwrap();
    assert_eq!(shown_art(s, title).unwrap().id(), landscape.id());
    let mut other = title.clone();
    other.target.item = id(34).to_string();
    assert!(shown_art(s, &other).is_none());
}

#[tokio::test]
async fn sibling_list_plays_the_open_title_without_pushing_another_page() {
    use futures::StreamExt;
    for (kind, at, current, next, restart) in [
        ("tv.episode", 2, "Fog", "The Letter", false),
        ("music.recording", 0, "Low Tide", "Beacon", true),
    ] {
        let mut state = sample(kind);
        let s = state.catalog.surface.as_mut().unwrap();
        let serial = s.nav.visit().serial;
        let item = s.detail.as_ref().unwrap().summary.target.item.clone();
        let task = inline::act(s, Input::Play(at, item));
        let mut stream =
            iced_runtime::task::into_stream(task).expect("request playback");
        let Some(iced_runtime::Action::Output(DomainMessage::Ui(
            UiMessage::Catalog(Message::Click(visit, Action::Play(replay))),
        ))) = stream.next().await
        else {
            panic!("expected the normal Play action");
        };
        assert_eq!(replay, restart);
        assert!(visit == s.token());
        assert_eq!(s.nav.visit().serial, serial);
        assert_eq!(s.sequence.lineup.current().unwrap().title.title, current);
        assert_eq!(s.sequence.lineup.upcoming().unwrap().title.title, next);
        assert!(s.notice.is_none() && !s.browser.play_from_parent);
    }
}

#[tokio::test]
async fn sibling_list_does_not_guess_a_repeated_track_after_a_refresh() {
    let mut state = sample("music.release");
    let s = state.catalog.surface.as_mut().unwrap();
    let rows = &mut s.inline.rows.titles;
    rows.push(rows[1].clone());
    let repeated = rows[1].target.item.clone();
    let serial = s.nav.visit().serial;
    drop(inline::act(s, Input::Play(0, repeated.clone())));
    assert_eq!(s.nav.visit().serial, serial);
    assert!(s.sequence.lineup.current().is_none());
    drop(inline::act(s, Input::Play(3, repeated)));
    assert_eq!(s.sequence.lineup.current().unwrap().number, 4);
}

#[tokio::test]
async fn sibling_list_rejects_changed_order_before_drawing_another_track() {
    let mut state = sample("music.recording");
    let s = state.catalog.surface.as_mut().unwrap();
    let detail = s.detail.as_mut().unwrap();
    detail
        .overview
        .as_mut()
        .unwrap()
        .siblings
        .as_mut()
        .unwrap()
        .revision = 2;
    drop(opened(s));
    tracks(&mut state);
    let s = surface(&state);
    assert!(s.inline.rows.titles.is_empty());
    assert!(s.inline.rows.reading == Reading::Failed);
    assert!(!shows_words(&state, "Beacon"));
    let s = state.catalog.surface.as_mut().unwrap();
    let place = s
        .detail
        .as_mut()
        .unwrap()
        .overview
        .as_mut()
        .unwrap()
        .siblings
        .as_mut()
        .unwrap();
    place.revision = 1;
    place.position = 2;
    drop(opened(s));
    tracks(&mut state);
    let s = surface(&state);
    assert!(s.inline.rows.titles.is_empty());
    assert!(s.inline.rows.reading == Reading::Failed);
}
