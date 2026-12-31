use super::*;
use crate::domains::{
    player::{messages::PlayerMessage, update::update_player},
    ui::{
        catalog,
        playback_ui::{self, PlaybackMessage},
    },
};
use ferrex_player_playback::{
    contract::{
        PlaybackSnapshot, PlaybackSource, PlaybackState, SessionGeneration,
    },
    state::Untitled,
};
use iced::{
    Element, Length,
    widget::{button, column, container, row, slider, text},
};
use std::time::Instant;

#[derive(Debug)]
pub(super) struct Session {
    api: BroadcastApi,
    screen: Screen,
    target: Tune,
    status: Reception,
    attempt: u64,
    cursor: u64,
    drag: Option<u64>,
    received: Instant,
    failures: u8,
}

#[derive(Clone, Debug)]
pub struct TuneResult {
    id: Uuid,
    target: Tune,
    api: BroadcastApi,
    page: Option<(usize, Box<Guide>)>,
    result: Result<(Screen, Reception), String>,
}

#[derive(Clone, Debug)]
pub enum Action {
    Watch(Tune),
    Play(Published),
    Tuned(Box<TuneResult>),
    Heartbeat(Uuid),
    Check(Uuid, Result<Reception, String>),
    Jump,
    Switch(i32),
    Neighbours(Uuid, usize, usize, Result<Box<Guide>, String>),
    Move(u64),
    Release,
    Seek(u64),
}

pub(super) fn message(action: Action) -> Message {
    Message::Player(action)
}
fn dispatch(action: Action) -> DomainMessage {
    DomainMessage::Ui(ui(message(action)))
}

fn idle() -> DomainUpdateResult {
    DomainUpdateResult::task(Task::none())
}

fn done(
    api: BroadcastApi,
    id: Uuid,
    position_ms: Option<u64>,
) -> Task<DomainMessage> {
    Task::perform(
        async move {
            let _ = api.close(id, position_ms).await;
        },
        |_| DomainMessage::NoOp,
    )
}

/// Stop the upstream promptly on exit, even while the next renewal sleeps.
/// Closing a stale ID cannot cancel a newer screen or a running recording.
pub(crate) fn release_screen(
    state: &mut State,
    position_ms: Option<u64>,
) -> Task<DomainMessage> {
    let tv = live_mut(state);
    tv.tuning = None;
    match tv.screen.take() {
        Some(session) => done(session.api, session.screen.id, position_ms),
        None => Task::none(),
    }
}

fn poll_screen(state: &State, session: &Session) -> Task<DomainMessage> {
    let id = session.screen.id;
    task(
        epoch(state),
        async move { tokio::time::sleep(Duration::from_secs(6)).await },
        move |_| wrap(message(Action::Heartbeat(id))),
    )
}

/// Only a decoded clock counts. A slider preview is not a played position.
pub(crate) fn growing_position(state: &State) -> Option<u64> {
    let session = current(state)?;
    let player = &state.domains.player.state;
    played_position(
        session.target,
        session.cursor,
        player.playback_generation,
        player.playback_snapshot()?,
    )
}

fn played_position(
    target: Tune,
    base: u64,
    expected: SessionGeneration,
    sample: &PlaybackSnapshot,
) -> Option<u64> {
    if !matches!(target, Tune::Recording { .. })
        || sample.generation != expected
        || !matches!(
            sample.state,
            PlaybackState::Playing
                | PlaybackState::Paused
                | PlaybackState::Ended
        )
        || sample.position.is_zero()
    {
        return None;
    }
    Some(base.saturating_add(sample.position.as_millis() as u64))
}

impl Session {
    fn end(&self) -> u64 {
        self.status.start_ms.saturating_add(self.status.duration_ms)
    }
    fn cursor_time(&self, state: &State) -> u64 {
        let elapsed = state
            .domains
            .player
            .state
            .playback_snapshot()
            .map(|p| p.position.as_millis() as u64)
            .unwrap_or(0);
        self.cursor.saturating_add(elapsed)
    }
    fn position(&self, state: &State) -> u64 {
        self.drag
            .unwrap_or_else(|| self.cursor_time(state))
            .clamp(self.status.start_ms, self.end())
    }
    fn expired_pause(&self, state: &State) -> bool {
        self.drag.is_none()
            && self.cursor_time(state) < self.status.start_ms
            && paused(state)
    }
    fn resume_at(&self, state: &State) -> Option<u64> {
        self.expired_pause(state).then_some(self.status.start_ms)
    }
    fn behind(&self, state: &State) -> u64 {
        let pending = if self.status.ended {
            0
        } else {
            self.received.elapsed().as_millis() as u64
        };
        self.end()
            .saturating_add(pending)
            .saturating_sub(self.position(state))
            / 1000
    }
}

