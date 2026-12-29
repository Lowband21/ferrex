use super::*;
use crate::domains::ui::{
    messages::UiMessage,
    views::tenfoot::detail::tests::{
        story_details, story_details_with_seasons, story_movie_details,
    },
};
use ferrex_core::{
    api::types::story::{StoryMark, StoryMarkKind},
    player_prelude::{InProgressItem, UserWatchState},
};
use std::{
    io::{Read, Write},
    net::TcpListener,
};

// Exercise the real generation-bound header. Publishing an ordinary content
// receipt by itself should never cause the buttons to appear.
pub(crate) async fn enable(state: &mut State) {
    let receipt = state.content_access.as_ref().unwrap();
    let body = serde_json::to_string(
        &serde_json::json!({"status":"success","data":receipt.snapshot()}),
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let reply = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut buf = [0; 4096];
        let n = stream.read(&mut buf).unwrap();
        assert!(String::from_utf8_lossy(&buf[..n]).contains("content-access"));
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
             X-Ferrex-Story-Tools: 1\r\nConnection: close\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len(),
        )
        .unwrap();
    });
    let client = ferrex_player_api::ApiClient::new(url);
    client
        .set_token(state.companion_api.get_token().await)
        .await;
    client.publish_content_access(Some(receipt.clone()));
    client.verify_content_access("0".repeat(32)).await.unwrap();
    reply.join().unwrap();
    assert!(client.story_tools_supported());
    state.companion_api = client;
    let main = iced::window::Id::unique();
    state
        .windows
        .set(crate::domains::ui::windows::WindowKind::Main, main);
    state.windows.focused = Some(main);
}

fn enter(state: &mut State, media: MediaID) -> Uuid {
    let PlaybackMessage::Ordinary(super::super::Message::Finder(msg)) =
        offer(state, media)
            .expect("visible control")
            .expect("available control")
    else {
        panic!()
    };
    drop(super::super::update(
        state,
        super::super::Message::Finder(msg),
    ));
    state.ordinary_playback.finder.as_ref().expect("picker").id
}

fn open(state: &mut State, media: MediaID) -> Uuid {
    let id = enter(state, media);
    let p = state.ordinary_playback.finder.as_ref().unwrap();
    assert!(p.welcome && p.waiting());
    assert_eq!(p.actions(), [Action::Reveal, Action::Close]);
    assert_eq!(p.selection(), Action::Reveal);
    drop(update(state, Event(Kind::Press(id, Action::Activate))));
    assert!(!state.ordinary_playback.finder.as_ref().unwrap().welcome);
    id
}

fn image() -> iced::widget::image::Handle {
    let mut rgb = vec![0u8; 320 * 180 * 4];
    for y in 0..180 {
        for x in 0..320 {
            let i = (y * 320 + x) * 4;
            let c = if y > 130 {
                [32, 65, 86, 255]
            } else if (123..132).contains(&x) && y > 49 {
                [189, 125, 69, 255]
            } else if y > 95 + x / 8 {
                [48, 85, 96, 255]
            } else {
                [104, 137, 151, 255]
            };
            rgb[i..i + 4].copy_from_slice(&c);
        }
    }
    iced::widget::image::Handle::from_rgba(320, 180, rgb)
}

fn frame(entry: Entry, loc: Location) -> Picture {
    let marks = (0..6)
        .map(|index| StoryMark {
            start_ms: index * 45_000,
            still_ms: index * 45_000 + 1500,
            kind: StoryMarkKind::Dialogue,
        })
        .collect();
    Picture {
        loc,
        map: Arc::new(StoryPlaces {
            file_id: entry.file,
            file_revision: "edition-a".into(),
            duration_ms: 270_000,
            marks,
        }),
        handle: image(),
        near_input: false,
    }
}
fn deliver(p: &mut Picker, loc: Location) {
    let (id, want) = {
        let read = p.pending.as_ref().unwrap();
        (read.id, read.want)
    };
    assert!(
        want == Destination::Here(loc) || want == Destination::Start,
        "{want:?} vs {loc:?}"
    );
    let pic = frame(p.catalog.entries[loc.episode], loc);
    drop(p.read(id, Some(Ok(pic))))
}

