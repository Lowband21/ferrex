//! The ten-foot details page operated by a remote through the real loop:
//! input, the shared controller, layout, measuring and scrolling.
use super::*;
use crate::domains::ui::{
    playback_ui::trailers::tests::known,
    shell_ui::{navigation, tenfoot::HeaderTarget},
    types::ViewState,
    views::tenfoot::detail::{focus_id, option_id, tests::series_detail_state},
};
use ferrex_core::player_prelude::UserWatchState;
use ferrex_presentation::{couch_detail::CouchRow, detail_page::SectionKind};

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
