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
        "controls": {"create": false, "scan": false, "owned": [FAMILY]},
    });
    answer(&mut state, directory);
    state.domains.ui.state.view = ViewState::Library;
    drop(choose(&mut state, LibraryId(library)));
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
    for words in ["Harbour", "Play album", "Favorite", "More", "Back"] {
        assert!(shows_words(&state, words), "{words}");
    }
    for words in ["Playlists", "Refresh", "Original quality", "Spectrum off"] {
        assert!(!shows_words(&state, words), "{words} belongs behind More");
    }
    state.domains.ui.state.navigation.detail_menu = Some("more".into());
    for words in ["Playlists", "Refresh", "Audio · Original quality"] {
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
    let found: Vec<_> = placed
        .lead
        .iter()
        .chain(&placed.side)
        .chain(&placed.more)
        .chain(&placed.back)
        .chain(&placed.save)
        .map(|control| control.id)
        .collect();
    for id in all {
        // The order has tabs, and the rating has stars.
        let elsewhere = id == "album" || id == "rate" && placed.rates;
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
    assert!(s.play_on_open);
    // The page of the track has its name before the server answers.
    assert!(shows_words(&state, "Beacon"));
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
    for words in ["Harbour", "Back", "Refresh"] {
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
