//! Story controls and evidence from the original, ordinary playback clock.
//! Shell code owns the login, consent, file revision and network requests.
use crate::{
    contract::{
        EventSequence, PlaybackCommand, PlaybackSnapshot, PlaybackSource,
        SessionGeneration,
    },
    session::PlaybackSession,
    state::PlayerDomainState,
    video::{open_playback_session_impl, playback_content_fit},
};
use ferrex_core::api::types::story::{
    MAX_REPORT_MS, MAX_SPANS_PER_REPORT, MIN_REPORT_MS, StoryMoment, StoryRange,
};
use std::{
    fmt,
    time::{Duration, Instant},
};
use uuid::Uuid;

pub mod edits;
mod pause;
pub use edits::{EditAction, Edits};
pub use pause::{OnPause, Pause};

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum Action {
    Open,
    Back,
    Enable,
    Disable,
    CheckSettings,
    ConfirmErase,
    Query(String),
    Callback,
    Recap,
    Recent,
    Exchange,
    RewindTen,
    Restore,
    OnPause(Uuid, OnPause),
    TogglePause,
    Earlier,
    ConfirmEarlier,
    Movie,
    ConfirmMovie,
    RetryContext,
    Thread,
    BrowseThreads,
    Follow(usize),
    More,
    Pause,
    Captions,
    PreviousScene,
    NextScene,
    Edit(EditAction),
}

impl fmt::Debug for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StoryAction")
    }
}

#[derive(Default)]
pub struct Controls {
    pub available: bool,
    pub tools: bool,
    pub restore: Option<String>,
    /// Preparing or playing a one-off dialogue replay.
    pub exchange: bool,
    pub exchange_blocked: Option<&'static str>,
    pub shared: bool,
    pub can_manage: bool,
    pub enabled: bool,
    pub open: bool,
    pub confirm_erase: bool,
    pub pause: Pause,
    pub query: String,
    pub threads: Vec<String>,
    pub busy: bool,
    pub unverified: bool,
    pub status: Option<&'static str>,
    pub more: bool,
    pub replay: Option<Replay>,
    // This clock belongs to the whole detour. A multi-window edit can
    // replace its decoder many times without bringing back the controls.
    last_interaction: Option<Instant>,
    pub edits: Edits,
}

impl fmt::Debug for Controls {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoryControls")
            .field("open", &self.open)
            .field("busy", &self.busy)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub struct Replay {
    pub clips: u16,
    pub moments: Vec<StoryMoment>,
    pub duration_ms: u64,
    pub elapsed_ms: u64,
    pub paused: bool,
    /// Only present once this decoder has a selectable text track.
    pub captions: Option<bool>,
}

impl Replay {
    /// Seek only on this reel's clock. Source positions are labels, and
    /// may be hours away in an entirely different episode.
    pub fn scene_start(&self, forward: bool) -> Option<u64> {
        let index = self
            .moments
            .iter()
            .position(|moment| self.elapsed_ms < moment.until_ms)?;
        let target = if forward {
            self.moments.get(index + 1)?;
            self.moments[index].until_ms
        } else if index > 1 {
            self.moments[index - 2].until_ms
        } else {
            0
        };
        (target < self.duration_ms).then_some(target)
    }

    pub(crate) fn origin(&self) -> Option<String> {
        let moment = self
            .moments
            .iter()
            .find(|moment| self.elapsed_ms < moment.until_ms)?;
        let episode = match (moment.season, moment.episode) {
            (Some(s), Some(e)) => format!("S{s} E{e}"),
            _ => "Earlier".to_owned(),
        };
        let seconds = moment.source_ms / 1000;
        Some(format!(
            "{episode}  ·  {:02}:{:02}",
            seconds / 60,
            seconds % 60
        ))
    }
}

/// Replays own separate workers and event streams. Reserve the upper half
/// of the u64 namespace for these strictly private generations. An ordinary
/// viewing uses a signed database field and can never occupy this half.
pub(crate) fn child_generation() -> Option<SessionGeneration> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1 << 63);
    NEXT.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |previous| {
        previous.checked_add(1)
    })
    .ok()
    .map(SessionGeneration::new)
}

/// The exact original decoder stays paused, preserving its generation,
/// event ordering, authenticated transport, audio, subtitles and speed.
/// Only the child may own the presentation surface during the replay.
#[derive(Clone)]
pub struct ReturnPoint {
    file: Uuid,
    attempt: u64,
    generation: SessionGeneration,
    child: SessionGeneration,
    position: Duration,
    paused: bool,
    languages: (Option<String>, Option<String>),
}