#[tokio::test]
async fn story_finder_warms_in_order_without_revealing_or_skipping_any_picture()
{
    let (mut state, movie) = story_movie_details().await;
    enable(&mut state).await;
    let id = enter(&mut state, MediaID::Movie(movie));
    let attempt = state.domains.player.state.playback_attempt;
    let p = state.ordinary_playback.finder.as_mut().unwrap();
    let now = Instant::now();
    let first = Location::start(0);
    for index in 0..=3 {
        deliver(p, Location { index, ..first });
        assert!(p.welcome);
        assert_eq!(p.actions(), [Action::Reveal, Action::Close]);
        assert_eq!(p.picture.as_ref().unwrap().loc, first);
        assert_eq!(p.prepared.len(), index);
    }
    assert!(p.pending.is_none());
    drop(p.press(Action::Play, now));
    assert!(p.committing.is_none());
    drop(p.press(Action::Activate, now));
    assert_eq!(p.selection(), Action::Next);
    for index in [1, 2, 3] {
        drop(p.press(Action::Next, now));
        assert_eq!(p.picture.as_ref().unwrap().loc.index, index);
        assert!(!p.waiting());
    }
    let request = p.pending.as_ref().unwrap().id;
    drop(p.press(Action::Next, now));
    drop(p.press(Action::Next, now));
    assert!(p.waiting());
    assert_eq!(p.pending.as_ref().unwrap().id, request);
    drop(p.press(Action::Focus(false), now));
    assert!(p.waiting());
    assert_eq!(p.selection(), Action::More);
    deliver(p, Location { index: 4, ..first });
    assert_eq!(p.selection(), Action::More);
    for index in [3, 2] {
        drop(p.press(Action::Earlier, now));
        assert!(!p.waiting());
        assert_eq!(p.picture.as_ref().unwrap().loc.index, index);
    }
    drop(p.press(Action::Scrub(500), now));
    assert!(p.scrub.is_none());
    for target in [0, 3, 1] {
        drop(p.press(Action::Scrub(target), now));
        assert_eq!(p.picture.as_ref().unwrap().loc.index, 2);
    }
    drop(p.press(Action::Seek, now));
    assert_eq!(p.picture.as_ref().unwrap().loc.index, 1);
    assert!(!p.waiting());
    drop(p.press(Action::Scrub(5), now));
    drop(p.press(Action::Seek, now));
    assert!(p.waiting());
    deliver(p, Location { index: 5, ..first });
    assert!(p.next().is_none() && p.pending.is_none());
    drop(update(&mut state, Event(Kind::Press(id, Action::Close))));
    assert!(!active(&state));
    assert_eq!(state.domains.player.state.playback_attempt, attempt);
}

#[tokio::test]
async fn story_finder_new_profile_steps_across_episodes_then_moves_inside_the_last_familiar_one()
 {
    let (mut state, _, episodes) = story_details().await;
    let media = MediaID::Episode(episodes[0]);
    assert!(offer(&state, media).is_none());
    enable(&mut state).await;
    let attempt = state.domains.player.state.playback_attempt;
    let id = open(&mut state, media);
    let picker = state.ordinary_playback.finder.as_mut().unwrap();
    assert!(picker.catalog.tour);
    assert_eq!(picker.catalog.entries.len(), 3);
    deliver(picker, Location::tour(0));
    assert!(!picker.actions().contains(&Action::More));
    drop(picker.press(Action::More, Instant::now()));
    assert!(!picker.menu, "no empty menu on the first episode");
    for ep in 1..=2 {
        deliver(picker, Location::tour(ep));
        assert_eq!(
            picker.picture.as_ref().unwrap().loc.episode,
            ep - 1,
            "speculation is invisible"
        );
        drop(picker.press(Action::Next, Instant::now()));
    }
    drop(picker.press(Action::Unknown, Instant::now()));
    assert_eq!(picker.picture.as_ref().unwrap().loc, Location::start(1));
    assert!(!picker.waiting(), "the previous opening is already decoded");
    assert_eq!(picker.entry().unwrap().media, MediaID::Episode(episodes[1]));
    assert!(!picker.review);
    assert!(picker.actions().contains(&Action::Play));
    drop(update(&mut state, Event(Kind::Press(id, Action::Close))));
    assert!(!active(&state));
    assert_eq!(state.domains.player.state.playback_attempt, attempt);
}

