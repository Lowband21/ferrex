//! The engine owns controls and samples. Keep the catalog writer independent
//! of ordinary viewing and continue draining it after returning to details.
use super::*;
use crate::domains::player::{messages::PlayerMessage, update::update_player};
use ferrex_connect::local_resource::LocalResource;
use ferrex_player_playback::contract::{
    AacClock, BackendRequest, EndReason, PlaybackSource, PlaybackState,
};
use ferrex_presentation::catalog::{CatalogCheckpoint, CatalogProgress};
use std::io;

mod continuous;
pub(super) use continuous::{order_prepared, preload_order};
mod subtitles;
mod watch_party;
use ferrex_player_playback::channel_mode::{
    ChannelPlaybackTicket, PlaybackContext,
};
pub use subtitles::SubtitleFiles;
pub(super) use subtitles::attach;
pub(crate) use watch_party::{
    GuestVideo, Programme, guest_video, party_target, programme, start_guest,
    start_programme,
};

pub(in crate::domains::ui) use super::super::playback_ui::update::backend_request;

// The desktop trials reserve the window probe for pictures. Their null
// audio sink is configured independently by the mpv adapter. Using that
// probe for songs bypasses the Linux sound-only target and its audio tap.
pub(super) fn source_backend(audio_only: bool) -> BackendRequest {
    if cfg!(target_os = "linux") && audio_only {
        BackendRequest::Auto
    } else {
        backend_request()
    }
}

pub(in crate::domains::ui) fn supported(state: &State) -> bool {
    ferrex_player_playback::video::embedded_playback_ready(
        &state.domains.player.state,
        backend_request(),
    )
}

/// A recording card can represent audio or a music video. Let it resolve
/// when audio is available. The resolved stream always has the final say.
pub(super) fn title_ready(state: &State, title: &CatalogTitle) -> bool {
    source_ready(state, title.kind.starts_with("music."))
}

fn detail_audio(s: &Surface, detail: &CatalogDetail) -> bool {
    if let Some(notes) = &detail.media
        && detail.summary.kind == "music.recording"
    {
        return !notes.video;
    }
    detail.summary.kind.starts_with("music.")
        && !matches!(
            sequence::displayed(s, detail),
            Some(("videos" | "music_videos", _))
        )
}

pub(super) fn ready(state: &State, s: &Surface) -> bool {
    let audio = s.detail.as_ref().map_or_else(
        || s.selected().is_some_and(|f| f.family == "music"),
        |d| detail_audio(s, d),
    );
    source_ready(state, audio)
}

pub(in crate::domains::ui) fn source_ready(state: &State, audio: bool) -> bool {
    availability(state, audio).is_ok()
        // The active picture can own the only rendering device. It is
        // released after switch confirmation, before the final open.
        || (!audio && play_order_ui::can_offer_switch(state)
            && state.domains.player.state.playback_snapshot().is_some_and(|s|
                s.generation==state.domains.player.state.playback_generation && s.video.is_some()))
}

fn availability(state: &State, audio: bool) -> Result<(), String> {
    ferrex_player_playback::video::source_playback_availability(
        &state.domains.player.state,
        source_backend(audio),
        audio,
    )
    .map_err(|error| error.message)
}

pub(super) fn unavailable(s: &Surface, detail: &CatalogDetail) -> &'static str {
    if detail_audio(s, detail) {
        "Audio playback is unavailable in this build. Use a player with embedded mpv support."
    } else {
        "Video playback needs the embedded player and an available display."
    }
}

/// Recheck on the tap and after asynchronous open and range work. Never
/// displace a newly admitted movie, channel or party with an older reply.
pub(super) fn can_select(state: &State) -> bool {
    can_start(state) || play_order_ui::can_offer_switch(state)
}

pub(in crate::domains::ui) fn can_start(state: &State) -> bool {
    state.catalog.listening.is_none() && available(state)
}

pub(super) fn available(state: &State) -> bool {
    state.catalog.pending.is_none()
        && state.catalog.downloads.reader.is_none()
        && !crate::remote::party::active(state)
        && !state.ordinary_playback.starting()
        && state.domains.player.state.idle()
}

pub struct Prepared {
    pub(super) plan: OpenedCatalogItem,
    pub(super) playback: CatalogPlayback,
    local: LocalResource,
    mp4: bool,
    converted: Option<AacClock>,
    verified: Instant,
    moved_position: Option<u64>,
}