impl fmt::Debug for ReturnPoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoryReturnPoint").finish_non_exhaustive()
    }
}

impl ReturnPoint {
    /// Inspect a settled playhead without creating a replay generation.
    pub fn paused(state: &PlayerDomainState) -> Option<&PlaybackSnapshot> {
        let snapshot = state.playback_snapshot()?;
        if snapshot.generation != state.playback_generation
            || snapshot.generation.get() > i64::MAX as u64
            || !snapshot.is_paused()
            || snapshot.last_position_sequence.is_none()
            || state
                .video_opt
                .as_ref()
                .is_some_and(|video| !video.story_position_ready())
            || !state.ordinary_seek_confirmed(snapshot)
            || snapshot.buffer.buffering
            || state.seeking
            || state.dragging
            || state.story.replay.is_some()
            || state.current_source.is_none()
            || state.untitled.is_some()
            || !matches!(
                state.playback_context,
                crate::channel_mode::PlaybackContext::Ordinary
            )
        {
            return None;
        }
        Some(snapshot)
    }

    /// The playing track may have been chosen automatically. Intent alone
    /// only records explicit choices, and a new file can reuse a local ID.
    pub fn track_languages(
        state: &PlayerDomainState,
    ) -> (Option<String>, Option<String>) {
        use ferrex_presentation::track_selection::normalize_language_tag;

        let tag = |s: &str| normalize_language_tag(s).filter(|s| s.len() <= 32);
        let tracks = state
            .playback_snapshot()
            .filter(|s| s.generation == state.playback_generation)
            .map(|s| &s.tracks);
        let intent = state.playback_track_intent().unwrap_or_default();
        let sound = tracks
            .and_then(|t| {
                let id = t.selected_audio.as_ref()?;
                t.audio.iter().find(|a| a.id == *id)?.language.as_deref()
            })
            .and_then(tag)
            .or_else(|| intent.audio_language.as_deref().and_then(tag));
        let text = tracks
            .and_then(|t| {
                let id = t.selected_subtitle.as_ref()?;
                t.subtitles
                    .iter()
                    .find(|s| s.id == *id)?
                    .language
                    .as_deref()
            })
            .and_then(tag)
            .or_else(|| intent.subtitle_language.as_deref().and_then(tag))
            .or_else(|| sound.clone());
        (sound, text)
    }

    pub fn capture(state: &PlayerDomainState, paused: bool) -> Option<Self> {
        let snapshot = Self::paused(state)?;
        let languages = Self::track_languages(state);
        Some(Self {
            file: state.current_media.as_ref()?.id,
            attempt: state.playback_attempt,
            generation: snapshot.generation,
            child: child_generation()?,
            position: snapshot.position,
            paused,
            languages,
        })
    }

    pub fn position_ms(&self) -> u64 {
        self.position.as_millis().min(u64::MAX as u128) as u64
    }

    /// Resolve languages against each episode's own set of streams.
    pub fn languages(&self) -> (Option<String>, Option<String>) {
        self.languages.clone()
    }

    pub fn child(&self) -> SessionGeneration {
        self.child
    }

    fn same_selection(&self, state: &PlayerDomainState) -> bool {
        self.attempt == state.playback_attempt
            && state.playback_generation == self.generation
            && state
                .current_media
                .as_ref()
                .is_some_and(|m| m.id == self.file)
            && state.current_source.is_some()
    }

    pub fn still_paused(&self, state: &PlayerDomainState) -> bool {
        self.same_selection(state)
            && self.languages == Self::track_languages(state)
            && !state.seeking
            && !state.dragging
            && state.playback_snapshot().is_some_and(|s| {
                s.is_paused()
                    && state.ordinary_seek_confirmed(s)
                    && s.generation == self.generation
                    && s.position == self.position
            })
    }

    pub fn start(
        &self,
        state: &mut PlayerDomainState,
        source: &PlaybackSource,
    ) -> bool {
        source.is_direct_bridge() && self.start_child(state, source)
    }

    /// Only the same authorized direct-play source can be clipped. This
    /// private worker uses the same isolation as a Story replay.
    pub fn start_extra_scene(
        &self,
        state: &mut PlayerDomainState,
        session: Uuid,
        target_ms: u64,
        end_ms: u64,
    ) -> bool {
        let Some(clip) = state.video_opt.as_ref().and_then(|video| {
            video.scene_source(
                state.current_source.as_ref()?,
                session,
                target_ms,
                end_ms,
            )
        }) else {
            return false;
        };
        self.start_child(
            state,
            &clip.with_track_intent(state.playback_track_intent()),
        )
    }

