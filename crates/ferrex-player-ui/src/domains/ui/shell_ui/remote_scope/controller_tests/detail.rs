//! The ten-foot details page operated by a remote through the real loop:
//! input, the shared controller, layout, measuring and scrolling.
use super::*;
use crate::{
    domains::{
        player::view::tests::{FILES, answer, bring_fonts, reply},
        ui::{
            playback_ui::{
                self, PlaybackMessage, Starter, plays_from,
                trailers::tests::{known, serve},
            },
            shell_ui::{navigation, tenfoot::HeaderTarget},
            types::ViewState,
            views::tenfoot::detail::{
                focus_id, option_id,
                tests::{series_detail_state, story_movie_details},
            },
        },
    },
    state::InterfaceMode,
};
use ferrex_core::player_prelude::{MediaID, MovieID, UserWatchState};
use ferrex_player_api::{services::api::FilmReply, testing::TestApiService};
use ferrex_presentation::{couch_detail::CouchRow, detail_page::SectionKind};
use std::sync::Arc;

const SEASONS: CouchRow = CouchRow::Section {
    kind: SectionKind::Seasons,
};
const EPISODES: CouchRow = CouchRow::Section {
    kind: SectionKind::Episodes,
};
const CAST: CouchRow = CouchRow::Section {
    kind: SectionKind::Cast,
};

async fn series(size: Size, scale: f32) -> Frame {
    let (mut state, series_id, _, _) =
        series_detail_state(3, 8, 14, false).await;
    state.domains.media.state.user_watch_state = Some(UserWatchState::new());
    navigation::stack(
        &mut state,
        &[ViewState::Library, ViewState::SeriesDetail { series_id }],
    );
    let mut frame = Frame::new(Box::new(state)).await;
    frame.size = size;
    frame.state.window_size = size;
    frame.state.domains.ui.state.size_provider =
        SizeProvider::new(ScalingContext::new().with_user_scale(scale));
    frame.layout_tick().await;
    frame
}

impl Frame {
    /// Presses `direction` once and answers with where the remote is, having
    /// checked that all of it is on screen.
    async fn go(&mut self, direction: SpatialDirection) -> (CouchRow, u32) {
        self.controller(SpatialAction::Move(direction)).await;
        self.layout_tick().await;
        self.resting()
    }

    #[track_caller]
    fn resting(&mut self) -> (CouchRow, u32) {
        let detail = &self.state.domains.ui.state.tenfoot_detail;
        let focus = detail.focus().expect("the page has focus");
        self.whole(&focus_id(focus));
        (focus.row, focus.index)
    }

    /// The control `id` is drawn, and nothing cuts any of it off.
    #[track_caller]
    fn whole(&mut self, id: &Id) {
        let measured = self.measurement();
        let target = measured
            .containers
            .get(id)
            .unwrap_or_else(|| panic!("{id:?} is not drawn"));
        let shown = clipped_bounds(
            target.bounds,
            &target.regions,
            Rectangle::with_size(self.size),
        )
        .unwrap_or_else(|| panic!("{id:?} is off screen"));
        assert!(
            (shown.width - target.bounds.width).abs() < 0.6
                && (shown.height - target.bounds.height).abs() < 0.6,
            "{id:?} is cut off at {:?}: {:?} shows {shown:?}",
            self.size,
            target.bounds
        );
    }

    fn scrolled(&self) -> f32 {
        self.state.domains.ui.state.tenfoot_detail.scroll_y
    }
}

