use super::*;
use crate::{
    common::focus::{SpatialAction, SpatialDirection},
    domains::ui::{
        shell_ui::UiShellMessage,
        windows::{PlayerOverlayWindowState, WindowKind},
    },
};
use iced::{
    Subscription, event,
    keyboard::{self, Key as KeyboardKey, key::Named},
};

pub(crate) fn can_cross(state: &State) -> bool {
    let p = &state.domains.player.state;
    state.cut.end.as_ref().is_some_and(|end| {
        end.phase == Phase::Linked && end.successor == Key::current(state)
    }) && controls_available(state)
        && state.playback_runtime.dispatching.is_none()
        && !p.show_diagnostics
        && !crate::domains::ui::channels::player_recovery_visible(state)
        && !crate::domains::ui::messages::subscriptions::covered(state)
        && !state.domains.search.state.presentation.is_open()
        && p.playback_snapshot().is_some_and(|s| {
            p.ordinary_seek_confirmed(s)
                && s.position <= Duration::from_secs(3)
                && (s.is_playing() || s.is_paused())
        })
}

pub(crate) fn stop_message(state: &State) -> Option<DomainMessage> {
    let watch = state.cut.watch.as_ref()?;
    let MediaID::Episode(id) = watch.key.media else {
        return None;
    };
    if Some(watch.key) != Key::current(state)
        || !state.domains.settings.playback.auto_play_next
    {
        return None;
    }
    // The normal queue has already resolved the current row. Do not walk an
    // entire series again on every redraw of the playback controls.
    let p = &state.domains.player.state;
    if let Some(order) = super::super::update::episode_sequence(state) {
        if order.stop_after.contains(&id.0)
            || order.episodes.last() == Some(&id.0)
        {
            return None;
        }
    } else if matches!(
        p.series_episodes,
        ferrex_player_playback::state::SeriesEpisodes::Known
    ) && p
        .queue
        .as_ref()
        .is_some_and(|queue| queue.facts.next.is_none())
    {
        return None;
    }
    Some(msg(Uuid::nil(), Event::ToggleStop(watch.key)))
}

fn controls(state: &State, direction: SpatialAction) -> Option<DomainMessage> {
    use SpatialAction::*;
    use SpatialDirection::*;
    let p = &state.domains.player.state;
    if state.cut.watch.is_none() || !p.controls || !controls_available(state) {
        return None;
    }
    let key = Key::current(state)?;
    let back = state.cut.end.as_ref().filter(|e| e.phase == Phase::Linked);
    let stop = stop_message(state);
    if direction == Move(Up) && state.cut.action_focus.is_none()
        && (back.is_some() || stop.is_some()) && state.interface_mode.is_tenfoot()
        && crate::domains::ui::views::tenfoot::player_overlay::up_has_destination(state) {
        return None;
    }
    let focus = match (direction, state.cut.action_focus) {
        (Move(Up), None) if back.is_some() => Some(Action::Return),
        (Move(Up), None) if stop.is_some() => Some(Action::StopOnce),
        (Move(Right), Some(_)) if stop.is_some() => Some(Action::StopOnce),
        (Move(Left), Some(_)) if back.is_some() => Some(Action::Return),
        (Move(Down) | Back, Some(_)) => None,
        (Activate, Some(Action::Return)) => {
            return Some(back?.act_msg(Action::Return));
        }
        (Activate, Some(Action::StopOnce)) => return stop,
        (Move(_), Some(here)) => Some(here),
        _ => return None,
    };
    Some(msg(Uuid::nil(), Event::Focus(key, focus)))
}

pub(crate) fn spatial(
    state: &State,
    action: SpatialAction,
) -> Option<DomainUpdateResult> {
    use SpatialAction::*;
    use SpatialDirection::*;
    if state.domains.player.state.cues.replaying
        || state.domains.search.state.presentation.is_open()
        || crate::domains::ui::messages::subscriptions::covered(state)
    {
        return None;
    }
    let message =
        if let Some(end) = state.cut.end.as_ref().filter(|_| modal(state)) {
            end.act_msg(match action {
                Move(Left) => Action::Left,
                Move(Right) => Action::Right,
                Move(Up) => Action::Up,
                Move(Down) => Action::Down,
                Activate => Action::Activate,
                Back => Action::Back,
                _ => return Some(DomainUpdateResult::task(Task::none())),
            })
        } else if action == Move(Left)
            && !state.domains.player.state.controls
            && can_cross(state)
        {
            state.cut.end.as_ref()?.act_msg(Action::Return)
        } else {
            controls(state, action)?
        };
    Some(DomainUpdateResult::task(Task::done(message)))
}

