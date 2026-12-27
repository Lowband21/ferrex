//! The engine owns controls and samples. Keep the catalog writer independent
//! of ordinary viewing and continue draining it after returning to details.
use super::*;
use crate::domains::player::{messages::PlayerMessage, update::update_player};
use ferrex_connect::local_resource::LocalResource;
use ferrex_player_playback::contract::{
    BackendRequest, EndReason, PlaybackSource, PlaybackState,
};
use ferrex_presentation::catalog::{CatalogCheckpoint, CatalogProgress};
use std::io;

fn backend_request() -> BackendRequest {
    #[cfg(all(test, feature = "mpv"))]
    if std::env::var("FERREX_TEST_NULL_OUTPUT").as_deref() == Ok("1") {
        return BackendRequest::NativeWindowProbe;
    }
    BackendRequest::Auto
}

pub(super) fn supported(state: &State) -> bool {
    ferrex_player_playback::video::embedded_playback_ready(
        &state.domains.player.state,
        backend_request(),
    )
}

/// Recheck on the tap and after asynchronous open and range work. Never
/// displace a newly admitted movie, channel or party with an older reply.
pub(super) fn can_start(state: &State) -> bool {
    let player = &state.domains.player.state;
    state.catalog.pending.is_none()
        && !crate::remote::party::active(state)
        && !state.ordinary_playback.starting()
        && player.current_source.is_none()
        && player.pending_source_attempt.is_none()
        && player.pending_identified_playback.is_none()
        && player.pending_channel_ticket.is_none()
        && !player.channel_suspended
        && !player.ordinary_recovery_pending
        && !player.is_resolving_stream_url
        && !player.is_loading_video
        && player.video_opt.is_none()
}

pub struct Prepared {
    plan: OpenedCatalogItem,
    pub(super) playback: CatalogPlayback,
    local: LocalResource,
    verified: Instant,
}

pub(super) async fn prepare(
    connection: CatalogConnection,
    plan: OpenedCatalogItem,
) -> Option<Arc<Prepared>> {
    let grant = connection.grant().ok()?;
    let playback = plan.playback(&grant).ok()?;
    let verified = Instant::now();
    let first = connection.range(&plan, &playback.part, 0, 0).await.ok()?;
    let length = first.length;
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
    Some(Arc::new(Prepared {
        plan,
        playback,
        local,
        verified,
    }))
}

pub(super) struct Session {
    id: Uuid,
    authority: ContentTaskAuthority,
    connection: CatalogConnection,
    grant: FeatureGrant,
    pub(super) active: Option<Arc<Prepared>>,
    plan: OpenedCatalogItem,
    attempt: u64,
    part: String,
    writer: CatalogProgress,
    started: Instant,
    last_ok: Instant,
    checking: Option<Instant>,
    paused: bool,
    uncertain: bool,
}