/// The remote reaches every row with Down and returns to Play with Up, and
/// whatever has focus is wholly on screen: on a television, on a small window
/// and with the largest text on the smallest one.
#[tokio::test]
async fn the_remote_reaches_every_row_and_always_sees_what_has_focus() {
    use SpatialDirection as D;
    for (size, scale) in [
        (Size::new(1920.0, 1080.0), 1.0),
        (Size::new(1280.0, 720.0), 1.5),
        (Size::new(960.0, 540.0), 3.0),
    ] {
        let mut frame = series(size, scale).await;
        // The first press only shows where the remote is.
        assert_eq!(frame.go(D::Up).await, (CouchRow::Bar, 0));
        let opened = frame.scrolled();

        let mut rows = vec![CouchRow::Bar];
        for _ in 0..12 {
            let (row, _) = frame.go(D::Down).await;
            if rows.last() != Some(&row) {
                rows.push(row);
            }
        }
        let expected =
            [CouchRow::Bar, SEASONS, EPISODES, CAST, CouchRow::About];
        assert_eq!(rows, expected, "{size:?}");
        for _ in 0..12 {
            frame.go(D::Up).await;
        }
        assert_eq!(frame.resting(), (CouchRow::Bar, 0));
        assert_eq!(frame.scrolled(), opened, "a row has one scroll position");

        // The bar ends in `⋯` however little fits before it, and every card of
        // a rail longer than the screen can be reached.
        let mut last = frame.resting();
        loop {
            let next = frame.go(D::Right).await;
            if next == last {
                break;
            }
            last = next;
        }
        frame.controller(SpatialAction::Activate).await;
        let options = frame.text_bounds().0;
        assert!(
            options.iter().any(|(text, _)| text == "Play on…")
                || options.iter().any(|(text, _)| text == "Follow"),
            "`⋯` opens what waits behind it: {options:?}"
        );
        let drawn = frame.measurement().containers;
        let count = (0..)
            .take_while(|index| drawn.contains_key(&option_id(*index)))
            .count();
        for _ in 1..count {
            frame.controller(SpatialAction::Move(D::Up)).await;
        }
        for index in 0..count {
            frame.whole(&option_id(index));
            frame.controller(SpatialAction::Move(D::Down)).await;
        }
        frame.controller(SpatialAction::Back).await;
        for _ in 0..3 {
            frame.go(D::Down).await;
        }
        for index in 1..14 {
            assert_eq!(frame.go(D::Right).await, (CAST, index));
        }
    }
}

/// On a television the title, the bar, the seasons and their episodes share
/// the first screen, so the page only scrolls for what is under them.
#[tokio::test]
async fn a_series_opens_on_its_title_with_its_episodes_in_view() {
    use SpatialDirection as D;
    let mut frame = series(Size::new(1920.0, 1080.0), 1.0).await;
    assert_eq!(frame.scrolled(), 0.0);
    let texts = frame.text_bounds().0;
    for shown in ["Profile Series", "Season 1", "1. Episode 1 of season 1"] {
        let (_, bounds) = texts
            .iter()
            .find(|(text, _)| text == shown)
            .unwrap_or_else(|| panic!("{shown} is drawn: {texts:?}"));
        assert!(
            bounds.y >= 0.0 && bounds.y + bounds.height <= 1080.0,
            "{shown} at {bounds:?}"
        );
    }
    for _ in 0..2 {
        frame.go(D::Down).await;
        assert_eq!(frame.scrolled(), 0.0);
    }
    frame.go(D::Down).await;
    assert!(frame.scrolled() > 0.0);
}

/// Moving along the season tabs shows each season's episodes at once, and Down
/// goes into the season just chosen.
#[tokio::test]
async fn season_tabs_show_their_episodes_as_the_remote_moves() {
    use SpatialDirection as D;
    let mut frame = series(Size::new(1920.0, 1080.0), 1.0).await;
    assert_eq!(frame.go(D::Down).await, (SEASONS, 0));
    assert_eq!(frame.go(D::Right).await, (SEASONS, 1));
    let drawn = |frame: &mut Frame, text: &str| {
        frame.text_bounds().0.iter().any(|(shown, _)| shown == text)
    };
    assert!(drawn(&mut frame, "1. Episode 1 of season 2"));
    assert!(!drawn(&mut frame, "1. Episode 1 of season 1"));
    assert_eq!(frame.go(D::Down).await, (EPISODES, 0));
    assert_eq!(frame.go(D::Up).await, (SEASONS, 1));

    // OK opens that season's own controls, and Back returns to its tab.
    frame.controller(SpatialAction::Activate).await;
    assert!(drawn(&mut frame, "Mark season watched"));
    frame.controller(SpatialAction::Back).await;
    assert!(!drawn(&mut frame, "Mark season watched"));
    assert_eq!(frame.resting(), (SEASONS, 1));
}

