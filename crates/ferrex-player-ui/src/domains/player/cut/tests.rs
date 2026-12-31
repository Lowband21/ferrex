use super::*;
use ferrex_player_playback::contract::EventSequence;

#[cfg(feature = "mpv")]
mod native;

async fn film() -> (State, Ending) {
    let (state, _, _) = super::super::story::tests::fixture().await;
    let now = Instant::now();
    let key = Key::current(&state).unwrap();
    let authority = ContentTaskAuthority::capture(&state).unwrap();
    let mut end = Ending::new(&state, key, authority, vec![], true, now);
    end.previous.name = "The Far Shore".into();
    (state, end)
}

fn add_pictures(end: &mut Ending) {
    for (i, seconds) in [2, 27, 31].into_iter().enumerate() {
        let color = [30 + 50 * i as u8, 141, 177, 255];
        end.previous.pictures.push(Moment::for_test(
            Handle::from_rgba(64, 36, color.repeat(64 * 36)),
            seconds,
        ));
    }
    end.selected = 2;
}

fn episodes(end: &mut Ending) {
    end.previous.key.media = MediaID::Episode(EpisodeID(Uuid::from_u128(21)));
    end.previous.episode = Some(Number {
        season: 1,
        episode: 3,
    });
    end.previous.name = "The Crossing".into();
    end.previous.series = Some("Signal Grove".into());
    end.next = Some(Next {
        id: EpisodeID(Uuid::from_u128(24)),
        number: Some(Number {
            season: 1,
            episode: 4,
        }),
        rollover: false,
    });
    end.focus = Action::Forward;
}

#[tokio::test]
async fn ticket_order_can_stop_at_a_new_season_and_retry_never_starts_it() {
    use ferrex_core::api::types::catalog::EpisodeSequence;
    use ferrex_player_playback::contract::PlaybackSource;
    let (mut state, _, _, episodes) =
        crate::domains::ui::views::tenfoot::detail::tests::series_detail_state(
            2, 3, 0, false,
        )
        .await;
    state.domains.ui.state.view = ViewState::Player;
    state.domains.settings.playback.auto_play_next = true;
    let current = episodes[0];
    let following = episodes[3];
    state.domains.player.state.current_media_id =
        Some(MediaID::Episode(current));
    let ticket =
        |state: &mut State, order: Vec<Uuid>, stop_after: Vec<Uuid>| {
            let sequence = EpisodeSequence {
                markers: vec![],
                dialogue: None,
                episodes: order,
                stop_after,
            };
            let source = PlaybackSource::new(
                "http://127.0.0.1:9/fixture".parse().unwrap(),
            );
            state.domains.player.state.set_playback_source(
                source.with_episode_sequence(Some(sequence)),
            );
        };
    let now = Instant::now();
    let ending = |state: &State| {
        Ending::new(
            state,
            Key::current(state).unwrap(),
            ContentTaskAuthority::capture(state).unwrap(),
            vec![],
            false,
            now,
        )
    };
    // The profile names a different episode than the next one in the library.
    ticket(&mut state, vec![current.0, following.0], vec![current.0]);
    let mut end = ending(&state);
    drop(end.resolve(&mut state, now));
    assert_eq!((end.phase, end.focus), (Phase::Choices, Action::Forward));
    let next = end.next.as_ref().unwrap();
    assert_eq!(next.id, following);
    assert_eq!(next.card(), "Season 2 · Episode 1");
    assert_eq!(next.spoken(), "S2 E1");
    assert!(state.domains.settings.playback.auto_play_next);

    for separate in [vec![], vec![following.0]] {
        ticket(&mut state, separate, vec![]);
        let mut end = ending(&state);
        drop(end.resolve(&mut state, now));
        assert!(end.single() && end.last.is_none());
        assert_eq!(end.focus, Action::Done);
    }
    for incomplete in
        [vec![current.0, Uuid::new_v4()], vec![current.0, current.0]]
    {
        ticket(&mut state, incomplete, vec![]);
        let mut end = ending(&state);
        assert!(end.auto);
        drop(end.resolve(&mut state, now));
        assert_eq!(end.phase, Phase::Checking);
        let later = now + series::END_WAIT;
        drop(end.advance(&mut state, later));
        assert!(end.unknown && !end.single());
        assert_eq!((end.phase, end.focus), (Phase::Choices, Action::Forward));
        end.previous.file = Some(Uuid::new_v4());
        drop(end.act(&mut state, Action::Activate, later));
        assert_eq!(end.phase, Phase::Checking);
        let abandoned = end.refresh.expect("retry the file's order");
        let revised = || {
            Some(std::sync::Arc::new(EpisodeSequence {
                markers: vec![],
                dialogue: None,
                episodes: vec![current.0, following.0],
                stop_after: vec![],
            }))
        };
        drop(end.act(&mut state, Action::Stay, later));
        end.refreshed(abandoned, revised());
        assert_eq!(end.phase, Phase::Choices);
        assert!(end.next.is_none() && end.revised_order.is_none());
        drop(end.act(&mut state, Action::Activate, later));
        let request = end.refresh.unwrap();
        assert_ne!(abandoned, request);
        end.refreshed(abandoned, revised());
        assert_eq!(end.refresh, Some(request));
        end.refreshed(request, revised());
        drop(end.advance(&mut state, later + BLACK));
        assert_eq!(end.next.as_ref().unwrap().id, following);
        assert_eq!((end.phase, end.focus), (Phase::Choices, Action::Forward));
        assert_eq!(Key::current(&state), Some(end.previous.key));
    }
    ticket(&mut state, vec![following.0, current.0], vec![]);
    let mut end = ending(&state);
    drop(end.resolve(&mut state, now));
    assert!(end.single());
    assert_eq!(end.last, Some("Caught up"));
    assert_eq!(end.focus, Action::Done);
}