    fn start_child(
        &self,
        state: &mut PlayerDomainState,
        source: &PlaybackSource,
    ) -> bool {
        if !self.still_paused(state) {
            return false;
        }
        let Some(mut parent) = state.video_opt.take() else {
            return false;
        };
        if !parent.park_for_story() {
            state.video_opt = Some(parent);
            return false;
        }
        let Some(mut decoder) = open_child(state, source, self.child) else {
            // The menu is still open. Keep the parent paused until Back.
            if parent.resume_from_story() {
                state.video_opt = Some(parent);
            }
            return false;
        };
        decoder.isolate_story(parent);
        state.video_opt = Some(decoder);
        true
    }

    fn owns(&self, state: &PlayerDomainState) -> bool {
        self.same_selection(state)
            && state
                .video_opt
                .as_ref()
                .and_then(PlaybackSession::story_snapshot)
                .is_some_and(|s| s.generation == self.child)
    }

    /// Replace just the child. On failure the closed child still holds the
    /// original worker, so the caller can return through the usual path.
    pub fn next_window(
        &mut self,
        state: &mut PlayerDomainState,
        source: &PlaybackSource,
    ) -> bool {
        if !source.is_direct_bridge() || !self.owns(state) {
            return false;
        }
        let Some(generation) = child_generation() else {
            return false;
        };
        if state
            .video_opt
            .as_mut()
            .is_none_or(|v| v.apply_command(PlaybackCommand::Shutdown).is_err())
        {
            return false;
        }
        let Some(mut decoder) = open_child(state, source, generation) else {
            return false;
        };
        let Some(parent) = state
            .video_opt
            .as_mut()
            .and_then(PlaybackSession::take_story_parent)
        else {
            return false;
        };
        decoder.isolate_story(parent);
        state.video_opt = Some(decoder);
        self.child = generation;
        true
    }

    /// When the output changes owner the parent must not restart.
    pub fn restore_paused(mut self, state: &mut PlayerDomainState) -> bool {
        self.paused = true;
        self.restore(state)
    }

    /// A late completion cannot unpark a newer replay or a superseded file.
    pub fn restore(&self, state: &mut PlayerDomainState) -> bool {
        if !self.owns(state) {
            return false;
        }
        let Some(mut parent) = state
            .video_opt
            .as_mut()
            .and_then(PlaybackSession::take_story_parent)
        else {
            return false;
        };
        // Release the child's targets and audio output before reattachment.
        drop(state.video_opt.take());
        if !parent.resume_from_story()
            || parent.snapshot().generation != self.generation
            || parent.snapshot().position != self.position
        {
            return false;
        }
        // Respect the level and mute the viewer chose during the replay
        // before letting the original play its first sample.
        parent.set_muted(state.is_muted);
        parent.set_volume(state.volume);
        if !self.paused && !parent.play_after_story() {
            return false;
        }
        state.video_opt = Some(parent);
        state.last_click_time = None;
        state.update_controls(true);
        true
    }
}

pub(crate) fn open_child(
    state: &PlayerDomainState,
    source: &PlaybackSource,
    generation: SessionGeneration,
) -> Option<PlaybackSession> {
    let mut decoder = open_playback_session_impl(
        source,
        Duration::ZERO,
        generation,
        state.backend_request,
        #[cfg(feature = "mpv-vulkan-composited")]
        state.mpv_vulkan_compositor.as_ref(),
    )
    .ok()?;
    decoder.set_volume(state.volume);
    decoder.set_muted(state.is_muted);
    let _ = decoder.apply_command(PlaybackCommand::SetContentFit(
        playback_content_fit(state.content_fit),
    ));
    if state.is_fullscreen {
        let _ = decoder.apply_command(PlaybackCommand::SetFullscreen(true));
    }
    decoder.synchronize_snapshot();
    if decoder.snapshot().target.uses_native_presenter() {
        decoder.set_native_presenter_host_visible(true);
    }
    Some(decoder)
}

impl Controls {
    pub fn show_replay_controls(&mut self, at: Instant) {
        self.last_interaction = Some(at);
    }

    pub fn replay_controls_visible(&self) -> bool {
        self.replay.as_ref().is_some_and(|replay| {
            replay.paused
                || self
                    .last_interaction
                    .is_none_or(|at| at.elapsed() < Duration::from_secs(3))
        })
    }

