//! One armed recording. The old lease and its writer are kept separate
//! from the following occurrence until the final receipt arrives.
use super::*;

pub(super) struct Armed {
    ticket: Uuid,
    current: u64,
    next: u64,
    spectrum: bool,
    song: Arc<dock::Continuation>,
    source: PlaybackSource,
}

fn eligible(s: &Surface, arm: &Armed) -> bool {
    let sequence = &s.sequence;
    sequence.next.is_none()
        && arm.spectrum == sequence.spectrum
        && arm.song.prepared.fresh()
        && sequence
            .lineup
            .current()
            .is_some_and(|c| c.number == arm.current)
        && sequence.lineup.upcoming().is_some_and(|c| {
            c.number == arm.next
                && c.title.target == arm.song.detail.summary.target
        })
        && sequence.prepared.as_ref().is_some_and(|(slot, song)| {
            *slot == arm.next && Arc::ptr_eq(&arm.song, song)
        })
}

fn candidate(s: &Surface) -> Option<Armed> {
    let (number, song) = s.sequence.prepared.as_ref()?;
    let next = &song.prepared;
    if next.playback.video
        || !next.fresh()
        || !s.is_collection()
        || s.selected()?.family != "music"
        || !song.detail.summary.available
        || song.detail.summary.kind != "music.recording"
        || !matches!(s.nav.visit().route, CatalogRoute::Playing { .. })
        || next.plan.summary(&s.grant).ok()?.target
            != song.detail.summary.target
    {
        return None;
    }
    let current = s.sequence.lineup.current()?;
    // A replay of the exact same item needs the preceding position receipt
    // before its next lease is opened. Use the ordinary confirmed path.
    if current.title.target == song.detail.summary.target {
        return None;
    }
    let arm = Armed {
        ticket: Uuid::new_v4(),
        current: current.number,
        next: *number,
        spectrum: s.sequence.spectrum,
        song: song.clone(),
        source: PlaybackSource::new(next.local.url().clone())
            .with_header("Authorization", next.local.authorization())
            .with_audio_only(true)
            .with_aac_clock(next.clock(song.detail.media.as_ref()))
            .with_listening(s.sequence.gain, spectrum(s))
            .with_music_format(next.music_format(song.detail.media.as_ref()))
            .with_title(song.detail.summary.title.clone()),
    };
    eligible(s, &arm).then_some(arm)
}

pub(super) fn synchronize(state: &mut State) -> Option<Task<DomainMessage>> {
    let p = state.catalog.pending.as_ref()?;
    if p.active.as_ref()?.playback.video
        || p.completed
        || p.previous.is_some()
        || !plays(state)
        || state.domains.player.state.playback_attempt != p.attempt
    {
        return None;
    }
    let change = state
        .domains
        .player
        .state
        .video_opt
        .as_mut()?
        .take_recording();
    if let Some(ticket) = change {
        return Some(commit(state, ticket).unwrap_or_else(|| revoke(state)));
    }
    let surface = state.catalog.output()?;
    let snapshot = state.domains.player.state.playback_snapshot()?;
    let playing = snapshot.state == PlaybackState::Playing;
    let near = p.active.as_ref()?.playback.duration_ms.is_some_and(|end| {
        end.saturating_sub(snapshot.position.as_millis() as u64) <= 5_500
    });
    if let Some(armed) = &p.armed {
        let crossed = snapshot.state == PlaybackState::Loading;
        if eligible(surface, armed)
            && !p.uncertain
            && (crossed || playing && near)
        {
            return None;
        }
        if !state
            .domains
            .player
            .state
            .video_opt
            .as_mut()?
            .clear_recording()
        {
            return Some(revoke(state));
        }
        state.catalog.pending.as_mut()?.armed = None;
        let s = state.catalog.output_mut()?;
        s.sequence.prepared = None;
        s.sequence.probing = None;
    } else if playing
        && near
        && !p.uncertain
        && let Some(arm) = candidate(surface)
        && state
            .domains
            .player
            .state
            .video_opt
            .as_mut()?
            .stage_recording(arm.ticket, &arm.source)
    {
        state.catalog.pending.as_mut()?.armed = Some(arm);
    }
    None
}

fn commit(state: &mut State, ticket: Uuid) -> Option<Task<DomainMessage>> {
    let panel = sequence::panels::preferred(state);
    let old = state.catalog.pending.as_mut()?;
    let attempt = old.attempt;
    let arm = old.armed.take()?;
    let s = state.catalog.output_mut()?;
    if ticket != arm.ticket
        || !eligible(s, &arm)
        || !s.sequence.lineup.commit_upcoming(arm.current, arm.next)
    {
        return None;
    }
    let detail = &arm.song.detail;
    let target = &detail.summary.target;
    if !matches!(s.nav.visit().route, CatalogRoute::Playing { .. }) {
        return None;
    }
    let from = s.nav.back(s.nav.visit().serial)?;
    s.nav.back(from.serial)?;
    let next = s.nav.push(
        s.nav.visit().serial,
        CatalogRoute::Detail {
            library: target.library.clone(),
            item: target.item.clone(),
        },
    )?;
    s.nav.push(
        next.serial,
        CatalogRoute::Playing {
            library: target.library.clone(),
            item: target.item.clone(),
        },
    )?;
    // Image keys include the library, item and revision, and this
    // transition stays in the same verified account and queue.
    // A late request for the previous song's track list must not
    // replace this recording's album when leaving the player.
    s.inline.clear();
    s.detail = Some(detail.clone());
    s.replay = true;
    s.sequence.prepared = None;
    s.sequence.probing = None;
    s.sequence.lyrics = Default::default();
    s.sequence.adjustment = detail
        .media
        .as_ref()
        .and_then(|n| n.viewer.as_ref())
        .map_or(0, |v| v.lyric_offset_ms);
    if let Some(panel) = panel {
        sequence::panels::present(s, panel);
    }
    let mut now = Session::for_source(s, arm.song.prepared.clone(), attempt);
    let player = &mut state.domains.player.state;
    player.last_valid_duration =
        arm.song.prepared.playback.duration_ms.unwrap_or_default() as f64
            / 1000.;
    player.pending_resume_position = None;
    player.set_playback_source(arm.source);
    let mut old = state.catalog.pending.take()?;
    old.completed = true;
    old.active = None;
    old.writer.finish();
    let flush = old.write(true);
    if !old.settled() {
        now.previous = Some(Box::new(old));
    }
    state.catalog.pending = Some(now);
    crate::remote::catalog_output(state, true);
    Some(Task::batch([artwork::output(state), flush]))
}