#[tokio::test]
async fn film_leaves_black_and_no_picture_until_chosen_then_returns_to_the_shot()
 {
    let (mut state, mut end) = film().await;
    add_pictures(&mut end);
    let now = end.since;
    drop(end.resolve(&mut state, now));
    assert_eq!(end.reveal, now + QUIET);
    // Nothing under black is a live default action.
    drop(end.act(&mut state, Action::Activate, now + BLACK));
    assert!(!end.closed);
    let seen = now + QUIET;
    drop(end.act(&mut state, Action::Left, seen));
    assert_eq!(end.phase, Phase::Looking);
    assert_eq!(end.focus, Action::Replay);
    drop(end.act(&mut state, Action::Left, seen));
    assert_eq!(end.picture().unwrap().start.as_secs(), 27);
    drop(end.act(&mut state, Action::Activate, seen));
    let Some(Clip::Preparing(token)) = end.clip else {
        panic!("replay was not requested");
    };
    drop(end.act(&mut state, Action::Back, seen));
    assert_eq!(end.phase, Phase::Looking);
    assert_eq!(end.selected, 1);
    assert!(end.clip.is_none());
    end.prepared(&mut state, token, None, seen);
    assert!(end.error.is_none(), "an abandoned read stole focus");
    drop(end.act(&mut state, Action::Back, seen));
    assert_eq!((end.phase, end.focus), (Phase::Choices, Action::Done));
    assert!(end.asleep(seen + Duration::from_secs(9)));
    drop(end.act(&mut state, Action::Activate, seen + Duration::from_secs(10)));
    assert!(!end.closed);
    assert!(!end.asleep(seen + Duration::from_secs(11)));
}

