//! The analysis lifetime follows the visible player and its exact session.
//! No waveform or FFT data is persisted, queued or sent to the server.
use super::super::{minimized, plays};
use super::{Effect, Frames, Motion, Preferences, Stereo};
use crate::{
    common::messages::DomainMessage,
    domains::ui::{types::ViewState, views::library_surface},
    state::State,
};
use ferrex_player_playback::contract::SessionGeneration;
use iced::{Element, Task};
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Debug, Clone, Copy)]
pub(crate) enum Change {
    Effect(Effect),
    Palette,
    Sensitivity,
    Motion,
    Fill(bool),
}

#[derive(Default)]
pub(in super::super) struct Analysis {
    owner: Option<(Uuid, SessionGeneration)>,
    enabled: bool,
    failed: bool,
    renderer: super::shader::Health,
    waiting: Option<Instant>,
    frames: Frames,
    immersive: bool,
    options: Preferences,
}

fn profile(state: &State) -> Option<String> {
    if state.catalog.downloads.reader.is_some() {
        return super::super::downloads::profile(state);
    }
    let access = state.content_access.as_ref()?;
    Some(format!("{}:{}", access.server_id, access.account_id))
}

pub(in super::super) fn options(state: &State) -> Preferences {
    let prefs = &library_surface::retained(state).preferences.visualizers;
    profile(state)
        .and_then(|id| prefs.get(&id).copied())
        .unwrap_or_default()
}

pub(in super::super) fn change(
    state: &mut State,
    change: Change,
) -> Task<DomainMessage> {
    if visible(state).is_none() {
        return Task::none();
    }
    let Some(id) = profile(state) else {
        return Task::none();
    };
    let mut settings = options(state);
    match change {
        Change::Fill(active) => {
            state.catalog.analysis.immersive = active;
            return Task::none();
        }
        Change::Effect(effect) => settings.effect = effect,
        Change::Palette => settings.palette = settings.palette.next(),
        Change::Sensitivity => {
            settings.sensitivity = settings.sensitivity.next()
        }
        Change::Motion => settings.motion = settings.motion.next(),
    }
    state.catalog.analysis.options = settings;
    let map = &mut library_surface::retained_mut(state).preferences.visualizers;
    if map.insert(id, settings) == Some(settings) {
        return Task::none();
    }
    library_surface::save_preferences(state)
}

fn visible(state: &State) -> Option<(Uuid, SessionGeneration)> {
    if state.interface_mode.is_tenfoot()
        || !matches!(state.domains.ui.state.view, ViewState::Player)
        || minimized(state)
        || !plays(state)
    {
        return None;
    }
    if state.catalog.downloads.reader.is_some() {
        return Some((
            super::super::downloads::analysis_id(state)?,
            state.domains.player.state.playback_generation,
        ));
    }
    let s = state.catalog.output()?;
    let p = &s.sequence;
    if !s.current(state)
        || !p.visualizing
        || p.expanded
        || p.settings
        || p.alternatives
        || p.show_lyrics
    {
        return None;
    }
    let detail = s.detail.as_ref()?;
    if detail.summary.kind != "music.recording" || detail.media.as_ref()?.video
    {
        return None;
    }
    Some((
        state.catalog.pending.as_ref()?.id,
        state.domains.player.state.playback_generation,
    ))
}

pub(in super::super) fn immersive(state: &State) -> bool {
    state.catalog.analysis.immersive
        && visible(state).is_some()
        && supported(state)
}

pub(in super::super) fn collapse(state: &mut State) -> bool {
    if !immersive(state) {
        return false;
    }
    state.catalog.analysis.immersive = false;
    true
}

pub(in super::super) fn supported(state: &State) -> bool {
    let current = visible(state).map(|(id, _)| id);
    let analyzer = &state.catalog.analysis;
    !((analyzer.failed || analyzer.renderer.rejected())
        && analyzer.owner.map(|o| o.0) == current)
        && state
            .domains
            .player
            .state
            .video_opt
            .as_ref()
            .is_none_or(|session| {
                session.stereo_analysis_supported() != Some(false)
            })
}

pub(in super::super) fn wants_frame(state: &State) -> bool {
    if visible(state).is_none() || !supported(state) {
        return false;
    }
    let analysis = &state.catalog.analysis;
    analysis.frames.last.is_none() || analysis.options.motion != Motion::Frozen
}