    pub fn label(&self, action: &Action, fallback: &str) -> String {
        if *action == Action::Restore
            && let Some(label) = self.restore.as_ref()
        {
            return label.clone();
        }
        if *action == Action::ConfirmMovie
            && let Some(ms) = self.pause.confirm_movie
        {
            return format!(
                "Recap through {}",
                ferrex_presentation::detail_page::clock_label(ms)
            );
        }
        if *action == Action::Recent
            && let Some(info) = &self.pause.context
            && info.recent_ms != 0
        {
            return pause::replay_label(info.recent_ms);
        }
        if let Action::Follow(index) = action
            && let Some(label) = self.threads.get(*index)
        {
            return label.clone();
        }
        if let Action::Edit(action) = action {
            self.edits.label(action, fallback)
        } else {
            fallback.to_owned()
        }
    }

    pub fn description(&self) -> &'static str {
        if self.shared {
            "Choose the same replay on every screen within 45 seconds. Only parts everyone has watched can appear. The party stays paused."
        } else if self.unverified {
            "Could not verify your Story setting. Recording is paused on this player."
        } else if self.confirm_erase && self.can_manage {
            "Turn off Story and delete played ranges, saved Story edits and edit progress for this account on all devices? Ordinary watch history stays intact."
        } else if self.pause.confirm_movie.is_some() {
            "Seen the movie up to here? This recap can include anything before this point, even scenes you skipped. It won’t change your history."
        } else if self.pause.confirm_earlier {
            "Seen every earlier episode? Story may show spoilers from up to six previous episodes, including parts you skipped. Only for this visit. Your watch history stays the same."
        } else if !self.threads.is_empty() {
            "These names and phrases came up in different scenes you’ve watched. Choose one to follow it in order."
        } else if self.enabled && self.can_manage && self.edits.open {
            self.edits.description()
        } else if self.enabled {
            self.pause.guidance()
        } else if !self.can_manage {
            "Sign in with full access to turn on Story."
        } else if self.pause.recap_after_confirm {
            "Turn on Story to catch up. This server remembers the parts you watch and can read their subtitles on pause. You choose whether to include earlier scenes. Turn it off to erase Story history and edits."
        } else {
            "Story remembers the parts you watch on this server. It can read their subtitles on pause or when you ask. Turn it off to erase Story history and edits."
        }
    }

    /// Desktop and 10-foot controls share the exact same available actions.
    pub fn choices(&self) -> Vec<(Action, &'static str)> {
        let mut actions = Vec::new();
        if let Some(replay) = &self.replay {
            if self.exchange && self.busy {
                return vec![(Action::Back, "Cancel")];
            }
            if self.shared {
                actions.push((Action::Back, "End replay for everyone"));
            } else {
                actions.push((
                    Action::Pause,
                    if replay.paused { "Play" } else { "Pause" },
                ));
                actions.push((Action::Back, "Return to video"));
            }
            if let Some(enabled) = replay.captions {
                actions.push((
                    Action::Captions,
                    if enabled {
                        "Captions on"
                    } else {
                        "Captions off"
                    },
                ));
            }
            if !self.shared
                && self.edits.clock.is_none()
                && let Some(first) = replay.moments.first()
            {
                actions.push((
                    Action::PreviousScene,
                    if self.exchange {
                        "Replay again"
                    } else if replay.elapsed_ms < first.until_ms {
                        "Replay scene"
                    } else {
                        "Previous scene"
                    },
                ));
                if !self.exchange && replay.scene_start(true).is_some() {
                    actions.push((Action::NextScene, "Next scene"));
                }
            }
            return actions;
        }
        if self.exchange {
            if !self.busy {
                actions.push((Action::RewindTen, "Rewind 10 seconds"));
                if self.exchange_blocked.is_none() {
                    actions.push((Action::Exchange, "Try again"));
                }
            }
            actions.push((
                Action::Back,
                if self.busy { "Cancel" } else { "Back to video" },
            ));
            return actions;
        }
        if self.shared {
            if self.enabled {
                actions.push((Action::Callback, "Show us why"));
                actions.push((Action::Recap, "Catch us up"));
            }
            actions.push((
                Action::Back,
                if self.busy { "Cancel replay" } else { "Back" },
            ));
            return actions;
        }
        // Keep the same rows and their scroll position while a replay is
        // being prepared. A click should never collapse the menu to Back.
        if !self.busy || self.main_panel() || !self.threads.is_empty() {
            if self.unverified {
                return vec![
                    (Action::CheckSettings, "Check Story status"),
                    (Action::Back, "Back"),
                ];
            }
            if self.confirm_erase && self.can_manage {
                // The first press of OK in the confirmation never erases data.
                return vec![
                    (Action::Back, "Keep Story on"),
                    (Action::ConfirmErase, "Turn off and delete"),
                ];
            }
            if self.pause.confirm_movie.is_some() && self.can_manage {
                return vec![
                    (
                        Action::Back,
                        if self.pause.recap_after_confirm {
                            "Back to video"
                        } else {
                            "Keep my place"
                        },
                    ),
                    (Action::ConfirmMovie, "Recap from the start"),
                ];
            }
            if self.pause.confirm_earlier && self.can_manage {
                return vec![
                    (
                        Action::Back,
                        if self.pause.recap_after_confirm {
                            "Back to video"
                        } else {
                            "Only what I watched here"
                        },
                    ),
                    (
                        Action::ConfirmEarlier,
                        if self.pause.recap_after_confirm {
                            "I’ve seen them · Play recap"
                        } else {
                            "I’ve seen all earlier episodes"
                        },
                    ),
                ];
            }
            if self.enabled {
                if self.can_manage && self.edits.open {
                    return self.edits.choices();
                }
                if !self.threads.is_empty() {
                    actions.extend(
                        (0..self.threads.len())
                            .map(|i| (Action::Follow(i), "Follow phrase")),
                    );
                    actions.push((Action::Back, "Back"));
                    return actions;
                }
                if self.tools {
                    if self.restore.is_some() {
                        actions.push((
                            Action::Restore,
                            "Restore previous position",
                        ))
                    }
                    actions.push((Action::Exchange, "Replay exchange · CC"));
                }
                actions.push((
                    Action::Callback,
                    if self.pause.has_choices() {
                        "Explore possible clues"
                    } else {
                        "Show me why"
                    },
                ));
                actions.push((Action::Recap, "Catch me up"));
                if self.pause.supported {
                    actions.push((Action::Recent, "Replay last few seconds"));
                }
                actions.push((Action::Thread, "Follow this thread"));
                actions.push((Action::BrowseThreads, "Browse story threads"));
                if self.more {
                    actions.push((Action::More, "More from this thread"));
                }
                if self.pause.needs_retry() {
                    actions.push((Action::RetryContext, "Check again"));
                }
                if self.can_manage && self.pause.offer_movie() {
                    actions.push((
                        Action::Movie,
                        "I’ve seen the movie up to here…",
                    ));
                }
                if self.can_manage && self.pause.offer_earlier() {
                    actions.push((
                        Action::Earlier,
                        if self.pause.include_earlier {
                            "Use only what I watched here"
                        } else {
                            "I’ve seen earlier episodes…"
                        },
                    ));
                }
                // On a cold start the only useful way into a recap may
                // otherwise be off screen, below five unavailable actions.
                if self.pause.context.as_ref().is_some_and(|c| c.recap == Some(ferrex_core::api::types::story::StoryMiss::NoCoverage))
                    && let Some(index) = actions.iter().position(|(a, _)| matches!(a, Action::Earlier | Action::Movie))
                {
                    actions[..=index].rotate_right(1);
                }
                if self.can_manage {
                    actions.push((
                        Action::Edit(EditAction::Open),
                        "My story edits",
                    ));
                }
            } else {
                if self.tools {
                    if self.restore.is_some() {
                        actions.push((
                            Action::Restore,
                            "Restore previous position",
                        ))
                    }
                    actions.push((Action::Exchange, "Replay exchange · CC"));
                }
                if self.can_manage {
                    actions.push((Action::Enable, "Turn on Story"));
                }
            }
            if self.pause.supported && (self.enabled || self.can_manage) {
                actions.push((
                    Action::TogglePause,
                    if self.pause.hidden {
                        "Show Story on pause"
                    } else {
                        "Hide Story on pause"
                    },
                ));
            }
            if self.enabled && self.can_manage {
                actions.push((Action::Disable, "Turn off Story…"));
            }
        }
        actions.push((Action::Back, "Back"));
        actions
    }
}