/// Route local Back or activation to the visible controls. Never interpret
/// an ordinary transport seek as a request to switch episodes.
pub(crate) fn local_input(state: &State, message: &mut DomainMessage) {
    use PlayerMessage as M;
    if state.playback_runtime.dispatching.is_some()
        || state.domains.player.state.cues.replaying
    {
        return;
    }
    let Some(end) = &state.cut.end else {
        return;
    };
    if end.phase == Phase::Linked {
        return;
    }
    let action = match message {
        DomainMessage::Player(M::NavigateBack)
        | DomainMessage::Ui(UiMessage::Shell(UiShellMessage::NavigateBack)) => {
            Action::Back
        }
        DomainMessage::Player(M::PlayPause | M::VideoClicked) => {
            Action::Activate
        }
        _ => return,
    };
    *message = end.act_msg(action);
}

pub(crate) fn intercept(
    state: &mut State,
    message: &PlayerMessage,
) -> Option<Task<DomainMessage>> {
    use PlayerMessage as M;
    if matches!(
        message,
        M::Stop
            | M::NavigateHome
            | M::StopForNavigation
            | M::PlayTrailer { .. }
    ) {
        leave(state);
        return None;
    }
    let end = state.cut.end.as_ref()?;
    if end.phase == Phase::Linked
        || state.playback_runtime.dispatching.is_some()
    {
        return None;
    }
    if matches!(message, M::EndOfStream | M::ProgressHeartbeat)
        && end.successor.is_none()
        && end.phase != Phase::Opening
    {
        return Some(Task::none());
    }
    if matches!(end.clip, Some(Clip::Playing(_))) {
        match message {
            M::PlaybackEventsReady => {
                if let Some(session) = &mut state.domains.player.state.video_opt
                {
                    session.synchronize_snapshot();
                }
                return Some(Task::none());
            }
            M::CaptureNativeVideoHost(_)
            | M::NativeVideoHostCaptured { .. }
            | M::NativePresenterUpdated
            | M::NativePresenterRefresh
            | M::ToggleMute
            | M::SetVolume(_)
            | M::AdjustVolume(_)
            | M::SetMuted(_)
            | M::ToggleFullscreen
            | M::DisableFullscreen => return None,
            M::PlayMediaWithId(..)
            | M::PlayIdentifiedOrdinary { .. }
            | M::ResetAttempt(_)
            | M::ResetAfterStop => {
                leave(state);
                return None;
            }
            _ => return Some(Task::none()),
        }
    }
    None
}

fn key_action(key: Named, shift: bool) -> Option<Action> {
    Some(match key {
        Named::ArrowLeft => Action::Left,
        Named::ArrowRight => Action::Right,
        Named::ArrowUp => Action::Up,
        Named::ArrowDown => Action::Down,
        Named::Tab if shift => Action::BackTab,
        Named::Tab => Action::Tab,
        Named::Enter | Named::Space => Action::Activate,
        Named::Escape | Named::Backspace => Action::Back,
        _ => return None,
    })
}