#[tokio::test]
async fn a_scene_preview_temporarily_owns_the_linked_episode_controls() {
    use crate::common::focus::{SpatialAction, SpatialDirection};
    let (mut state, mut end) = film().await;
    episodes(&mut end);
    let p = &mut state.domains.player.state;
    p.current_media_id = Some(MediaID::Episode(end.next.as_ref().unwrap().id));
    let s = p.test_snapshot.as_mut().unwrap();
    s.position = Duration::from_secs(1);
    s.state = PlaybackState::Paused;
    end.phase = Phase::Opening;
    let now = Instant::now();
    drop(end.advance(&mut state, now));
    assert_eq!(end.phase, Phase::Linked);
    let scope = end.id;
    state.cut.end = Some(Box::new(end));
    assert!(can_cross(&state));
    let left = SpatialAction::Move(SpatialDirection::Left);
    let p = &mut state.domains.player.state;
    p.controls = true;
    p.cues.replaying = true;
    state.cut.action_focus = Some(Action::Return);
    drop(synchronize(&mut state));
    assert!(!can_cross(&state));
    assert!(!controls_focused(&state));
    assert!(controls_row(&state, iced::Size::new(900., 500.)).is_none());
    assert!(spatial(&state, left).is_none());
    // A queued press from just before the scene opened is also fenced.
    let press = || Message {
        scope,
        event: Event::Act(Action::Return),
    };
    drop(update(&mut state, press()));
    assert!(!modal(&state));
    let mut back = DomainMessage::Player(PlayerMessage::NavigateBack);
    local_input(&state, &mut back);
    assert!(matches!(
        back,
        DomainMessage::Player(PlayerMessage::NavigateBack)
    ));
    state.domains.player.state.cues.replaying = false;
    assert!(can_cross(&state));
    drop(update(&mut state, press()));
    assert!(modal(&state));
    assert_eq!(state.cut.end.as_ref().unwrap().phase, Phase::Freezing);
}

#[tokio::test]
async fn the_successor_is_held_only_after_a_real_pause_and_does_not_move_when_browsing()
 {
    let (mut state, mut end) = film().await;
    add_pictures(&mut end);
    episodes(&mut end);
    let p = &mut state.domains.player.state;
    p.current_media_id = Some(MediaID::Episode(end.next.as_ref().unwrap().id));
    p.playback_generation = p.playback_generation.next().unwrap();
    let s = p.test_snapshot.as_mut().unwrap();
    s.generation = p.playback_generation;
    s.position = Duration::from_millis(2950);
    s.state = PlaybackState::Playing;
    end.phase = Phase::Opening;
    let now = Instant::now();
    drop(end.advance(&mut state, now));
    assert_eq!(end.phase, Phase::Linked);
    let next = Key::current(&state).unwrap();
    state.cut.end = Some(Box::new(end));
    state.domains.player.state.controls = false;
    assert!(can_cross(&state));
    // A transport command from a slider, fine shortcut or another renderer
    // must never be reinterpreted as a step across the end.
    let mut seek = DomainMessage::Player(PlayerMessage::SeekRelative(-10.));
    local_input(&state, &mut seek);
    assert!(matches!(
        seek,
        DomainMessage::Player(PlayerMessage::SeekRelative(-10.))
    ));
    use crate::common::focus::{SpatialAction, SpatialDirection};
    let left = SpatialAction::Move(SpatialDirection::Left);
    assert!(spatial(&state, left).is_some());
    state
        .domains
        .player
        .state
        .test_snapshot
        .as_mut()
        .unwrap()
        .position = Duration::from_millis(3001);
    assert!(!can_cross(&state));
    assert!(spatial(&state, left).is_none());
    state
        .domains
        .player
        .state
        .test_snapshot
        .as_mut()
        .unwrap()
        .position = Duration::from_millis(2950);
    let mut end = *state.cut.end.take().unwrap();
    drop(end.act(&mut state, Action::Return, now));
    drop(end.advance(&mut state, now));
    assert!(end.frozen.is_none());
    assert_eq!(end.phase, Phase::Freezing);
    let s = state.domains.player.state.test_snapshot.as_mut().unwrap();
    s.state = PlaybackState::Paused;
    s.position = Duration::from_millis(3100);
    s.last_position_sequence = Some(EventSequence::new(45));
    drop(end.advance(&mut state, now));
    assert_eq!(end.phase, Phase::Held);
    let acted = [Action::Left, Action::Left, Action::Right, Action::Right];
    for action in acted {
        drop(end.act(&mut state, action, now));
    }
    assert_eq!(end.focus, Action::Forward);
    assert_eq!(end.frozen.as_ref().unwrap().at.as_millis(), 3100);
    assert!(end.frozen.as_ref().unwrap().image.is_none());
    drop(end.act(&mut state, Action::Activate, now));
    assert_eq!(end.phase, Phase::Linked);
    assert_eq!(Key::current(&state), Some(next));
    assert_eq!(
        state
            .domains
            .player
            .state
            .playback_snapshot()
            .unwrap()
            .position
            .as_millis(),
        3100
    );
    assert!(state.domains.player.state.ordinary_observations.is_empty());
}