#[tokio::test]
async fn story_finder_keeps_the_stop_button_at_the_last_picture() {
    let (mut state, movie) = story_movie_details().await;
    enable(&mut state).await;
    open(&mut state, MediaID::Movie(movie));
    let p = state.ordinary_playback.finder.as_mut().unwrap();
    let start = Location::start(0);
    for index in [4, 5, 3] {
        deliver(p, Location { index, ..start });
    }
    assert_eq!(p.selection(), Action::Next);
    assert!(!p.actions().contains(&Action::Unknown));
    let now = Instant::now();
    drop(p.press(Action::Scan, now));
    assert_eq!(p.selection(), Action::Unknown);
    assert!(!p.actions().contains(&Action::Play));
    drop(p.press(Action::Focus(false), now));
    assert!(p.scanning);
    assert_eq!(p.selection(), Action::Scan);
    drop(p.tick(now + DWELL));
    assert!(p.next().is_none());
    drop(p.tick(now + 3 * DWELL));
    assert_eq!(p.picture.as_ref().unwrap().loc.index, 5);
    assert_eq!(p.selection(), Action::Scan);
    assert_eq!(p.label(Action::Scan, false), "Keep picture");
    drop(p.press(Action::Focus(true), now));
    assert_eq!(p.selection(), Action::Unknown);
    drop(p.press(Action::Play, now));
    assert!(p.committing.is_none());
    drop(p.press(Action::Focus(false), now));
    drop(p.press(Action::Activate, now));
    assert!(!p.scanning && p.committing.is_none());
    assert_eq!(p.picture.as_ref().unwrap().loc.index, 5);
    assert!(!p.actions().contains(&Action::Next));
    assert_ne!(p.selection(), Action::Play);
    drop(p.press(Action::Earlier, now));
    drop(p.press(Action::Scan, now));
    drop(p.tick(now + DWELL));
    drop(p.press(Action::Activate, now));
    assert_eq!(p.picture.as_ref().unwrap().loc.index, 4);
    assert!(p.review && !p.scanning && p.committing.is_none());
}

#[tokio::test]
async fn story_finder_elapsed_time_cannot_skip_a_slow_picture_and_release_never_starts_playback()
 {
    let (mut state, movie) = story_movie_details().await;
    enable(&mut state).await;
    let attempt = state.domains.player.state.playback_attempt;
    let id = open(&mut state, MediaID::Movie(movie));
    let p = state.ordinary_playback.finder.as_mut().unwrap();
    let loc = Location::start(0);
    deliver(p, loc);
    let now = Instant::now();
    drop(p.press(Action::Hold, now));
    assert!(p.waiting());
    drop(p.tick(now + DWELL * 8));
    drop(p.press(Action::Hold, now + DWELL * 9));
    assert_eq!(p.picture.as_ref().unwrap().loc, loc);
    deliver(p, Location { index: 1, ..loc });
    drop(p.tick(p.since + DWELL - Duration::from_millis(1)));
    assert!(!p.waiting());
    deliver(p, Location { index: 2, ..loc });
    drop(p.tick(p.since + DWELL * 30));
    assert_eq!(p.picture.as_ref().unwrap().loc.index, 2);
    let stale = p.pending.as_ref().unwrap().id;
    drop(p.press(Action::Release, now + DWELL * 10));
    assert_eq!(p.picture.as_ref().unwrap().loc.index, 1);
    assert!(p.review && !p.scanning && p.committing.is_none());
    let late = frame(p.catalog.entries[0], Location { index: 3, ..loc });
    drop(update(&mut state, Event(Kind::Read(stale, Some(Ok(late))))));
    let p = state.ordinary_playback.finder.as_ref().unwrap();
    assert_eq!(p.picture.as_ref().unwrap().loc.index, 1);
    assert_eq!(state.domains.player.state.playback_attempt, attempt);
    drop(update(&mut state, Event(Kind::Press(id, Action::Close))));
    assert!(!active(&state));
}

#[tokio::test]
async fn story_finder_excludes_future_episodes_and_stops_on_blur_or_login_change()
 {
    let (mut state, _, episodes) = story_details().await;
    enable(&mut state).await;
    let mut watch = UserWatchState::new();
    watch.completed.insert(episodes[0].0);
    watch.in_progress.insert(
        episodes[1].0,
        InProgressItem {
            ending_file_id: None,
            media_id: episodes[1].0,
            position: 715.125,
            duration: 1800.,
            last_watched: 1,
        },
    );
    state.domains.media.state.user_watch_state = Some(watch);
    let _ = open(&mut state, MediaID::Episode(episodes[1]));
    let p = state.ordinary_playback.finder.as_mut().unwrap();
    assert!(!p.catalog.tour);
    assert_eq!(p.catalog.entries.len(), 2);
    assert_eq!(p.catalog.entries[1].limit, Some(715_125));
    deliver(
        p,
        Location {
            episode: 0,
            index: 5,
            episodes: false,
        },
    );
    assert!(p.next().is_none() && p.later_episode());
    drop(p.press(Action::Scan, Instant::now()));
    assert!(!p.scanning);
    assert_eq!(p.selection(), Action::NextEpisode);
    drop(p.press(Action::Activate, Instant::now()));
    deliver(p, Location::start(1));
    drop(p.press(Action::Scan, Instant::now()));
    assert!(p.scanning);
    state.windows.focused = None;
    synchronize(&mut state);
    assert!(!state.ordinary_playback.finder.as_ref().unwrap().scanning);
    state.companion_api.set_token(None).await;
    synchronize(&mut state);
    assert!(!active(&state));
}