pub(crate) fn subscription(state: &State) -> Subscription<DomainMessage> {
    if state.domains.player.state.cues.replaying {
        return Subscription::none();
    }
    let mut subscriptions = Vec::new();
    let now = Instant::now();
    let end = state.cut.end.as_deref();
    if let Some(e) = end {
        let age = now.saturating_duration_since(e.since);
        let idle = now.saturating_duration_since(e.touched);
        let animate = !state.domains.settings.display.reduce_poster_motion
            && ((matches!(e.phase, Phase::Held | Phase::Releasing)
                && age <= TRANSITION)
                || (now >= e.reveal
                    && now.duration_since(e.reveal) < TRANSITION)
                || (idle + TRANSITION >= e.dim_at() && idle < e.dim_at()));
        let running = if e.phase == Phase::Linked {
            age <= OFFER
        } else {
            !e.asleep(now)
        };
        if running {
            let step = if animate {
                16
            } else if e.clip.is_some() {
                80
            } else {
                120
            };
            subscriptions.push(
                iced::time::every(Duration::from_millis(step))
                    .map(|_| msg(Uuid::nil(), Event::Tick)),
            );
        }
    }
    let window = if state.windows.player_overlay_state()
        == PlayerOverlayWindowState::Active
    {
        state.windows.get(WindowKind::PlayerOverlay)
    } else {
        state.windows.get(WindowKind::Main)
    };
    if let Some(window) = window
        && !state.domains.search.state.presentation.is_open()
        && !crate::domains::ui::messages::subscriptions::covered(state)
    {
        if let Some(e) = end.filter(|_| modal(state)) {
            subscriptions.push(
                event::listen_with(|event, status, id| {
                    Some((event, status, id))
                })
                .with((e.id, window))
                .filter_map(
                    |((scope, window), (event, status, id))| {
                        if window != id || status == event::Status::Captured {
                            return None;
                        }
                        let iced::Event::Keyboard(
                            keyboard::Event::KeyPressed {
                                key: KeyboardKey::Named(key),
                                modifiers,
                                repeat,
                                ..
                            },
                        ) = event
                        else {
                            return None;
                        };
                        if repeat || modifiers.command() || modifiers.alt() {
                            return None;
                        }
                        Some(msg(
                            scope,
                            Event::Act(key_action(key, modifiers.shift())?),
                        ))
                    },
                ),
            );
        } else if !state.interface_mode.is_tenfoot()
            && (state.cut.watch.is_some() || end.is_some())
            && !state.domains.player.state.menu_is_open()
        {
            let boundary = end.filter(|_| can_cross(state)).map(|e| e.id);
            subscriptions.push(
                event::listen_with(|event, status, id| {
                    Some((event, status, id))
                })
                .with((window, boundary))
                .filter_map(
                    |((window, boundary), (event, status, id))| {
                        if window != id || status == event::Status::Captured {
                            return None;
                        }
                        let iced::Event::Keyboard(
                            keyboard::Event::KeyPressed {
                                key: KeyboardKey::Named(key),
                                modifiers,
                                repeat: false,
                                ..
                            },
                        ) = event
                        else {
                            return None;
                        };
                        if modifiers.command() || modifiers.alt() {
                            return None;
                        }
                        match key {
                            Named::ArrowLeft if modifiers.is_empty() => {
                                Some(msg(boundary?, Event::Act(Action::Return)))
                            }
                            Named::Tab => Some(msg(
                                Uuid::nil(),
                                Event::Cycle(modifiers.shift()),
                            )),
                            Named::Enter => {
                                Some(msg(Uuid::nil(), Event::Select))
                            }
                            _ => None,
                        }
                    },
                ),
            );
        }
    }
    Subscription::batch(subscriptions)
}

pub(super) fn keyboard(
    state: &mut State,
    activate: bool,
    reverse: bool,
) -> DomainUpdateResult {
    use SpatialAction::*;
    use SpatialDirection::*;
    if state.domains.player.state.cues.replaying {
        return DomainUpdateResult::task(Task::none());
    }
    if !state.domains.player.state.controls {
        state.domains.player.state.update_controls(true);
        return DomainUpdateResult::task(Task::none());
    }
    let action = if activate {
        Activate
    } else if reverse {
        match state.cut.action_focus {
            None if stop_message(state).is_some() => {
                state.cut.action_focus = Some(Action::StopOnce);
                state.domains.player.state.update_controls(true);
                return DomainUpdateResult::task(Task::none());
            }
            Some(Action::StopOnce) if state.cut.end.is_some() => Move(Left),
            Some(_) => Move(Down),
            None => Move(Up),
        }
    } else {
        match state.cut.action_focus {
            Some(Action::Return) if stop_message(state).is_some() => {
                Move(Right)
            }
            Some(_) => Move(Down),
            None => Move(Up),
        }
    };
    spatial(state, action)
        .unwrap_or_else(|| DomainUpdateResult::task(Task::none()))
}
