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
use std::time::Instant;
mod bar;

#[cfg(test)]
use bar::boundaries;
pub(crate) use bar::{
    QuickAction, can_jump, clocks, label, quick_action, seek_bar, titles,
    transport,
};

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
    // Record starts at the live edge, even when the user is watching on
    // delay. Confirm that explicitly and expire the prompt on inactivity.
    armed: Option<Intent>,
    feedback: Option<(Instant, String)>,
    pending: Option<ChannelStep>,
}

#[derive(Debug)]
struct Intent {
    requested: Instant,
    // A rollover must not turn confirmation for one broadcast into
    // consent for the next one.
    listing: Option<AirTime>,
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
    Restart(Published),
    Tuned(Box<TuneResult>),
    Heartbeat(Uuid),
    Check(Uuid, Result<Reception, (String, Option<u16>)>),
    Jump,
    Quick,
    Disarm,
    Switch(i32),
    Settle(Uuid),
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
    pub(super) fn saved(&mut self, channel: Uuid, summary: &str) {
        if matches!(self.target,Tune::Channel{channel:id} if id==channel) {
            self.feedback = Some((Instant::now(), summary.into()));
        }
    }
    fn receipt(&self) -> Option<&str> {
        self.feedback
            .as_ref()
            .filter(|(t, _)| t.elapsed() < Duration::from_secs(9))
            .map(|(_, v)| v.as_str())
    }
    fn on_air(&self) -> Option<&AirTime> {
        let air = self.status.air.as_ref()?;
        title_at(
            air,
            air.now
                .saturating_add(self.received.elapsed().as_secs() as i64),
        )
        .0
    }
    fn confirming(&self) -> bool {
        self.armed.as_ref().is_some_and(|intent| {
            intent.requested.elapsed() < Duration::from_secs(10)
                && intent.listing.as_ref() == self.on_air()
                && !self.status.ended
                && self.status.air.as_ref().is_some_and(|a| {
                    a.can_record && a.own_recording == Some(false)
                })
        })
    }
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
            // The decoder can already be playing a newer segment than
            // the end in our last heartbeat. Counting that interval twice
            // makes the delay jump when the next report arrives.
            .saturating_sub(
                self.drag
                    .unwrap_or_else(|| self.cursor_time(state))
                    .max(self.status.start_ms),
            )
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

pub(crate) fn return_hint(state: &State) -> Option<&'static str> {
    Some(match current(state)?.target {
        Tune::Channel { .. } => {
            "The live buffer ends when you switch. Tune in again at the live edge."
        }
        Tune::Recording { .. } => {
            "You can return to this recording in the guide."
        }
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
        session.armed = None;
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
        if let Some(s) = &mut live_mut(state).screen {
            s.pending = None;
        }
        return idle();
    };
    let id = current(state)
        .and_then(|s| s.pending)
        .map_or_else(Uuid::new_v4, |s| s.id);
    let s = live_mut(state);
    s.tuning = Some(id);
    s.error = None;
    s.notice = None;
    s.follow_up = None;
    DomainUpdateResult::task(task(
        epoch(state),
        async move {
            let compatible = cfg!(all(
                feature = "webos",
                target_os = "linux",
                not(feature = "mpv-vulkan-composited")
            ));
            let result = match api.tune_as(target, compatible).await {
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

#[derive(Debug, Clone, Copy)]
struct ChannelStep {
    id: Uuid,
    offset: usize,
    index: usize,
}

impl ChannelStep {
    fn new(
        offset: usize,
        index: usize,
        delta: i32,
        total: usize,
    ) -> Option<Self> {
        let (offset, index) = adjacent(offset, index, delta, total)?;
        Some(Self {
            id: Uuid::new_v4(),
            offset,
            index,
        })
    }

    fn caption(self, state: &State) -> String {
        let tv = live(state);
        let target = tv
            .guide
            .as_ref()
            .filter(|_| self.offset == tv.offset)
            .and_then(|g| g.channels.get(self.index));
        if let Some(station) = target {
            let name = format!("{}  {}", station.number, station.name);
            format!("Tuning   {}", name.trim())
        } else {
            format!(
                "Tuning   Channel {} in this list",
                self.offset + self.index + 1
            )
        }
    }
}

// A held channel key moves the preview immediately. Only open the last
// destination, and never issue two requests for the same account in parallel.
fn settle(state: &State) -> Task<DomainMessage> {
    let Some(step) = current(state).and_then(|s| s.pending) else {
        return Task::none();
    };
    task(
        epoch(state),
        async { tokio::time::sleep(Duration::from_millis(280)).await },
        move |()| wrap(message(Action::Settle(step.id))),
    )
}

fn step_channel(state: &mut State, delta: i32) -> DomainUpdateResult {
    let Some(session) = current(state) else {
        return idle();
    };
    let Tune::Channel { channel } = session.target else {
        return idle();
    };
    let tv = live(state);
    let Some(guide) = &tv.guide else {
        return idle();
    };
    let Some(index) = guide.channels.iter().position(|row| row.id == channel)
    else {
        return idle();
    };
    let (from, row) = session
        .pending
        .map_or((tv.offset, index), |s| (s.offset, s.index));
    let Some(step) = ChannelStep::new(from, row, delta, guide.total) else {
        return idle();
    };
    let waiting = tv.tuning.is_some();
    let back = !waiting && (step.offset, step.index) == (tv.offset, index);
    if let Some(s) = &mut live_mut(state).screen {
        s.pending = (!back).then_some(step);
        s.armed = None;
    }
    if waiting || back {
        idle()
    } else {
        DomainUpdateResult::task(settle(state))
    }
}

pub(super) fn update(state: &mut State, action: Action) -> DomainUpdateResult {
    match action {
        Action::Play(media) | Action::Restart(media) => {
            use ferrex_model::MediaID;
            let id = if media.series.is_some() {
                MediaID::Episode(media.item.into())
            } else {
                MediaID::Movie(media.item.into())
            };
            playback_ui::update_playback_ui(
                state,
                if matches!(action, Action::Restart(_)) {
                    PlaybackMessage::PlayMediaWithIdFromStart(id)
                } else {
                    PlaybackMessage::PlayMediaWithId(id)
                },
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
            let pending = current(state)
                .and_then(|s| s.pending)
                .filter(|step| step.id != id);
            let (screen, status) = match result {
                Ok(pair) => pair,
                Err(error) => {
                    if let Some(old) = &mut live_mut(state).screen {
                        old.pending = pending;
                        old.feedback = Some((Instant::now(), error));
                        return DomainUpdateResult::task(settle(state));
                    } else {
                        live_mut(state).error = Some(error)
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
                armed: None,
                feedback: None,
                pending,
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
            r.task = Task::batch([r.task, pulse, settle(state)]);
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
                    api.renew(id, position).await.map_err(|e| {
                        let hint = if matches!(e.status, Some(404 | 410)) {
                            "This viewing session ended. It may be open on another screen. Choose Watch to reopen it here.".to_owned()
                        } else {
                            explain(&e)
                        };
                        (hint, e.status)
                    })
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
            // The server retires the old screen before the reply for its
            // replacement arrives. A heartbeat for that old ID must not stop
            // the new player. A genuine revocation still ends playback.
            if matches!(result, Err((_, Some(404 | 410))))
                && live(state).tuning.is_some()
                && let Some(s) = current(state)
                    .filter(|s| s.pending.is_some() && s.api.current())
            {
                return DomainUpdateResult::task(poll_screen(state, s));
            }
            let Some(s) = &mut live_mut(state).screen else {
                return idle();
            };
            match result {
                Ok(status) => {
                    if status
                        .air
                        .as_ref()
                        .is_some_and(|a| a.own_recording == Some(true))
                    {
                        s.armed = None;
                    }
                    s.status = status;
                    s.received = Instant::now();
                    s.failures = 0;
                }
                Err((e, status)) => {
                    let retired = matches!(status, Some(401 | 403 | 404 | 410));
                    s.failures += 1;
                    if retired || s.failures >= 3 || !s.api.current() {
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
        Action::Switch(delta) => step_channel(state, delta),
        Action::Settle(id) => {
            let tv = live(state);
            let Some(ChannelStep { offset, index, .. }) = current(state)
                .and_then(|s| s.pending)
                .filter(|s| s.id == id && tv.tuning.is_none())
            else {
                return idle();
            };
            if offset == tv.offset
                && let Some(station) =
                    tv.guide.as_ref().and_then(|g| g.channels.get(index))
            {
                let target = Tune::Channel {
                    channel: station.id,
                };
                if current(state).is_some_and(|s| s.target == target) {
                    if let Some(s) = &mut live_mut(state).screen {
                        s.pending = None;
                    }
                    return idle();
                }
                return watch(state, target, None);
            }
            let Some(api) = state.api_service.broadcast_api() else {
                if let Some(s) = &mut live_mut(state).screen {
                    s.pending = None;
                }
                return idle();
            };
            let mut query = tv.query();
            query.offset = offset;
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
            if current(state)
                .and_then(|s| s.pending)
                .is_none_or(|p| p.id != id)
            {
                return DomainUpdateResult::task(settle(state));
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
                        screen.pending = None;
                        screen.feedback = Some((Instant::now(), reason));
                    }
                    return idle();
                }
            };
            watch(state, Tune::Channel { channel }, Some((offset, guide)))
        }
        Action::Disarm => {
            if let Some(s) = live_mut(state).screen.as_mut() {
                s.armed = None;
            }
            idle()
        }
        Action::Quick => {
            let Some(s) = current(state) else {
                return idle();
            };
            let Some(action) = quick_action(state) else {
                return idle();
            };
            match action {
                QuickAction::Beginning => {
                    return load(state, s.status.start_ms, Start::Play);
                }
                QuickAction::Record | QuickAction::Retry => {
                    if let Some(s) = live_mut(state).screen.as_mut() {
                        s.armed = Some(Intent {
                            requested: Instant::now(),
                            listing: s.on_air().cloned(),
                        });
                    }
                    return idle();
                }
                QuickAction::Confirm => {}
            }
            let Some(air) = &s.status.air else {
                return idle();
            };
            let channel = air.channel;
            let expected_airing =
                s.armed.as_ref().and_then(|intent| intent.listing.clone());
            let command =
                retry_recording(state, channel, expected_airing.as_ref())
                    .cloned()
                    .unwrap_or_else(|| Command::Schedule {
                        request: Uuid::new_v4(),
                        channel,
                        schedule: Schedule::Now {
                            seconds: expected_airing.is_none().then_some(3600),
                        },
                        expected_airing,
                        options: Options::default(),
                    });
            if let Some(s) = live_mut(state).screen.as_mut() {
                s.armed = None;
            }
            super::update(state, Message::Send(command))
        }
        Action::Jump => {
            let Some(s) = current(state).filter(|s| !s.status.ended) else {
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
    if s.confirming()
        && matches!(
            m,
            PlayerMessage::HideControls | PlayerMessage::NavigateBack
        )
    {
        return Some(update(state, Action::Disarm));
    }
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
        PlayerMessage::ToggleQueue => Action::Quick,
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

/// Titles and clocks are relative to the selected frame. The guide may be
/// showing a different date or only search results while the player is open.
fn wall_time(r: &Reception, at: u64) -> Option<i64> {
    let first = r.first_ms?;
    let offset = at.saturating_sub(r.start_ms).min(r.duration_ms);
    Some(
        first
            .saturating_add(i64::try_from(offset).ok()?)
            .div_euclid(1000),
    )
}

// Keep the request identity across a lost response. A change of channel
// or listing (even one within the same time slot) is a different booking.
fn retry_recording<'a>(
    state: &'a State,
    channel: Uuid,
    airing: Option<&AirTime>,
) -> Option<&'a Command> {
    let command = live(state).uncertain.as_ref()?;
    let Command::Schedule {
        channel: target,
        schedule: Schedule::Now { .. },
        expected_airing,
        ..
    } = command
    else {
        return None;
    };
    (*target == channel && expected_airing.as_ref() == airing)
        .then_some(command)
}

fn title_at(air: &OnAir, at: i64) -> (Option<&AirTime>, Option<&AirTime>) {
    let playing = air.listings.iter().find(|p| p.start <= at && at < p.end);
    let next = air.listings.iter().find(|p| {
        p.start > at && playing.is_none_or(|shown| p.start >= shown.end)
    });
    (playing, next)
}

#[cfg(test)]
mod switching_tests {
    use super::*;
    use ferrex_player_playback::contract::PlaybackTarget;

    fn tuned_player() -> State {
        let mut state = State::new("http://127.0.0.1:9".into());
        let channel = Uuid::new_v4();
        let player = &mut state.domains.player.state;
        player.controls = true;
        player.untitled = Some(Untitled::Broadcast("Nature".into()));
        let attempt = player.playback_attempt;
        let api = state.api_service.broadcast_api().unwrap();
        let status = Reception {
            start_ms: 10_000,
            duration_ms: 100_000,
            first_ms: Some(100_000),
            ended: false,
            problem: None,
            air: Some(OnAir {
                channel,
                station: "Nature".into(),
                number: "7".into(),
                now: 200,
                can_record: true,
                own_recording: Some(false),
                listings: vec![
                    AirTime {
                        season: None,
                        episode: None,
                        end_inferred: false,
                        start: 100,
                        end: 175,
                        title: "Earlier".into(),
                        subtitle: None,
                    },
                    AirTime {
                        season: None,
                        episode: None,
                        end_inferred: false,
                        start: 175,
                        end: 225,
                        title: "Current".into(),
                        subtitle: Some("Night tide".into()),
                    },
                    AirTime {
                        season: None,
                        episode: None,
                        end_inferred: false,
                        start: 225,
                        end: 325,
                        title: "Next".into(),
                        subtitle: None,
                    },
                ],
            }),
        };
        live_mut(&mut state).screen = Some(Session {
            api,
            screen: Screen {
                id: Uuid::new_v4(),
                manifest: String::new(),
                window_seconds: 600,
                start_at_beginning: false,
            },
            target: Tune::Channel { channel },
            status,
            attempt,
            cursor: 25_000,
            drag: None,
            received: Instant::now(),
            failures: 0,
            armed: None,
            feedback: None,
            pending: None,
        });
        state
    }

    #[tokio::test]
    async fn rapid_channel_keys_preview_the_last_choice_and_skip_superseded_tunes()
     {
        let mut state = tuned_player();
        state.domains.ui.state.view = ViewState::Player;
        let (mut tv, _, _) = super::super::tests::fixture();
        let guide = tv.guide.as_mut().unwrap();
        let Tune::Channel { channel } = current(&state).unwrap().target else {
            unreachable!()
        };
        guide.channels[0].id = channel;
        for name in ["Forest", "Cinema", "Sport"] {
            let mut station = guide.channels[0].clone();
            station.id = Uuid::new_v4();
            station.name = name.into();
            guide.channels.push(station);
        }
        guide.total = guide.channels.len();
        live_mut(&mut state).guide = tv.guide;
        drop(update(&mut state, Action::Quick));
        assert_eq!(quick_action(&state), Some(QuickAction::Confirm));
        drop(update(&mut state, Action::Switch(1)));
        let first = current(&state).unwrap().pending.unwrap().id;
        assert!(label(&state).contains("Forest"));
        assert!(quick_action(&state).is_none());
        drop(update(&mut state, Action::Switch(1)));
        assert!(label(&state).contains("Cinema"));
        drop(update(&mut state, Action::Settle(first)));
        assert!(live(&state).tuning.is_none());
        drop(update(&mut state, Action::Switch(-1)));
        drop(update(&mut state, Action::Switch(-1)));
        assert!(current(&state).unwrap().pending.is_none());
        assert_eq!(quick_action(&state), Some(QuickAction::Record));
        drop(update(&mut state, Action::Switch(-1)));
        let open = current(&state).unwrap().pending.unwrap().id;
        drop(update(&mut state, Action::Settle(open)));
        assert_eq!(live(&state).tuning, Some(open));
        drop(update(&mut state, Action::Switch(-1)));
        assert!(label(&state).contains("Cinema"));
        let s = current(&state).unwrap();
        let response = TuneResult {
            id: open,
            target: s.target,
            api: s.api.clone(),
            page: None,
            result: Err("Unavailable".to_string()),
        };
        drop(update(&mut state, Action::Tuned(Box::new(response))));
        let last = current(&state).unwrap().pending.unwrap().id;
        assert_ne!(last, open);
        assert!(label(&state).contains("Cinema"));
        assert!(live(&state).tuning.is_none());
        drop(release_screen(&mut state, None));
        drop(update(&mut state, Action::Settle(last)));
        assert!(live(&state).tuning.is_none());
    }

    #[tokio::test]
    async fn retry_belongs_to_the_same_channel_and_confirmed_airing() {
        let mut state = tuned_player();
        let session = current(&state).unwrap();
        let channel = session.status.air.as_ref().unwrap().channel;
        let request = Uuid::new_v4();
        let listing = session.on_air().cloned();
        let command = Command::Schedule {
            request,
            channel,
            schedule: Schedule::Now { seconds: None },
            expected_airing: listing.clone(),
            options: Options::default(),
        };
        live_mut(&mut state).uncertain = Some(command);
        assert_eq!(quick_action(&state), Some(QuickAction::Retry));
        assert!(matches!(
            retry_recording(&state, channel, listing.as_ref()),
            Some(Command::Schedule { request: id, .. }) if *id == request
        ));
        assert!(retry_recording(&state, channel, None).is_none());
        assert!(
            retry_recording(&state, Uuid::new_v4(), listing.as_ref()).is_none()
        );
        drop(update(&mut state, Action::Quick));
        assert_eq!(quick_action(&state), Some(QuickAction::Confirm));
        let air = live_mut(&mut state)
            .screen
            .as_mut()
            .unwrap()
            .status
            .air
            .as_mut()
            .unwrap();
        air.now = 226;
        assert_eq!(quick_action(&state), Some(QuickAction::Record));
    }

    #[tokio::test]
    async fn confirming_live_capture_follows_the_live_listing_and_back_cancels()
    {
        let mut state = tuned_player();
        assert!(titles(&state).unwrap().0.ends_with("Earlier"));
        assert!(titles(&state).unwrap().1.unwrap().starts_with("Live now"));
        assert_eq!(quick_action(&state), Some(QuickAction::Record));
        drop(update(&mut state, Action::Quick));
        assert_eq!(quick_action(&state), Some(QuickAction::Confirm));
        assert!(label(&state).contains(&view::time(225)));
        assert!(label(&state).contains("Current"));
        assert!(!label(&state).contains("“Earlier”"));
        assert_eq!(clocks(&state), Some((view::time(100), view::time(200))));
        assert_eq!(boundaries(&current(&state).unwrap().status), vec![0.75]);
        drop(update(&mut state, Action::Disarm));
        assert_eq!(quick_action(&state), Some(QuickAction::Record));
        drop(update(&mut state, Action::Quick));
        assert!(intercept(&mut state, &PlayerMessage::NavigateBack).is_some());
        assert_eq!(quick_action(&state), Some(QuickAction::Record));
        drop(update(&mut state, Action::Quick));
        live_mut(&mut state)
            .screen
            .as_mut()
            .unwrap()
            .status
            .air
            .as_mut()
            .unwrap()
            .listings[1]
            .title = "Replacement".into();
        // A different title in the same timeslot also needs fresh consent.
        assert_eq!(quick_action(&state), Some(QuickAction::Record));
        drop(update(&mut state, Action::Quick));
        assert!(live(&state).writing.is_none());
        assert!(label(&state).contains("Replacement"));
        let s = live_mut(&mut state).screen.as_mut().unwrap();
        s.status.air.as_mut().unwrap().now = 226;
        assert_eq!(quick_action(&state), Some(QuickAction::Record));
        drop(update(&mut state, Action::Quick));
        assert!(live(&state).writing.is_none());
        assert_eq!(quick_action(&state), Some(QuickAction::Confirm));
        assert!(label(&state).contains(&view::time(325)));
        assert!(label(&state).contains("Next"));
        live_mut(&mut state)
            .screen
            .as_mut()
            .unwrap()
            .status
            .air
            .as_mut()
            .unwrap()
            .own_recording = None;
        assert_eq!(quick_action(&state), None);
        assert!(!label(&state).contains("Record live"));
    }

    #[test]
    fn titles_track_the_buffered_frame_and_do_not_fill_a_gap() {
        let air = OnAir {
            channel: Uuid::new_v4(),
            station: "Channel".into(),
            number: "8".into(),
            now: 190,
            can_record: true,
            own_recording: Some(false),
            listings: vec![
                AirTime {
                    season: None,
                    episode: None,
                    end_inferred: false,
                    start: 10,
                    end: 120,
                    title: "Earlier".into(),
                    subtitle: None,
                },
                AirTime {
                    season: None,
                    episode: None,
                    end_inferred: false,
                    start: 132,
                    end: 240,
                    title: "Current".into(),
                    subtitle: None,
                },
            ],
        };
        let mut r = Reception {
            start_ms: 30_000,
            duration_ms: 80_000,
            first_ms: Some(110_000),
            ended: false,
            problem: None,
            air: Some(air.clone()),
        };
        let at = wall_time(&r, 35_000).unwrap();
        assert_eq!(at, 115);
        let (earlier, next) = title_at(&air, at);
        assert_eq!(earlier.unwrap().title, "Earlier");
        assert_eq!(next.unwrap().title, "Current");
        assert!(title_at(&air, wall_time(&r, 40_000).unwrap()).0.is_none());
        assert_eq!(
            title_at(&air, wall_time(&r, 52_000).unwrap())
                .0
                .unwrap()
                .title,
            "Current"
        );
        r.start_ms += 20_000;
        r.first_ms = Some(130_000);
        assert_eq!(wall_time(&r, 52_000), Some(132));
        r.first_ms = None;
        assert_eq!(wall_time(&r, 52_000), None);
    }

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