impl Session {
    fn current(&self, state: &State) -> bool {
        self.authority.is_current(state)
            && self.connection.grant().is_ok_and(|g| g == self.grant)
            && state.is_authenticated
    }
    fn write(&mut self, flush: bool) -> Task<DomainMessage> {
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
        let Ok(call) = self.plan.save_time(
            &self.grant,
            &operation,
            sample.expected_revision,
            sample.source_ms,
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
    if !can_start(state) || !supported(state) {
        if let Some(s) = state.catalog.surface.as_mut() {
            s.busy = false;
            s.notice =
                Some("Playback is busy or the display is unavailable. Try again when ready.".into());
        }
        return none();
    }
    let Some(surface) = state.catalog.surface.as_mut() else {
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
    let playback = &prepared.playback;
    let resume = playback.resume_ms.filter(|_| !surface.replay);
    // The playback diagnostic and operating-system title are process-wide.
    // Keep the private title on the account's detail surface only.
    let source = PlaybackSource::new(prepared.local.url().clone())
        .with_header("Authorization", prepared.local.authorization())
        .with_audio_only(!playback.video)
        .with_title(if playback.video {
            "Personal video"
        } else {
            "Audio"
        });
    let player = &mut state.domains.player.state;
    player.reset();
    player.queue = None;
    player.queue_items.clear();
    player.catalog_playback = true;
    player.backend_request = backend_request();
    player.pending_resume_position = resume.map(|ms| ms as f32 / 1000.);
    player.last_valid_duration =
        playback.duration_ms.unwrap_or_default() as f64 / 1000.;
    let start = Instant::now();
    state.catalog.pending = Some(Session {
        id: Uuid::new_v4(),
        connection: surface.connection.clone(),
        authority: surface.authority.clone(),
        grant: surface.grant.clone(),
        active: Some(prepared.clone()),
        plan: prepared.plan.clone(),
        attempt: player.playback_attempt,
        part: playback.part.clone(),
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
    });
    let disconnect = crate::remote::local_start(state);
    crate::remote::catalog_output(state, true);
    crate::domains::ui::playback_ui::origin::capture(state);
    let mut result =
        update_player(state, PlayerMessage::SetStreamSource(source));
    result.task = Task::batch([disconnect, result.task]);
    result
}

/// Before controls destroy the live decoder, retain the final confirmed sample.
/// An unrelated or uncorrelated EOF must not mark a clip as finished.
pub(crate) fn observe(state: &mut State, message: &PlayerMessage) {
    let Some(session) = state
        .catalog
        .pending
        .as_mut()
        .filter(|s| s.active.is_some())
    else {
        return;
    };
    let player = &state.domains.player.state;
    if !player.catalog_playback || player.playback_attempt != session.attempt {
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
        session.writer.observe(0);
    } else if !player.dragging
        && !player.seeking
        && snapshot.last_position_sequence.is_some()
        && matches!(
            snapshot.state,
            PlaybackState::Playing | PlaybackState::Paused
        )
        && snapshot.first_playing_position.is_some()
    {
        session.writer.observe(snapshot.position.as_millis().min(u64::MAX as u128) as u64);
    }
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
    if crate::remote::party::active(state) {
        return revoke(state);
    }
    let player = &state.domains.player.state;
    if !player.catalog_playback || player.playback_attempt != p.attempt {
        if state.domains.player.state.current_source.is_none() {
            state.domains.player.state.catalog_playback = false;
        }
        crate::remote::catalog_output(state, false);
        let pending = state.catalog.pending.as_mut().unwrap();
        pending.active = None;
        let write = pending.write(true);
        if !pending.writer.unsettled() {
            state.catalog.pending = None;
        }
        if let Some(surface) = state.catalog.surface.as_mut() {
            surface.nav.back(surface.nav.visit().serial);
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

pub(super) fn tick(state: &mut State) -> Task<DomainMessage> {
    observe(state, &PlayerMessage::PlaybackEventsReady);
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
    let write = session.write(false);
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
    state.catalog = Controller {
        added,
        ..Default::default()
    };
    let player = &mut state.domains.player.state;
    if player.catalog_playback {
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
    let Some(p) = state.catalog.pending.as_ref().filter(|s| s.id == id) else {
        return Task::none();
    };
    if !p.current(state) {
        return revoke(state);
    }
    let p = state.catalog.pending.as_mut().unwrap();
    match result {
        Ok(ack)
            if ack.operation_id == operation
                && p.writer.acknowledge(&operation, ack.revision) =>
        {
            p.uncertain = false;
            if p.active.is_none() && !p.writer.unsettled() {
                state.catalog.pending = None;
                if let Some(s) = state.catalog.surface.as_mut() {
                    s.notice = Some("Progress saved.".into())
                }
            } else if p.active.is_none() || p.paused {
                return p.write(true);
            }
        }
        Err(err)
            if err.delivery
                == ferrex_player_api::history::Delivery::Uncertain =>
        {
            p.writer.failed(&operation);
            p.uncertain = true;
            if let Some(s) = state.catalog.surface.as_mut() {
                s.notice = Some(
                    "Progress was not confirmed. Retry to reconcile this save."
                        .into(),
                )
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
    if let Some(p) = state.catalog.pending.as_mut()
        && let Some(checkpoint) = p.writer.retry()
    {
        p.uncertain = false;
        return p.dispatch(checkpoint);
    }
    Task::none()
}
pub(super) fn uncertain(state: &State) -> bool {
    state.catalog.pending.as_ref().is_some_and(|p| p.uncertain)
}

/// Remote controls get only a per-playback token. No catalog ID, artwork,
/// playback URL or title is transferable through a movie loader.
pub(crate) fn remote_item(
    state: &State,
) -> Option<ferrex_remote_core::wire::Item> {
    use ferrex_remote_core::wire::{Item, Kind};
    let p = state.catalog.pending.as_ref()?;
    let source = p.active.as_ref()?;
    (state.domains.player.state.catalog_playback && p.current(state)).then_some(
        Item {
            id: p.id,
            kind: if source.playback.video {
                Kind::Video
            } else {
                Kind::Audio
            },
        },
    )
}
