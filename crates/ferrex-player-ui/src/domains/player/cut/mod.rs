//! The cut belongs to a local playback visit. One side is a bounded memory
//! of the finished title. The other is either a choice or the very same
//! ordinary decoder, paused in place.
mod handoff;
mod input;
mod moments;
mod order;
#[cfg(test)]
mod tests;
mod view;

use crate::{
    activity::{Activity, activity},
    common::messages::{
        ContentTaskAuthority, DomainMessage, DomainUpdateResult,
    },
    domains::{
        library::series,
        ui::{
            messages::UiMessage,
            playback_ui::{self, PlaybackMessage},
            types::ViewState,
        },
    },
    state::State,
};
use ferrex_core::{
    api::types::catalog::MarkerKind,
    player_prelude::{EpisodeID, Media, MediaID, SeriesLike},
};
use ferrex_player_playback::{
    PlayerMessage,
    channel_mode::PlaybackContext,
    contract::{
        EndReason, PlaybackState, SessionGeneration, TrackPreferenceIntent,
    },
    cut::{Excerpt, Replay},
    update::PlaybackEpisodeNavigator,
};
use iced::{Task, widget::image::Handle};
use moments::{Moment, Reel};
use order::Following;
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};
use uuid::Uuid;

#[cfg(test)]
pub(crate) use input::stop_message as toggle_stop_for_test;
pub(crate) use input::{
    can_cross, intercept, local_input, spatial, subscription,
};
pub(crate) use view::{controls_row, overlay};

const BLACK: Duration = Duration::from_secs(1);
const QUIET: Duration = Duration::from_millis(2600);
const OFFER: Duration = Duration::from_millis(4500);
const TRANSITION: Duration = Duration::from_millis(340);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    attempt: u64,
    generation: SessionGeneration,
    media: MediaID,
}

impl Key {
    fn current(state: &State) -> Option<Self> {
        let p = &state.domains.player.state;
        Some(Self {
            attempt: p.playback_attempt,
            generation: p.playback_generation,
            media: p.current_media_id?,
        })
    }
}

struct Watching {
    key: Key,
    authority: ContentTaskAuthority,
    reel: Reel,
    stop: bool,
    recovering: bool,
}

#[derive(Default)]
pub(crate) struct Controller {
    watch: Option<Watching>,
    end: Option<Box<Ending>>,
    action_focus: Option<Action>,
}

impl Controller {
    pub(crate) fn focus_changed(
        &mut self,
        player: &ferrex_player_playback::PlayerDomainState,
    ) {
        if let Some(watch) = &mut self.watch {
            watch.reel.visibility_changed(player.playback_snapshot());
        }
    }
}

// Diagnostics can name the phase without leaking a frame, title or ticket.
impl std::fmt::Debug for Controller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cut")
            .field("phase", &self.end.as_ref().map(|end| end.phase))
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Replay,
    Forward,
    Done,
    Again,
    Look,
    Stay,
    Earlier,
    Later,
    Waiting,
    Return,
    StopOnce,
    Back,
    Left,
    Right,
    Up,
    Down,
    Activate,
    Wake,
    Tab,
    BackTab,
}

#[derive(Clone)]
pub struct Message {
    scope: Uuid,
    event: Event,
}

#[derive(Clone)]
enum Event {
    Order(Uuid, Option<EpisodeOrder>),
    Finished(Key),
    Tick,
    Act(Action),
    Hover(Action),
    ToggleStop(Key),
    Focus(Key, Option<Action>),
    Cycle(bool),
    Select,
    Prepared(Uuid, Option<Box<Excerpt>>),
}

impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cut")
    }
}

fn msg(scope: Uuid, event: Event) -> DomainMessage {
    DomainMessage::Ui(UiMessage::Cut(Message { scope, event }))
}

pub(super) fn finished(
    attempt: u64,
    generation: SessionGeneration,
    media: MediaID,
) -> DomainMessage {
    msg(
        Uuid::nil(),
        Event::Finished(Key {
            attempt,
            generation,
            media,
        }),
    )
}

fn output_is_local(state: &State) -> bool {
    state.is_authenticated
        && crate::remote::local_output(state)
        && !state.playback_runtime.stop_pending
        && state.playback_runtime.dispatching.is_none()
        && state.playback_runtime.pending.is_empty()
        && !state
            .playback_runtime
            .operations
            .as_ref()
            .is_some_and(|receiver| {
                receiver.native_publication_deferred()
                    || receiver.transfer_in_progress()
            })
        && state
            .playback_runtime
            .session_projection()
            .is_none_or(|s| s.blocker.is_none())
        && !crate::domains::ui::catalog::minimized(state)
}