#[tokio::test]
async fn story_finder_first_picture_and_failed_picture_have_a_way_back() {
    let (mut state, movie) = story_movie_details().await;
    enable(&mut state).await;
    let id = open(&mut state, MediaID::Movie(movie));
    let picker = state.ordinary_playback.finder.as_mut().unwrap();
    let first = picker.pending.as_ref().unwrap().id;
    drop(picker.read(first, Some(Err(Fault::Map))));
    assert_eq!(picker.actions(), vec![Action::Retry, Action::Close]);
    drop(picker.press(Action::Retry, Instant::now()));
    deliver(picker, Location::start(0));
    drop(picker.press(Action::Unknown, Instant::now()));
    assert_eq!(picker.picture.as_ref().unwrap().loc, Location::start(0));
    assert_eq!(picker.selection(), Action::Play);
    drop(picker.press(Action::Next, Instant::now()));
    let next = picker.pending.as_ref().unwrap().id;
    drop(picker.read(next, Some(Err(Fault::Still))));
    assert_eq!(picker.selection(), Action::Retry);
    assert!(!picker.actions().contains(&Action::Play));
    drop(update(&mut state, Event(Kind::Press(id, Action::Close))));
    assert!(!active(&state));
}

#[tokio::test]
async fn story_finder_commits_only_an_explicit_verified_start_on_the_ordinary_clock()
 {
    use futures::StreamExt;
    let (mut state, movie) = story_movie_details().await;
    enable(&mut state).await;
    let media = MediaID::Movie(movie);
    let id = open(&mut state, media);
    let picker = state.ordinary_playback.finder.as_mut().unwrap();
    deliver(
        picker,
        Location {
            index: 3,
            ..Location::start(0)
        },
    );
    let before = state.domains.player.state.playback_attempt;
    drop(update(&mut state, Event(Kind::Press(id, Action::Play))));
    let commit = state
        .ordinary_playback
        .finder
        .as_ref()
        .unwrap()
        .committing
        .unwrap();
    drop(update(
        &mut state,
        Event(Kind::Ready(Uuid::new_v4(), Ok(()))),
    ));
    assert_eq!(state.domains.player.state.playback_attempt, before);
    let result = update(&mut state, Event(Kind::Ready(commit, Ok(()))));
    let mut stream = iced_runtime::task::into_stream(result.task).unwrap();
    while let Some(msg) = stream.next().await {
        if let iced_runtime::Action::Output(DomainMessage::Ui(
            UiMessage::Playback(PlaybackMessage::Ordinary(
                super::super::Message::Start(start),
            )),
        )) = msg
        {
            assert_eq!(start.media.media_id, media);
            assert_eq!(start.position, Some(135.));
            assert!(
                !start.start_paused
                    && !start.replay
                    && start.catch_up.is_none()
            );
            assert!(!active(&state));
            return;
        }
    }
    panic!("missing verified ordinary start")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires a headless WGPU slot"]
async fn story_finder_layout_and_pointer_actions() {
    use crate::domains::ui::theme::MediaServerTheme;
    use iced::{
        Color, Size,
        advanced::{renderer::Headless, widget::Operation},
    };
    use iced_test::{
        Selector,
        core::{clipboard, mouse},
        runtime::{UserInterface, user_interface},
    };
    {
        let mut fonts =
            iced_wgpu::graphics::text::font_system().write().unwrap();
        fonts.load_font(
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../design/assets/fonts/Inter.ttf"
            ))
            .as_slice()
            .into(),
        );
        fonts.load_font(lucide_icons::lucide_font_bytes().into());
    }
    let mut renderer = <iced::Renderer as Headless>::new(
        iced::Font::with_name("Inter"),
        iced::Pixels(16.),
        None,
    )
    .await
    .unwrap();
    let (mut state, _, episodes) =
        story_details_with_seasons(&[1, 2, 4, 5], 3).await;
    enable(&mut state).await;
    let id = open(&mut state, MediaID::Episode(episodes[0]));
    let p = state.ordinary_playback.finder.as_mut().unwrap();
    let catalog = p.catalog.clone();
    let entry = catalog.entries[1];
    let mut stop_target = None::<iced::Point>;
    for (name, x, y, couch) in [
        ("find-welcome", 1280, 720, false),
        ("find-welcome-couch", 1920, 1080, true),
        ("find-welcome-small", 480, 330, false),
        ("find", 1280, 720, false),
        ("find-compact", 640, 360, false),
        ("find-small", 480, 330, false),
        ("find-couch", 1920, 1080, true),
        ("find-review", 1280, 720, true),
        ("find-first", 1280, 720, false),
        ("find-menu", 640, 360, false),
        ("find-scan", 1280, 720, false),
        ("find-scan-end", 1280, 720, false),
        ("find-failure", 640, 360, false),
        ("find-start-failure", 640, 360, false),
        ("find-start", 1280, 720, false),
        ("find-end", 1280, 720, false),
        ("find-episode-end", 1280, 720, false),
        ("find-menu-small", 480, 330, false),
        ("find-review-small", 480, 330, false),
        ("find-scan-small", 480, 330, false),
        ("find-phone", 375, 640, false),
        ("find-menu-seasons", 1280, 720, false),
        ("find-menu-seasons-small", 375, 640, false),
    ] {
        p.catalog = catalog.clone();
        p.offer.origin = catalog.entries[2];
        p.catalog.tour = name == "find-first"
            || name == "find-welcome-small"
            || name.starts_with("find-menu-seasons");
        if !p.catalog.tour {
            p.offer.origin.limit = Some(1_160_000);
            p.catalog.first = 1;
            p.catalog.entries =
                Arc::from([catalog.entries[0], entry, p.offer.origin]);
        }
        let index = match name {
            "find-start" => 0,
            "find-end" | "find-scan-end" | "find-episode-end" => 5,
            _ => 3,
        };
        let mut pic = frame(
            entry,
            Location {
                episode: 1,
                index,
                episodes: false,
            },
        );
        pic.near_input = name == "find";
        if name == "find-end" {
            // The very last mark before Resume. No more episodes or
            // moments. Pressing the old Next target must be inert.
            p.offer.origin.limit = Some(245_000);
            Arc::make_mut(&mut p.catalog.entries)[2] = p.offer.origin;
            pic = frame(
                p.offer.origin,
                Location {
                    index,
                    ..Location::start(2)
                },
            );
        }
        if name == "find-first" || name.starts_with("find-menu-seasons") {
            let i = if name == "find-first" { 1 } else { 6 };
            pic = frame(p.catalog.entries[i], Location::tour(i));
            p.offer.origin.limit = None;
        }
        drop(p.display(pic));
        p.welcome = name.starts_with("find-welcome");
        p.review = name.starts_with("find-review");
        p.menu = name.starts_with("find-menu");
        p.scanning = name.starts_with("find-scan");
        if name == "find-failure" {
            p.failed = Some((Destination::Start, Fault::Still));
            assert_eq!(p.label(Action::Retry, true), "Try again");
        } else if name == "find-start-failure" {
            p.failed = Some((Destination::Start, Fault::Play));
            assert_eq!(p.label(Action::Retry, true), "Retry playback");
        }
        let size = Size::new(x as f32, y as f32);
        let mut ui = UserInterface::build(
            p.surface(size, couch),
            size,
            user_interface::Cache::default(),
            &mut renderer,
        );
        let mut frame = Vec::new();
        for _ in 0..3 {
            ui.update(
                &[iced::Event::Window(iced::window::Event::RedrawRequested(
                    Instant::now(),
                ))],
                mouse::Cursor::Unavailable,
                &mut renderer,
                &mut clipboard::Null,
                &mut vec![],
            );
            ui.draw(
                &mut renderer,
                &MediaServerTheme::theme(),
                &iced::advanced::renderer::Style {
                    text_color: Color::WHITE,
                },
                mouse::Cursor::Unavailable,
            );
            frame = <iced::Renderer as Headless>::screenshot(
                &mut renderer,
                Size::new(x, y),
                1.,
                Color::BLACK,
            );
        }
        if let Some(dir) = std::env::var_os("FERREX_STORY_SHOTS") {
            let path = std::path::Path::new(&dir).join(format!("{name}.png"));
            ::image::save_buffer_with_format(
                path,
                &frame,
                x,
                y,
                ::image::ColorType::Rgba8,
                ::image::ImageFormat::Png,
            )
            .unwrap();
        }
        let mut targets = p.actions();
        if matches!(name, "find-end" | "find-episode-end") {
            let mut hint = Selector::find(
                "Tab   Choose      ·      Enter   Select      ·      Esc   Cancel",
            );
            ui.operate(
                &mut renderer,
                &mut iced::advanced::widget::operation::black_box(&mut hint),
            );
            assert!(matches!(
                hint.finish(),
                iced::advanced::widget::operation::Outcome::Some(Some(_))
            ));
        }
        if name == "find-end" {
            assert!(!targets.contains(&Action::Next));
            assert!(!targets.contains(&Action::NextEpisode));
            targets.push(Action::Next);
        }
        for a in targets {
            let label = p.label(a, view::Layout::new(size, couch).short);
            let mut find = Selector::find(label);
            ui.operate(
                &mut renderer,
                &mut iced::advanced::widget::operation::black_box(&mut find),
            );
            let iced::advanced::widget::operation::Outcome::Some(Some(target)) =
                find.finish()
            else {
                panic!("{name}: missing {label}")
            };
            let bounds = target.bounds();
            let shown = target
                .visible_bounds()
                .unwrap_or_else(|| panic!("{name}: hidden {label}"));
            assert!(
                bounds.width > 0.
                    && bounds.height > 0.
                    && (bounds.width - shown.width).abs() < 0.5
                    && (bounds.height - shown.height).abs() < 0.5
                    && bounds.x >= 0.
                    && bounds.y >= 0.
                    && bounds.x + bounds.width <= size.width + 0.1
                    && bounds.y + bounds.height <= size.height + 0.1,
                "{name}: clipped {label} {bounds:?} {shown:?}"
            );
            let mut position = shown.center();
            if matches!(a, Action::Next | Action::Unknown | Action::Play)
                && x == 1280
                && !couch
            {
                if a == Action::Play {
                    assert!(
                        bounds.x > size.width / 2. + 36.,
                        "{name} overlaps the step or stop target"
                    );
                } else {
                    // Labels skip the trailing chevron, so use the centre
                    // of the window when checking the actual click below.
                    assert!(
                        (position.x - size.width / 2.).abs() < 15.,
                        "{name} shifted {a:?}"
                    );
                    position.x = size.width / 2.;
                }
            }
            if a == Action::Unknown && x == 1280 && !couch {
                assert!(
                    (position.x - size.width / 2.).abs() < 1.,
                    "{name} needs a centred stop button"
                );
                let previous = *stop_target.get_or_insert(position);
                assert!(
                    position.distance(previous) < 1.0,
                    "{name} moved the stop button from {previous:?} to {position:?}"
                );
            }
            let mut messages = vec![];
            for ev in [
                mouse::Event::CursorMoved { position },
                mouse::Event::ButtonPressed(mouse::Button::Left),
                mouse::Event::ButtonReleased(mouse::Button::Left),
            ] {
                ui.update(
                    &[iced::Event::Mouse(ev)],
                    mouse::Cursor::Available(position),
                    &mut renderer,
                    &mut clipboard::Null,
                    &mut messages,
                );
            }
            if name == "find-end" && a == Action::Next {
                assert!(messages.is_empty(), "Next activated at the end");
                continue;
            }
            let [
                DomainMessage::Ui(UiMessage::Playback(
                    PlaybackMessage::Ordinary(super::super::Message::Finder(
                        msg,
                    )),
                )),
            ] = messages.as_slice()
            else {
                panic!("{name}: missing or extra press for {label}");
            };
            assert!(
                matches!(msg.0, Kind::Press(source, action) if action == a && source == id),
                "{name}: wrong press for {label}"
            );
        }
    }
}

