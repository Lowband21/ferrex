//! Local media controls. Keyboard and MPRIS input carry the play that
//! accepted them and then go through the usual player command router.
//! A controller, party or shared output keeps its own confirmation policy.
mod bus;

use crate::{
    common::messages::DomainMessage,
    domains::{
        player::messages::PlayerMessage,
        ui::{catalog, channels::broadcast, playback_ui::ordinary},
    },
    state::State,
};
use ferrex_player_playback::contract::PlaybackState;
use iced::{Subscription, event, keyboard};
use std::{
    hash::{Hash, Hasher},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::watch;
use uuid::Uuid;

// This key never leaves the process. D-Bus track identifiers are unrelated
// random values, also renewed on a gapless change with the same decoder.
#[derive(Copy, Clone, Eq, PartialEq)]
struct Binding {
    account: Option<Uuid>,
    attempt: u64,
    generation: u64,
    catalog: Option<Uuid>,
}

#[derive(Clone)]
struct Now {
    binding: Binding,
    token: Uuid,
    title: Option<Arc<str>>,
    paused: bool,
    position: i64,
    read: Instant,
    duration: Option<i64>,
    rate: f64,
    volume: f64,
    seek: bool,
    speed: bool,
    next: bool,
    previous: bool,
}

impl Now {
    fn at(&self, now: Instant) -> i64 {
        let delta = if self.paused {
            0
        } else {
            (now.saturating_duration_since(self.read).as_secs_f64()
                * 1_000_000.
                * self.rate) as i64
        };
        self.position
            .saturating_add(delta)
            .min(self.duration.unwrap_or(i64::MAX))
    }

    fn jumped(&self, old: &Self) -> bool {
        old.token == self.token
            && old.at(self.read).abs_diff(self.position) > 350_000
    }

    fn transport_changed(&self, old: &Self) -> bool {
        self.token != old.token
            || self.title != old.title
            || self.duration != old.duration
            || self.paused != old.paused
            || self.seek != old.seek
            || self.speed != old.speed
            || self.rate != old.rate
            || self.volume != old.volume
            || self.next != old.next
            || self.previous != old.previous
    }

    fn capture(state: &State, prior: Option<&Self>) -> Option<Self> {
        let p = &state.domains.player.state;
        if (!state.is_authenticated
            && !(catalog::plays(state) && catalog::media_keys::saved(state)))
            || state.interface_mode.is_tenfoot()
            || state.endpoint.draining()
            || !crate::remote::standalone_output(state)
            || p.channel_suspended
            || p.story.open
            || p.ordinary_recovery_pending
            || ordinary::cues::previewing(state)
            || !p.has_internal_session()
        {
            return None;
        }
        let sample = p.playback_snapshot()?;
        if sample.generation != p.playback_generation
            || sample.first_playing_position.is_none()
            || !matches!(
                sample.state,
                PlaybackState::Playing
                    | PlaybackState::Paused
                    | PlaybackState::Seeking
                    | PlaybackState::Buffering
            )
        {
            return None;
        }
        let catalog = catalog::media_keys::current(state)?;
        let binding = Binding {
            account: state
                .content_access
                .as_ref()
                .map(|scope| scope.account_id),
            attempt: p.playback_attempt,
            generation: sample.generation.get(),
            catalog: catalog.id,
        };
        let same = prior.filter(|n| n.binding == binding);
        // A catalog title may be intentionally absent. Only ordinary
        // playback may fall back to the already visible presentation.
        let title = if catalog::plays(state) {
            catalog.title
        } else {
            p.presentation_title
                .as_ref()
                .filter(|(id, _)| p.current_media_id == Some(*id))
                .map(|(_, name)| name.as_str())
        }
        .and_then(|name| safe_title(name, same.and_then(|n| n.title.as_ref())));
        let live = broadcast::active(state);
        let duration = (!live)
            .then_some(p.source_duration.unwrap_or(p.last_valid_duration))
            .and_then(micros)
            .filter(|&d| d > 0);
        let (previous, next) =
            crate::domains::ui::playback_ui::orders::steps(state)
                .or(catalog.steps)
                .unwrap_or_else(|| {
                    p.queue.as_ref().map_or((false, false), |queue| {
                        (queue.can_previous, queue.can_next)
                    })
                });
        let rate = if sample.speed.is_finite() && sample.speed > 0. {
            sample.speed
        } else {
            1.
        };
        let volume = if sample.muted || !p.volume.is_finite() {
            0.
        } else {
            p.volume.clamp(0., 1.)
        };
        Some(Self {
            binding,
            token: same.map_or_else(Uuid::new_v4, |n| n.token),
            title,
            paused: match sample.state {
                PlaybackState::Playing => false,
                PlaybackState::Paused => true,
                _ => same.is_some_and(|s| s.paused),
            },
            position: micros(p.last_valid_position).unwrap_or(0),
            read: Instant::now(),
            duration,
            rate,
            volume,
            seek: duration.is_some()
                && sample.capabilities.seek
                && p.seek_controls_enabled(),
            speed: !live && sample.capabilities.speed,
            next: !live && next,
            previous: !live && previous,
        })
    }

    fn accept(&self, request: Request) -> Option<PlayerMessage> {
        if self.token != request.token
            || request.sent.elapsed() > Duration::from_secs(2)
        {
            return None;
        }
        match request.control {
            Control::Pause if !self.paused => Some(PlayerMessage::Pause),
            Control::Play if self.paused => Some(PlayerMessage::Play),
            Control::Stop => Some(PlayerMessage::Stop),
            Control::Position(at)
                if self.seek && at >= 0 && at <= self.duration? =>
            {
                Some(PlayerMessage::SeekTo(Duration::from_micros(at as u64)))
            }
            Control::Volume(v) if v.is_finite() => {
                Some(PlayerMessage::SetVolume(v.clamp(0., 1.)))
            }
            Control::Speed(v) if self.speed && (0.5..=2.).contains(&v) => {
                Some(PlayerMessage::SetPlaybackSpeed(v))
            }
            Control::Next if self.next => Some(PlayerMessage::NextEpisode),
            Control::Previous if self.previous => {
                Some(PlayerMessage::PreviousEpisode)
            }
            _ => None,
        }
    }
}

fn micros(seconds: f64) -> Option<i64> {
    (seconds.is_finite() && seconds >= 0.)
        .then_some((seconds * 1_000_000.) as i64)
}

/// No fallback to a local filename or delivery address on a lock screen.
fn safe_title(name: &str, prior: Option<&Arc<str>>) -> Option<Arc<str>> {
    let name = name.trim();
    if name.is_empty()
        || name.len() > 512
        || name.contains("://")
        || name.starts_with(['/', '~'])
        || name.contains('\\')
        || name.chars().any(char::is_control)
    {
        return None;
    }
    Some(
        prior
            .filter(|v| v.as_ref() == name)
            .cloned()
            .unwrap_or_else(|| Arc::from(name)),
    )
}

#[derive(Clone, Copy)]
enum Control {
    Play,
    Pause,
    Next,
    Previous,
    Stop,
    Position(i64),
    Volume(f64),
    Speed(f64),
}

#[derive(Clone, Copy)]
pub struct Request {
    token: Uuid,
    control: Control,
    sent: Instant,
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LocalMediaControl")
    }
}