#[tokio::test]
async fn stay_cancels_the_pending_start_and_an_old_activation_has_no_authority()
{
    let (mut state, mut end) = film().await;
    episodes(&mut end);
    add_pictures(&mut end);
    state.domains.player.state.current_media_id = Some(end.previous.key.media);
    let before = state.domains.player.state.playback_attempt;
    let old = end.id;
    let now = Instant::now();
    end.phase = Phase::Opening;
    end.focus = Action::Stay;
    end.reveal = now + BLACK;
    drop(end.act(&mut state, Action::Left, now));
    assert!(!end.auto);
    assert_eq!(end.phase, Phase::Choices);
    assert_eq!(end.focus, Action::Replay);
    assert_ne!(before, state.domains.player.state.playback_attempt);
    let next = MediaID::Episode(end.next.as_ref().unwrap().id);
    let result = playback_ui::update_playback_ui(
        &mut state,
        PlaybackMessage::ContinueMedia {
            media_id: next,
            attempt: before,
        },
    );
    assert!(result.events.is_empty());
    // A batch of empty tasks can still have a stream. No accepted start
    // or other action may come out of it.
    if let Some(mut stream) = iced_runtime::task::into_stream(result.task) {
        use futures::StreamExt;
        assert!(stream.next().await.is_none());
    }
    assert!(state.domains.player.state.current_media_id.is_none());
    end.id = Uuid::new_v4();
    state.cut.end = Some(Box::new(end));
    drop(update(
        &mut state,
        Message {
            scope: old,
            event: Event::Act(Action::Done),
        },
    ));
    assert!(modal(&state));
    state.is_authenticated = false;
    drop(synchronize(&mut state));
    assert!(!modal(&state) && state.cut.watch.is_none());
}

// Both shortcuts fade. The route through the actual player controls must
// still work even when rewind belongs to the current episode again.
#[tokio::test]
async fn the_previous_ending_and_stop_once_share_keyboard_and_remote_focus() {
    use crate::common::focus::{SpatialAction, SpatialDirection};
    use futures::StreamExt;

    async fn dispatch(state: &mut State, result: DomainUpdateResult) {
        let mut messages =
            iced_runtime::task::into_stream(result.task).unwrap();
        let Some(iced_runtime::Action::Output(DomainMessage::Ui(
            UiMessage::Cut(message),
        ))) = messages.next().await
        else {
            panic!("expected a player control")
        };
        drop(update(state, message));
    }
    let (mut state, mut end) = film().await;
    episodes(&mut end);
    let current = MediaID::Episode(end.next.as_ref().unwrap().id);
    state.domains.settings.playback.auto_play_next = true;
    let p = &mut state.domains.player.state;
    p.current_media_id = Some(current);
    p.controls = false;
    let s = p.test_snapshot.as_mut().unwrap();
    s.state = PlaybackState::Playing;
    s.position = Duration::from_secs(22);
    let now = Instant::now();
    end.phase = Phase::Opening;
    drop(end.advance(&mut state, now));
    assert_eq!(end.phase, Phase::Linked);
    end.since = now - OFFER;
    state.cut.end = Some(Box::new(end));
    drop(synchronize(&mut state));
    assert!(input::stop_message(&state).is_some());
    assert!(!can_cross(&state));
    drop(input::keyboard(&mut state, true, false));
    assert!(state.domains.player.state.controls);
    assert!(!controls_focused(&state));

    let tab = input::keyboard(&mut state, false, false);
    dispatch(&mut state, tab).await;
    assert_eq!(controls_label(&state), Some("Previous ending"));
    let right =
        spatial(&state, SpatialAction::Move(SpatialDirection::Right)).unwrap();
    dispatch(&mut state, right).await;
    assert_eq!(controls_label(&state), Some("Stop after this episode"));
    let toggle = spatial(&state, SpatialAction::Activate).unwrap();
    dispatch(&mut state, toggle).await;
    assert!(state.cut.watch.as_ref().unwrap().stop);
    let reverse = input::keyboard(&mut state, false, true);
    dispatch(&mut state, reverse).await;
    assert_eq!(controls_label(&state), Some("Previous ending"));
    let down =
        spatial(&state, SpatialAction::Move(SpatialDirection::Down)).unwrap();
    dispatch(&mut state, down).await;
    assert!(!controls_focused(&state));
    let up =
        spatial(&state, SpatialAction::Move(SpatialDirection::Up)).unwrap();
    dispatch(&mut state, up).await;
    let enter = input::keyboard(&mut state, true, false);
    dispatch(&mut state, enter).await;
    assert_eq!(state.cut.end.as_ref().unwrap().phase, Phase::Freezing);
    assert!(!controls_focused(&state));
    assert!(state.domains.settings.playback.auto_play_next);
    assert!(state.cut.watch.as_ref().unwrap().stop);
    assert_eq!(state.domains.player.state.current_media_id, Some(current));
}