#[tokio::test]
async fn story_finder_a_stray_watched_flag_does_not_strand_the_viewer_on_the_pilot()
 {
    let (mut state, _, episodes) = story_details().await;
    enable(&mut state).await;
    let mut watch = UserWatchState::new();
    watch.completed.insert(episodes[2].0);
    state.domains.media.state.user_watch_state = Some(watch);
    open(&mut state, MediaID::Episode(episodes[0]));
    let p = state.ordinary_playback.finder.as_ref().unwrap();
    assert_eq!(p.catalog.entries.len(), 3);
    assert!(p.catalog.tour);
}

#[tokio::test]
async fn story_finder_rechecks_the_episode_before_showing_a_prepared_opening() {
    let (mut state, _, episodes) = story_details().await;
    enable(&mut state).await;
    let id = open(&mut state, MediaID::Episode(episodes[0]));
    let p = state.ordinary_playback.finder.as_mut().unwrap();
    deliver(p, Location::tour(0));
    // The cached opening and the search's catalogue agree with each
    // other, but the live repository now points to a different file.
    Arc::make_mut(&mut p.catalog.entries)[1].file = Uuid::new_v4();
    deliver(p, Location::tour(1));
    assert_eq!(p.prepared.len(), 1);
    drop(update(&mut state, Event(Kind::Press(id, Action::Next))));
    let p = state.ordinary_playback.finder.as_ref().unwrap();
    assert!(p.picture.is_none() && p.prepared.is_empty());
    assert!(p.pending.is_none());
    assert!(matches!(p.failed, Some((_, Fault::Changed))));
    assert_eq!(p.actions(), vec![Action::Close]);
}

