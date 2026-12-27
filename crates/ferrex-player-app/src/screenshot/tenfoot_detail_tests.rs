//! The ten-foot details pages driven by remote presses through the
//! production program: what the first screen shows, and that every control
//! and rail below it can be reached and left again.
use super::collection_save_tests::{Step, stage_live};
use super::*;
use ferrex_core::player_prelude::{
    BackdropSize, ImageRequest, ImageSize, Media, MediaID, PosterSize, Priority,
};
use ferrex_player_ui::common::focus::{SpatialAction, SpatialDirection};
use ferrex_player_ui::domains::ui::shell_ui::{
    UiShellMessage, tenfoot::Message,
};
use ferrex_player_ui::infra::design_preview::atmosphere::fixture_image;

const SIZE: Size = Size::new(1920.0, 1080.0);

/// Curated posters and backdrops in place of the presets' generated patterns.
fn curated(state: &State, media: MediaID, title: &str) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../design/assets/curated-cinema-001")
        .join(title);
    let load = |name: &str, width| {
        fixture_image(&fs::read(root.join(name)).unwrap(), width).unwrap()
    };
    let (poster, backdrop) =
        (load("poster.jpg", 512), load("backdrop.jpg", 1280));
    let mark = |iid: Option<uuid::Uuid>,
                size,
                handle: &iced::widget::image::Handle| {
        if let Some(iid) = iid {
            state.image_service.mark_loaded(
                &ImageRequest::new(iid, size).with_priority(Priority::Visible),
                handle.clone(),
                1,
            );
        }
    };
    let art = |poster_iid, backdrop_iid| {
        for size in [
            PosterSize::W154,
            PosterSize::W185,
            PosterSize::W342,
            PosterSize::W500,
            PosterSize::W780,
            state.domains.settings.display.detail_poster_quality,
        ] {
            mark(poster_iid, ImageSize::Poster(size), &poster);
        }
        for size in [BackdropSize::W780, BackdropSize::W1280] {
            mark(backdrop_iid, ImageSize::Backdrop(size), &backdrop);
        }
    };
    let accessor = &state.domains.ui.state.repo_accessor;
    match accessor.get(&media).unwrap() {
        Media::Movie(movie) => art(
            movie.details.primary_poster_iid,
            movie.details.primary_backdrop_iid,
        ),
        Media::Series(series) => {
            art(
                series.details.primary_poster_iid,
                series.details.primary_backdrop_iid,
            );
            for season in accessor.get_series_seasons(&series.id).unwrap() {
                art(season.details.primary_poster_iid, None);
                for episode in accessor.get_season_episodes(&season.id).unwrap()
                {
                    mark(
                        episode.details.primary_still_iid,
                        ImageSize::thumbnail(),
                        &backdrop,
                    );
                }
            }
        }
        _ => {}
    }
}

/// The movie or series whose artwork the page draws.
fn title(state: &State) -> MediaID {
    use ferrex_player_ui::domains::ui::types::ViewState;
    match state.domains.ui.state.view {
        ViewState::MovieDetail { movie_id } => MediaID::Movie(movie_id),
        ViewState::SeriesDetail { series_id } => MediaID::Series(series_id),
        ViewState::EpisodeDetail { episode_id } => {
            let accessor = &state.domains.ui.state.repo_accessor;
            let Ok(Media::Episode(episode)) =
                accessor.get(&MediaID::Episode(episode_id))
            else {
                panic!("the preset's episode is cached");
            };
            MediaID::Series(episode.series_id)
        }
        _ => panic!("expected a details page"),
    }
}

fn press(action: SpatialAction) -> Step<'static> {
    Step::Message(DomainMessage::Ui(
        UiShellMessage::TenFoot(Message::Input(action)).into(),
    ))
}

/// Operates one page and draws it after each named group of presses, and
/// answers with how far it had scrolled in each picture. Each page is its own
/// test, so the harness renders them side by side.
fn walk(
    scenario: PlayerScenario,
    name: &str,
    art: &str,
    drawn: &[(&str, &[SpatialAction])],
) -> Vec<f32> {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _context = runtime.enter();
    let output = PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR")
            .expect("isolated capture directory"),
    );
    fs::create_dir_all(&output).unwrap();
    let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
    let mut state = scenario.build(&config);
    curated(&state, title(&state), art);
    let mut scrolled = Vec::new();
    for (step, presses) in drawn {
        // A page scrolls only for a window that is in use, which the window
        // manager says and the harness does not.
        let window = iced::window::Id::unique();
        let focused = [
            Step::Message(DomainMessage::Ui(
                UiShellMessage::MainWindowOpened(window).into(),
            )),
            Step::Message(DomainMessage::WindowFocusObserved {
                window,
                focused: true,
            }),
        ];
        // Widgets report their layout when an event reaches them; the window
        // redraws after every message, and here the pointer stands in for that.
        let presses = presses
            .iter()
            .flat_map(|action| [press(*action), Step::Input("move (1900,4)")]);
        state = stage_live(
            state,
            // Artwork is uploaded over the frames after the last press.
            &focused
                .into_iter()
                .chain(presses)
                .chain([Step::Frames(20)])
                .collect::<Vec<_>>(),
            &output.join(format!("{name}-{step}.png")),
            SIZE,
        );
        let detail = &state.domains.ui.state.tenfoot_detail;
        println!(
            "focus {name} {step} scroll={}: {:?}",
            detail.scroll_y,
            detail.focus()
        );
        scrolled.push(detail.scroll_y);
    }
    scrolled
}

const UP: SpatialAction = SpatialAction::Move(SpatialDirection::Up);
const DOWN: SpatialAction = SpatialAction::Move(SpatialDirection::Down);
const LEFT: SpatialAction = SpatialAction::Move(SpatialDirection::Left);
const RIGHT: SpatialAction = SpatialAction::Move(SpatialDirection::Right);
const OK: SpatialAction = SpatialAction::Activate;
const BACK: SpatialAction = SpatialAction::Back;

#[test]
#[ignore = "native renderer and isolated XDG required; no live services"]
fn native_tenfoot_movie_details() {
    walk(
        PlayerScenario::TenFootDetail,
        "movie",
        "arrival",
        &[
            ("open", &[UP]),
            ("more", &[RIGHT, RIGHT, RIGHT, RIGHT, OK]),
            ("sidebar", &[BACK, LEFT, LEFT, LEFT, LEFT, LEFT]),
            ("about", &[RIGHT, DOWN, DOWN, DOWN, DOWN, DOWN]),
        ],
    );
}

#[test]
#[ignore = "native renderer and isolated XDG required; no live services"]
fn native_tenfoot_series_details() {
    let scrolled = walk(
        PlayerScenario::TenFootSeriesDetail,
        "series",
        "stalker",
        &[
            ("open", &[UP]),
            ("season-3", &[DOWN, RIGHT]),
            ("season-options", &[LEFT, OK]),
            ("episodes", &[BACK, DOWN]),
            ("cast", &[DOWN]),
            ("about", &[DOWN]),
        ],
    );
    // The seasons and their episodes share the first screen with the title.
    assert_eq!(scrolled[..4], [0.0; 4]);
    assert!(
        0.0 < scrolled[4] && scrolled[4] < scrolled[5],
        "{scrolled:?}"
    );
}

#[test]
#[ignore = "native renderer and isolated XDG required; no live services"]
fn native_tenfoot_episode_details() {
    walk(
        PlayerScenario::TenFootEpisodeDetail,
        "episode",
        "stalker",
        &[("open", &[UP]), ("siblings", &[DOWN, DOWN])],
    );
}
