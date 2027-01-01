//! One armed recording. The old lease and its writer are kept separate
//! from the following occurrence until the final receipt arrives.
use super::*;

// The preload token identifies a single network request. Neither the
// selected queue occurrence nor the progress writer changes on delivery.
pub(super) struct Lookahead {
    id: Uuid,
    proposal: play_order_ui::Transition,
    spectrum: bool,
    kbps: Option<u16>,
    song: Option<Arc<dock::Continuation>>,
}

impl Lookahead {
    fn fits(&self, state: &State, s: &Surface) -> bool {
        self.proposal.fits(state)
            && self.spectrum == s.sequence.spectrum
            && self.kbps == s.audio_kbps
            && self.song.as_ref().is_none_or(|r| r.prepared.fresh())
    }
}

pub(in super::super) fn preload_order(
    state: &mut State,
) -> Task<DomainMessage> {
    let Some(s) = state.catalog.output() else {
        return Task::none();
    };
    if state
        .catalog
        .pending
        .as_ref()
        .and_then(|p| p.lookahead.as_ref())
        .is_some_and(|a| a.fits(state, s))
    {
        return Task::none();
    }
    let Some(proposal) = play_order_ui::Transition::candidate(state) else {
        return Task::none();
    };
    let Some(session) = s.session().cloned() else {
        return Task::none();
    };
    let (spectrum, kbps) = (s.sequence.spectrum, s.audio_kbps);
    let connection = s.connection.clone();
    let grant = s.grant.clone();
    let Some(p) = state
        .catalog
        .pending
        .as_mut()
        .filter(|p| !p.completed && !p.uncertain && p.active.is_some())
    else {
        return Task::none();
    };
    let id = Uuid::new_v4();
    p.lookahead = Some(Lookahead {
        id,
        proposal,
        spectrum,
        kbps,
        song: None,
    });
    Task::perform(
        async move {
            let (start, source) =
                proposal.authorize(connection.clone(), grant).await?;
            order_bridge::open(
                session, connection, start, source, kbps, spectrum, true,
            )
            .await
        },
        move |song| msg(Message::OrderPrepared(id, song)),
    )
}

pub(in super::super) fn order_prepared(
    state: &mut State,
    id: Uuid,
    song: Option<Arc<dock::Continuation>>,
) {
    if let Some(p) = state
        .catalog
        .pending
        .as_mut()
        .filter(|p| p.active.is_some() && !p.completed)
        && let Some(a) = p.lookahead.as_mut().filter(|a| a.id == id)
    {
        a.song = song;
    }
}

enum Destination {
    Lineup { current: u64, next: u64 },
    Order(play_order_ui::Transition),
}

pub(super) struct Armed {
    ticket: Uuid,
    destination: Destination,
    spectrum: bool,
    song: Arc<dock::Continuation>,
    source: PlaybackSource,
}

fn eligible(state: &State, s: &Surface, arm: &Armed) -> bool {
    let sequence = &s.sequence;
    if sequence.next.is_some()
        || arm.spectrum != sequence.spectrum
        || !arm.song.prepared.fresh()
    {
        return false;
    }
    match arm.destination {
        Destination::Order(proposal) => state
            .catalog
            .pending
            .as_ref()
            .and_then(|p| p.lookahead.as_ref())
            .is_some_and(|a| {
                a.proposal == proposal
                    && a.fits(state, s)
                    && order_bridge::reference(&arm.song.detail.summary.target)
                        == Some(proposal.target())
                    && a.song
                        .as_ref()
                        .is_some_and(|song| Arc::ptr_eq(&arm.song, song))
            }),
        Destination::Lineup { current, next } => {
            !play_order_ui::owns(state)
                && sequence
                    .lineup
                    .current()
                    .is_some_and(|c| c.number == current)
                && sequence.lineup.upcoming().is_some_and(|c| {
                    c.number == next
                        && c.title.target == arm.song.detail.summary.target
                })
                && sequence.prepared.as_ref().is_some_and(|(slot, song)| {
                    *slot == next && Arc::ptr_eq(&arm.song, song)
                })
        }
    }
}

fn candidate(state: &State, s: &Surface) -> Option<Armed> {
    let current = s.sequence.lineup.current()?;
    let (destination, song) = if play_order_ui::owns(state) {
        let a = state.catalog.pending.as_ref()?.lookahead.as_ref()?;
        (Destination::Order(a.proposal), a.song.as_ref()?)
    } else {
        let (next, song) = s.sequence.prepared.as_ref()?;
        (
            Destination::Lineup {
                current: current.number,
                next: *next,
            },
            song,
        )
    };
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
    // A replay of the exact same item needs the preceding position receipt
    // before its next lease is opened. Use the ordinary confirmed path.
    if current.title.target == song.detail.summary.target {
        return None;
    }
    let arm = Armed {
        ticket: Uuid::new_v4(),
        destination,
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
    eligible(state, s, &arm).then_some(arm)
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
        if eligible(state, surface, armed)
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
        && !crate::remote::party::active(state)
        && !crate::remote::party::sharing_order(state)
        && near
        && !p.uncertain
        && let Some(arm) = candidate(state, surface)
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
    let s = state.catalog.output()?;
    if ticket != arm.ticket
        || !eligible(state, s, &arm)
        || !matches!(s.nav.visit().route, CatalogRoute::Playing { .. })
    {
        return None;
    }
    let detail = &arm.song.detail;
    let target = &detail.summary.target;
    let independent = match arm.destination {
        Destination::Lineup { current, next } => {
            let s = state.catalog.output_mut()?;
            if !s.sequence.lineup.commit_upcoming(current, next) {
                return None;
            }
            false
        }
        Destination::Order(proposal) => {
            // The native player hosts only the current recording. All
            // remaining rows and edits belong to the mixed order.
            let mut lineup = CatalogLineup::default();
            if !lineup.insert(vec![detail.summary.clone()], false) {
                return None;
            }
            let grant = &state.catalog.output()?.grant;
            let version = arm
                .song
                .prepared
                .plan
                .summary(grant)
                .ok()?
                .rendition
                .parse()
                .ok()?;
            let independent = proposal.advance(state, version)?;
            state.catalog.output_mut()?.sequence.lineup = lineup;
            independent
        }
    };
    let s = state.catalog.output_mut()?;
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
    now.independent = independent;
    let player = &mut state.domains.player.state;
    player.last_valid_duration =
        arm.song.prepared.playback.duration_ms.unwrap_or_default() as f64
            / 1000.;
    player.pending_resume_position = None;
    player.set_playback_source(arm.source);
    let mut old = state.catalog.pending.take()?;
    now.remote_session = old.remote_session;
    old.completed = true;
    old.lookahead = None;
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