pub(super) fn eligible(state: &State) -> bool {
    if crate::domains::ui::playback_ui::orders::owns(state) {
        return false;
    }
    let p = &state.domains.player.state;
    matches!(
        p.current_media_id,
        Some(MediaID::Movie(_) | MediaID::Episode(_))
    ) && p.untitled.is_none()
        && matches!(p.playback_context, PlaybackContext::Ordinary)
        && matches!(state.domains.ui.state.view, ViewState::Player)
        && activity(state) == Activity::Alone
        && output_is_local(state)
        && state.connection.authority().is_some()
        && !p.companion_start_pending()
        && !p.ordinary_recovery_pending
        && p.pending_identified_playback.is_none()
        && p.pending_channel_ticket.is_none()
}

fn tag() -> u64 {
    static TAG: AtomicU64 = AtomicU64::new(1);
    TAG.fetch_add(1, Ordering::Relaxed)
}

fn in_marker(state: &State, position: Duration) -> bool {
    if playback_ui::ordinary::cues::inside_offer(state, position) {
        return true;
    }
    let at = position.as_millis() as u64;
    let p = &state.domains.player.state;
    p.current_source
        .as_ref()
        .filter(|_| p.plays_own_file())
        .and_then(|s| s.episode_sequence())
        .is_some_and(|order| {
            order.markers.iter().take(64).any(|m| {
                matches!(
                    m.kind,
                    MarkerKind::Opening
                        | MarkerKind::Ending
                        | MarkerKind::Recap
                        | MarkerKind::Preview
                ) && (m.start_ms..m.end_ms).contains(&at)
            })
        })
}

fn observe(state: &mut State, now: Instant) {
    let key = Key::current(state);
    if !eligible(state) {
        // Ordinary delivery can replace its decoder and attempt in the
        // middle of a visit. Keep the viewer's one-time stop, but drop
        // pictures belonging to a now closed source.
        if state.domains.player.state.ordinary_recovery_pending
            && output_is_local(state)
            && activity(state) == Activity::Alone
            && state.cut.watch.as_ref().is_some_and(|watch| {
                watch.stop
                    && watch.authority.is_current(state)
                    && key.is_some_and(|k| watch.key.media == k.media)
            })
        {
            if let Some(watch) = &mut state.cut.watch {
                watch.recovering = true;
                watch.reel = Reel::default();
            }
        } else {
            state.cut.watch = None;
        }
        return;
    }
    let Some(key) = key else {
        return;
    };
    if let Some(watch) = &mut state.cut.watch
        && watch.recovering
        && watch.key.media == key.media
    {
        watch.key = key;
        watch.recovering = false;
    }
    if !state
        .cut
        .watch
        .as_ref()
        .is_some_and(|w| w.key == key && w.authority.is_current(state))
    {
        state.cut.watch =
            ContentTaskAuthority::capture(state).map(|authority| Watching {
                key,
                authority,
                reel: Reel::default(),
                stop: false,
                recovering: false,
            });
    }
    let visible = super::foreground(state);
    let marked = visible
        && state
            .domains
            .player
            .state
            .playback_snapshot()
            .is_some_and(|s| in_marker(state, s.position));
    let Some(watch) = &mut state.cut.watch else {
        return;
    };
    let reel = &mut watch.reel;
    if !visible {
        reel.visibility_changed(state.domains.player.state.playback_snapshot());
        return;
    }
    let p = &mut state.domains.player.state;
    let Some(s) = p.playback_snapshot() else {
        return;
    };
    if s.generation == key.generation {
        reel.remember_tracks(s);
    }
    if s.generation != key.generation
        || p.seeking
        || p.dragging
        || p.story.open
        || p.cues.replaying
        || !p.ordinary_seek_confirmed(s)
        || marked
    {
        reel.interrupt();
        return;
    }
    let Some(video) = &mut p.video_opt else {
        return;
    };
    if video.story_snapshot().is_some() {
        reel.interrupt();
        return;
    }
    if let Some(frame) = video.take_cut_frame() {
        reel.accept(frame, video.snapshot().position);
    }
    let ticket = tag();
    if reel.observe(video.snapshot(), now, ticket)
        && !video.request_cut_frame(ticket)
    {
        reel.unavailable();
    }
}