/// A trailer that is known late moves nothing under the remote. Back from it
/// is on its button again. A watch party plays titles, so it offers none.
#[tokio::test]
async fn back_from_a_trailer_is_on_its_button_again() {
    use SpatialDirection as D;
    let mut frame = series(Size::new(1920.0, 1080.0), 1.0).await;
    let offered = |frame: &mut Frame| {
        let texts = frame.text_bounds().0;
        texts.iter().any(|(text, _)| text == "Trailer")
    };
    let focused = |frame: &mut Frame| {
        let detail = &frame.state.domains.ui.state.tenfoot_detail;
        let id = focus_id(detail.focus().unwrap());
        frame.measurement().containers[&id].bounds
    };
    assert_eq!(frame.go(D::Up).await, (CouchRow::Bar, 0));
    assert!(!offered(&mut frame));
    let play = focused(&mut frame);
    known(&mut frame.state, 1);
    frame.layout_tick().await;
    assert!(offered(&mut frame));
    assert_eq!(focused(&mut frame), play);

    // This server hands out no ticket, so it ends at the player's own words.
    assert_eq!(frame.go(D::Right).await, (CouchRow::Bar, 1));
    frame.controller(SpatialAction::Activate).await;
    assert!(matches!(
        frame.state.domains.ui.state.view,
        ViewState::VideoError { .. }
    ));
    frame.controller(SpatialAction::Back).await;
    frame.layout_tick().await;
    assert!(matches!(
        frame.state.domains.ui.state.view,
        ViewState::SeriesDetail { .. }
    ));
    assert_eq!(frame.resting(), (CouchRow::Bar, 1));

    host_a_party(&mut frame.state);
    assert!(!offered(&mut frame));
}

const MISSING: &str = "The file on this server is not there. Aunt Olive has it \
                       in 4K HDR.";

/// Nothing plays the film. This file would, if the viewer agreed.
fn refusal(sentence: &str, offer: Option<&str>) -> FilmReply {
    let mut body = answer(FILES.len(), &[]);
    body["status"] = "error".into();
    body["error"] = sentence.into();
    body["data"]["offer"] = offer.into();
    reply(422, &body)
}

/// The page of a film that was left after ten minutes, on a television.
async fn film(
    refusals: impl IntoIterator<Item = FilmReply>,
) -> (Frame, Arc<TestApiService>, MovieID) {
    let (mut state, film) = story_movie_details().await;
    let api = serve(&mut state, &[]);
    api.set_playback_ticket("ticket");
    api.answer_film_requests(refusals);
    let mut watch = UserWatchState::new();
    watch.update_progress(film.0, 600.0, 7_020.0);
    state.domains.media.state.user_watch_state = Some(watch);
    state.interface_mode = InterfaceMode::TenFoot;
    let mut frame = Frame::new(state).await;
    frame.size = Size::new(1920.0, 1080.0);
    frame.state.window_size = frame.size;
    frame.state.domains.ui.state.size_provider =
        SizeProvider::new(ScalingContext::new().with_user_scale(1.0));
    frame.layout_tick().await;
    (frame, api, film)
}

/// What the server was asked about films, in that order.
fn film_requests(api: &TestApiService) -> Vec<serde_json::Value> {
    let requests = api.film_requests().into_iter();
    let bodies = requests.filter_map(|request| request.body);
    bodies
        .map(|body| serde_json::from_slice(&body).unwrap())
        .collect()
}

impl Frame {
    /// Whether the viewer reads exactly this somewhere.
    fn says(&mut self, words: &str) -> bool {
        self.text_bounds().0.iter().any(|(shown, _)| shown == words)
    }

    /// Leaves a picture where the environment names a folder for them.
    fn picture(&mut self, name: &str) {
        if let Some(folder) = std::env::var_os("FERREX_STORY_SHOTS") {
            let file = format!("{name}.png");
            let path = std::path::Path::new(&folder).join(file);
            self.capture_native_root(&path);
        }
    }
}