pub(super) fn aac_clock(
    playback: &CatalogPlayback,
    mp4: bool,
    notes: Option<&CatalogNotes>,
    converted: Option<AacClock>,
) -> Option<AacClock> {
    if !mp4 || playback.video {
        return None;
    }
    if playback.audio_kbps.is_some() {
        return converted;
    }
    let media = notes?;
    AacClock::source(
        media.aac_frames?,
        media.sample_rate?,
        playback.duration_ms,
    )
}

impl Prepared {
    fn clock(&self, media: Option<&CatalogNotes>) -> Option<AacClock> {
        aac_clock(&self.playback, self.mp4, media, self.converted)
    }
    fn music_format(&self, notes: Option<&CatalogNotes>) -> Option<(u16, u32)> {
        if self.playback.video {
            return None;
        }
        if self.playback.audio_kbps.is_some() {
            // The audio delivery endpoint always converts to AAC stereo at 48 kHz.
            return Some((2, 48_000));
        }
        let notes = notes?;
        notes.channels.zip(notes.sample_rate)
    }

    pub(super) fn fresh(&self) -> bool {
        self.verified.elapsed() < Duration::from_secs(6)
    }
}

pub(super) async fn prepare(
    connection: CatalogConnection,
    plan: OpenedCatalogItem,
) -> Option<Arc<Prepared>> {
    prepare_destination(connection, plan, None).await
}

/// Both the browser and the independent listening surface must claim
/// the verified session after the new stream has passed its range probe.
pub(super) async fn confirm_destination(
    connection: &CatalogConnection,
    claim: &CatalogCall,
) -> Option<u64> {
    let CatalogData::Queue {
        lineup: None,
        position_ms: Some(ms),
    } = connection.exchange(claim).await.ok()?.data
    else {
        return None;
    };
    Some(ms)
}