struct Title {
    key: Key,
    name: String,
    series: Option<String>,
    episode: Option<Number>,
    file: Option<Uuid>,
    tracks: Option<TrackPreferenceIntent>,
    duration: Option<Duration>,
    pictures: Vec<Moment>,
}

#[derive(Clone, Copy)]
struct Number {
    season: u16,
    episode: u16,
}

impl Number {
    fn short(self) -> String {
        format!("S{} E{}", self.season, self.episode)
    }
}

struct Next {
    id: EpisodeID,
    number: Option<Number>,
    rollover: bool,
}

impl Next {
    fn capture(state: &State, id: EpisodeID, previous: Option<Number>) -> Self {
        let number = match state
            .domains
            .ui
            .state
            .repo_accessor
            .get(&MediaID::Episode(id))
        {
            Ok(Media::Episode(ep)) => Some(Number {
                season: ep.season_number.value(),
                episode: ep.episode_number.value(),
            }),
            _ => None,
        };
        let rollover = number
            .zip(previous)
            .is_some_and(|(n, old)| n.season != old.season);
        Self {
            id,
            number,
            rollover,
        }
    }

    /// No title or preview for a picture the viewer has not seen.
    fn card(&self) -> String {
        match self.number {
            Some(n) if self.rollover => {
                format!("Season {} · Episode {}", n.season, n.episode)
            }
            Some(n) => format!("Episode {}", n.episode),
            None => "Next episode".into(),
        }
    }

    fn spoken(&self) -> String {
        match self.number {
            Some(n) if self.rollover => n.short(),
            Some(n) => format!("episode {}", n.episode),
            None => "next episode".into(),
        }
    }
}

impl Title {
    fn capture(state: &State, key: Key, pictures: Vec<Moment>) -> Self {
        let p = &state.domains.player.state;
        let repo = &state.domains.ui.state.repo_accessor;
        let mut title = Self {
            key,
            name: p.display_title().unwrap_or("Finished").to_owned(),
            series: None,
            episode: None,
            file: p
                .current_media
                .as_ref()
                .filter(|f| f.media_id == key.media)
                .map(|f| f.id),
            tracks: p.playback_track_intent(),
            duration: p
                .playback_snapshot()
                .map(|s| s.duration.unwrap_or(s.position))
                .filter(|duration| !duration.is_zero()),
            pictures,
        };
        if let Ok(Media::Episode(ep)) = repo.get(&key.media) {
            if p.current_media.as_ref().is_some_and(|f| f.id == ep.file.id) {
                title.file = Some(ep.file.id);
            }
            title.episode = Some(Number {
                season: ep.season_number.value(),
                episode: ep.episode_number.value(),
            });
            if !ep.details.name.trim().is_empty() {
                title.name = ep.details.name.trim().to_owned();
            }
            if let Ok(Media::Series(series)) =
                repo.get(&MediaID::Series(ep.series_id))
            {
                title.series = Some(series.title().to_owned());
            }
        }
        title
    }
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
enum Phase {
    Checking,
    Opening,
    Choices,
    Looking,
    Linked,
    Freezing,
    Held,
    Interrupted,
    Releasing,
}

struct Frozen {
    file: Option<Uuid>,
    at: Duration,
    ticket: u64,
    image: Option<Handle>,
    requested: bool,
    settled: bool,
}

enum Clip {
    Preparing(Uuid),
    Playing(Replay),
}

type EpisodeOrder =
    std::sync::Arc<ferrex_core::api::types::catalog::EpisodeSequence>;

struct Ending {
    last: Option<&'static str>,
    refresh: Option<Uuid>,
    revised_order: Option<EpisodeOrder>,
    id: Uuid,
    authority: ContentTaskAuthority,
    previous: Title,
    next: Option<Next>,
    unknown: bool,
    auto: bool,
    phase: Phase,
    since: Instant,
    reveal: Instant,
    touched: Instant,
    focus: Action,
    selected: usize,
    bound: u64,
    successor: Option<Key>,
    frozen: Option<Frozen>,
    clip: Option<Clip>,
    clip_since: Instant,
    error: Option<&'static str>,
    closed: bool,
}

/// A private scene can be preparing before it has its own decoder. The
/// successor remains linked, but its controls cannot borrow this surface.
fn controls_available(state: &State) -> bool {
    let p = &state.domains.player.state;
    !p.cues.replaying && !p.menu_is_open() && !p.dragging && !p.seeking
}

pub(crate) fn controls_label(state: &State) -> Option<&'static str> {
    match state.cut.action_focus {
        Some(Action::Return) => Some("Previous ending"),
        Some(Action::StopOnce) => Some("Stop after this episode"),
        _ => None,
    }
}