fn current(state: &State) -> Option<&Session> {
    let p = &state.domains.player.state;
    live(state).screen.as_ref().filter(|s| {
        matches!(p.untitled, Some(Untitled::Broadcast(_)))
            && p.playback_attempt == s.attempt
    })
}

pub(crate) fn active(state: &State) -> bool {
    current(state).is_some()
}
pub(crate) fn switching(state: &State) -> bool {
    current(state).is_some_and(|s| matches!(s.target, Tune::Channel { .. }))
        && live(state).guide.as_ref().is_some_and(|g| g.total > 1)
}

fn paused(state: &State) -> bool {
    state
        .domains
        .player
        .state
        .video_opt
        .as_ref()
        .is_some_and(|p| p.paused())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Start {
    New,
    Play,
    Seek,
}

fn load(state: &mut State, at: u64, start: Start) -> DomainUpdateResult {
    let admit = start == Start::New;
    let stay_paused = start == Start::Seek && paused(state);
    let Some(session) = &live(state).screen else {
        return idle();
    };
    let Ok(mut url) = session.api.decoder_address(&session.screen) else {
        return idle();
    };
    let label = match session.target {
        Tune::Channel { channel } => live(state)
            .station(channel)
            .map(|c| c.name.as_str())
            .unwrap_or("Live TV"),
        Tune::Recording { recording } => live(state)
            .recorder
            .as_ref()
            .and_then(|d| d.recordings.iter().find(|r| r.id == recording))
            .map(|r| r.programme.title.as_str())
            .unwrap_or("Recording"),
    }
    .to_owned();
    url.query_pairs_mut().append_pair("cursor", &at.to_string());
    let source = PlaybackSource::new(url)
        .with_broadcast()
        .with_title(label.clone());
    let disconnect = if admit {
        playback_ui::origin::capture(state);
        crate::remote::local_start(state)
    } else {
        Task::none()
    };
    let player = &mut state.domains.player.state;
    if admit {
        player.reset();
    } else {
        // A late EOF from the old cursor must not close the new screen.
        player.begin_playback_attempt();
    }
    player.queue = None;
    player.queue_items.clear();
    player.untitled = Some(Untitled::Broadcast(label));
    player.pending_resume_position = None;
    player.start_paused = stay_paused;
    player.last_valid_duration = 0.;
    player.last_valid_position = 0.;
    player.backend_request = catalog::playback::backend_request();
    let attempt = player.playback_attempt;
    if let Some(session) = &mut live_mut(state).screen {
        session.attempt = attempt;
        session.cursor = at;
        session.drag = None;
    }
    let mut r = update_player(state, PlayerMessage::SetStreamSource(source));
    r.task = Task::batch([disconnect, r.task]);
    r
}

fn watch(
    state: &mut State,
    target: Tune,
    page: Option<(usize, Box<Guide>)>,
) -> DomainUpdateResult {
    if live(state).tuning.is_some() {
        return idle();
    }
    if current(state).is_none()
        && (!catalog::playback::can_start(state)
            || !catalog::playback::supported(state))
    {
        live_mut(state).error = Some(
            "Close the other player or connect a video output first.".into(),
        );
        return idle();
    }
    let Some(api) = state.api_service.broadcast_api() else {
        return idle();
    };
    let id = Uuid::new_v4();
    let s = live_mut(state);
    s.tuning = Some(id);
    s.error = None;
    DomainUpdateResult::task(task(
        epoch(state),
        async move {
            let result = match api.tune(target).await {
                Err(e) => Err(explain(&e)),
                Ok(screen) => match api.renew(screen.id, None).await {
                    Ok(r) => Ok((screen, r)),
                    Err(e) => {
                        let _ = api.close(screen.id, None).await;
                        Err(explain(&e))
                    }
                },
            };
            (api, page, result)
        },
        move |(api, page, result)| {
            wrap(message(Action::Tuned(Box::new(TuneResult {
                id,
                target,
                api,
                page,
                result,
            }))))
        },
    ))
}

fn adjacent(
    offset: usize,
    index: usize,
    delta: i32,
    total: usize,
) -> Option<(usize, usize)> {
    let position = offset.checked_add(index)?;
    if total < 2 || position >= total {
        return None;
    }
    let next = (position as i128 + i128::from(delta)).rem_euclid(total as i128)
        as usize;
    (next != position).then_some((next / PAGE * PAGE, next % PAGE))
}

pub(super) fn update(state: &mut State, action: Action) -> DomainUpdateResult {
    match action {
        Action::Play(media) => {
            use ferrex_model::MediaID;
            let id = if media.series.is_some() {
                MediaID::Episode(media.item.into())
            } else {
                MediaID::Movie(media.item.into())
            };
            playback_ui::update_playback_ui(
                state,
                PlaybackMessage::PlayMediaWithId(id),
            )
        }
        Action::Watch(target) => watch(state, target, None),
        Action::Tuned(response) => {
            let TuneResult {
                id,
                target,
                api,
                page,
                result,
            } = *response;
            let selected = live(state).tuning == Some(id);
            if selected {
                live_mut(state).tuning = None;
            }
            let admit = current(state).is_none();
            let visible =
                matches!(state.domains.ui.state.view, ViewState::Channels)
                    && live(state).open;
            if !selected
                || !api.current()
                || (admit && (!visible || !catalog::playback::can_start(state)))
            {
                return DomainUpdateResult::task(result.map_or_else(
                    |_| Task::none(),
                    |(screen, _)| done(api, screen.id, None),
                ));
            }
            let (screen, status) = match result {
                Ok(pair) => pair,
                Err(error) => {
                    live_mut(state).error = Some(error.clone());
                    if let Some(old) = &mut live_mut(state).screen {
                        old.status.problem = Some(error);
                    }
                    return idle();
                }
            };
            let at = if screen.start_at_beginning {
                0
            } else {
                status
                    .start_ms
                    .saturating_add(status.duration_ms.saturating_sub(2000))
            };
            let session = Session {
                api,
                screen,
                status,
                target,
                attempt: 0,
                cursor: at,
                drag: None,
                received: Instant::now(),
                failures: 0,
            };
            let pulse = poll_screen(state, &session);
            let tv = live_mut(state);
            if let Some((offset, guide)) = page {
                tv.loading = None;
                tv.offset = offset;
                tv.guide = Some(*guide);
                if matches!(tv.page, Page::Station(_) | Page::Programme(..)) {
                    tv.go(Page::Guide);
                }
            }
            tv.screen = Some(session);
            let mut r =
                load(state, at, if admit { Start::New } else { Start::Play });
            r.task = Task::batch([r.task, pulse]);
            r
        }
        Action::Heartbeat(id) => {
            let Some(s) =
                live(state).screen.as_ref().filter(|s| s.screen.id == id)
            else {
                return idle();
            };
            let api = s.api.clone();
            let position = growing_position(state);
            DomainUpdateResult::task(task(
                epoch(state),
                async move {
                    api.renew(id, position).await.map_err(|e| explain(&e))
                },
                move |r| wrap(message(Action::Check(id, r))),
            ))
        }
        Action::Check(id, result) => {
            if live(state)
                .screen
                .as_ref()
                .is_none_or(|s| s.screen.id != id)
            {
                return idle();
            }
            if current(state).is_none()
                || !matches!(
                    state.domains.ui.state.view,
                    ViewState::Player | ViewState::LoadingVideo { .. }
                )
            {
                let Some(s) = live_mut(state).screen.take() else {
                    return idle();
                };
                return DomainUpdateResult::task(done(s.api, id, None));
            }
            let Some(s) = &mut live_mut(state).screen else {
                return idle();
            };
            match result {
                Ok(status) => {
                    s.status = status;
                    s.received = Instant::now();
                    s.failures = 0;
                }
                Err(e) => {
                    s.status.problem = Some(e.clone());
                    s.failures += 1;
                    if s.failures >= 3 || !s.api.current() {
                        live_mut(state).error = Some(e);
                        return update_player(state, PlayerMessage::Stop);
                    }
                }
            }
            DomainUpdateResult::task(
                current(state)
                    .map(|s| poll_screen(state, s))
                    .unwrap_or_else(Task::none),
            )
        }
        Action::Switch(delta) => {
            let Some(Tune::Channel { channel }) =
                current(state).map(|s| s.target)
            else {
                return idle();
            };
            let Some(g) = &live(state).guide else {
                return idle();
            };
            let Some(i) = g.channels.iter().position(|s| s.id == channel)
            else {
                return idle();
            };
            let tv = live(state);
            if tv.tuning.is_some() {
                return idle();
            }
            let Some((offset, index)) = adjacent(tv.offset, i, delta, g.total)
            else {
                return idle();
            };
            if offset == tv.offset
                && let Some(station) = g.channels.get(index)
            {
                return watch(
                    state,
                    Tune::Channel {
                        channel: station.id,
                    },
                    None,
                );
            }
            let Some(api) = state.api_service.broadcast_api() else {
                return idle();
            };
            let mut query = tv.query();
            query.offset = offset;
            let id = Uuid::new_v4();
            live_mut(state).tuning = Some(id);
            DomainUpdateResult::task(task(
                epoch(state),
                async move {
                    api.guide(query)
                        .await
                        .map(Box::new)
                        .map_err(|e| explain(&e))
                },
                move |r| {
                    wrap(message(Action::Neighbours(id, offset, index, r)))
                },
            ))
        }
        Action::Neighbours(id, offset, index, result) => {
            if live(state).tuning != Some(id) {
                return idle();
            }
            live_mut(state).tuning = None;
            if !active(state) {
                return idle();
            }
            let (channel, guide) = match result.and_then(|guide| {
                let station = guide.channels.get(index).ok_or_else(|| {
                    "The guide changed. Refresh and try again.".to_string()
                })?;
                Ok((station.id, guide))
            }) {
                Ok(pair) => pair,
                Err(reason) => {
                    if let Some(screen) = &mut live_mut(state).screen {
                        screen.status.problem = Some(reason);
                    }
                    return idle();
                }
            };
            watch(state, Tune::Channel { channel }, Some((offset, guide)))
        }
        Action::Jump => {
            let Some(s) = current(state) else {
                return idle();
            };
            let at = s.end().saturating_sub(1).max(s.status.start_ms);
            load(state, at, Start::Play)
        }
        Action::Seek(at) => {
            let Some(s) = current(state) else {
                return idle();
            };
            load(state, at.clamp(s.status.start_ms, s.end()), Start::Seek)
        }
        Action::Move(at) => {
            if let Some(s) = &mut live_mut(state).screen {
                s.drag = Some(at)
            }
            idle()
        }
        Action::Release => {
            if let Some(at) = current(state).and_then(|s| s.drag) {
                update(state, Action::Seek(at))
            } else {
                idle()
            }
        }
    }
}

/// Desktop shortcuts and TV's spatially focused transport address the same
/// rolling media clock. A decoder restart never creates a second tuner lease.
pub(crate) fn intercept(
    state: &mut State,
    m: &PlayerMessage,
) -> Option<DomainUpdateResult> {
    let s = current(state)?;
    if matches!(m, PlayerMessage::Play | PlayerMessage::PlayPause)
        && let Some(at) = s.resume_at(state)
    {
        return Some(load(state, at, Start::Play));
    }
    let action = match m {
        PlayerMessage::SeekRelative(seconds)
        | PlayerMessage::SeekRelativeWithoutControls(seconds) => Action::Seek(
            s.position(state)
                .saturating_add_signed((seconds * 1000.) as i64),
        ),
        PlayerMessage::Seek(seconds) if seconds.is_finite() => Action::Move(
            s.status
                .start_ms
                .saturating_add((seconds.max(0.) * 1000.) as u64)
                .min(s.end()),
        ),
        PlayerMessage::SeekRelease if s.drag.is_some() => Action::Release,
        PlayerMessage::SeekTo(at) => Action::Seek(
            s.status.start_ms.saturating_add(at.as_millis() as u64),
        ),
        PlayerMessage::OpenOutputPicker => Action::Jump,
        PlayerMessage::PreviousEpisode => Action::Switch(-1),
        PlayerMessage::NextEpisode => Action::Switch(1),
        _ => return None,
    };
    Some(update(state, action))
}

/// Seconds from the oldest available frame and total playable duration.
pub(crate) fn window_time(state: &State) -> Option<(f64, f64)> {
    let s = current(state)?;
    Some((
        s.position(state).saturating_sub(s.status.start_ms) as f64 / 1000.,
        s.status.duration_ms as f64 / 1000.,
    ))
}

pub(crate) fn label(state: &State) -> String {
    let Some(s) = current(state) else {
        return String::new();
    };
    if let Some(problem) = &s.status.problem {
        return problem.clone();
    }
    if s.status.ended {
        return match s.target {
            Tune::Recording { .. } => "Recording finished",
            Tune::Channel { .. } => "Buffered video",
        }
        .into();
    }
    if s.expired_pause(state) {
        return "Paused video expired. Play resumes at the oldest available point.".into();
    }
    let delay = s.behind(state);
    if delay <= 6 {
        "LIVE".into()
    } else {
        format!("{}:{:02} behind live", delay / 60, delay % 60)
    }
}

pub(crate) fn transport(
    state: &State,
    size: iced::Size,
) -> Option<Element<'static, DomainMessage>> {
    let s = current(state)?;
    if !state.domains.player.state.controls {
        return None;
    }
    let scale = state.domains.ui.state.size_provider.scale;
    let jump = button(text("Jump to live").size(15. * scale))
        .on_press(dispatch(Action::Jump));
    let mut actions = row![text(label(state)).size(16. * scale)]
        .align_y(iced::Alignment::Center)
        .spacing(10. * scale);
    if switching(state) && size.width > 600. * scale {
        actions = actions
            .push(button("Channel −").on_press(dispatch(Action::Switch(-1))))
            .push(button("Channel +").on_press(dispatch(Action::Switch(1))));
    }
    let first = s.status.start_ms as f64;
    let seek = slider(
        first..=(s.end() as f64).max(first + 1.),
        s.position(state) as f64,
        |at| dispatch(Action::Move(at as u64)),
    )
    .on_release(dispatch(Action::Release))
    .step(1000.)
    .width(Length::Fill);
    if !s.status.ended {
        actions = actions.push(jump);
    }
    let (elapsed, total) = window_time(state)?;
    let stamp = crate::domains::player::view::format_time;
    let rail = row![
        text(stamp(elapsed)).size(14. * scale),
        seek,
        text(stamp(total)).size(14. * scale)
    ]
    .align_y(iced::Alignment::Center)
    .spacing(10. * scale);
    let pad = if size.width < 480. * scale { 14. } else { 28. };
    Some(
        container(column![actions.wrap(), rail].spacing(5. * scale))
            .width(Length::Fill)
            .padding([0., pad * scale])
            .into(),
    )
}