pub(super) async fn prepare_destination(
    connection: CatalogConnection,
    plan: OpenedCatalogItem,
    claim: Option<CatalogCall>,
) -> Option<Arc<Prepared>> {
    let grant = connection.grant().ok()?;
    let playback = plan.playback(&grant).ok()?;
    if playback.audio_kbps.is_some() {
        connection.warm_audio(&plan, &playback.part).await.ok()?;
    }
    let verified = Instant::now();
    // Keep the ordinary authorization probe at one byte. For the
    // server's AAC conversion, the same read also obtains its movie clock.
    let end = if playback.audio_kbps.is_some() {
        AacClock::PREFIX as u64 - 1
    } else {
        0
    };
    let first = connection.range(&plan, &playback.part, 0, end).await.ok()?;
    let converted = AacClock::converted(&first.bytes);
    let length = first.length;
    let confirm = connection.clone();
    let source = plan.clone();
    let part = playback.part.clone();
    let mime = first.media_type.clone();
    let local =
        LocalResource::start(length, &first.media_type, move |start, end| {
            let (connection, plan, part, mime) = (
                connection.clone(),
                source.clone(),
                part.clone(),
                mime.clone(),
            );
            async move {
                let slice = connection
                    .range(&plan, &part, start, end)
                    .await
                    .map_err(|_| io::ErrorKind::PermissionDenied)?;
                if slice.length != length || slice.media_type != mime {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                Ok(slice.bytes)
            }
        })
        .await
        .ok()?;
    let moved_position = if let Some(claim) = claim {
        Some(confirm_destination(&confirm, &claim).await?)
    } else {
        None
    };
    Some(Arc::new(Prepared {
        moved_position,
        mp4: first.media_type == "audio/mp4",
        converted,
        plan,
        playback,
        local,
        verified,
    }))
}

pub(super) struct Session {
    pub(super) id: Uuid,
    // A private control session spans consecutive recordings in this
    // decoder. Each recording keeps its own seek and admission token.
    remote_session: ferrex_remote_core::wire::SessionId,
    authority: ContentTaskAuthority,
    connection: CatalogConnection,
    grant: FeatureGrant,
    pub(super) active: Option<Arc<Prepared>>,
    plan: OpenedCatalogItem,
    attempt: u64,
    part: String,
    writer: CatalogProgress,
    acknowledged_sample: Option<Uuid>,
    pub(super) independent: bool,
    started: Instant,
    last_ok: Instant,
    checking: Option<Instant>,
    paused: bool,
    uncertain: bool,
    retry_notice: bool,
    completed: bool,
    lookahead: Option<continuous::Lookahead>,
    armed: Option<continuous::Armed>,
    previous: Option<Box<Session>>,
    subtitles: Option<Arc<SubtitleFiles>>,
    attached: bool,
}

impl Session {
    fn for_source(
        surface: &Surface,
        prepared: Arc<Prepared>,
        attempt: u64,
    ) -> Self {
        let playback = &prepared.playback;
        let start = Instant::now();
        Self {
            id: Uuid::new_v4(),
            remote_session: ferrex_remote_core::wire::SessionId(Uuid::new_v4()),
            connection: surface.connection.clone(),
            authority: surface.authority.clone(),
            grant: surface.grant.clone(),
            active: Some(prepared.clone()),
            plan: prepared.plan.clone(),
            attempt,
            part: playback.part.clone(),
            independent: false,
            acknowledged_sample: None,
            writer: CatalogProgress::new(
                playback.revision,
                playback.duration_ms,
                playback.resume_ms,
            ),
            started: start,
            last_ok: prepared.verified,
            checking: None,
            paused: false,
            uncertain: false,
            retry_notice: false,
            completed: false,
            lookahead: None,
            armed: None,
            previous: None,
            subtitles: None,
            attached: false,
        }
    }

    fn settled(&self) -> bool {
        self.previous.is_none()
            && (self.independent || !self.writer.unsettled())
    }

    fn current(&self, state: &State) -> bool {
        self.authority.is_current(state)
            && self.connection.grant().is_ok_and(|g| g == self.grant)
            && state.is_authenticated
    }
    fn write(&mut self, flush: bool) -> Task<DomainMessage> {
        if self.independent {
            return Task::none();
        }
        let time =
            self.started.elapsed().as_micros().min(u64::MAX as u128) as u64;
        let Some(sample) =
            self.writer.prepare(Uuid::new_v4().to_string(), time, flush)
        else {
            return Task::none();
        };
        self.dispatch(sample)
    }
    fn dispatch(&mut self, sample: CatalogCheckpoint) -> Task<DomainMessage> {
        let id = self.id;
        let operation = sample.operation_id;
        let Ok(call) = self.plan.checkpoint(
            &self.grant,
            &operation,
            sample.expected_revision,
            sample.source_ms,
            sample.finished,
            sample.played_ms,
        ) else {
            self.writer.failed(&operation);
            self.uncertain = true;
            return Task::none();
        };
        let connection = self.connection.clone();
        Task::perform(
            async move { connection.exchange(&call).await },
            move |answer| {
                let answer = answer.map(|a| match a.data {
                    CatalogData::Receipt(r) => r,
                    _ => unreachable!("a position call only decodes a receipt"),
                });
                msg(Message::Saved(id, operation.clone(), answer))
            },
        )
    }
}

pub(super) fn start(
    state: &mut State,
    prepared: Option<Arc<Prepared>>,
) -> DomainUpdateResult {
    start_output(state, prepared, None, None)
}

fn spectrum(surface: &Surface) -> Option<[u8; 3]> {
    (surface.sequence.legacy_meter && surface.sequence.spectrum).then(|| {
        let [red, green, blue, _] =
            crate::domains::ui::theme::design_accent().into_rgba8();
        [red, green, blue]
    })
}

fn start_output(
    state: &mut State,
    prepared: Option<Arc<Prepared>>,
    party_position: Option<u64>,
    channel: Option<ChannelPlaybackTicket>,
) -> DomainUpdateResult {
    let blocked =
        if party_position.is_none() && channel.is_none() && !available(state) {
            Some(
                "Playback is busy. Finish the current session or pending save."
                    .into(),
            )
        } else {
            prepared.as_ref().and_then(|input| {
                availability(state, !input.playback.video).err()
            })
        };
    if let Some(reason) = blocked {
        if let Some(s) = state.catalog.output_mut() {
            s.busy = false;
            s.notice = Some(reason);
        }
        return none();
    }
    let panel = sequence::panels::preferred(state);
    let Some(surface) = state.catalog.output_mut() else {
        return none();
    };
    surface.busy = false;
    let Some(prepared) = prepared else {
        surface.notice = Some(
            "Cannot open this media. Check access, file availability and format.".into(),
        );
        return none();
    };
    let CatalogRoute::Detail { library, item } = surface.nav.visit().route
    else {
        return none();
    };
    if prepared.verified.elapsed() >= Duration::from_secs(7)
        || !prepared
            .plan
            .summary(&surface.grant)
            .is_ok_and(|p| p.target.library == library && p.target.item == item)
        || surface
            .nav
            .push(
                surface.nav.visit().serial,
                CatalogRoute::Playing { library, item },
            )
            .is_none()
    {
        surface.notice = Some(
            "Playback could not start. Check your connection and any active session.".into(),
        );
        return none();
    }
    surface.sequence.legacy_meter = panel.is_none();
    surface.sequence.lyrics = Default::default();
    // Audio starts with its words unless the visualizer is selected. A
    // saved choice follows a switch between this recording and its video.
    surface.sequence.show_lyrics = !surface.sequence.spectrum
        && surface.detail.as_ref().is_some_and(|d| {
            d.summary.kind == "music.recording"
                && d.media.as_ref().is_some_and(|n| !n.video)
        });
    surface.sequence.themes = Default::default();
    surface.sequence.adjustment = surface
        .detail
        .as_ref()
        .and_then(|d| d.media.as_ref())
        .and_then(|n| n.viewer.as_ref())
        .map_or(0, |v| v.lyric_offset_ms);
    if let Some(reading) = surface.sequence.lineup.window(0, 0).reading
        && let Some(notes) =
            surface.detail.as_ref().and_then(|d| d.media.as_ref())
        && notes.lyrics.is_some()
    {
        surface.sequence.show_lyrics = reading.visible;
        surface.sequence.adjustment = reading.adjustment_ms;
        if let Some(label) = reading.language
            && let Some(index) = notes
                .lyric_tracks
                .iter()
                .position(|t| t.language.eq_ignore_ascii_case(&label))
        {
            surface.sequence.lyrics.sheet = index as u32 + 1;
        }
    }
    if (surface.controls.resume_queue
        || (panel.is_some() && !prepared.playback.video))
        && surface.is_collection()
        && surface.sequence.lineup.current().is_none()
        && let Some(detail) = &surface.detail
    {
        surface
            .sequence
            .lineup
            .insert(vec![detail.summary.clone()], false);
    }
    if let Some(panel) = panel {
        sequence::panels::present(surface, panel);
    }
    let playback = &prepared.playback;
    let resume = channel
        .as_ref()
        .map(|t| t.resume_position_ms)
        .or(party_position)
        .or(prepared.moved_position)
        .or(surface.sequence.take_position())
        .filter(|ms| playback.duration_ms.is_none_or(|d| *ms < d))
        .or_else(|| playback.resume_ms.filter(|_| !surface.replay));
    // The playback diagnostic and operating-system title are process-wide.
    // Keep the private title on the account's detail surface only.
    let label = if surface.is_collection() {
        surface
            .detail
            .as_ref()
            .map(|d| d.summary.title.as_str())
            .unwrap_or(if playback.video { "Video" } else { "Music" })
    } else if playback.video {
        "Personal video"
    } else {
        "Audio"
    };
    let source = PlaybackSource::new(prepared.local.url().clone())
        .with_header("Authorization", prepared.local.authorization())
        .with_audio_only(!playback.video)
        .with_aac_clock(
            prepared
                .clock(surface.detail.as_ref().and_then(|d| d.media.as_ref())),
        )
        .with_video_interval(playback.clip_start_ms, playback.duration_ms)
        .with_dialogue(
            surface
                .detail
                .as_ref()
                .and_then(|d| d.media.as_ref()?.viewer.as_ref())
                .and_then(|v| {
                    v.dialogue.as_ref().or(v.inherited_dialogue.as_ref())
                })
                .cloned(),
        )
        .with_listening(surface.sequence.gain, spectrum(surface))
        .with_music_format(prepared.music_format(
            surface.detail.as_ref().and_then(|d| d.media.as_ref()),
        ))
        .with_title(label.to_owned());
    let player = &mut state.domains.player.state;
    player.reset();
    player.queue = None;
    player.queue_items.clear();
    player.untitled = Some(Untitled::Catalog);
    if let Some(ticket) = channel {
        player.current_media_id = Some(ticket.media_id);
        player
            .accepted_channel_directives
            .insert(ticket.directive_id);
        player.playback_context = PlaybackContext::Channel(ticket);
        player.last_valid_position = resume.unwrap_or_default() as f64 / 1000.;
    }
    player.start_paused = party_position.is_some();
    player.backend_request = source_backend(!playback.video);
    player.pending_resume_position = resume.map(|ms| ms as f32 / 1000.);
    player.last_valid_duration =
        playback.duration_ms.unwrap_or_default() as f64 / 1000.;
    let video = playback.video;
    let mut session =
        Session::for_source(surface, prepared, player.playback_attempt);
    session.independent = state.orders.presented(
        surface.id,
        surface
            .detail
            .as_ref()
            .and_then(|detail| order_bridge::reference(&detail.summary.target)),
        player.playback_attempt,
    );
    let words = if video && surface.is_collection() {
        subtitles::fetch(&session)
    } else {
        Task::none()
    };
    state.catalog.pending = Some(session);
    if video {
        state.catalog.docked = false;
    }
    let disconnect = if party_position.is_some() {
        crate::remote::party::started(state);
        Task::none()
    } else {
        crate::remote::local_start(state)
    };
    crate::remote::catalog_output(state, true);
    if !state.catalog.docked {
        crate::domains::ui::playback_ui::origin::capture(state);
    }
    let mut result =
        update_player(state, PlayerMessage::SetStreamSource(source));
    let art = artwork::output(state);
    result.task = Task::batch([disconnect, result.task, art, words]);
    result
}

/// Before controls destroy the live decoder, retain the final confirmed sample.
/// An unrelated or uncorrelated EOF must not mark a clip as finished.
pub(crate) fn observe(state: &mut State, message: &PlayerMessage) {
    super::downloads::observe(state, message);
    let Some(session) = state
        .catalog
        .pending
        .as_mut()
        .filter(|s| s.active.is_some())
    else {
        return;
    };
    observe_decoder(
        &state.domains.player.state,
        message,
        session.attempt,
        session.started,
        &mut session.writer,
        &mut session.completed,
    );
}

pub(super) fn observe_decoder(
    player: &ferrex_player_playback::state::PlayerDomainState,
    message: &PlayerMessage,
    attempt_id: u64,
    started: Instant,
    writer: &mut CatalogProgress,
    completed: &mut bool,
) {
    if player.untitled != Some(Untitled::Catalog)
        || player.playback_attempt != attempt_id
    {
        return;
    }
    let Some(snapshot) = player
        .playback_snapshot()
        .filter(|p| p.generation == player.playback_generation)
    else {
        return;
    };
    if let PlayerMessage::PlaybackEnded {
        attempt,
        generation,
        sequence,
    } = message
        && player.admits_playback_end(*attempt, *generation, *sequence)
        && snapshot.end_reason == Some(EndReason::Eof)
        && snapshot.first_playing_position.is_some()
    {
        *completed = true;
        writer.finish();
    } else if player.dragging || player.seeking {
        writer.discontinuity();
    } else if snapshot.last_position_sequence.is_some()
        && matches!(
            snapshot.state,
            PlaybackState::Playing | PlaybackState::Paused
        )
        && snapshot.first_playing_position.is_some()
    {
        writer.rendered(
            snapshot.position.as_millis().min(u64::MAX as u128) as u64,
            started.elapsed().as_micros().min(u64::MAX as u128) as u64,
        );
    }
}

// Once another renderer owns the next transition, do not leave a
// speculative track in the old decoder. A ticket which already crossed
// must be processed by the matching playback session before any handoff.
pub(super) fn disarm(state: &mut State) -> bool {
    let Some(session) = state.catalog.pending.as_mut() else {
        return true;
    };
    if session.armed.is_some()
        && !state
            .domains
            .player
            .state
            .video_opt
            .as_mut()
            .is_some_and(|player| player.clear_recording())
    {
        return false;
    }
    session.armed = None;
    session.lookahead = None;
    true
}

pub(super) fn synchronize(state: &mut State) -> Task<DomainMessage> {
    let Some(p) = state.catalog.pending.as_ref() else {
        return Task::none();
    };
    if !p.current(state) {
        return revoke(state);
    }
    if p.active.is_none() {
        return Task::none();
    }
    // Joining Devices first acknowledges the saved station, then opens
    // a separate lease for this occurrence. Keep the solo position writer
    // until start_guest retires it. Range and access checks still run.
    if crate::remote::party::adopting_queue(state) {
        return if disarm(state) {
            Task::none()
        } else {
            revoke(state)
        };
    }
    if crate::remote::party::active(state)
        && p.plan.party_selection(&p.grant).is_err()
    {
        return revoke(state);
    }
    if let Some(task) = continuous::synchronize(state) {
        return task;
    }
    let Some(p) = state.catalog.pending.as_ref() else {
        return Task::none();
    };
    let player = &state.domains.player.state;
    if !plays(state) || player.playback_attempt != p.attempt {
        if plays(state) && player.current_source.is_none() {
            state.domains.player.state.untitled = None;
        }
        let managed =
            super::super::playback_ui::orders::owns_attempt(state, p.attempt);
        crate::remote::catalog_output(state, false);
        let pending = state.catalog.pending.as_mut().unwrap();
        let completed = pending.completed && !managed;
        pending.active = None;
        pending.armed = None;
        pending.lookahead = None;
        let write = pending.write(true);
        if pending.settled() {
            state.catalog.pending = None;
            feed::invalidate(&mut state.catalog);
        }
        let watching = crate::remote::party::active(state);
        if let Some(surface) = state.catalog.output_mut() {
            surface.nav.back(surface.nav.visit().serial);
            surface.browser.refresh_after_player = surface.browser.enabled
                && !surface.browser.play_from_parent
                && (surface.is_collection() || surface.video_profile());
            surface.sequence.probing = None;
            if completed && !watching {
                surface.sequence.completed();
            } else {
                surface.sequence.prepared = None;
            }
            surface.last_check = Instant::now();
        }
        return write;
    }
    let paused = player
        .playback_snapshot()
        .is_some_and(|p| p.state == PlaybackState::Paused);
    let pending = state.catalog.pending.as_mut().unwrap();
    let flush = paused && !pending.paused;
    pending.paused = paused;
    if flush {
        pending.write(true)
    } else {
        Task::none()
    }
}

fn remember(state: &State) -> Task<DomainMessage> {
    let Some(surface) = state
        .catalog
        .output()
        .filter(|s| s.controls.resume_queue && s.is_collection())
    else {
        return Task::none();
    };
    let Some(session) = state
        .catalog
        .pending
        .as_ref()
        .filter(|p| p.active.is_some() && !p.completed && p.current(state))
    else {
        return Task::none();
    };
    let player = &state.domains.player.state;
    if player.playback_attempt != session.attempt
        || !player.playback_snapshot().is_some_and(|s| {
            s.generation == player.playback_generation
                && matches!(
                    s.state,
                    PlaybackState::Playing | PlaybackState::Paused
                )
        })
    {
        return Task::none();
    }
    let Ok(Some(call)) = surface
        .sequence
        .lineup
        .remember(&surface.grant, &session.plan)
    else {
        return Task::none();
    };
    let id = session.id;
    let connection = session.connection.clone();
    Task::perform(
        async move {
            match connection.exchange(&call).await {
                Ok(answer) => match answer.next {
                    None => true,
                    Some(retry) => connection.exchange(&retry).await.is_ok(),
                },
                Err(_) => false,
            }
        },
        move |ok| msg(Message::Remembered(id, ok)),
    )
}

fn automatic_theme(state: &mut State) -> Option<Task<DomainMessage>> {
    let owner = state.catalog.pending.as_ref()?;
    if !owner.current(state)
        || owner.last_ok.elapsed() >= Duration::from_secs(7)
        || owner.uncertain
        || owner.completed
        || owner.attempt != state.domains.player.state.playback_attempt
        || crate::remote::party::active(state)
        || state.domains.player.state.playback_snapshot()?.state
            != PlaybackState::Playing
    {
        return None;
    }
    let duration = owner.active.as_ref()?.playback.duration_ms?;
    let at = sequence::clock(state)?;
    let output = state.catalog.output_mut()?;
    let detail = output.detail.as_ref()?;
    let program = &mut output.sequence;
    if detail.summary.kind != "tv.episode" || !program.lineup.skip_themes() {
        return None;
    }
    let end = program
        .themes
        .observe(detail.media.as_ref()?, at, duration)?;
    state.catalog.pending.as_mut()?.writer.discontinuity();
    Some(
        update_player(state, PlayerMessage::SeekTo(Duration::from_millis(end)))
            .task,
    )
}

pub(super) fn tick(state: &mut State) -> Task<DomainMessage> {
    observe(state, &PlayerMessage::PlaybackEventsReady);
    let resume = remember(state);
    let theme = automatic_theme(state).unwrap_or_else(Task::none);
    let pause = if state
        .catalog
        .pending
        .as_ref()
        .is_some_and(|p| p.active.is_some())
        && state
            .catalog
            .output_mut()
            .is_some_and(|s| s.sequence.lineup.take_sleep_pause())
    {
        update_player(state, PlayerMessage::Pause).task
    } else {
        Task::none()
    };
    let Some(session) = state
        .catalog
        .pending
        .as_mut()
        .filter(|p| p.active.is_some())
    else {
        return Task::none();
    };
    let elapsed = session.last_ok.elapsed();
    if elapsed >= Duration::from_secs(7) {
        return revoke(state);
    }
    subtitles::activate(session, &mut state.domains.player.state);
    let write = Task::batch([session.write(false), resume, pause, theme]);
    if session.checking.is_some() || elapsed < Duration::from_secs(2) {
        return write;
    }
    session.checking = Some(Instant::now());
    let id = session.id;
    let connection = session.connection.clone();
    let plan = session.plan.clone();
    let part = session.part.clone();
    let check = Task::perform(
        async move { connection.range(&plan, &part, 0, 0).await.is_ok() },
        move |ok| msg(Message::Guard(id, ok)),
    );
    Task::batch([write, check])
}

pub(super) fn guard(
    state: &mut State,
    id: Uuid,
    ok: bool,
) -> Task<DomainMessage> {
    let Some(p) = state
        .catalog
        .pending
        .as_mut()
        .filter(|p| p.id == id && p.active.is_some())
    else {
        return Task::none();
    };
    if !ok {
        let epoch = p.authority.authority.epoch;
        return Task::batch([revoke(state), stale(epoch)]);
    }
    if let Some(start) = p.checking.take() {
        if start.elapsed() >= Duration::from_secs(7) {
            return revoke(state);
        }
        p.last_ok = start;
    }
    Task::none()
}

pub(super) fn revoke(state: &mut State) -> Task<DomainMessage> {
    // A real-time refusal can arrive with a fully buffered clip. Drop the
    // picture as well as its lease and disclose no item to a replacement login.
    if state
        .catalog
        .pending
        .as_ref()
        .is_some_and(|p| p.current(state))
    {
        state.domains.ui.state.toast_manager.push(
            crate::domains::ui::feedback_ui::ToastNotification::warning(
                "Playback stopped. Refresh the library to check access and availability."
            ),Duration::from_secs(6));
    }
    crate::remote::catalog_output(state, false);
    super::clear_selection(state);
    // A library that was just added comes with a new grant.
    let added = state.catalog.added.take();
    let downloads = std::mem::take(&mut state.catalog.downloads);
    let saved_playing = downloads.reader.is_some();
    state.catalog = Controller {
        downloads,
        added,
        ..Default::default()
    };
    let player = &mut state.domains.player.state;
    if !saved_playing && player.untitled == Some(Untitled::Catalog) {
        player.stop_native_playback();
        player.current_source = None;
        player.current_url = None;
        return update_player(state, PlayerMessage::NavigateBack).task;
    }
    Task::none()
}

pub(super) fn saved(
    state: &mut State,
    id: Uuid,
    operation: String,
    result: Result<CatalogReceipt, HistoryError>,
) -> Task<DomainMessage> {
    let Some(owner) = state.catalog.pending.as_ref() else {
        return Task::none();
    };
    if !owner.current(state) {
        return revoke(state);
    }
    let owner = state.catalog.pending.as_mut().unwrap();
    let previous = owner.id != id;
    let p = if previous {
        let Some(prior) = owner.previous.as_deref_mut().filter(|s| s.id == id)
        else {
            return Task::none();
        };
        prior
    } else {
        &mut *owner
    };
    match result {
        Ok(ack)
            if ack.operation_id == operation
                && p.writer.acknowledge(&operation, ack.revision) =>
        {
            p.uncertain = false;
            p.acknowledged_sample = Uuid::parse_str(&operation).ok();
            // A routine acknowledgement can arrive over the next track.
            // Confirm only a save the listener explicitly retried.
            if std::mem::take(&mut p.retry_notice) {
                state
                    .domains
                    .ui
                    .state
                    .toast_manager
                    .success("Progress saved.");
            }
            if previous && !p.writer.unsettled() {
                owner.previous = None;
                if owner.active.is_none() && owner.settled() {
                    state.catalog.pending = None;
                }
                feed::invalidate(&mut state.catalog);
                return Task::none();
            }
            if p.active.is_none() && p.settled() {
                state.catalog.pending = None;
                feed::invalidate(&mut state.catalog);
            } else if p.active.is_none() || p.paused {
                let writing = p.write(true);
                if p.settled() {
                    feed::invalidate(&mut state.catalog);
                }
                return writing;
            }
        }
        Err(err)
            if err.delivery
                == ferrex_player_api::history::Delivery::Uncertain =>
        {
            p.writer.failed(&operation);
            p.uncertain = true;
            if let Some(s) = &state.catalog.surface {
                let news =
                    crate::domains::ui::feedback_ui::ToastNotification::info(
                        "Progress was not confirmed. Retry save.",
                    )
                    .on_press(s.click(super::Action::Retry));
                state
                    .domains
                    .ui
                    .state
                    .toast_manager
                    .push(news, std::time::Duration::from_secs(8));
            }
        }
        _ => {
            let epoch = p.authority.authority.epoch;
            return Task::batch([revoke(state), stale(epoch)]);
        }
    }
    Task::none()
}

pub(super) fn retry(state: &mut State) -> Task<DomainMessage> {
    if let Some(p) = state.catalog.pending.as_mut().and_then(|s| {
        if s.uncertain {
            Some(s)
        } else {
            s.previous.as_deref_mut()
        }
    }) && let Some(checkpoint) = p.writer.retry()
    {
        p.uncertain = false;
        p.retry_notice = true;
        return p.dispatch(checkpoint);
    }
    Task::none()
}
/// A group can continue a qualifying play by identifying the last
/// accepted observation. Never forward a stream lease to another device.
pub(super) fn prior_sample(
    state: &mut State,
) -> Result<Option<Uuid>, Task<DomainMessage>> {
    let Some(pending) = state.catalog.pending.as_ref() else {
        return Ok(None);
    };
    if pending.active.is_none()
        || !pending.current(state)
        || pending.attempt != state.domains.player.state.playback_attempt
    {
        return Ok(None);
    }
    if pending.independent {
        return Ok(None);
    }
    if let Some(event) = pending.acknowledged_sample {
        return Ok(Some(event));
    }
    observe(state, &PlayerMessage::PlaybackEventsReady);
    let Some(session) = state.catalog.pending.as_mut() else {
        return Ok(None);
    };
    if session.writer.unsettled() {
        return Err(session.write(true));
    }
    Ok(None)
}

pub(super) fn uncertain(state: &State) -> bool {
    state.catalog.pending.as_ref().is_some_and(|p| {
        p.uncertain || p.previous.as_ref().is_some_and(|prev| prev.uncertain)
    })
}

/// Remote controls get only a per-playback token. No catalog ID, artwork,
/// playback URL or title is transferable through a movie loader.
pub(crate) fn remote_item(
    state: &State,
) -> Option<ferrex_remote_core::wire::Item> {
    remote_playback(state).map(|(_, item)| item)
}

pub(crate) fn remote_playback(
    state: &State,
) -> Option<(
    ferrex_remote_core::wire::SessionId,
    ferrex_remote_core::wire::Item,
)> {
    use ferrex_remote_core::wire::{Item, Kind};
    let p = state.catalog.pending.as_ref()?;
    let source = p.active.as_ref()?;
    (plays(state) && p.current(state)).then_some((
        p.remote_session,
        Item {
            id: p.id,
            kind: if source.playback.video {
                Kind::Video
            } else {
                Kind::Audio
            },
        },
    ))
}

/// The same live player must still own the acknowledged order when a
/// response arrives. Do not replace a newer solo queue or a different cut.
pub(crate) fn device_order(state: &State) -> Option<(Uuid, u64, bool)> {
    let surface = state.catalog.output()?;
    let session = state.catalog.pending.as_ref()?;
    let player = &state.domains.player.state;
    if surface.playlist_output
        || !surface.controls.resume_queue
        || !session.current(state)
        || session.completed
        || session.uncertain
        || session.previous.is_some()
        || session.active.is_none()
        || session.attempt != player.playback_attempt
    {
        return None;
    }
    let station = surface
        .sequence
        .lineup
        .device_station(&session.grant, &session.plan)?
        .parse()
        .ok()?;
    let position = super::sequence::clock(state)?.checked_mul(1000)?;
    let playing = match player.playback_snapshot()?.state {
        PlaybackState::Playing => true,
        PlaybackState::Paused => false,
        _ => return None,
    };
    Some((station, position, playing))
}