struct Point {
    generation: SessionGeneration,
    sequence: EventSequence,
    boundary: Option<EventSequence>,
    at: Instant,
    first_ms: u64,
    ms: u64,
    speed: f64,
}

impl Point {
    fn read(s: &PlaybackSnapshot, now: Instant) -> Option<Self> {
        let sequence = s.last_position_sequence?;
        let ms = u64::try_from(s.position.as_millis()).ok()?;
        let first_ms =
            u64::try_from(s.position.as_nanos().div_ceil(1_000_000)).ok()?;
        if !s.is_playing()
            || s.buffer.buffering
            || s.first_playing_position.is_none()
            || s.last_continuity_break.is_some_and(|v| v >= sequence)
            || s.duration.is_some_and(|duration| s.position > duration)
            || !s.speed.is_finite()
            || !(0.1..=4.).contains(&s.speed)
        {
            return None;
        }
        Some(Self {
            generation: s.generation,
            sequence,
            boundary: s.last_continuity_break,
            at: now,
            first_ms,
            ms,
            speed: s.speed,
        })
    }

    fn follows(&self, earlier: &Self) -> bool {
        let wall = self.at.saturating_duration_since(earlier.at).as_secs_f64();
        let advance = self.ms.saturating_sub(earlier.ms);
        self.generation == earlier.generation
            && self.boundary == earlier.boundary
            && self.sequence > earlier.sequence
            && self.speed == earlier.speed
            && wall <= 2.0
            && advance > 0
            && advance as f64 <= wall * self.speed * 1_000. + 125.
    }
}