#[tokio::test]
async fn story_finder_revocation_during_a_speculative_read_drops_the_visible_image()
 {
    let (mut state, movie) = story_movie_details().await;
    enable(&mut state).await;
    open(&mut state, MediaID::Movie(movie));
    let p = state.ordinary_playback.finder.as_mut().unwrap();
    deliver(p, Location::start(0));
    let id = p.pending.as_ref().unwrap().id;
    assert!(!p.waiting());
    drop(p.read(id, Some(Err(Fault::Access))));
    assert!(p.picture.is_none() && p.prepared.is_empty());
    assert_eq!(p.actions(), vec![Action::Close]);
    drop(p.press(Action::Play, Instant::now()));
    assert!(p.committing.is_none());
}

#[tokio::test]
async fn story_finder_can_go_back_to_the_saved_episode_after_ordinary_admission()
 {
    use crate::domains::ui::playback_ui::ordinary::{self, Message};
    use futures::StreamExt;

    async fn started(task: Task<DomainMessage>) -> ordinary::Start {
        let mut stream = iced_runtime::task::into_stream(task).unwrap();
        while let Some(msg) = stream.next().await {
            if let iced_runtime::Action::Output(DomainMessage::Ui(
                UiMessage::Playback(PlaybackMessage::Ordinary(Message::Start(
                    start,
                ))),
            )) = msg
            {
                return start;
            }
        }
        panic!("missing ordinary handoff")
    }

    let (mut state, _, episodes) = story_details().await;
    enable(&mut state).await;
    let mut watch = UserWatchState::new();
    watch.completed.insert(episodes[0].0);
    watch.in_progress.insert(
        episodes[1].0,
        InProgressItem {
            ending_file_id: None,
            media_id: episodes[1].0,
            position: 715.125,
            duration: 1800.,
            last_watched: 1,
        },
    );
    state.domains.media.state.user_watch_state = Some(watch);
    let target = MediaID::Episode(episodes[1]);
    let id = open(&mut state, target);
    let picker = state.ordinary_playback.finder.as_mut().unwrap();
    deliver(
        picker,
        Location {
            index: 3,
            ..Location::start(0)
        },
    );
    drop(update(&mut state, Event(Kind::Press(id, Action::Play))));
    let commit = state
        .ordinary_playback
        .finder
        .as_ref()
        .unwrap()
        .committing
        .unwrap();
    let task = update(&mut state, Event(Kind::Ready(commit, Ok(())))).task;
    let start = started(task).await;
    assert_eq!(start.media.media_id, MediaID::Episode(episodes[0]));
    assert_eq!(start.position, Some(135.));
    let reserved = state
        .ordinary_playback
        .restore
        .as_ref()
        .expect("return point on exact lookup");
    assert_eq!(reserved.attempt, start.attempt);
    assert!(!reserved.installed);
    assert_eq!(reserved.origin.limit, Some(715_125));
    assert_eq!(reserved.destination.file, start.media.id);
    assert!(restore_label(&state).is_none());
    drop(ordinary::update(&mut state, Message::Start(start)));
    if let Some(begin) = &state.ordinary_playback.begin {
        let command = begin.request.command_id;
        drop(ordinary::update(
            &mut state,
            Message::Ready(command, Ok(None)),
        ));
    }
    assert_eq!(
        state.domains.player.state.pending_resume_position,
        Some(135.)
    );
    let saved = state
        .ordinary_playback
        .restore
        .as_ref()
        .expect("return point after installation");
    assert!(saved.installed);
    assert_eq!(saved.attempt, state.domains.player.state.playback_attempt);
    assert!(saved.access.current(&state) && saved.origin.current(&state));
    assert_eq!(
        state.domains.player.state.current_media_id,
        Some(saved.destination.media)
    );
    assert_eq!(
        state
            .domains
            .player
            .state
            .current_media
            .as_ref()
            .unwrap()
            .id,
        saved.destination.file
    );
    assert_eq!(
        restore_label(&state),
        Some(format!("Restore {}", saved.origin.at(715_125)))
    );
    assert!(restore_label(&state).unwrap().ends_with("11:55"));
    let original = started(restore(&mut state)).await;
    assert_eq!(original.media.media_id, target);
    assert_eq!(original.position, Some(715.125));
    assert!(!original.replay && !original.start_paused);
    assert!(restore_label(&state).is_none());
    assert!(state.ordinary_playback.restore.is_none());
}