#[cfg(test)]
mod switching_tests {
    use super::*;
    use ferrex_player_playback::contract::PlaybackTarget;

    #[test]
    fn only_the_current_recording_clock_moves_the_library_resume_point() {
        let id = Uuid::new_v4();
        let recording = Tune::Recording { recording: id };
        let generation = SessionGeneration::new(3);
        let mut clock = PlaybackSnapshot::new(
            generation,
            PlaybackTarget::MPV_INTEGRATED,
            Default::default(),
        );
        clock.position = Duration::from_millis(4_121);
        let read = |s: &PlaybackSnapshot| {
            played_position(recording, 32_000, generation, s)
        };
        assert_eq!(read(&clock), None);
        clock.state = PlaybackState::Paused;
        assert_eq!(read(&clock), Some(36_121));
        assert_eq!(
            played_position(
                Tune::Channel { channel: id },
                32_000,
                generation,
                &clock
            ),
            None
        );
        clock.state = PlaybackState::Seeking;
        assert_eq!(read(&clock), None);
        clock.state = PlaybackState::Playing;
        clock.generation = SessionGeneration::new(2);
        assert_eq!(read(&clock), None);
    }

    #[test]
    fn channel_steps_follow_the_filtered_lineup_across_partial_pages() {
        let all = 2 * PAGE + 1;
        assert_eq!(adjacent(0, PAGE - 1, 1, all), Some((PAGE, 0)));
        assert_eq!(adjacent(PAGE, 0, -1, all), Some((0, PAGE - 1)));
        assert_eq!(adjacent(2 * PAGE, 0, 1, all), Some((0, 0)));
        assert_eq!(adjacent(0, 0, -1, all), Some((2 * PAGE, 0)));
        assert_eq!(adjacent(2 * PAGE, 0, -1, PAGE), None);
        assert_eq!(adjacent(0, 0, 1, 1), None);
    }
}