/// A rolling, local clock for deliberate one-shot replays. Unlike Evidence
/// this never produces reports. Keep the last complete interval on a pause,
/// and discard it on a seek, a background transition or another file.
#[derive(Default)]
pub struct ExchangeWindow {
    point: Option<Point>,
    recent: Option<StoryRange>,
}

impl fmt::Debug for ExchangeWindow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExchangeWindow").finish_non_exhaustive()
    }
}

impl ExchangeWindow {
    pub fn observe(&mut self, snapshot: &PlaybackSnapshot, now: Instant) {
        if snapshot.is_paused() {
            return;
        }
        let Some(point) = Point::read(snapshot, now) else {
            *self = Self::default();
            return;
        };
        if let Some(old) = &self.point {
            if point.generation == old.generation
                && point.sequence == old.sequence
            {
                return;
            }
            if point.follows(old) {
                let from = self.recent.map_or(old.first_ms, |v| v.start_ms);
                self.recent = Some(StoryRange {
                    start_ms: from.max(point.ms.saturating_sub(30_000)),
                    end_ms: point.ms,
                });
            } else {
                self.recent = None;
            }
        }
        self.point = Some(point);
    }

    pub fn at(&self, position_ms: u64) -> Option<StoryRange> {
        let at = self.recent?;
        (at.end_ms <= position_ms
            && position_ms - at.end_ms <= 1_100
            && at.end_ms.saturating_sub(at.start_ms) >= 500)
            .then_some(at)
    }
}

/// No inferred prefix, time extrapolation, padding, or EOF completion.
/// At most one batch stays in memory while the network owner is busy.
#[derive(Default)]
pub struct Evidence {
    point: Option<Point>,
    span: Option<StoryRange>,
    pending: Vec<StoryRange>,
}

impl fmt::Debug for Evidence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoryEvidence").finish_non_exhaustive()
    }
}

impl Evidence {
    fn finish(&mut self) {
        if let Some(span) = self.span.take()
            && span.end_ms - span.start_ms >= MIN_REPORT_MS
        {
            if self.pending.len() == MAX_SPANS_PER_REPORT {
                self.pending.remove(0);
            }
            self.pending.push(span);
        }
    }

    pub fn interrupt(&mut self) {
        self.point = None;
        self.finish();
    }

    pub fn observe(&mut self, snapshot: &PlaybackSnapshot, now: Instant) {
        let Some(mut point) = Point::read(snapshot, now) else {
            self.interrupt();
            return;
        };
        if let Some(previous) = &self.point {
            if point.generation == previous.generation
                && point.sequence == previous.sequence
            {
                return;
            }
            if point.follows(previous) {
                // Round the beginning inward after every discontinuity.
                // While the run is continuous, a periodic flush splits it
                // at a shared millisecond without leaving an artificial gap.
                let start_ms = previous.first_ms;
                point.first_ms = point.ms;
                if self
                    .span
                    .is_some_and(|s| point.ms - s.start_ms > MAX_REPORT_MS)
                {
                    self.finish();
                }
                self.span
                    .get_or_insert(StoryRange {
                        start_ms,
                        end_ms: start_ms,
                    })
                    .end_ms = point.ms;
            } else {
                self.finish();
            }
        }
        self.point = Some(point);
    }

