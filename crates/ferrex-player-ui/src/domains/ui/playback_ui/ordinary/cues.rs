//! Cues belong to one identified delivery, accepted direct-play plan and
//! decoder. A lookup is a side effect of starting that decoder, never a gate.
use super::*;
use crate::domains::ui::{messages::UiMessage, types::ViewState};
use ferrex_client_core::playback::cues::{
    Guard, Jump, PlaybackCues, Preferences, Sample, SceneAction,
    compatible_duration, scene_action,
};
use ferrex_player_playback::{
    PlayerDomainState,
    channel_mode::PlaybackContext,
    contract::{PlaybackState, PresenterState, TrackId},
    cues::{Action, Input},
    story::ReturnPoint,
};
use std::time::{Duration, Instant};

mod details;
mod preview;
mod timing;
pub(crate) use details::append_actions;

#[derive(Debug, Default)]
pub(super) struct Controller {
    active: Option<Active>,
    viewing: Option<Uuid>,
    retired_renewal: Option<Uuid>,
    guard: Guard,
    // The decoder can settle its ordinary watch fence before this UI
    // projects a rejection. Keep the cue request's own sequence.
    jump_after: Option<ferrex_player_playback::contract::EventSequence>,
    seen: HashSet<Uuid>,
    submitted: HashSet<timing::Disputed>,
    preview: Option<preview::Preview>,
    details: Option<details::Page>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Key {
    attempt: u64,
    generation: u64,
    delivery: Uuid,
    viewing: Uuid,
    file: Uuid,
    session: Uuid,
}

#[derive(Debug)]
struct Active {
    key: Key,
    visit: Uuid,
    map: Option<PlaybackCues>,
    pending: Option<(Uuid, Purpose)>,
    retry_scenes: bool,
    report: Option<timing::Report>,
    sample: Option<u64>,
    checkpoint: bool,
    heard: Option<TrackId>,
}

#[derive(Debug, Clone)]
pub struct Event(Kind);
#[derive(Debug, Clone)]
enum Kind {
    Read(Uuid, Uuid, Purpose, Option<PlaybackCues>),
    PauseTimeout(Key),
    Renew(Uuid),
    Renewed(Uuid, PersonalResult<()>),
    Reported(Uuid, Uuid, bool),
    Details(details::Event),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Load,
    Refresh,
    Reveal,
    Play(Uuid, bool),
}

const RETRY_SCENES: &str =
    "Couldn’t verify the timings. Choose Extra scenes to retry.";

/// A failed check revokes destinations, including any previously displayed
/// offer. The same decoder still owns its confirmed clock and local Undo.
fn scene_failure(
    active: &mut Active,
    guard: &mut Guard,
    p: &mut PlayerDomainState,
) {
    if !timing::awaiting_map(active) {
        active.report = None;
        p.cues.timing = None;
    }
    if let Some(map) = &mut active.map {
        map.offers.clear();
        map.scenes.clear();
        map.scene_hint = false;
    }
    guard.cancel_automatic();
    active.retry_scenes = true;
    active.visit = Uuid::new_v4();
    p.cues.visit = Some(active.visit);
    p.cues.prompt = None;
    p.cues.hint = false;
    p.cues.scenes.clear();
    p.cues.scene_status = Some(RETRY_SCENES);
}

fn event(kind: Kind) -> DomainMessage {
    message(Message::Cues(Box::new(Event(kind))))
}

fn press(kind: Kind) -> UiMessage {
    super::super::PlaybackMessage::Ordinary(Message::Cues(Box::new(Event(
        kind,
    ))))
    .into()
}

/// Completion and Resume apply to a solo desktop viewing even when its
/// controls are hidden. An autoplay handoff can bind its own successor
/// before the new decoder publishes its first frame.
pub(crate) fn can_bind_file(state: &State, media: MediaID) -> bool {
    ready(state)
        && catch_up::ordinary_output(state)
        && crate::remote::local_viewing(state, media)
}

/// Interactive prompts and independent previews need exclusive control.
pub(crate) fn local(state: &State) -> bool {
    ready(state) && !state.interface_mode.is_tenfoot() && catch_up::local(state)
}

fn ready(state: &State) -> bool {
    state.is_authenticated
        && state.connection.network_actions()
        && state.content_access.is_some()
        && !state.playback_runtime.stop_pending
        && state.playback_runtime.dispatching.is_none()
        && state.playback_runtime.pending.is_empty()
        && state
            .playback_runtime
            .operations
            .as_ref()
            .is_none_or(|receiver| {
                !receiver.native_publication_deferred()
                    && !receiver.transfer_in_progress()
            })
        && state
            .playback_runtime
            .session_projection()
            .is_none_or(|s| s.blocker.is_none())
}

fn binding(state: &State) -> Option<&OrdinaryViewingBinding> {
    let p = &state.domains.player.state;
    let IdentifiedPlaybackBinding::Ordinary(b) =
        p.identified_playback.as_ref()?
    else {
        return None;
    };
    (matches!(p.playback_context, PlaybackContext::Ordinary)
        && p.current_media_id == Some(b.media_id)
        && p.pending_identified_playback.is_none()
        && p.pending_channel_ticket.is_none()
        && !p.ordinary_recovery_pending
        && !p.is_resolving_stream_url
        && p.untitled.is_none()
        && state.ordinary_playback.finish.owns(b.delivery_id))
    .then_some(b)
}

fn key(state: &State) -> Option<Key> {
    if !local(state) {
        return None;
    }
    let b = binding(state)?;
    let p = &state.domains.player.state;
    let media = p.current_media.as_ref()?;
    let snapshot = p.playback_snapshot()?;
    if !matches!(
        state.domains.ui.state.view,
        ViewState::Player | ViewState::LoadingVideo { .. }
    ) || media.media_id != b.media_id
        || snapshot.generation != p.playback_generation
        || snapshot.editions.len() > 1
        || snapshot.presenter == PresenterState::Failed
        || p.story.replay.is_some()
    {
        return None;
    }
    Some(Key {
        attempt: p.playback_attempt,
        generation: p.playback_generation.get(),
        delivery: b.delivery_id,
        viewing: b.viewing_id,
        file: media.id,
        session: p.original_session()?,
    })
}

/// The series ticket can carry the same opening as a file map. Share this
/// gate between rendering and activation, even when a preference hides the
/// map's prompt. A server without the map route keeps its ticket controls.
pub(crate) fn owns_episode_markers(state: &State) -> bool {
    let p = &state.domains.player.state;
    let cues = &state.ordinary_playback.cues;
    p.cues.replaying
        || p.story.replay.is_some()
        || cues.preview.is_some()
        || key(state).is_some_and(|current| cues.loading_or_mapped(current))
}

/// Recent-ending pictures should cover the story even when the viewer has
/// turned prompts off. Use only published interiors. A credit start or
/// finish point alone cannot rule out a later scene.
pub(crate) fn inside_offer(state: &State, position: Duration) -> bool {
    let p = &state.domains.player.state;
    let Some(active) = &state.ordinary_playback.cues.active else {
        return false;
    };
    if p.cues.visit != Some(active.visit)
        || active.key.attempt != p.playback_attempt
        || active.key.generation != p.playback_generation.get()
        || active.heard != p.current_audio_track
        || p.current_media.as_ref().map(|m| m.id) != Some(active.key.file)
    {
        return false;
    }
    let at = position.as_millis() as u64;
    active.map.as_ref().is_some_and(|map| {
        let index = map.offers.partition_point(|o| o.to_ms <= at);
        map.offers.get(index).is_some_and(|o| o.from_ms <= at)
    })
}

impl Controller {
    fn loading_or_mapped(&self, current: Key) -> bool {
        // Include the first frame before synchronize starts the lookup.
        self.active.as_ref().is_none_or(|a| {
            a.key != current || a.pending.is_some() || a.map.is_some()
        })
    }
}

pub(crate) fn paused_viewing(state: &State) -> Option<Uuid> {
    let snapshot = state.domains.player.state.playback_snapshot()?;
    let b = binding(state)?;
    let delivery = b.delivery_id;
    (snapshot.is_paused()
        && can_bind_file(state, b.media_id)
        && state.ordinary_playback.cues.retired_renewal != Some(delivery))
    .then_some(delivery)
}

pub(crate) fn renew(id: Uuid) -> DomainMessage {
    event(Kind::Renew(id))
}

fn fetch(state: &mut State, purpose: Purpose) -> Task<DomainMessage> {
    let Ok(api) = capture_api(state) else {
        let ctl = &mut state.ordinary_playback.cues;
        if matches!(purpose, Purpose::Reveal | Purpose::Play(..))
            && let Some(active) = &mut ctl.active
        {
            scene_failure(
                active,
                &mut ctl.guard,
                &mut state.domains.player.state,
            );
        }
        return Task::none();
    };
    let Some(active) = state.ordinary_playback.cues.active.as_mut() else {
        return Task::none();
    };
    if active.pending.is_some() {
        return Task::none();
    }
    let id = Uuid::new_v4();
    let key = active.key;
    let visit = active.visit;
    active.pending = Some((id, purpose));
    Task::perform(
        async move {
            api.playback_cues(
                key.file,
                Some(key.session),
                matches!(purpose, Purpose::Reveal | Purpose::Play(..)),
            )
            .await
            .ok()
            .flatten()
        },
        move |map| event(Kind::Read(visit, id, purpose, map)),
    )
}

/// No extrapolated time, duration estimate or seek-bar preview. A changing
/// request can temporarily leave an old snapshot on the surface.
fn confirmed(
    p: &PlayerDomainState,
    map: &PlaybackCues,
) -> Option<(u64, Sample)> {
    let s = p.playback_snapshot()?;
    let duration = u64::try_from(s.duration?.as_millis()).ok()?;
    let at_ms = u64::try_from(s.position.as_millis()).ok()?;
    if p.dragging
        || p.seeking
        || s.buffer.buffering
        || p.story.open
        || s.generation != p.playback_generation
        || !s.capabilities.seek
        || !s.capabilities.correlated_seek
        || s.tracks.selected_audio != p.current_audio_track
        || s.editions.len() > 1
        || !p.ordinary_seek_confirmed(s)
        || p.video_opt
            .as_ref()
            .is_some_and(|v| !v.cue_position_ready())
        || matches!(
            s.presenter,
            PresenterState::Hidden
                | PresenterState::Suspended
                | PresenterState::Failed
        )
        || !matches!(s.state, PlaybackState::Playing | PlaybackState::Paused)
        || !compatible_duration(map.duration_ms, duration)
        || map.offers.last().is_some_and(|o| o.to_ms >= duration)
        || map.scenes.last().is_some_and(|s| {
            s.onset_ms >= duration || s.end_ms.is_some_and(|end| end > duration)
        })
        || at_ms >= duration
        || at_ms >= map.duration_ms
    {
        return None;
    }
    Some((
        s.last_position_sequence?.get(),
        Sample {
            at_ms,
            playing: s.is_playing()
                && !p.menu_is_open()
                && s.first_playing_position.is_some()
                && s.speed == 1.0
                && s.last_continuity_break
                    .is_none_or(|b| s.last_position_sequence > Some(b)),
        },
    ))
}

fn foreground(state: &State) -> bool {
    !crate::domains::player::cut::modal(state)
        && state.windows.focused.is_some_and(|id| {
            state.windows.is_main_window(id)
                || state.windows.is_player_overlay_window(id)
        })
        && !state.domains.search.state.presentation.is_open()
        && !state.domains.ui.state.collection_save.visible
}

/// Feed each observation once. Pauses, hidden output and menus may cancel
/// a countdown even without a new position.
fn project(state: &mut State) -> Task<DomainMessage> {
    let visible = foreground(state);
    let ctl = &mut state.ordinary_playback.cues;
    let Some(active) = &mut ctl.active else {
        return Task::none();
    };
    let Some(map) = &active.map else {
        return Task::none();
    };
    let p = &mut state.domains.player.state;
    let prefs = state.domains.settings.playback.cues;
    p.cues.visit = Some(active.visit);
    p.cues.prefs = prefs;
    if ctl.guard.pending()
        && let Some(after) = ctl.jump_after
        && p.playback_snapshot().is_some_and(|s| {
            s.last_rejected_seek
                .is_some_and(|rejected| rejected > after)
                && s.last_seek_completion_sequence
                    .is_none_or(|done| done <= after)
        })
    {
        // Only an explicit rejection before a physical seek releases this
        // fence. A timeout or missing position is never evidence of failure.
        ctl.guard.failed();
        if p.channel_seek_after == Some(after) {
            p.channel_seek_after = None;
        }
        p.seeking = false;
        p.seek_started_time = None;
        p.show_track_notification("Couldn’t seek. Try again.".into());
    }
    let Some((sequence, mut sample)) = confirmed(p, map) else {
        p.cues.prompt = None;
        p.cues.undo = None;
        p.cues.replay = None;
        p.cues.hint = false;
        p.cues.timing = None;
        if let Some(report) = &mut active.report {
            report.close();
        }
        p.cues.can_finish = false;
        p.cues.scenes.clear();
        if p.cues.scene_status.is_some() && active.pending.is_none() {
            p.cues.scene_status = Some("Waiting for playback to settle…");
        }
        ctl.guard.cancel_automatic();
        return Task::none();
    };
    sample.playing &= visible;
    if !sample.playing {
        ctl.guard.cancel_automatic();
    }
    if let Some(s) = p.playback_snapshot() {
        if s.last_continuity_break
            .is_some_and(|b| active.sample.is_some_and(|old| b.get() > old))
        {
            ctl.guard.cancel_automatic();
        }
        if ctl.guard.pending()
            && let Some(landing) = s.last_seek_landing
            && let Ok(ms) = u64::try_from(landing.as_millis())
        {
            ctl.guard.landed(ms);
        }
        if active.sample != Some(sequence)
            && let Some(jump) = ctl.guard.pending_offer()
        {
            active.report = timing::Report::landed(
                map,
                jump,
                ctl.jump_after,
                s,
                &ctl.submitted,
            );
        }
    }
    let mut decision = ferrex_client_core::playback::cues::Decision::default();
    if active.sample != Some(sequence) {
        active.sample = Some(sequence);
        decision = ctl.guard.observe(map, sample, prefs, &mut ctl.seen);
    }
    p.cues.prompt = ctl.guard.prompt(map, prefs);
    p.cues.undo = ctl.guard.undo_label();
    p.cues.replay = ctl.guard.replay_id();
    p.cues.timing = active
        .report
        .as_ref()
        .filter(|_| {
            active
                .pending
                .is_none_or(|(_, purpose)| purpose == Purpose::Refresh)
        })
        .map(|r| r.phase);
    p.cues.can_finish = sample.at_ms > 0
        && state.ordinary_playback.finish.available()
        && map.finish_at_ms.is_none_or(|t| sample.at_ms < t);
    p.cues.hint = prefs.show_hint(
        map,
        sample.at_ms,
        matches!(p.current_media_id, Some(MediaID::Movie(_))),
    );
    if p.show_settings && active.pending.is_none() && active.retry_scenes {
        p.cues.scene_status = Some(RETRY_SCENES);
    } else if p.show_settings
        && active.pending.is_none()
        && p.cues.scene_status.is_some()
    {
        p.cues.scenes = map
            .scenes
            .iter()
            .enumerate()
            .filter_map(|(i, scene)| {
                let action = scene_action(map, Some(sample.at_ms), scene)?;
                let verb = match action {
                    SceneAction::Preview { .. } => "Preview",
                    SceneAction::Navigate => "Play",
                };
                Some((
                    scene.id,
                    matches!(action, SceneAction::Preview { .. }),
                    format!(
                        "{verb} scene {}  ·  {}",
                        i + 1,
                        ferrex_player_playback::view::format_time(
                            scene.onset_ms as f64 / 1000.0
                        )
                    ),
                ))
            })
            .collect();
        p.cues.scene_status = Some(match p.cues.scenes.first() {
            Some((_, true, _)) => "Preview returns here and keeps your place.",
            Some((_, false, _)) => "Play moves your bookmark to the scene.",
            None if map.scenes.is_empty() => {
                "No verified destinations are available for this edition."
            }
            None => "These scenes can only be opened during the credits.",
        });
    }
    if let Some(jump) = decision.automatic {
        return seek(state, jump);
    }
    if decision.checkpoint || active.checkpoint {
        active.checkpoint = false;
        return update_player(state, PlayerMessage::ProgressHeartbeat);
    }
    Task::none()
}

pub(super) fn synchronize(state: &mut State) -> Task<DomainMessage> {
    if !matches!(
        state.domains.ui.state.view,
        ViewState::Player | ViewState::LoadingVideo { .. }
    ) {
        preview::close(state);
        state.ordinary_playback.cues.active = None;
        state.domains.player.state.cues = Default::default();
        return details::synchronize(state);
    }
    state.ordinary_playback.cues.details = None;
    let current = key(state);
    let existing = state.ordinary_playback.cues.active.as_ref().map(|a| a.key);
    if current != existing {
        preview::close(state);
        let ctl = &mut state.ordinary_playback.cues;
        ctl.guard.interrupt();
        ctl.active = None;
        state.domains.player.state.cues = Default::default();
        if let Some(key) = current {
            if ctl.viewing != Some(key.viewing) {
                ctl.viewing = Some(key.viewing);
                ctl.guard = Guard::default();
                ctl.submitted.clear();
            }
            ctl.active = Some(Active {
                key,
                visit: Uuid::new_v4(),
                pending: None,
                retry_scenes: false,
                report: None,
                sample: None,
                checkpoint: false,
                map: None,
                heard: state.domains.player.state.current_audio_track.clone(),
            });
            return fetch(state, Purpose::Load);
        }
    }
    if current.is_none() {
        return Task::none();
    }
    if state.ordinary_playback.cues.preview.is_some() {
        preview::poll(state);
        return Task::none();
    }
    let ctl = &mut state.ordinary_playback.cues;
    let p = &mut state.domains.player.state;
    if let Some(active) = &mut ctl.active
        && active.heard != p.current_audio_track
    {
        // Initial track discovery is part of loading this session. An
        // actual switch invalidates any projected or in-flight actions.
        let initial = active.heard.is_none() && active.sample.is_none();
        active.heard.clone_from(&p.current_audio_track);
        if !initial && (active.map.is_some() || active.pending.is_some()) {
            active.visit = Uuid::new_v4();
            active.pending = None;
            active.retry_scenes = false;
            active.report = None;
            active.map = None;
            active.sample = None;
            p.cues = Default::default();
            ctl.guard.interrupt();
            return fetch(state, Purpose::Load);
        }
    }
    if !p.show_settings {
        if let Some(active) = &mut ctl.active
            && active.map.is_some()
        {
            if !matches!(active.pending, Some((_, Purpose::Refresh))) {
                active.pending = None;
            }
            if let Some(report) = &mut active.report {
                report.close();
            }
        }
        p.cues.scene_status = None;
        p.cues.scenes.clear();
    }
    project(state)
}

fn seek(state: &mut State, jump: Jump) -> Task<DomainMessage> {
    // An ordinary precise seek uses mpv absolute+exact and waits for its
    // accepted request, playback restart and correlated position query.
    let at = Duration::from_millis(jump.target_ms);
    let _ = crate::domains::player::story::intercept(
        state,
        &PlayerMessage::SeekTo(at),
    );
    let p = &mut state.domains.player.state;
    let after = p.playback_snapshot().and_then(|s| s.last_sequence);
    if after.is_none()
        || p.video_opt
            .as_mut()
            .is_none_or(|video| video.seek(at, true).is_err())
    {
        state.ordinary_playback.cues.guard.failed();
        p.show_track_notification("Couldn’t seek. Try again.".into());
        return Task::none();
    }
    p.channel_seek_after = after;
    state.ordinary_playback.cues.jump_after = after;
    p.seeking = true;
    p.seek_started_time = Some(Instant::now());
    p.show_settings = false;
    p.cues.prompt = None;
    p.cues.undo = None;
    p.cues.replay = None;
    Task::none()
}

fn input(state: &mut State, input: Input) -> Task<DomainMessage> {
    let Some(current) = key(state) else {
        return Task::none();
    };
    apply_input(state, current, input)
}

fn preference(prefs: &mut Preferences, action: Action) -> bool {
    match action {
        Action::Opening(mode) => prefs.opening = mode,
        Action::Recaps => prefs.recap = !prefs.recap,
        Action::Endings => prefs.ending = !prefs.ending,
        Action::Credits => prefs.credits = !prefs.credits,
        Action::Hints => prefs.hints = !prefs.hints,
        _ => return false,
    }
    true
}

fn apply_input(
    state: &mut State,
    current: Key,
    input: Input,
) -> Task<DomainMessage> {
    let Some(active) = &state.ordinary_playback.cues.active else {
        return Task::none();
    };
    if active.key != current
        || input.visit != active.visit
        || state.domains.player.state.cues.visit != Some(input.visit)
        || state.domains.player.state.cues.replaying
        || active.heard != state.domains.player.state.current_audio_track
        || !foreground(state)
    {
        return Task::none();
    }
    let p = &mut state.domains.player.state;
    let Some(map) = &active.map else {
        return Task::none();
    };
    // Preferences apply to the viewer's settings even during a stall or
    // a lookup. Only transport actions require a settled decoder position.
    let prefs = &mut state.domains.settings.playback.cues;
    if p.show_settings && preference(prefs, input.action) {
        state.ordinary_playback.cues.guard.cancel_automatic();
        p.cues.prefs = *prefs;
        if crate::domains::settings::persistence::save(state).is_err() {
            state.domains.player.state.show_track_notification(
                "Couldn’t save these settings on this device.".into(),
            );
        }
        return Task::none();
    }
    if state.ordinary_playback.cues.guard.pending()
        || (active
            .pending
            .is_some_and(|(_, purpose)| purpose != Purpose::Refresh)
            && input.action != Action::Finish)
    {
        return Task::none();
    }
    if input.action == Action::Scenes && p.show_settings {
        if active.report.as_ref().is_some_and(timing::Report::sending) {
            return Task::none();
        }
        // An explicit reveal can supersede the background refresh.
        state
            .ordinary_playback
            .cues
            .active
            .as_mut()
            .unwrap()
            .pending = None;
        p.cues.scene_status = Some("Looking for extra scenes…");
        p.cues.scenes.clear();
        return fetch(state, Purpose::Reveal);
    }
    if let Some(video) = &mut p.video_opt {
        video.synchronize_snapshot();
    }
    let Some((sequence, sample)) = confirmed(p, map) else {
        return Task::none();
    };
    if p.original_session() != Some(current.session) || p.cues.replaying {
        return Task::none();
    }
    let ctl = &mut state.ordinary_playback.cues;
    let active = ctl.active.as_mut().unwrap();
    let map = active.map.as_ref().unwrap();
    let guard = &mut ctl.guard;
    if active.sample != Some(sequence) {
        // A delayed click may have left the offer. Refresh just the manual
        // decision, never an automatic jump from an input event.
        guard.cancel_automatic();
        active.checkpoint |= guard
            .observe(
                map,
                Sample {
                    playing: false,
                    ..sample
                },
                *prefs,
                &mut ctl.seen,
            )
            .checkpoint;
        active.sample = Some(sequence);
    }
    match input.action {
        Action::Dismiss(id) => guard.dismiss(id, map),
        Action::Activate(id) => {
            if let Some(jump) = guard.activate(map, *prefs, id) {
                return seek(state, jump);
            }
        }
        Action::Replay(id) => {
            if let Some(jump) = guard.replay(id) {
                return seek(state, jump);
            }
        }
        Action::Undo(id) => {
            if let Some(jump) = guard.undo(id) {
                return seek(state, jump);
            }
        }
        _ if !p.show_settings => {}
        Action::WrongTiming(_) | Action::Report(..) => {
            return timing::press(state, current, input);
        }
        Action::Scene(id, preview)
            if p.cues.scenes.iter().any(|(scene, was_preview, _)| {
                *scene == id && *was_preview == preview
            }) =>
        {
            p.cues.scene_status = Some("Checking this edition…");
            p.cues.scenes.clear();
            return fetch(state, Purpose::Play(id, preview));
        }
        Action::Finish if p.cues.can_finish => {
            return finish::exit(state, current.delivery);
        }
        _ => {}
    }
    Task::none()
}

pub(crate) fn previewing(state: &State) -> bool {
    state.ordinary_playback.cues.preview.is_some()
}

pub(crate) fn intercept(
    state: &mut State,
    message: &PlayerMessage,
) -> Option<Task<DomainMessage>> {
    if state.ordinary_playback.cues.preview.is_some() {
        return preview::intercept(state, message);
    }
    match message {
        PlayerMessage::Cue(action) => Some(input(state, *action)),
        PlayerMessage::NavigateBack
        | PlayerMessage::Stop
        | PlayerMessage::NavigateHome => {
            finish::exiting(state);
            None
        }
        PlayerMessage::Seek(_)
        | PlayerMessage::SeekTo(_)
        | PlayerMessage::SeekRelative(_)
        | PlayerMessage::SeekRelativeWithoutControls(_)
        | PlayerMessage::SeekBarPressed
        | PlayerMessage::ChapterSelected(_)
        | PlayerMessage::EditionSelected(_)
        | PlayerMessage::QualitySelected(_)
        | PlayerMessage::SourceSelected(_)
        | PlayerMessage::AudioTrackSelected(_)
        | PlayerMessage::CycleAudioTrack => {
            state.ordinary_playback.cues.guard.interrupt();
            None
        }
        _ => None,
    }
}

pub(super) fn update(
    state: &mut State,
    Event(kind): Event,
) -> Task<DomainMessage> {
    match kind {
        Kind::Details(event) => return details::update(state, event),
        Kind::Reported(visit, request, sent) => {
            return timing::acknowledge(state, visit, request, sent);
        }
        Kind::PauseTimeout(key)
            if state
                .ordinary_playback
                .cues
                .preview
                .as_ref()
                .is_some_and(|p| p.preparing(key)) =>
        {
            preview::poll(state);
        }
        Kind::Renew(delivery) if paused_viewing(state) == Some(delivery) => {
            let b = binding(state).cloned().unwrap();
            if let Ok(api) = capture_api(state) {
                return Task::perform(
                    async move { api.renew_viewing(&b).await },
                    move |result| event(Kind::Renewed(delivery, result)),
                );
            }
        }
        Kind::Renewed(id, Err(error))
            if binding(state).is_some_and(|b| b.delivery_id == id) =>
        {
            // An opening-only map is valid without an ending lease. Network
            // failures leave the next renewal armed while the film is paused.
            if matches!(&error.code, PersonalChannelCode::OtherServer(code) if code == "watch_unbound")
            {
                state.ordinary_playback.cues.retired_renewal = Some(id);
                return Task::none();
            }
            if !matches!(error.status, Some(401 | 403 | 404 | 405 | 409 | 410))
            {
                return Task::none();
            }
            state.ordinary_playback.cues.retired_renewal = Some(id);
            preview::close(state);
            if let Some(active) = &mut state.ordinary_playback.cues.active {
                active.map = None;
                active.pending = None;
            }
            state.domains.player.state.cues = Default::default();
        }
        Kind::Read(visit, request, purpose, map) => {
            let current = key(state);
            return received(state, current, visit, request, purpose, map);
        }
        _ => {}
    }
    Task::none()
}

fn received(
    state: &mut State,
    current: Option<Key>,
    visit: Uuid,
    request: Uuid,
    purpose: Purpose,
    map: Option<PlaybackCues>,
) -> Task<DomainMessage> {
    let visible = foreground(state);
    let ctl = &mut state.ordinary_playback.cues;
    let Some(active) = ctl.active.as_mut().filter(|a| {
        Some(a.key) == current
            && a.visit == visit
            && a.pending == Some((request, purpose))
    }) else {
        return Task::none();
    };
    active.pending = None;
    let p = &mut state.domains.player.state;
    if purpose == Purpose::Refresh
        || purpose == Purpose::Reveal && timing::awaiting_map(active)
    {
        if timing::refresh(active, &ctl.submitted, map) {
            active.retry_scenes = false;
        } else if purpose == Purpose::Reveal {
            scene_failure(active, &mut ctl.guard, p);
        }
        return Task::none();
    }
    let Some(map) = timing::admit(active, &ctl.submitted, map) else {
        if purpose == Purpose::Load {
            active.map = None;
            p.cues = Default::default();
        } else {
            scene_failure(active, &mut ctl.guard, p);
        }
        return Task::none();
    };
    active.retry_scenes = false;
    let same = active.map.as_ref().is_some_and(|old| {
        old.revision == map.revision
            && (!matches!(purpose, Purpose::Play(..))
                || old.scenes == map.scenes)
    });
    active.map = Some(map);
    if !same {
        active.visit = Uuid::new_v4();
        active.report = None;
        active.sample = None;
        // A revision can change while the menu is open. Keep local
        // recovery on the same decoder, never an old automatic countdown.
        if purpose == Purpose::Load {
            ctl.guard.interrupt();
        } else {
            ctl.guard.cancel_automatic();
        }
        p.cues = Default::default();
    }
    if !p.show_settings || purpose == Purpose::Load {
        return Task::none();
    }
    let map = active.map.as_ref().unwrap();
    if let Purpose::Play(id, was_preview) = purpose
        && visible
        && same
        && let Some(scene) = map.scenes.iter().find(|scene| scene.id == id)
        && let Some((_, sample)) = confirmed(p, map)
    {
        match scene_action(map, Some(sample.at_ms), scene) {
            Some(SceneAction::Navigate) if !was_preview => {
                if let Some(jump) = ctl.guard.navigate(scene) {
                    return seek(state, jump);
                }
            }
            Some(SceneAction::Preview { end_ms }) if was_preview => {
                let target = scene.target_ms;
                return preview::start(state, target, end_ms);
            }
            _ => {}
        }
    }
    p.cues.scene_status = Some("Checking destinations…");
    Task::none()
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::*;
    use ferrex_client_core::playback::cues::{CueKind, Mode, PlaybackOffer};
    use ferrex_player_playback::contract::{
        EventSequence, PlaybackCapabilities, PlaybackPositionObservation,
        PlaybackSnapshot, PlaybackTarget, SessionGeneration,
    };

    pub(super) async fn player() -> (State, Uuid) {
        let (mut state, begin, binding) = fixture().await;
        let file = begin.start.media.id;
        let session = Uuid::new_v4();
        let visit = Uuid::new_v4();
        let id = Uuid::new_v4();
        state.domains.ui.state.view = ViewState::Player;
        let window = iced::window::Id::unique();
        state
            .windows
            .set(crate::domains::ui::windows::WindowKind::Main, window);
        state.windows.focused = Some(window);
        finish::opened(&mut state, &binding, 1, false);
        let p = &mut state.domains.player.state;
        p.current_media_id = Some(binding.media_id);
        p.current_media = Some(begin.start.media);
        p.identified_playback =
            Some(IdentifiedPlaybackBinding::Ordinary(binding.clone()));
        p.playback_generation = SessionGeneration::INITIAL;
        let mut s = PlaybackSnapshot::new(
            p.playback_generation,
            PlaybackTarget::MPV_VULKAN_COMPOSITED,
            PlaybackCapabilities {
                seek: true,
                correlated_seek: true,
                ..Default::default()
            },
        );
        s.state = PlaybackState::Playing;
        s.duration = Some(Duration::from_secs(100));
        s.first_playing_position = Some(PlaybackPositionObservation {
            position: Duration::from_secs(9),
            sequence: EventSequence::new(1),
        });
        p.test_snapshot = Some(s);
        let key = Key {
            attempt: p.playback_attempt,
            generation: p.playback_generation.get(),
            delivery: binding.delivery_id,
            viewing: binding.viewing_id,
            file,
            session,
        };
        state.ordinary_playback.cues.active = Some(Active {
            key,
            visit,
            pending: None,
            retry_scenes: false,
            report: None,
            sample: None,
            heard: None,
            checkpoint: false,
            map: Some(PlaybackCues {
                version: 1,
                file_id: file,
                session: Some(session),
                revision: Uuid::new_v4(),
                duration_ms: 100_000,
                first_credits_ms: Some(80_000),
                finish_at_ms: Some(95_000),
                last_position_ms: None,
                scene_hint: false,
                scenes: Vec::new(),
                offers: vec![PlaybackOffer {
                    id,
                    kind: CueKind::Opening,
                    from_ms: 10_000,
                    until_ms: 28_000,
                    to_ms: 30_000,
                    scene: false,
                    automatic: true,
                    theme_id: Some(Uuid::new_v4()),
                }],
            }),
        });
        (state, id)
    }

    pub(super) fn advance(state: &mut State, sequence: u64, at: u64) {
        let s = state.domains.player.state.test_snapshot.as_mut().unwrap();
        s.last_position_sequence = Some(EventSequence::new(sequence));
        s.last_sequence = s.last_position_sequence;
        s.position = Duration::from_millis(at);
        let _ = project(state);
    }

    #[tokio::test]
    async fn the_ending_reel_uses_interiors_even_when_prompts_are_off() {
        let (mut state, _) = player().await;
        state.domains.settings.playback.cues.opening =
            ferrex_client_core::playback::cues::Mode::Off;
        advance(&mut state, 1, 12_000);
        assert!(state.domains.player.state.cues.prompt.is_none());
        for (ms, expected) in [
            (9_999, false),
            (10_000, true),
            (29_999, true),
            (30_000, false),
            (80_000, false),
            (98_000, false),
        ] {
            assert_eq!(
                inside_offer(&state, Duration::from_millis(ms)),
                expected
            );
        }
        state.domains.player.state.playback_attempt += 1;
        assert!(!inside_offer(&state, Duration::from_secs(12)));
    }

    #[tokio::test]
    async fn rejected_jump_restores_the_prompt_without_undo_after_watch_settles()
     {
        let (mut state, id) = player().await;
        advance(&mut state, 1, 12_000);
        let ctl = &mut state.ordinary_playback.cues;
        let map = ctl.active.as_ref().unwrap().map.as_ref().unwrap();
        let prefs = state.domains.settings.playback.cues;
        assert!(ctl.guard.activate(map, prefs, id).is_some());
        ctl.jump_after = Some(EventSequence::new(1));
        let p = &mut state.domains.player.state;
        p.channel_seek_after = None;
        p.test_snapshot.as_mut().unwrap().last_rejected_seek =
            Some(EventSequence::new(2));
        advance(&mut state, 3, 12_100);
        assert!(!state.ordinary_playback.cues.guard.pending());
        let controls = &state.domains.player.state.cues;
        assert_eq!(controls.prompt.unwrap().id, id);
        assert!(controls.undo.is_none());
        assert!(controls.timing.is_none());
    }

    #[tokio::test]
    async fn a_coalesced_stall_cancels_auto_and_manual_stays_available() {
        let (mut state, id) = player().await;
        state.domains.settings.playback.cues.opening = Mode::Automatic;
        advance(&mut state, 1, 9_000);
        advance(&mut state, 2, 10_000);
        let prompt = state.domains.player.state.cues.prompt.unwrap();
        assert_eq!(prompt.id, id);
        assert_eq!(prompt.countdown, Some(5));
        state
            .domains
            .player
            .state
            .test_snapshot
            .as_mut()
            .unwrap()
            .last_continuity_break = Some(EventSequence::new(3));
        advance(&mut state, 4, 11_000);
        assert_eq!(
            state.domains.player.state.cues.prompt.unwrap().countdown,
            None
        );
        state.domains.player.state.dragging = true;
        advance(&mut state, 5, 12_000);
        assert!(state.domains.player.state.cues.prompt.is_none());
        state.domains.player.state.dragging = false;
        advance(&mut state, 6, 14_000);
        assert_eq!(state.domains.player.state.cues.prompt.unwrap().id, id);
        advance(&mut state, 7, 28_000);
        assert!(state.domains.player.state.cues.prompt.is_none());
    }

    #[tokio::test]
    async fn episode_ticket_defers_to_file_cues_even_when_openings_are_off() {
        let (mut state, _) = player().await;
        state.domains.settings.playback.cues.opening = Mode::Off;
        advance(&mut state, 1, 12_000);
        assert!(state.domains.player.state.cues.prompt.is_none());
        let cues = &mut state.ordinary_playback.cues;
        let key = cues.active.as_ref().unwrap().key;
        assert!(cues.loading_or_mapped(key));
        let active = cues.active.as_mut().unwrap();
        active.map = None;
        active.pending = Some((Uuid::new_v4(), Purpose::Load));
        assert!(cues.loading_or_mapped(key));
        cues.active.as_mut().unwrap().pending = None;
        assert!(!cues.loading_or_mapped(key));
        assert!(cues.loading_or_mapped(Key {
            session: Uuid::new_v4(),
            ..key
        }));
        cues.active = None;
        assert!(cues.loading_or_mapped(key));
        // No regular direct-play session, as on an independent catalog item.
        assert!(!owns_episode_markers(&state));
        state.domains.player.state.cues.replaying = true;
        assert!(owns_episode_markers(&state));
    }

    #[tokio::test]
    async fn no_jump_on_an_unconfirmed_seek_mismatched_clock_or_unsupported_decoder()
     {
        let (mut state, _) = player().await;
        state.domains.player.state.channel_seek_after =
            Some(EventSequence::new(1));
        advance(&mut state, 2, 16_000);
        assert!(state.domains.player.state.cues.shortcut().is_none());
        state
            .domains
            .player
            .state
            .test_snapshot
            .as_mut()
            .unwrap()
            .last_seek_completion_sequence = Some(EventSequence::new(3));
        advance(&mut state, 3, 16_000);
        assert!(state.domains.player.state.cues.shortcut().is_some());
        state
            .domains
            .player
            .state
            .test_snapshot
            .as_mut()
            .unwrap()
            .duration = Some(Duration::from_secs(102));
        advance(&mut state, 4, 17_000);
        assert!(state.domains.player.state.cues.shortcut().is_none());
        let s = state.domains.player.state.test_snapshot.as_mut().unwrap();
        s.duration = Some(Duration::from_secs(100));
        s.capabilities.correlated_seek = false;
        advance(&mut state, 5, 18_000);
        assert!(state.domains.player.state.cues.shortcut().is_none());
    }

    #[tokio::test]
    async fn scene_buttons_follow_the_confirmed_clock_and_pause_during_a_seek()
    {
        let (mut state, _) = player().await;
        let active = state.ordinary_playback.cues.active.as_mut().unwrap();
        active.map.as_mut().unwrap().scenes.push(
            ferrex_client_core::playback::cues::ExtraScene {
                id: Uuid::new_v4(),
                target_ms: 88_200,
                onset_ms: 89_000,
                end_ms: Some(91_000),
            },
        );
        let p = &mut state.domains.player.state;
        p.show_settings = true;
        p.cues.scene_status = Some("Looking for extra scenes…");
        advance(&mut state, 2, 9_000);
        assert!(state.domains.player.state.cues.scenes[0].1);
        state.domains.player.state.seeking = true;
        advance(&mut state, 3, 84_000);
        assert!(state.domains.player.state.cues.scenes.is_empty());
        state.domains.player.state.seeking = false;
        advance(&mut state, 4, 84_000);
        assert!(!state.domains.player.state.cues.scenes[0].1);
        advance(&mut state, 5, 95_000);
        assert!(state.domains.player.state.cues.scenes[0].1);
    }

    #[tokio::test]
    async fn failed_scene_checks_keep_undo_and_finish_and_admit_an_explicit_retry()
     {
        let scene = ferrex_client_core::playback::cues::ExtraScene {
            id: Uuid::new_v4(),
            target_ms: 88_200,
            onset_ms: 89_000,
            end_ms: Some(91_000),
        };
        for purpose in [Purpose::Reveal, Purpose::Play(scene.id, true)] {
            let (mut state, id) = player().await;
            advance(&mut state, 1, 12_000);
            let ctl = &mut state.ordinary_playback.cues;
            let active = ctl.active.as_mut().unwrap();
            let (key, visit) = (active.key, active.visit);
            let map = active.map.as_mut().unwrap();
            map.scenes.push(scene.clone());
            let mut fresh = map.clone();
            let prefs = state.domains.settings.playback.cues;
            ctl.guard.activate(map, prefs, id).unwrap();
            advance(&mut state, 2, 30_100);
            let p = &mut state.domains.player.state;
            assert_eq!(p.cues.undo.unwrap().0, id);
            p.show_settings = true;
            p.cues.scene_status = Some("Checking this edition…");
            let request = Uuid::new_v4();
            state
                .ordinary_playback
                .cues
                .active
                .as_mut()
                .unwrap()
                .pending = Some((request, purpose));
            let _ =
                received(&mut state, Some(key), visit, request, purpose, None);
            advance(&mut state, 3, 30_200);
            let controls = &state.domains.player.state.cues;
            assert!(controls.scenes.is_empty() && controls.prompt.is_none());
            assert_eq!(controls.scene_status, Some(RETRY_SCENES));
            assert!(controls.can_finish);
            assert_eq!(controls.undo.unwrap().0, id);
            let retry = controls.input(Action::Scenes).unwrap();
            assert_ne!(retry.visit, visit);
            let active = state.ordinary_playback.cues.active.as_ref().unwrap();
            let revoked = active.map.as_ref().unwrap();
            assert!(revoked.offers.is_empty() && revoked.scenes.is_empty());
            assert!(state.ordinary_playback.cues.loading_or_mapped(key));

            let _ = apply_input(&mut state, key, retry);
            let (request, purpose) = state
                .ordinary_playback
                .cues
                .active
                .as_ref()
                .unwrap()
                .pending
                .unwrap();
            assert_eq!(purpose, Purpose::Reveal);
            // A late result for the old visit cannot restore its offers.
            let _ = received(
                &mut state,
                Some(key),
                visit,
                request,
                purpose,
                Some(fresh.clone()),
            );
            assert!(
                state
                    .ordinary_playback
                    .cues
                    .active
                    .as_ref()
                    .unwrap()
                    .retry_scenes
            );
            fresh.revision = Uuid::new_v4();
            let _ = received(
                &mut state,
                Some(key),
                retry.visit,
                request,
                purpose,
                Some(fresh),
            );
            advance(&mut state, 4, 30_300);
            let controls = &state.domains.player.state.cues;
            assert_eq!(controls.scenes[0].0, scene.id);
            assert!(controls.scenes[0].1 && controls.can_finish);
            assert_eq!(controls.undo.unwrap().0, id);
            assert_eq!(
                state
                    .ordinary_playback
                    .cues
                    .guard
                    .undo(id)
                    .unwrap()
                    .target_ms,
                12_000
            );
        }
    }

    #[tokio::test]
    async fn visible_preferences_work_while_buffering_or_checking_scenes() {
        let (mut state, _) = player().await;
        state.domains.settings.folder = None;
        advance(&mut state, 1, 12_000);
        let p = &mut state.domains.player.state;
        p.show_settings = true;
        p.test_snapshot.as_mut().unwrap().buffer.buffering = true;
        let active = state.ordinary_playback.cues.active.as_ref().unwrap();
        let (key, visit) = (active.key, active.visit);
        let before = state.domains.settings.playback.cues;
        let _ = apply_input(
            &mut state,
            key,
            Input {
                visit,
                action: Action::Hints,
            },
        );
        assert_ne!(state.domains.settings.playback.cues.hints, before.hints);

        state
            .ordinary_playback
            .cues
            .active
            .as_mut()
            .unwrap()
            .pending = Some((Uuid::new_v4(), Purpose::Reveal));
        let _ = apply_input(
            &mut state,
            key,
            Input {
                visit,
                action: Action::Opening(Mode::Off),
            },
        );
        assert_eq!(state.domains.player.state.cues.prefs.opening, Mode::Off);
        let _ = apply_input(
            &mut state,
            key,
            Input {
                visit: Uuid::new_v4(),
                action: Action::Credits,
            },
        );
        assert_eq!(
            state.domains.settings.playback.cues.credits,
            before.credits
        );
        state.domains.player.state.show_settings = false;
        let _ = apply_input(
            &mut state,
            key,
            Input {
                visit,
                action: Action::Endings,
            },
        );
        assert_eq!(state.domains.settings.playback.cues.ending, before.ending);
        assert!(!state.ordinary_playback.cues.guard.pending());
    }

    #[tokio::test]
    async fn renew_is_only_for_the_local_parked_delivery() {
        let (mut state, _) = player().await;
        let delivery = state
            .ordinary_playback
            .cues
            .active
            .as_ref()
            .unwrap()
            .key
            .delivery;
        assert_eq!(paused_viewing(&state), None);
        state
            .domains
            .player
            .state
            .test_snapshot
            .as_mut()
            .unwrap()
            .state = PlaybackState::Paused;
        assert_eq!(paused_viewing(&state), Some(delivery));
        state.playback_runtime.stop_pending = true;
        assert_eq!(paused_viewing(&state), None);
        state.playback_runtime.stop_pending = false;
        let rejected = |code, status| {
            Event(Kind::Renewed(
                delivery,
                Err(PersonalChannelError::from_server_code(
                    code, status, true, true,
                )),
            ))
        };
        let _ = update(&mut state, rejected("watch_retry", 503));
        assert_eq!(paused_viewing(&state), Some(delivery));
        let _ = update(&mut state, rejected("watch_unbound", 409));
        assert_eq!(paused_viewing(&state), None);
        assert!(
            state
                .ordinary_playback
                .cues
                .active
                .as_ref()
                .unwrap()
                .map
                .is_some()
        );
        state.ordinary_playback.cues.retired_renewal = None;
        let _ = update(&mut state, rejected("watch_stale_observation", 409));
        assert!(
            state
                .ordinary_playback
                .cues
                .active
                .as_ref()
                .unwrap()
                .map
                .is_none()
        );
        assert_eq!(paused_viewing(&state), None);
        state.ordinary_playback.cues.retired_renewal = None;
        state.domains.player.state.identified_playback = None;
        assert_eq!(paused_viewing(&state), None);
    }
}