pub(in super::super) fn sync(state: &mut State, sample: bool) {
    let owner = visible(state);
    if state.catalog.analysis.owner != owner {
        let settings = owner.map(|_| options(state)).unwrap_or_default();
        if state.catalog.analysis.enabled
            && let Some(session) = state.domains.player.state.video_opt.as_mut()
        {
            let _ = session.set_stereo_analysis(false);
        }
        // Keep the large view through a track boundary on the same decoder.
        // A return to browsing or opening another panel retires it.
        let immersive = state.catalog.analysis.immersive
            && state
                .catalog
                .analysis
                .owner
                .zip(owner)
                .is_some_and(|(old, new)| old.1 == new.1);
        state.catalog.analysis = Analysis {
            owner,
            options: settings,
            immersive,
            ..Default::default()
        };
    }
    let Some((_, generation)) = owner else {
        return;
    };
    if !supported(state) {
        if state.catalog.analysis.enabled
            && let Some(output) = state.domains.player.state.video_opt.as_mut()
        {
            let _ = output.set_stereo_analysis(false);
        }
        state.catalog.analysis = Analysis::default();
        if state.catalog.downloads.reader.is_some() {
            super::super::downloads::unsupported(state);
        } else if let Some(surface) = state.catalog.output_mut() {
            super::super::sequence::panels::present(
                surface,
                library_surface::ListeningPanel::Artwork,
            );
            surface.notice=Some("Visualizer unavailable on this output. Playback will continue.".into());
        }
        return;
    }
    let output = &mut state.domains.player.state;
    let seek = output.seeking || output.dragging;
    let playing = output
        .playback_snapshot()
        .is_some_and(|v| v.generation == generation && v.is_playing());
    let analysis = &mut state.catalog.analysis;
    let Some(session) = output.video_opt.as_mut() else {
        return;
    };
    if seek {
        analysis.frames = Frames::default();
        analysis.waiting = None;
    }
    let frozen = analysis.options.motion == Motion::Frozen
        && analysis.frames.last.is_some();
    if session.stereo_analysis_supported() == Some(false) {
        analysis.failed = true;
    }
    if seek || !playing || frozen || analysis.failed {
        if analysis.enabled {
            let _ = session.set_stereo_analysis(false);
            analysis.enabled = false;
        }
        analysis.waiting = None;
        return;
    }
    if !analysis.enabled {
        if session.set_stereo_analysis(true).is_err() {
            analysis.failed = true;
            return;
        }
        analysis.enabled = true;
        analysis.waiting = Some(Instant::now());
    }
    if !sample {
        return;
    }
    if let Some(frame) = session.stereo_spectrum() {
        analysis.frames.update(
            frame.epoch as u64,
            frame.at,
            Stereo {
                left: frame.left,
                right: frame.right,
            },
            analysis.options.motion,
        );
        analysis.waiting = None;
    } else if analysis.waiting.get_or_insert_with(Instant::now).elapsed()
        > Duration::from_secs(6)
    {
        let _ = session.set_stereo_analysis(false);
        analysis.enabled = false;
        analysis.failed = true;
    }
}

#[cfg(all(test, feature = "mpv", target_os = "linux"))]
pub(in super::super) fn reject_frame(state: &State) {
    assert!(
        visible(state).is_some()
            && visible(state) == state.catalog.analysis.owner
    );
    state.catalog.analysis.renderer.reject();
}

pub(in super::super) fn draw<'a>(
    state: &State,
    height: impl Into<iced::Length>,
) -> Option<Element<'a, DomainMessage>> {
    let analysis = &state.catalog.analysis;
    if visible(state)? != analysis.owner?
        || analysis.failed
        || analysis.renderer.rejected()
    {
        return None;
    }
    let (_, _, frame) = analysis.frames.last?;
    Some(super::shader::view(
        &frame,
        analysis.options,
        height,
        analysis.renderer.clone(),
    ))
}

#[cfg(test)]
pub(in super::super) fn sample(
    state: &State,
) -> Option<(Duration, [f32; 64], [f32; 64])> {
    let analysis = &state.catalog.analysis;
    if visible(state)? != analysis.owner? || analysis.failed {
        return None;
    }
    let (_, time, frame) = analysis.frames.last?;
    Some((time, frame.left, frame.right))
}