pub(crate) fn controls_focused(state: &State) -> bool {
    controls_label(state).is_some()
}

pub(crate) fn modal(state: &State) -> bool {
    state
        .cut
        .end
        .as_ref()
        .is_some_and(|end| end.phase != Phase::Linked)
}

pub(crate) fn leave(state: &mut State) {
    if let Some(mut end) = state.cut.end.take() {
        end.close_clip(state);
    }
    state.cut.watch = None;
    state.cut.action_focus = None;
}

pub(crate) fn update(
    state: &mut State,
    message: Message,
) -> DomainUpdateResult {
    let now = Instant::now();
    let empty = || DomainUpdateResult::task(Task::none());
    match message.event {
        Event::Finished(key) => {
            let p = &state.domains.player.state;
            if Some(key) != Key::current(state)
                || p.delivered_eof != Some((key.attempt, key.generation))
                || state
                    .cut
                    .end
                    .as_ref()
                    .is_some_and(|end| end.previous.key == key)
            {
                return empty();
            }
            if !eligible(state) {
                // Ownership changed while final progress was dispatched.
                return super::update::update_player(
                    state,
                    PlayerMessage::EndOfStream,
                );
            }
            let Some(authority) = ContentTaskAuthority::capture(state) else {
                return empty();
            };
            let watch = state
                .cut
                .watch
                .take()
                .filter(|w| w.key == key && w.authority.is_current(state));
            let stop = watch.as_ref().is_some_and(|w| w.stop);
            let mut reel = watch.map(|w| w.reel).unwrap_or_default();
            let tracks = reel.tracks.take();
            let pictures = reel.finish();
            let mut end =
                Ending::new(state, key, authority, pictures, stop, now);
            if tracks.is_some() {
                end.previous.tracks = tracks;
            }
            let result = end.resolve(state, now);
            state.cut.end = Some(Box::new(end));
            state.cut.action_focus = None;
            result
        }
        Event::ToggleStop(key) => {
            if eligible(state)
                && !state.domains.player.state.cues.replaying
                && Key::current(state) == Some(key)
                && let Some(watch) = &mut state.cut.watch
                && watch.key == key
                && matches!(key.media, MediaID::Episode(_))
            {
                watch.stop = !watch.stop;
                state.domains.player.state.update_controls(true);
            }
            empty()
        }
        Event::Tick => empty(),
        Event::Focus(key, focus) => {
            if Key::current(state) == Some(key)
                && !modal(state)
                && controls_available(state)
            {
                state.cut.action_focus = focus;
                state.domains.player.state.update_controls(true);
            }
            empty()
        }
        Event::Cycle(reverse) => input::keyboard(state, false, reverse),
        Event::Select => input::keyboard(state, true, false),
        event => {
            let Some(mut end) = state.cut.end.take() else {
                return empty();
            };
            let result = if message.scope == end.id && end.owns(state) {
                match event {
                    Event::Act(action) => end.act(state, action, now),
                    Event::Hover(action) => {
                        if !end.preparing() && end.clip.is_none() {
                            end.focus = action;
                            end.touched = now;
                        }
                        empty()
                    }
                    Event::Order(request, order) => {
                        end.refreshed(request, order);
                        empty()
                    }
                    Event::Prepared(id, prepared) => {
                        end.prepared(state, id, prepared, now);
                        empty()
                    }
                    _ => empty(),
                }
            } else {
                empty()
            };
            if !end.closed {
                state.cut.end = Some(end);
            }
            result
        }
    }
}

pub(crate) fn synchronize(state: &mut State) -> Task<DomainMessage> {
    let now = Instant::now();
    if !modal(state) {
        observe(state, now);
    }
    if !state.domains.player.state.controls || !controls_available(state) {
        state.cut.action_focus = None;
    }
    let Some(mut end) = state.cut.end.take() else {
        return Task::none();
    };
    let task = if end.owns(state) {
        end.advance(state, now)
    } else {
        end.close_clip(state);
        state.cut.action_focus = None;
        return Task::none();
    };
    if !end.closed {
        state.cut.end = Some(end);
    }
    task
}