#[tokio::test]
async fn instructions_to_another_renderer_cannot_become_local_end_actions() {
    let (mut state, end) = film().await;
    assert!(eligible(&state));
    state.cut.end = Some(Box::new(end));
    crate::remote::follow_test_source(&mut state);
    assert!(!eligible(&state));
    drop(synchronize(&mut state));
    assert!(!modal(&state));
}

#[tokio::test]
async fn stopping_once_survives_a_delivery_retry_but_not_a_different_episode() {
    let (mut state, mut end) = film().await;
    episodes(&mut end);
    state.domains.player.state.current_media_id = Some(end.previous.key.media);
    let now = Instant::now();
    observe(&mut state, now);
    let key = Key::current(&state).unwrap();
    drop(update(
        &mut state,
        Message {
            scope: Uuid::nil(),
            event: Event::ToggleStop(key),
        },
    ));
    assert!(state.cut.watch.as_ref().unwrap().stop);
    let player = &mut state.domains.player.state;
    player.ordinary_recovery_pending = true;
    player.begin_playback_attempt().unwrap();
    observe(&mut state, now);
    let player = &mut state.domains.player.state;
    player.ordinary_recovery_pending = false;
    player.begin_playback_attempt().unwrap();
    observe(&mut state, now);
    let visit = state.cut.watch.as_ref().unwrap();
    assert_eq!(Some(visit.key), Key::current(&state));
    assert!(visit.stop);
    state.domains.player.state.current_media_id =
        Some(MediaID::Episode(end.next.unwrap().id));
    observe(&mut state, now);
    assert!(!state.cut.watch.as_ref().unwrap().stop);
}

#[tokio::test]
async fn only_a_matching_terminal_delivery_opens_the_cut() {
    let (mut state, end) = film().await;
    let key = end.previous.key;
    drop(update(
        &mut state,
        Message {
            scope: Uuid::nil(),
            event: Event::Finished(key),
        },
    ));
    assert!(!modal(&state));
    state.domains.player.state.delivered_eof =
        Some((key.attempt, key.generation));
    state
        .domains
        .player
        .state
        .test_snapshot
        .as_mut()
        .unwrap()
        .state = PlaybackState::Ended;
    state
        .domains
        .player
        .state
        .test_snapshot
        .as_mut()
        .unwrap()
        .end_reason = Some(EndReason::Eof);
    drop(update(
        &mut state,
        Message {
            scope: Uuid::nil(),
            event: Event::Finished(key),
        },
    ));
    let id = state.cut.end.as_ref().unwrap().id;
    drop(update(
        &mut state,
        Message {
            scope: Uuid::nil(),
            event: Event::Finished(key),
        },
    ));
    assert_eq!(state.cut.end.as_ref().unwrap().id, id);
    state.domains.player.state.begin_playback_attempt();
    drop(synchronize(&mut state));
    assert!(state.cut.end.is_none());
}