impl Request {
    fn new(token: Uuid, control: Control) -> Self {
        Self {
            token,
            control,
            sent: Instant::now(),
        }
    }
}

pub(crate) struct Bridge {
    id: Uuid,
    latest: watch::Sender<Option<Now>>,
}

impl std::fmt::Debug for Bridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MediaControls")
    }
}

impl Default for Bridge {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            latest: watch::channel(None).0,
        }
    }
}

struct Feed {
    id: Uuid,
    rx: watch::Receiver<Option<Now>>,
}

impl Hash for Feed {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state)
    }
}

fn key(
    event: iced::Event,
    status: event::Status,
    _: iced::window::Id,
) -> Option<keyboard::key::Named> {
    use keyboard::{Event::KeyPressed, Key::Named, key::Named::*};
    if let iced::Event::Keyboard(KeyPressed {
        key: Named(key),
        repeat: false,
        modifiers,
        ..
    }) = event
        && status == event::Status::Ignored
        && modifiers.is_empty()
        && matches!(
            key,
            MediaPlay
                | MediaPause
                | MediaPlayPause
                | MediaStop
                | MediaTrackNext
                | MediaTrackPrevious
        )
    {
        Some(key)
    } else {
        None
    }
}

pub(crate) fn subscription(state: &State) -> Subscription<DomainMessage> {
    let bridge = &state.media_keys;
    let next = Now::capture(state, bridge.latest.borrow().as_ref());
    let hotkey = next.as_ref().map(|n| (n.token, n.paused));
    bridge.latest.send_if_modified(|current| {
        let signal = match (&next, current.as_ref()) {
            (None, None) => return false,
            (Some(new), Some(old)) => {
                new.transport_changed(old) || new.jumped(old)
            }
            _ => true,
        };
        *current = next;
        signal
    });
    let Some(binding) = hotkey else {
        return Subscription::none();
    };
    Subscription::batch([
        event::listen_with(key)
            .with(binding)
            .map(|((token, paused), key)| {
                use keyboard::key::Named::{
                    MediaPause, MediaPlay, MediaStop, MediaTrackNext,
                    MediaTrackPrevious,
                };
                let command = match key {
                    MediaPlay => Control::Play,
                    MediaPause => Control::Pause,
                    MediaStop => Control::Stop,
                    MediaTrackNext => Control::Next,
                    MediaTrackPrevious => Control::Previous,
                    _ if paused => Control::Play,
                    _ => Control::Pause,
                };
                DomainMessage::MediaControl(Request::new(token, command))
            }),
        Subscription::run_with(
            Feed {
                id: bridge.id,
                rx: bridge.latest.subscribe(),
            },
            bus::listen,
        ),
    ])
}