    pub fn interrupted(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn take(&mut self) -> Vec<StoryRange> {
        self.finish();
        std::mem::take(&mut self.pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{
        PlaybackCapabilities, PlaybackEvent, PlaybackEventEnvelope,
        PlaybackState, PlaybackTarget, reduce_event,
    };
    use std::time::Duration;

    fn snapshot() -> PlaybackSnapshot {
        PlaybackSnapshot::new(
            SessionGeneration::INITIAL,
            PlaybackTarget::MPV_VULKAN_COMPOSITED,
            PlaybackCapabilities::default(),
        )
    }

    fn emit(s: &mut PlaybackSnapshot, event: PlaybackEvent) {
        let generation = s.generation;
        let sequence = s
            .last_sequence
            .map_or(EventSequence::FIRST, |n| n.next().unwrap());
        reduce_event(
            s,
            PlaybackEventEnvelope {
                generation,
                sequence,
                event,
            },
        );
    }

    fn position(s: &mut PlaybackSnapshot, ms: u64) {
        emit(s, PlaybackEvent::PositionChanged(Duration::from_millis(ms)));
    }

    #[test]
    fn the_first_fractional_millisecond_is_excluded_only_after_a_break() {
        let mut s = snapshot();
        let mut proof = Evidence::default();
        let now = Instant::now();
        emit(&mut s, PlaybackEvent::StateChanged(PlaybackState::Playing));
        for i in 0..=4 {
            let elapsed = Duration::from_millis(i * 500);
            emit(
                &mut s,
                PlaybackEvent::PositionChanged(
                    Duration::from_micros(10_000_001) + elapsed,
                ),
            );
            proof.observe(&s, now + elapsed);
            if i == 1 {
                assert_eq!(
                    proof.take(),
                    [StoryRange {
                        start_ms: 10_001,
                        end_ms: 10_500
                    }]
                );
            }
            if i == 2 {
                proof.interrupt();
            }
        }
        assert_eq!(
            proof.take(),
            [
                StoryRange {
                    start_ms: 10_500,
                    end_ms: 11_000
                },
                StoryRange {
                    start_ms: 11_501,
                    end_ms: 12_000
                },
            ]
        );
    }

    #[test]
    fn story_exchange_window_stops_at_a_seek_and_keeps_the_last_playing_clock_on_pause()
     {
        let mut s = snapshot();
        let mut clock = ExchangeWindow::default();
        let now = Instant::now();
        emit(&mut s, PlaybackEvent::StateChanged(PlaybackState::Playing));
        for i in 0..=72 {
            position(&mut s, 50_000 + i * 500);
            clock.observe(&s, now + Duration::from_millis(i * 500));
        }
        assert_eq!(
            clock.at(86_000),
            Some(StoryRange {
                start_ms: 56_000,
                end_ms: 86_000
            })
        );
        emit(&mut s, PlaybackEvent::StateChanged(PlaybackState::Paused));
        clock.observe(&s, now + Duration::from_secs(400));
        assert_eq!(clock.at(86_700).unwrap().end_ms, 86_000);
        assert!(clock.at(85_900).is_none() && clock.at(88_000).is_none());
        emit(&mut s, PlaybackEvent::StateChanged(PlaybackState::Playing));
        emit(
            &mut s,
            PlaybackEvent::SeekCompleted {
                position: Duration::from_millis(85_900),
            },
        );
        position(&mut s, 86_100);
        clock.observe(&s, now + Duration::from_secs(401));
        assert!(
            clock.at(86_100).is_none(),
            "an overlapping seek also breaks the window"
        );
        position(&mut s, 86_600);
        clock.observe(&s, now + Duration::from_millis(401_500));
        assert_eq!(
            clock.at(86_600),
            Some(StoryRange {
                start_ms: 86_100,
                end_ms: 86_600
            })
        );
    }

    #[test]
    fn story_direct_exchange_offers_a_reason_and_a_rewind_without_enrollment() {
        let mut controls = Controls {
            available: true,
            tools: true,
            ..Default::default()
        };
        assert!(
            controls
                .choices()
                .iter()
                .any(|(a, _)| *a == Action::Exchange)
        );
        controls.open = true;
        controls.busy = true;
        controls.exchange = true;
        assert_eq!(controls.choices(), [(Action::Back, "Cancel")]);
        controls.busy = false;
        controls.exchange_blocked = Some("Play through a line first.");
        assert_eq!(
            controls.disabled_reason(&Action::Exchange),
            controls.exchange_blocked
        );
        assert_eq!(
            controls
                .choices()
                .iter()
                .map(|v| v.0.clone())
                .collect::<Vec<_>>(),
            [Action::RewindTen, Action::Back]
        );
    }

    #[test]
    fn coalesced_seek_and_pause_do_not_authorize_the_gap() {
        let mut s = snapshot();
        let mut proof = Evidence::default();
        let now = Instant::now();
        emit(&mut s, PlaybackEvent::StateChanged(PlaybackState::Playing));
        for (time, ms) in [
            (0, 50_000),
            (500, 50_500),
            (1000, 51_000),
            (1500, 51_500),
            (2000, 52_000),
        ] {
            if time == 1000 {
                emit(
                    &mut s,
                    PlaybackEvent::SeekCompleted {
                        position: Duration::from_millis(50_900),
                    },
                );
            }
            if time == 2000 {
                emit(
                    &mut s,
                    PlaybackEvent::StateChanged(PlaybackState::Paused),
                );
                emit(
                    &mut s,
                    PlaybackEvent::StateChanged(PlaybackState::Playing),
                );
            }
            position(&mut s, ms);
            proof.observe(&s, now + Duration::from_millis(time));
        }
        assert_eq!(
            proof.take(),
            [
                StoryRange {
                    start_ms: 50_000,
                    end_ms: 50_500
                },
                StoryRange {
                    start_ms: 51_000,
                    end_ms: 51_500
                },
            ]
        );
    }

    #[test]
    fn jumps_stalls_reloads_and_terminal_samples_never_add_unseen_time() {
        let mut proof = Evidence::default();
        let mut s = snapshot();
        let now = Instant::now();
        emit(&mut s, PlaybackEvent::StateChanged(PlaybackState::Playing));
        for (time, ms) in [
            (0, 1_000),
            (500, 25_000),
            (6000, 25_400),
            (6500, 25_900),
            (7000, 26_400),
        ] {
            if time == 6500 {
                s.generation = s.generation.next().unwrap();
            }
            if time == 7000 {
                emit(&mut s, PlaybackEvent::StateChanged(PlaybackState::Ended));
            }
            position(&mut s, ms);
            proof.observe(&s, now + Duration::from_millis(time));
        }
        assert!(proof.take().is_empty());
    }

    #[test]
    fn reports_are_bounded_and_preserve_continuous_edges_between_flushes() {
        let mut proof = Evidence::default();
        let mut s = snapshot();
        let now = Instant::now();
        emit(&mut s, PlaybackEvent::StateChanged(PlaybackState::Playing));
        for ms in (0..=121_000).step_by(500) {
            position(&mut s, ms);
            proof.observe(&s, now + Duration::from_millis(ms));
        }
        assert_eq!(
            proof.take(),
            [
                StoryRange {
                    start_ms: 0,
                    end_ms: MAX_REPORT_MS
                },
                StoryRange {
                    start_ms: MAX_REPORT_MS,
                    end_ms: 121_000
                },
            ]
        );
        position(&mut s, 121_500);
        proof.observe(&s, now + Duration::from_millis(121_500));
        assert_eq!(
            proof.take(),
            [StoryRange {
                start_ms: 121_000,
                end_ms: 121_500
            },]
        );
    }
}

#[test]
fn story_origins_move_on_the_replay_clock() {
    let mut replay = Replay {
        clips: 2,
        duration_ms: 7_000,
        elapsed_ms: 2_999,
        paused: false,
        captions: None,
        moments: vec![
            StoryMoment {
                until_ms: 3_000,
                source_ms: 123_500,
                season: Some(1),
                episode: Some(2),
            },
            StoryMoment {
                until_ms: 7_000,
                source_ms: 590_000,
                season: None,
                episode: None,
            },
        ],
    };
    assert_eq!(replay.origin().unwrap(), "S1 E2  ·  02:03");
    assert_eq!(replay.scene_start(false), Some(0));
    assert_eq!(replay.scene_start(true), Some(3_000));
    replay.elapsed_ms = 3_000;
    assert_eq!(replay.origin().unwrap(), "Earlier  ·  09:50");
    assert_eq!(replay.scene_start(false), Some(0));
    assert_eq!(replay.scene_start(true), None);
    replay.elapsed_ms = 7_000;
    assert!(replay.origin().is_none());
    assert_eq!(replay.scene_start(false), None);
    replay.moments.push(StoryMoment {
        until_ms: 9_000,
        source_ms: 1_234,
        season: None,
        episode: None,
    });
    replay.clips = 3;
    replay.duration_ms = 9_000;
    assert_eq!(replay.scene_start(false), Some(3_000));
    assert_eq!(replay.scene_start(true), None);
    replay.moments.clear();
    assert_eq!(replay.scene_start(false), None);
    assert_eq!(replay.scene_start(true), None);
}