/// Nothing plays the film, but others have it. Whoever agrees goes on where
/// they were, with OK on the remote control or a click.
#[tokio::test]
async fn a_film_that_does_not_play_can_come_from_somebody_else() {
    use SpatialDirection as D;
    bring_fonts();
    let away = "Nothing comes from Aunt Olive right now. Uncle Bob has it in \
                720p.";
    let nothing = "Nothing comes from Uncle Bob right now.";
    let (mut frame, api, _) = film([
        refusal(MISSING, Some(FILES[1])),
        refusal(away, Some(FILES[2])),
        refusal(nothing, None),
    ])
    .await;
    assert_eq!(frame.go(D::Up).await, (CouchRow::Bar, 0));
    frame.controller(SpatialAction::Activate).await;
    assert!(frame.says(MISSING) && frame.says("Play from Aunt Olive"));
    // The remote begins there and reaches Back as well.
    let leaves = |frame: &Frame| match frame.state.domains.ui.state.view {
        ViewState::VideoError { leaves, .. } => leaves,
        ref view => panic!("{view:?}"),
    };
    assert!(!leaves(&frame));
    frame.picture("television-offer");
    frame.controller(SpatialAction::Move(D::Right)).await;
    assert!(leaves(&frame));
    frame.picture("television-offer-back");
    frame.controller(SpatialAction::Move(D::Left)).await;
    frame.controller(SpatialAction::Activate).await;

    // The same on the desktop.
    frame.state.interface_mode = InterfaceMode::Desktop;
    frame.layout_tick().await;
    assert!(frame.says(away) && frame.says("Back"));
    assert!(!frame.says("Play from Aunt Olive"));
    frame.picture("desktop-offer");
    frame.click_text("Play from Uncle Bob").await;
    // Somebody who has the film is no offer yet.
    assert!(frame.says(nothing) && frame.says("Back"));
    frame.picture("desktop-no-offer");
    assert!(!frame.says("Play from Uncle Bob"));
    let asked = film_requests(&api);
    let picks: Vec<_> = asked.iter().map(|one| one.get("pick")).collect();
    let [olive, bob] = [FILES[1], FILES[2]].map(serde_json::Value::from);
    assert_eq!(picks, [None, Some(&olive), Some(&bob)]);
    assert!(
        asked.iter().all(|one| one["position"] == 600.0),
        "{asked:?}"
    );

    // With nothing left to offer, OK leaves as Back does.
    frame.state.interface_mode = InterfaceMode::TenFoot;
    frame.layout_tick().await;
    assert!(frame.says(nothing) && frame.says("Back"));
    frame.picture("television-no-offer");
    frame.controller(SpatialAction::Activate).await;
    let view = &frame.state.domains.ui.state.view;
    assert!(matches!(view, ViewState::MovieDetail { .. }), "{view:?}");
    frame.layout_tick().await;
    frame.picture("television-title");
}

/// Which source plays a title stands at the end of its facts, in full, also
/// in a small window and with large words. A source that is away says so.
#[tokio::test]
async fn a_title_says_which_source_plays_it() {
    use InterfaceMode::{Desktop, TenFoot};
    bring_fonts();
    let (film, _, movie) = film([]).await;
    let series = series(Size::new(1920.0, 1080.0), 1.0).await;
    let ViewState::SeriesDetail { series_id } =
        series.state.domains.ui.state.view
    else {
        panic!("the page of a series");
    };
    let titles = [
        ("film", film, MediaID::Movie(movie), "From North TV"),
        (
            "series",
            series,
            MediaID::Series(series_id),
            "Some episodes from North TV",
        ),
    ];
    for (name, mut frame, media, from) in titles {
        for (place, mode, size, scale) in [
            ("television", TenFoot, Size::new(1920.0, 1080.0), 1.0),
            ("television-large", TenFoot, Size::new(1280.0, 720.0), 2.5),
            ("desktop", Desktop, Size::new(1440.0, 900.0), 1.0),
            ("desktop-large", Desktop, Size::new(1440.0, 900.0), 1.5),
            ("desktop-small", Desktop, Size::new(900.0, 640.0), 1.0),
        ] {
            frame.state.interface_mode = mode;
            frame.size = size;
            frame.state.window_size = size;
            frame.state.domains.ui.state.size_provider =
                SizeProvider::new(ScalingContext::new().with_user_scale(scale));
            for (words, is_away) in
                [(from, false), ("North TV does not answer", true)]
            {
                let state = &mut frame.state;
                plays_from::tests::known(state, media, words, is_away);
                frame.layout_tick().await;
                let texts = frame.text_bounds().0;
                let (_, line) = texts
                    .iter()
                    .find(|(shown, _)| shown.ends_with(words))
                    .unwrap_or_else(|| panic!("{place} {name}: {texts:?}"));
                assert!(
                    line.x >= 0.0
                        && line.x + line.width <= size.width
                        && line.y + line.height <= size.height,
                    "{words} at {line:?} in the {place} {name}"
                );
                let about = if is_away { "-away" } else { "" };
                frame.picture(&format!("source-{name}-{place}{about}"));
            }
        }
    }
}