/// Recheck the local output in the UI thread, before the regular remote,
/// progress and queue interceptors see this action.
pub(crate) fn admit(state: &State, request: Request) -> Option<DomainMessage> {
    let now = Now::capture(state, state.media_keys.latest.borrow().as_ref())?;
    let accepted = now.accept(request)?;
    if matches!(
        accepted,
        PlayerMessage::NextEpisode | PlayerMessage::PreviousEpisode
    ) && let Some(step) = catalog::media_keys::step(
        state,
        matches!(accepted, PlayerMessage::PreviousEpisode),
    ) {
        return Some(step);
    }
    Some(DomainMessage::Player(accepted))
}

/// Feed the same snapshot, identity and action paths used by the Linux
/// desktop bus. No bus or media service is touched in the decoder tests.
#[cfg(all(test, feature = "mpv"))]
pub(crate) fn check_transport(
    state: &State,
    directions: (bool, bool),
    prior: Option<Uuid>,
) -> (Uuid, Option<DomainMessage>) {
    drop(subscription(state));
    let live=state.media_keys.latest.borrow().clone().unwrap_or_else(||{
        let p=&state.domains.player.state;
        panic!("missing local media controls {directions:?}, signed in {}, local {}, saved {}, catalog {}, exposed {}, video mode {}, draining {}, suspended {}, story {}, recovering {}, preview {}, internal {}, sample {:?}",
            state.is_authenticated,crate::remote::standalone_output(state),catalog::media_keys::saved(state),
            catalog::plays(state),catalog::media_keys::current(state).is_some(),state.interface_mode.is_tenfoot(),
            state.endpoint.draining(),p.channel_suspended,p.story.open,p.ordinary_recovery_pending,ordinary::cues::previewing(state),
            p.has_internal_session(),p.playback_snapshot().map(|s| (s.state,s.generation==p.playback_generation,s.first_playing_position.is_some())))
    });
    assert_eq!((live.previous, live.next), directions);
    if catalog::media_keys::saved(state) {
        assert!(
            live.title.is_none(),
            "offline labels must not reach the system bus"
        );
    }
    if let Some(old) = prior {
        assert_ne!(
            old, live.token,
            "a new playback occurrence needs a new track ID"
        );
        assert!(admit(state, Request::new(old, Control::Stop)).is_none());
    }
    let jump = |input| admit(state, Request::new(live.token, input));
    assert_eq!(jump(Control::Previous).is_some(), directions.0);
    let next = jump(Control::Next);
    assert_eq!(next.is_some(), directions.1);
    (live.token, next)
}