#[tokio::test]
async fn story_finder_review_and_start_elsewhere_keep_the_picture_until_a_choice()
 {
    let (mut state, _, episodes) = story_details().await;
    enable(&mut state).await;
    open(&mut state, MediaID::Episode(episodes[0]));
    let p = state.ordinary_playback.finder.as_mut().unwrap();
    let now = Instant::now();
    deliver(p, Location::tour(0));
    deliver(p, Location::tour(1));
    drop(p.press(Action::Next, now));
    drop(p.press(Action::Episode, now));
    let start = Location::start(1);
    assert!(!p.waiting());
    assert_eq!(p.picture.as_ref().unwrap().loc, start);
    deliver(p, Location { index: 1, ..start });
    drop(p.press(Action::Next, now));
    drop(p.press(Action::Unknown, now));
    assert_eq!(p.selection(), Action::Play);
    assert!(p.actions().contains(&Action::Explore));
    drop(p.press(Action::Explore, now));
    assert!(!p.review);
    assert_eq!(p.picture.as_ref().unwrap().loc, start);
    drop(p.press(Action::More, now));
    assert_eq!(p.selection(), Action::PreviousEpisode);
    drop(p.press(Action::Hold, now));
    drop(p.press(Action::Release, now + DWELL));
    assert_eq!(p.selection(), Action::First);
    drop(p.press(Action::Next, now));
    assert_eq!(p.selection(), Action::NextEpisode);
    assert!(p.menu && p.held.is_none() && p.committing.is_none());
    assert_eq!(p.picture.as_ref().unwrap().loc, start);
    drop(p.press(Action::More, now));
    assert!(!p.menu);
    assert_eq!(p.picture.as_ref().unwrap().loc, start);
}