#[tokio::test]
#[ignore = "requires a headless WGPU renderer"]
async fn pictures_captions_and_arrows_are_live_targets_at_player_sizes() {
    use iced::{
        Color, Event as RuntimeEvent, Font, Pixels, Point, Size, Theme,
        advanced::{
            clipboard,
            renderer::{Headless, Style},
        },
        mouse,
        widget::Space,
    };
    use iced_test::runtime::{UserInterface, user_interface::Cache};

    fn click(
        renderer: &mut iced::Renderer,
        screen: iced::Element<'_, DomainMessage>,
        size: Size,
        x: f32,
        y: f32,
    ) -> Vec<DomainMessage> {
        let mut ui =
            UserInterface::build(screen, size, Cache::default(), renderer);
        let at = Point::new(x, y);
        let left = mouse::Button::Left;
        let mut messages = Vec::new();
        let _ = ui.update(
            &[
                RuntimeEvent::Mouse(mouse::Event::CursorMoved { position: at }),
                RuntimeEvent::Mouse(mouse::Event::ButtonPressed(left)),
                RuntimeEvent::Mouse(mouse::Event::ButtonReleased(left)),
            ],
            mouse::Cursor::Available(at),
            renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        ui.draw(
            renderer,
            &Theme::Dark,
            &Style {
                text_color: Color::WHITE,
            },
            mouse::Cursor::Unavailable,
        );

        messages
    }

    let (mut state, mut end) = film().await;
    add_pictures(&mut end);
    episodes(&mut end);
    let frame = Handle::from_rgba(64, 36, [30, 60, 90, 255].repeat(64 * 36));
    end.frozen = Some(Frozen {
        file: None,
        at: Duration::from_secs(3),
        ticket: 0,
        image: Some(frame),
        requested: true,
        settled: true,
    });
    end.phase = Phase::Held;
    end.since = Instant::now() - BLACK;
    end.reveal = end.since;
    state.domains.settings.display.reduce_poster_motion = true;
    state.domains.ui.state.size_provider.scale = 1.;
    state.cut.end = Some(Box::new(end));
    ferrex_player_kit::typeface::bring();
    iced_wgpu::graphics::text::font_system()
        .write()
        .unwrap()
        .load_font(lucide_icons::lucide_font_bytes().into());
    let mut renderer = <iced::Renderer as Headless>::new(
        Font::with_name("Inter"),
        Pixels(16.),
        None,
    )
    .await
    .expect("an Iced renderer");
    for (size, points) in [
        (
            Size::new(1366., 768.),
            [
                (340., 360., Action::Replay),
                (967., 360., Action::Forward),
                (150., 584., Action::Replay),
                (954., 595., Action::Forward),
                (24., 340., Action::Earlier),
                (1265., 44., Action::Done),
            ],
        ),
        (
            Size::new(390., 844.),
            [
                (195., 270., Action::Replay),
                (195., 546., Action::Forward),
                (140., 419., Action::Replay),
                (150., 690., Action::Forward),
                (18., 420., Action::Earlier),
                (327., 34., Action::Done),
            ],
        ),
    ] {
        for (x, y, action) in points {
            let screen = overlay(&state, None, Space::new().into());
            let messages = click(&mut renderer, screen, size, x, y);
            let actions = messages
                .iter()
                .filter_map(|m| match m {
                    DomainMessage::Ui(UiMessage::Cut(Message {
                        event: Event::Act(a),
                        ..
                    })) if *a != Action::Wake => Some(*a),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(actions, [action], "tap {x}, {y} at {size:?}");
        }
    }

    // Exercise the same transport that contains the seek bar. At these
    // widths it needs two or three rows, independently of the action labels.
    let mut end = state.cut.end.take().unwrap();
    let next = MediaID::Episode(end.next.as_ref().unwrap().id);
    end.phase = Phase::Linked;
    end.frozen = None;
    let p = &mut state.domains.player.state;
    p.current_media_id = Some(next);
    p.presentation_title = Some((next, "Series  ·  S1 E4".to_owned()));
    p.test_snapshot.as_mut().unwrap().state = PlaybackState::Playing;
    p.last_valid_position = 3.;
    p.last_valid_duration = 1642.;
    p.source_duration = Some(1642.);
    p.controls = true;
    state.domains.settings.playback.auto_play_next = true;
    state.interface_mode = crate::state::InterfaceMode::Desktop;
    end.successor = Key::current(&state);
    state.cut.end = Some(end);
    drop(synchronize(&mut state));
    for (width, height, scale, row_y, play_y) in [
        (394., 540., 1., 315., 404.),
        (400., 360., 1., 145., 234.),
        (640., 360., 1., 186., 278.),
        (620., 470., 1.55, 137., 275.),
    ] {
        let size = Size::new(width, height);
        state.window_size = size;
        state.domains.ui.state.size_provider.scale = scale;
        let mut hit = |x, y| {
            let screen = state.domains.player.state.controls_overlay(
                size,
                scale,
                ferrex_player_playback::controls::Transport::Local,
                DomainMessage::Player,
                controls_row(&state, size),
            );
            click(&mut renderer, screen, size, x, y)
        };
        let left = hit(115., row_y);
        assert!(
            matches!(
                left.as_slice(),
                [DomainMessage::Ui(UiMessage::Cut(Message {
                    event: Event::Act(Action::Return),
                    ..
                }))]
            ),
            "return target at {size:?}"
        );
        let stop = hit(285. * scale, row_y);
        assert!(
            matches!(
                stop.as_slice(),
                [DomainMessage::Ui(UiMessage::Cut(Message {
                    event: Event::ToggleStop(_),
                    ..
                }))]
            ),
            "stop target at {size:?}"
        );
        let play = hit(width / 2., play_y);
        assert!(
            matches!(
                play.as_slice(),
                [DomainMessage::Player(PlayerMessage::PlayPause)]
            ),
            "play target at {size:?}"
        );
    }

    // A tall transport and the previous ending must share the same screen
    // as the next episode's opening. Check the real widgets and their hits.
    use ferrex_client_core::playback::cues::Prompt;
    use ferrex_player_playback::cues::Action as Cue;
    use iced::advanced::widget::Operation;
    use iced_test::Selector;
    let cues = &mut state.domains.player.state.cues;
    let id = Uuid::new_v4();
    cues.visit = Some(Uuid::new_v4());
    cues.prompt = Some(Prompt {
        id,
        label: "Skip opening",
        countdown: None,
    });
    for (width, height, scale) in [
        (400., 360., 1.),
        (640., 360., 1.25),
        (620., 470., 1.55),
        (900., 540., 1.),
    ] {
        let size = Size::new(width, height);
        state.window_size = size;
        state.domains.ui.state.size_provider.scale = scale;
        let screen = || {
            state.domains.player.state.controls_overlay(
                size,
                scale,
                ferrex_player_playback::controls::Transport::Local,
                DomainMessage::Player,
                controls_row(&state, size),
            )
        };
        let mut ui = UserInterface::build(
            screen(),
            size,
            Cache::default(),
            &mut renderer,
        );
        let mut targets = Vec::new();
        let (previous, stop) = if width < 752. * scale {
            ("Previous ending", "Stop after this")
        } else {
            ("Back to episode 3’s ending", "Stop after this episode")
        };
        for label in ["Skip opening   J", "Dismiss", previous, stop] {
            let mut find = Selector::find(label);
            ui.operate(
                &mut renderer,
                &mut iced::advanced::widget::operation::black_box(&mut find),
            );
            let iced::advanced::widget::operation::Outcome::Some(Some(item)) =
                find.finish()
            else {
                panic!("missing {label} at {size:?}");
            };
            let rect = item
                .visible_bounds()
                .unwrap_or_else(|| panic!("hidden {label} at {size:?}"));
            assert!(
                (item.bounds().height - rect.height).abs() < 0.1
                    && (item.bounds().width - rect.width).abs() < 0.1,
                "clipped {label} at {size:?}"
            );
            targets.push(rect);
        }
        if let Some(dir) = std::env::var_os("FERREX_STORY_SHOTS") {
            ui.draw(
                &mut renderer,
                &Theme::Dark,
                &Style {
                    text_color: Color::WHITE,
                },
                mouse::Cursor::Unavailable,
            );
            let pixels = <iced::Renderer as Headless>::screenshot(
                &mut renderer,
                Size::new(width as u32, height as u32),
                1.,
                Color::from_rgb8(10, 17, 23),
            );
            let file = format!("linked-opening-{width}.png");
            ::image::save_buffer_with_format(
                std::path::PathBuf::from(dir).join(file),
                &pixels,
                width as u32,
                height as u32,
                ::image::ColorType::Rgba8,
                ::image::ImageFormat::Png,
            )
            .unwrap();
        }
        for upper in &targets[..2] {
            for lower in &targets[2..] {
                assert!(
                    upper.y + upper.height + 10. * scale < lower.y,
                    "opening and ending overlap at {size:?}: {upper:?} and {lower:?}"
                );
            }
        }
        for (i, bounds) in targets.iter().enumerate() {
            let at = bounds.center();
            let messages = click(&mut renderer, screen(), size, at.x, at.y);
            let [message] = messages.as_slice() else {
                panic!("ambiguous target {i} at {size:?}: {messages:?}");
            };
            match (i, message) {
                (0, DomainMessage::Player(PlayerMessage::Cue(input))) => {
                    assert_eq!(input.action, Cue::Activate(id))
                }
                (1, DomainMessage::Player(PlayerMessage::Cue(input))) => {
                    assert_eq!(input.action, Cue::Dismiss(id))
                }
                (
                    2,
                    DomainMessage::Ui(UiMessage::Cut(Message {
                        event: Event::Act(Action::Return),
                        ..
                    })),
                ) => {}
                (
                    3,
                    DomainMessage::Ui(UiMessage::Cut(Message {
                        event: Event::ToggleStop(_),
                        ..
                    })),
                ) => {}
                _ => panic!("wrong target {i} at {size:?}: {message:?}"),
            }
        }
    }
}

/// What is known about the title's own file says nothing about another one.
#[tokio::test]
async fn an_opening_only_counts_in_the_file_it_was_found_in() {
    use crate::domains::player::view::tests::{
        ALL, answer, opened, read, renderer,
    };
    use ferrex_core::api::types::catalog::{EpisodeSequence, Marker};
    let (mut state, _) = film().await;
    let player = &mut state.domains.player.state;
    let snapshot = player.test_snapshot.as_mut().unwrap();
    snapshot.duration = Some(Duration::from_secs(100));
    let position = snapshot.position;
    let mut renderer = renderer();
    for (plays, counts) in [(0, true), (1, false)] {
        let opening = Marker {
            kind: MarkerKind::Opening,
            start_ms: 20_000,
            end_ms: 40_000,
        };
        let ticket = EpisodeSequence {
            markers: vec![opening],
            ..Default::default()
        };
        let source = opened(&answer(plays, &ALL)).await;
        let source = source.with_episode_sequence(Some(ticket));
        state.domains.player.state.set_playback_source(source);
        assert_eq!(in_marker(&state, position), counts);
        let film = iced::widget::Space::new().into();
        let screen = crate::domains::ui::catalog::overlay(&state, film);
        let size = iced::Size::new(1280.0, 720.0);
        let name = format!("opening-{plays}");
        let words = read(&mut renderer, screen, size, &name);
        assert_eq!(words.has("Skip opening"), counts);
    }
}
