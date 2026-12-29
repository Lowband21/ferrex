//! Exercise the real title action, including the More menu when the series
//! controls need the row. Drawing a reminder must leave the player unopened.
use super::*;
use crate::domains::ui::{
    interaction_ui::{InteractionMessage, update_interaction_ui},
    playback_ui::PlaybackMessage,
    shell_ui::navigation,
    views::{
        detail::page,
        movies,
        tenfoot::detail::tests::{story_details, story_movie_details},
        tv,
    },
};
use ferrex_core::player_prelude::{InProgressItem, UserWatchState};
use futures::StreamExt;

pub(super) async fn returning_series(renderer: &mut iced::Renderer) {
    let (mut state, series_id, episodes) = story_details().await;
    state.interface_mode = crate::state::InterfaceMode::Desktop;
    let size = iced::Size::new(1280., 720.);
    state.window_size = size;
    let episode_id = episodes[1];
    let (mut film, movie_id) = story_movie_details().await;
    film.window_size = size;
    let mut watch = UserWatchState::new();
    watch.completed.insert(episodes[0].0);
    state.domains.media.state.user_watch_state = Some(watch.clone());
    for (name, at) in [
        ("details-next", 0.0),
        ("details-series-resume", 361.25),
        ("details-new", 0.0),
        ("details-resume", 361.25),
        ("details-movie", 253.5),
        ("find-detail", 253.5),
    ] {
        let finder = name == "find-detail";
        if finder {
            crate::domains::ui::playback_ui::ordinary::finder::tests::enable(
                &mut film,
            )
            .await;
        }
        let (state, media) = if name == "details-movie" || finder {
            (&mut *film, MediaID::Movie(movie_id))
        } else {
            (&mut *state, MediaID::Episode(episode_id))
        };
        match name {
            "details-next" => {}
            "details-new" => {
                state.domains.media.state.user_watch_state =
                    Some(UserWatchState::new());
                navigation::stack(
                    state,
                    &[
                        ViewState::Library,
                        ViewState::EpisodeDetail { episode_id },
                    ],
                );
            }
            _ => {
                let id = if name == "details-movie" || finder {
                    movie_id.0
                } else {
                    episode_id.0
                };
                let mut watch = UserWatchState::new();
                if name == "details-series-resume" {
                    watch.completed.insert(episodes[0].0);
                }
                watch.in_progress.insert(
                    id,
                    InProgressItem {
                        ending_file_id: None,
                        media_id: id,
                        position: at,
                        duration: 1200.0,
                        last_watched: 1,
                    },
                );
                state.domains.media.state.user_watch_state = Some(watch);
            }
        }
        let mut opened_menu = false;
        let messages = loop {
            let view = match name {
                "details-next" | "details-series-resume" => {
                    tv::view_series_detail(state, series_id)
                }
                "details-movie" | "find-detail" => {
                    movies::view_movie_detail(state, movie_id)
                }
                _ => tv::view_episode_detail(state, &episode_id),
            };
            let mut ui = UserInterface::build(
                view,
                size,
                user_interface::Cache::default(),
                renderer,
            );
            for _ in 0..2 {
                ui.update(
                    &[iced::Event::Window(
                        iced::window::Event::RedrawRequested(Instant::now()),
                    )],
                    mouse::Cursor::Unavailable,
                    renderer,
                    &mut clipboard::Null,
                    &mut vec![],
                );
                ui.draw(
                    renderer,
                    &MediaServerTheme::theme(),
                    &iced::advanced::renderer::Style {
                        text_color: iced::Color::WHITE,
                    },
                    mouse::Cursor::Unavailable,
                );
                let frame = <iced::Renderer as Headless>::screenshot(
                    renderer,
                    iced::Size::new(size.width as u32, size.height as u32),
                    1.0,
                    iced::Color::from_rgb8(10, 17, 23),
                );
                if let Some(folder) = std::env::var_os("FERREX_STORY_SHOTS") {
                    let path =
                        std::path::PathBuf::from(folder).join(if opened_menu {
                            format!("{name}-more.png")
                        } else {
                            format!("{name}.png")
                        });
                    ::image::save_buffer_with_format(
                        path,
                        &frame,
                        size.width as u32,
                        size.height as u32,
                        ::image::ColorType::Rgba8,
                        ::image::ImageFormat::Png,
                    )
                    .unwrap();
                }
            }
            let mut find = Selector::find(if finder {
                "Find my place"
            } else {
                "Catch me up"
            });
            ui.operate(
                renderer,
                &mut iced::advanced::widget::operation::black_box(&mut find),
            );
            use iced::advanced::widget::operation::Outcome;
            let (shown, full, open) = match find.finish() {
                Outcome::Some(Some(control)) => {
                    (control.visible_bounds(), control.bounds(), false)
                }
                _ if !opened_menu => {
                    let id = if media == MediaID::Movie(movie_id) {
                        "detail-menu-more"
                    } else {
                        "detail-menu-episode-more"
                    };
                    let mut more = Selector::find(iced::widget::Id::new(id));
                    ui.operate(
                        renderer,
                        &mut iced::advanced::widget::operation::black_box(
                            &mut more,
                        ),
                    );
                    let Outcome::Some(Some(control)) = more.finish() else {
                        panic!(
                            "{name} has neither an inline reminder nor More"
                        );
                    };
                    (control.visible_bounds(), control.bounds(), true)
                }
                _ => panic!("{name} has no reminder inside More"),
            };
            let shown = shown.expect("reminder on screen");
            assert!(
                shown.width > 0.
                    && shown.height > 0.
                    && (full.width - shown.width).abs() < 0.1
                    && (full.height - shown.height).abs() < 0.1,
                "{name} clipped reminder to {shown:?} from {full:?}"
            );
            let position = shown.center();
            let mut messages = vec![];
            for event in [
                mouse::Event::CursorMoved { position },
                mouse::Event::ButtonPressed(mouse::Button::Left),
                mouse::Event::ButtonReleased(mouse::Button::Left),
            ] {
                ui.update(
                    &[iced::Event::Mouse(event)],
                    mouse::Cursor::Available(position),
                    renderer,
                    &mut clipboard::Null,
                    &mut messages,
                );
            }
            drop(ui);
            if !open {
                break messages;
            }
            for message in messages {
                if let UiMessage::Interaction(
                    message @ InteractionMessage::DetailMenu(Some(_)),
                ) = message
                {
                    drop(update_interaction_ui(state, message));
                }
            }
            assert!(
                state.domains.ui.state.navigation.watch_menu().is_some(),
                "{name} More did not open"
            );
            opened_menu = true;
        };
        let mut hits = 0;
        for message in messages {
            let message = if let UiMessage::Interaction(
                select @ InteractionMessage::DetailMenuSelected(_),
            ) = message
            {
                let selected = update_interaction_ui(state, select);
                let mut stream = iced_runtime::task::into_stream(selected.task)
                    .expect("menu selection");
                let Some(iced_runtime::Action::Output(DomainMessage::Ui(
                    message,
                ))) = stream.next().await
                else {
                    panic!("{name} More did not dispatch the reminder")
                };
                assert!(stream.next().await.is_none());
                assert!(
                    state.domains.ui.state.navigation.watch_menu().is_none()
                );
                message
            } else {
                message
            };
            if let UiMessage::DetailActivate(tap) = message {
                let result = page::activate(state, *tap);
                let mut stream = iced_runtime::task::into_stream(result.task)
                    .expect("a live detail action");
                if finder {
                    let Some(iced_runtime::Action::Output(DomainMessage::Ui(
                        UiMessage::Playback(msg),
                    ))) = stream.next().await
                    else {
                        panic!("missing picker activation")
                    };
                    assert!(stream.next().await.is_none());
                    drop(crate::domains::ui::playback_ui::update_playback_ui(
                        state, msg,
                    ));
                    assert!(crate::domains::ui::playback_ui::ordinary::finder::active(state));
                    hits += 1;
                    continue;
                }
                let Some(iced_runtime::Action::Output(DomainMessage::Ui(
                    UiMessage::Playback(PlaybackMessage::CatchUp(request)),
                ))) = stream.next().await
                else {
                    panic!("{name} dispatched a different action");
                };
                assert!(stream.next().await.is_none());
                assert!(matches!(request.activation(state),
                    Some(PlaybackMessage::PlayMediaWithIdAt(id, start))
                        if id == media && start == at));
                hits += 1;
            }
        }
        assert_eq!(hits, 1, "{name} dispatch count");
        assert!(state.story.visit.is_none());
    }
}
