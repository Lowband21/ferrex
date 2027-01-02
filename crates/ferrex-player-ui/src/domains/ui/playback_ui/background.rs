//! Window presentation follows an existing playback attempt. A change of
//! page never owns the media, the lease, or the progress writer.
use super::{PlaybackMessage, picture};
use crate::{
    common::messages::{DomainMessage, DomainUpdateResult},
    domains::{
        player::{messages::PlayerMessage, update::update_player},
        ui::{
            catalog,
            channels::broadcast,
            shell_ui::{Destination, UiShellMessage, navigation},
            types::ViewState,
        },
    },
    remote::party,
    state::State,
};
use ferrex_player_kit::{
    Icon, Ink, Type, action, entry, label, panel, slider, tone,
};
use ferrex_player_playback::view::format_time;
use iced::{
    Alignment, Element, Length, Task,
    widget::{
        Stack, column, container, mouse_area, opaque, responsive, row, shader,
    },
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Corner {
    #[default]
    BottomRight,
    BottomLeft,
    TopLeft,
    TopRight,
}

impl Corner {
    fn next(self) -> Self {
        match self {
            Self::BottomRight => Self::BottomLeft,
            Self::BottomLeft => Self::TopLeft,
            Self::TopLeft => Self::TopRight,
            Self::TopRight => Self::BottomRight,
        }
    }
}

#[derive(Default, Debug)]
pub(crate) struct Controller {
    attempt: Option<u64>,
    corner: Corner,
    hidden: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Restore,
    TogglePicture,
    Move,
    Settings,
    Subtitles,
    Exit,
}

fn send(attempt: u64, action: Action) -> DomainMessage {
    DomainMessage::Ui(PlaybackMessage::Background(attempt, action).into())
}

pub(crate) fn active(state: &State) -> bool {
    let p = &state.domains.player.state;
    state.is_authenticated
        && state.background_player.attempt == Some(p.playback_attempt)
        && p.has_internal_session()
        && !state.interface_mode.is_tenfoot()
}

pub(crate) fn browsing(state: &State) -> bool {
    active(state) || catalog::minimized(state)
}

fn picture_available(state: &State) -> bool {
    state
        .domains
        .player
        .state
        .playback_snapshot()
        .is_some_and(|v| {
            v.target.is_mpv_vulkan_composited() && v.video.is_some()
        })
}

/// A local navigation action that keeps playback must not request a
/// receiver stop or drop acknowledged remote input.
pub(crate) fn can_reduce(state: &State) -> bool {
    state.is_authenticated
        && !state.interface_mode.is_tenfoot()
        && matches!(state.domains.ui.state.view, ViewState::Player)
        && state.domains.player.state.has_internal_session()
        && !state.endpoint.draining()
        && !state.domains.player.state.story.open
        && !super::ordinary::cues::previewing(state)
}

/// Rebind a continuation admitted through the original player's reducer.
/// A late control from the prior item still carries its old attempt number.
pub(crate) fn continued(state: &mut State, from: u64) {
    if state.background_player.attempt == Some(from)
        && state.domains.player.state.has_internal_session()
    {
        state.background_player.attempt =
            Some(state.domains.player.state.playback_attempt);
    }
}

/// Only user navigation reaches this entry. Decoder end, revocation, an
/// explicit Stop and a transition between items keep their normal semantics.
pub(crate) fn back(
    state: &mut State,
    home: bool,
) -> Option<Task<DomainMessage>> {
    if !can_reduce(state) {
        return None;
    }
    if !home && catalog::collapse_visualizer(state) {
        return Some(Task::none());
    }
    let p = &state.domains.player.state;
    let close = if p.show_subtitle_menu {
        Some(PlayerMessage::ToggleSubtitleMenu)
    } else if p.show_quality_scale {
        Some(PlayerMessage::ToggleQualityScale)
    } else if p.show_film_details {
        Some(PlayerMessage::ToggleFilmDetails)
    } else if p.show_settings {
        Some(PlayerMessage::ToggleSettings)
    } else if p.queue_open {
        Some(PlayerMessage::ToggleQueue)
    } else if p.is_fullscreen {
        Some(PlayerMessage::ToggleFullscreen)
    } else {
        None
    };
    if let Some(message) = close {
        return Some(update_player(state, message).task);
    }
    let attempt = p.playback_attempt;
    let task = if let Some(task) = catalog::minimize_audio(state) {
        task
    } else {
        if !catalog::background_video(state) {
            return None;
        }
        state.background_player.attempt = Some(attempt);
        navigation::hide_listening(state)
    };
    Some(if home {
        task.chain(Task::done(DomainMessage::Ui(
            UiShellMessage::SelectDestination(Destination::Home).into(),
        )))
    } else {
        task
    })
}

pub(super) fn update(
    state: &mut State,
    attempt: u64,
    action: Action,
) -> DomainUpdateResult {
    let done = DomainUpdateResult::task;
    if !active(state) || state.background_player.attempt != Some(attempt) {
        return done(Task::none());
    }
    match action {
        Action::Move => {
            let dock = &mut state.background_player;
            dock.corner = dock.corner.next();
        }
        Action::TogglePicture => {
            state.background_player.hidden = !state.background_player.hidden;
        }
        Action::Exit => {
            if party::active(state) {
                return done(crate::remote::update(
                    state,
                    crate::remote::Message::Party(Box::new(
                        party::Input::Leave,
                    )),
                ));
            }
            let stop = DomainMessage::Player(PlayerMessage::Stop);
            if crate::playback_runtime::defer_input(state, &stop) {
                return done(Task::none());
            }
            crate::remote::observe_input(state, &PlayerMessage::Stop);
            return update_player(state, PlayerMessage::Stop);
        }
        Action::Restore | Action::Subtitles | Action::Settings => {
            state.background_player.attempt = None;
            catalog::restore_video(state);
            navigation::show_listening(state);
            let p = &mut state.domains.player.state;
            p.update_controls(true);
            return match action {
                Action::Subtitles => {
                    update_player(state, PlayerMessage::ToggleSubtitleMenu)
                }
                Action::Settings => {
                    update_player(state, PlayerMessage::ToggleSettings)
                }
                _ => done(Task::none()),
            };
        }
    }
    done(Task::none())
}

type View<'a> = Element<'a, DomainMessage>;

/// Place the bar before the main popovers so Search and other modals keep
/// input priority. Allocate height for it instead of covering the last row.
pub(crate) fn compose<'a>(state: &'a State, base: View<'a>) -> View<'a> {
    if !active(state) {
        // The controller can be pointed at another screen while this one
        // is idle. A foreign roster entry by itself never opens the bar.
        if state.domains.player.state.idle()
            && !catalog::minimized(state)
            && let Some(remote) = crate::remote::controller::remote_strip(state)
        {
            return column![container(base).height(Length::Fill), remote]
                .height(Length::Fill)
                .into();
        }
        return catalog::bar(state, base);
    }
    let p = &state.domains.player.state;
    let attempt = p.playback_attempt;
    if let Some(audio) =
        catalog::downloads::listening_bar(state, send(attempt, Action::Restore))
    {
        return column![container(base).height(Length::Fill), audio]
            .height(Length::Fill)
            .into();
    }
    let k = state.domains.ui.state.size_provider.kit();
    let selector = crate::remote::controller::switcher(
        state,
        crate::remote::controller::Picker::Bar,
    );
    let width = state.window_size.width / k.scale()
        - if selector.is_some() { 44. } else { 0. };
    let broadcast = broadcast::active(state);
    let transport = party::transport(state);
    let title = p
        .display_title()
        .filter(|title| !title.trim().is_empty())
        .unwrap_or("Video");
    let status = if broadcast {
        broadcast::label(state)
    } else if let Some(hint) = transport.hint() {
        hint.to_string()
    } else if party::active(state) {
        "Playing together".to_owned()
    } else if p.is_playing() {
        "Now playing".to_owned()
    } else {
        "Paused".to_owned()
    };
    let media = entry(&k, title)
        .first()
        .detail(status, Ink::Soft)
        .id("playback-restore")
        .on_press(send(attempt, Action::Restore));
    let button = |name, icon, what| {
        action(&k, name).quiet().only_icon(icon).on_press(what)
    };
    let mut line = row![media].spacing(k.px(5.)).align_y(Alignment::Center);
    if let Some(selector) = selector {
        line = line.push(selector);
    }
    let (play, icon) = if p.is_playing() {
        ("Pause", Icon::Pause)
    } else {
        ("Play", Icon::Play)
    };
    let toggle = action(&k, play)
        .lead()
        .only_icon(icon)
        .id("playback-toggle")
        .disabled(!transport.can_play())
        .on_press(DomainMessage::Player(PlayerMessage::PlayPause));
    let (time, total) = broadcast::window_time(state).unwrap_or((
        p.last_valid_position,
        p.source_duration.unwrap_or(p.last_valid_duration),
    ));
    let can_seek = total.is_finite()
        && total > 0.
        && time.is_finite()
        && transport.can_seek(p)
        && p.seek_controls_enabled()
        && p.playback_snapshot().is_some_and(|s| s.capabilities.seek);
    if width >= 740. && can_seek {
        line = line.push(button(
            "Back 10 seconds",
            Icon::Rewind,
            DomainMessage::Player(PlayerMessage::SeekRelative(-10.)),
        ));
    }
    line = line.push(toggle);
    if width >= 740. && can_seek {
        line = line.push(button(
            "Forward 30 seconds",
            Icon::FastForward,
            DomainMessage::Player(PlayerMessage::SeekRelative(30.)),
        ));
    }
    if width >= 840. && can_seek {
        line = line
            .push(
                label(&k, format_time(time))
                    .mono()
                    .size(Type::Small)
                    .ink(Ink::Soft),
            )
            .push(
                slider(
                    &k,
                    0.0..=total as f32,
                    time.clamp(0., total) as f32,
                    |v| {
                        DomainMessage::Player(PlayerMessage::Seek(f64::from(v)))
                    },
                )
                .id("playback-time")
                .on_release(DomainMessage::Player(PlayerMessage::SeekRelease))
                .step(0.1),
            )
            .push(
                label(&k, format_time(total))
                    .mono()
                    .size(Type::Small)
                    .ink(Ink::Soft),
            );
    }
    if width >= 580. {
        let (word, icon) = if p.is_muted {
            ("Unmute", Icon::VolumeX)
        } else {
            ("Mute", Icon::Volume2)
        };
        line = line.push(button(
            word,
            icon,
            DomainMessage::Player(PlayerMessage::ToggleMute),
        ));
        if width >= 1020. {
            line = line.push(
                slider(&k, 0.0..=1.0, p.volume as f32, |v| {
                    DomainMessage::Player(PlayerMessage::SetVolume(f64::from(
                        v,
                    )))
                })
                .width(k.px(86.))
                .step(0.01)
                .id("playback-volume"),
            );
        }
        if !broadcast || broadcast::switching(state) {
            let name = if broadcast { "Jump to live" } else { "Outputs" };
            line = line.push(button(
                name,
                if broadcast { Icon::Radio } else { Icon::Cast },
                DomainMessage::Player(PlayerMessage::OpenOutputPicker),
            ));
        }
        if width >= 940. && !p.available_subtitle_tracks.is_empty() {
            line = line.push(button(
                "Subtitles",
                Icon::Languages,
                send(attempt, Action::Subtitles),
            ));
        }
        line = line.push(button(
            "Playback settings",
            Icon::SlidersHorizontal,
            send(attempt, Action::Settings),
        ));
    }
    if width >= 510.
        && state.orders.has_items()
        && super::orders::can_offer_switch(state)
    {
        line = line.push(super::orders::bar_button(state));
    }
    let show = picture_available(state);
    if show {
        let (name, icon) = if state.background_player.hidden {
            ("Show picture", Icon::Eye)
        } else {
            ("Hide picture", Icon::EyeOff)
        };
        line = line.push(
            action(&k, name)
                .quiet()
                .only_icon(icon)
                .id("playback-picture")
                .on_press(send(attempt, Action::TogglePicture)),
        );
    }
    let (name, sign) = if party::active(state) {
        ("Leave group", Icon::LogOut)
    } else {
        ("Stop", Icon::Square)
    };
    let strip = panel(
        line.push(
            action(&k, name)
                .only_icon(sign)
                .quiet()
                .id("playback-stop")
                .on_press(send(attempt, Action::Exit)),
        ),
    )
    .height(Length::Shrink)
    .padding(iced::Padding::ZERO.right(k.px(12.)))
    .edge(ferrex_player_kit::paint::Side::Top, tone::seam_strong());
    let stage: View<'a> = if show && !state.background_player.hidden {
        let corner = state.background_player.corner;
        let inset = responsive(move |size| {
            let margin = k.px(16.);
            let side = (size.width * 0.285)
                .clamp(k.px(216.), k.px(430.))
                .min(size.width - margin * 2.)
                .min((size.height - k.px(86.)) * 16. / 9.);
            if side < 96. {
                return iced::widget::Space::new().into();
            }
            let video = mouse_area(
                shader(picture::Aperture)
                    .width(side)
                    .height(side * 9. / 16.),
            )
            .on_press(send(attempt, Action::Restore))
            .interaction(iced::mouse::Interaction::Pointer);
            let actions = row![
                action(&k, "Move to next corner")
                    .only_icon(Icon::CornerLeftUp)
                    .quiet()
                    .id("playback-move")
                    .on_press(send(attempt, Action::Move)),
                action(&k, "Restore player")
                    .only_icon(Icon::Maximize2)
                    .quiet()
                    .on_press(send(attempt, Action::Restore)),
                action(&k, "Hide picture")
                    .only_icon(Icon::EyeOff)
                    .quiet()
                    .on_press(send(attempt, Action::TogglePicture)),
            ]
            .spacing(k.px(4.))
            .align_y(Alignment::Center);
            let tile = opaque(
                panel(column![video, container(actions).align_right(side)])
                    .height(Length::Shrink)
                    .padding(k.pad(3., 3.)),
            );
            let host = container(tile).padding(margin);
            let host = match corner {
                Corner::BottomLeft | Corner::TopLeft => {
                    host.align_left(Length::Fill)
                }
                _ => host.align_right(Length::Fill),
            };
            match corner {
                Corner::BottomLeft | Corner::BottomRight => {
                    host.align_bottom(Length::Fill).into()
                }
                _ => host.align_top(Length::Fill).into(),
            }
        });
        Stack::new().push(base).push(inset).into()
    } else {
        base
    };
    let strip = crate::remote::controller::remote_strip(state)
        .unwrap_or_else(|| strip.into());
    column![container(stage).height(Length::Fill), strip]
        .height(Length::Fill)
        .into()
}