/// Everybody in a watch party sees the same cut. The server knows that from
/// the first request on, and nobody is asked whether they want another one.
#[tokio::test]
async fn a_party_gets_no_offer() {
    let (mut frame, api, film) = film([refusal(MISSING, Some(FILES[1]))]).await;
    host_a_party(&mut frame.state);
    let start = PlaybackMessage::PlayMediaWithOptions {
        id: MediaID::Movie(film),
        position: 12.0,
        start_paused: true,
    };
    let start =
        playback_ui::update::start(&mut frame.state, start, Starter::Party);
    frame.drain(start.task).await;
    let asked = film_requests(&api);
    assert_eq!(asked[0]["together"], true);
    assert_eq!(asked[0]["position"], 12.0);
    assert!(frame.says(MISSING));
    assert!(!frame.says("Play from Aunt Olive"));
}

#[tokio::test]
async fn back_to_top_returns_the_remote_to_play_without_moving_the_sidebar() {
    use SpatialDirection as D;
    let mut frame = series(Size::new(960.0, 540.0), 2.0).await;
    let arrow = Id::from("tenfoot-header:BackToTop");
    let search = Id::from("tenfoot-header:Search");
    let original = frame.measurement().containers;
    assert!(!original.contains_key(&arrow));
    for _ in 0..12 {
        frame.go(D::Down).await;
    }
    assert!(frame.scrolled() >= frame.size.height);
    frame.settle_back_to_top();
    frame.assert_control_visible(&arrow);
    assert_eq!(
        frame.measurement().containers[&search].bounds,
        original[&search].bounds
    );
    frame.controller(SpatialAction::Move(D::Left)).await;
    for _ in 0..5 {
        frame.controller(SpatialAction::Move(D::Down)).await;
    }
    assert_eq!(
        frame.state.domains.ui.state.tenfoot_shell.header_focus,
        Some(HeaderTarget::BackToTop)
    );
    frame.controller(SpatialAction::Activate).await;
    tenfoot::synchronize(&mut frame.state);
    frame.layout_tick().await;
    assert_eq!(frame.resting(), (CouchRow::Bar, 0));
    assert_eq!(frame.scrolled(), 0.0);
    assert!(!frame.measurement().containers.contains_key(&arrow));
    assert_eq!(frame.go(D::Down).await.0, SEASONS);
}

/// Left from Play lands on Back at the top of the sidebar, and it returns to
/// the page this one was opened from. A page of its own has no Back.
#[tokio::test]
async fn left_from_play_is_back() {
    use SpatialDirection as D;
    let mut frame = series(Size::new(1920.0, 1080.0), 1.0).await;
    let header =
        |frame: &Frame| frame.state.domains.ui.state.tenfoot_shell.header_focus;
    frame.controller(SpatialAction::Move(D::Left)).await;
    assert_eq!(header(&frame), Some(HeaderTarget::Back));
    frame.assert_control_visible(&Id::from("tenfoot-header:Back"));
    let home = Id::from("tenfoot-header:Home");
    let place = frame.measurement().containers[&home].bounds;
    frame.controller(SpatialAction::Move(D::Down)).await;
    assert_eq!(header(&frame), Some(HeaderTarget::Home));
    frame.controller(SpatialAction::Move(D::Up)).await;
    frame.controller(SpatialAction::Move(D::Right)).await;
    assert_eq!(header(&frame), None);
    assert_eq!(frame.resting(), (CouchRow::Bar, 0));

    frame.controller(SpatialAction::Move(D::Left)).await;
    frame.controller(SpatialAction::Activate).await;
    assert!(matches!(
        frame.state.domains.ui.state.view,
        ViewState::Library
    ));
    let measured = frame.measurement().containers;
    assert!(!measured.contains_key(&Id::from("tenfoot-header:Back")));
    assert_eq!(measured[&home].bounds, place, "the destinations stay put");
}