/// Called by the native playback trial. Use the same anchor, map, still,
/// bounded decoder and image handle as the title page, with real responses.
pub(crate) async fn first_visit_picture(
    connection: StoryConnection,
    media: MediaID,
    file: Uuid,
    limit: u64,
) -> StoryPoint {
    let entry = Entry {
        media,
        file,
        episode: Some((1, 2)),
        limit: Some(limit),
    };
    let result = picture::fetch(
        connection,
        Catalog::one(entry),
        entry,
        Destination::Start,
        None,
    )
    .await
    .expect("first picture");
    assert!(!result.near_input);
    assert_eq!(result.loc, Location::start(0));
    assert_eq!(result.map.file_id, file);
    assert!(result.map.marks[0].still_ms < limit);
    result.point()
}

#[tokio::test]
async fn story_finder_never_attaches_a_return_to_an_unrelated_play_of_the_same_file()
 {
    let (mut state, movie) = story_movie_details().await;
    enable(&mut state).await;
    let media = MediaID::Movie(movie);
    open(&mut state, media);
    let picker = state.ordinary_playback.finder.take().unwrap();
    let mut origin = picker.offer.origin;
    origin.limit = Some(35_000);
    let from = state.domains.player.state.playback_attempt;
    state.ordinary_playback.restore = Some(Restore {
        origin,
        destination: origin,
        attempt: from,
        installed: false,
        access: picker.offer.access.clone(),
    });
    let file = origin.file;
    state.domains.player.state.begin_playback_attempt();
    advance_admission(&mut state, from, media, Uuid::new_v4(), true);
    assert!(!state.ordinary_playback.restore.as_ref().unwrap().installed);
    let other = state.domains.player.state.playback_attempt;
    advance_admission(&mut state, other, media, file, true);
    assert!(!state.ordinary_playback.restore.as_ref().unwrap().installed);
    synchronize(&mut state);
    assert!(state.ordinary_playback.restore.is_none());
}

#[tokio::test]
async fn story_finder_can_skip_known_seasons_without_skipping_the_first_available_opening()
 {
    let (mut state, _, episodes) =
        story_details_with_seasons(&[1, 2, 4], 2).await;
    enable(&mut state).await;
    open(&mut state, MediaID::Episode(episodes[0]));
    let p = state.ordinary_playback.finder.as_mut().unwrap();
    assert!(p.catalog.tour);
    deliver(p, Location::tour(0));
    let now = Instant::now();
    for (action, index, season) in [
        (Action::NextSeason, 2, 2),
        (Action::NextSeason, 4, 4),
        (Action::PreviousSeason, 2, 2),
        (Action::PreviousSeason, 0, 1),
    ] {
        assert!(p.actions().contains(&Action::More));
        drop(p.press(Action::More, now));
        assert!(p.actions().contains(&action));
        assert!(!p.actions().contains(&Action::Play));
        drop(p.press(action, now));
        if p.waiting() {
            deliver(p, Location::tour(index))
        }
        assert_eq!(p.picture.as_ref().unwrap().loc, Location::tour(index));
        assert_eq!(p.entry().unwrap().episode, Some((season, 1)));
        assert!(!p.menu && !p.scanning && p.committing.is_none());
        if season == 4 {
            assert!(
                !p.other_starts(Location::tour(index))
                    .iter()
                    .any(|(a, _)| *a == Action::NextSeason)
            )
        }
    }
}
