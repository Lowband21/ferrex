//! A saved copy uses the same restricted loopback resource, decoder and
//! journal as an online item. Its permit only opens encrypted local blocks.
use super::transfer::access;
use super::*;
use crate::domains::player::{messages::PlayerMessage, update::update_player};
use crate::domains::ui::playback_ui::background;
use ferrex_connect::local_resource::LocalResource;
use ferrex_player_playback::contract::{
    AacClock, PlaybackSource, PlaybackState,
};
use ferrex_presentation::catalog::CatalogProgress;

pub struct Prepared {
    store: Arc<SavedLibrary>,
    step: offline::CatalogLocalStep,
    pub(super) key: String,
    pub(super) upcoming: listening::Labels,
    pub(super) item: CatalogDownload,
    pub(super) cover: Option<iced::widget::image::Handle>,
    local: LocalResource,
    clock: Option<AacClock>,
    rights: offline::PlaybackRights,
    subtitles: playback::SubtitleFiles,
}

impl Prepared {
    pub(super) fn valid(&self) -> bool {
        self.store.current()
            && self.item.expires_ms > chrono::Utc::now().timestamp_millis()
            && self.rights.valid(&self.key, &self.item.permit)
    }
}

pub(super) async fn prepare(
    store: Arc<SavedLibrary>,
    step: offline::CatalogLocalStep,
    window: Vec<offline::CatalogLocalStep>,
) -> Option<Arc<Prepared>> {
    let key = step.key.clone();
    let request = step.clone();
    let id = key.clone();
    let (item, clock, rights, picture, subtitles, upcoming) =
        access(&store, move |s| {
            let item = s.open_step(&request)?;
            let converted = if item.playback.audio_kbps.is_some()
                && item.byte_len >= AacClock::PREFIX as u64
            {
                let head =
                    s.read(&id, &item.permit, 0, AacClock::PREFIX as u32)?;
                AacClock::converted(&head)
            } else {
                None
            };
            let clock = playback::aac_clock(
                &item.playback,
                item.media_type == "audio/mp4",
                item.media.as_ref(),
                converted,
            );
            let upcoming = if item.playback.video {
                Vec::new()
            } else {
                listening::labels(s, &window)
            };
            let tracks = s.subtitles(&id, &item.permit)?;
            let clip =
                item.playback.clip_start_ms.zip(item.playback.duration_ms);
            Ok((
                item,
                clock,
                s.playback_rights(),
                s.cover(&id).ok().flatten(),
                playback::SubtitleFiles::prepare(tracks, clip),
                upcoming,
            ))
        })
        .await?;
    let cover =
        picture.map(crate::infra::cache::iced_image_handle::lazy_or_tv_image);
    let read = store.clone();
    let pin = item.permit.clone();
    let id = key.clone();
    let local = LocalResource::start(
        item.byte_len,
        &item.media_type,
        move |first, last| {
            let (read, pin, id) = (read.clone(), pin.clone(), id.clone());
            async move {
                let count = last
                    .checked_sub(first)
                    .and_then(|n| u32::try_from(n + 1).ok())
                    .ok_or(std::io::ErrorKind::InvalidInput)?;
                access(&read, move |s| s.read(&id, &pin, first, count))
                    .await
                    .ok_or_else(|| std::io::ErrorKind::PermissionDenied.into())
            }
        },
    )
    .await
    .ok()?;
    Some(Arc::new(Prepared {
        step,
        upcoming,
        store,
        key,
        item,
        clock,
        local,
        rights,
        subtitles,
        cover,
    }))
}

pub(crate) struct Reader {
    pub(super) input: Arc<Prepared>,
    pub(super) attempt: u64,
    pub(super) lyrics: lyrics::Reader,
    pub(super) page: listening::Page,
    clock: Instant,
    journal: CatalogProgress,
    completed: bool,
    writing: Option<Uuid>,
    last: Instant,
    paused: bool,
    finished: bool,
    failed: bool,
    attached: bool,
}

pub(super) fn start(
    state: &mut State,
    input: Arc<Prepared>,
) -> DomainUpdateResult {
    if !input.valid()
        || !playback::can_start(state)
        || !playback::source_ready(state, !input.item.playback.video)
        || !state
            .catalog
            .downloads
            .store
            .as_ref()
            .is_some_and(|s| Arc::ptr_eq(s, &input.store))
    {
        state.catalog.downloads.notice =
            Some("Stop the current player or check the saved copy.");
        return none();
    }
    let copy = &input.item;
    let playback = &copy.playback;
    let view = copy.media.as_ref().and_then(|m| m.viewer.as_ref());
    let source = PlaybackSource::new(input.local.url().clone())
        .with_header("Authorization", input.local.authorization())
        .with_audio_only(!playback.video)
        .with_aac_clock(input.clock)
        .with_video_interval(playback.clip_start_ms, playback.duration_ms)
        .with_dialogue(
            view.and_then(|v| {
                v.dialogue.as_ref().or(v.inherited_dialogue.as_ref())
            })
            .cloned(),
        )
        .with_title(copy.title.title.clone());
    let Some(order) = state
        .catalog
        .downloads
        .order
        .as_ref()
        .filter(|q| q.current() == input.step)
    else {
        return none();
    };
    let reduced = order.reduced;
    let source = if playback.video {
        source
    } else {
        let format = if playback.audio_kbps.is_some() {
            Some((2, 48_000))
        } else {
            copy.media
                .as_ref()
                .and_then(|m| m.channels.zip(m.sample_rate))
        };
        source
            .with_listening(order.gain, None)
            .with_music_format(format)
    };
    let page = listening::Page::for_item(state, copy);
    let player = &mut state.domains.player.state;
    player.reset();
    player.queue = None;
    player.queue_items.clear();
    player.untitled = Some(Untitled::Catalog);
    player.backend_request = playback::source_backend(!playback.video);
    player.pending_resume_position =
        playback.resume_ms.map(|ms| ms as f32 / 1000.);
    player.last_valid_duration =
        playback.duration_ms.unwrap_or_default() as f64 / 1000.;
    let journal = CatalogProgress::new(
        playback.revision,
        playback.duration_ms,
        playback.resume_ms,
    );
    let started = Instant::now();
    state.catalog.downloads.reader = Some(Reader {
        input,
        attempt: player.playback_attempt,
        page,
        lyrics: Default::default(),
        clock: started,
        journal,
        completed: false,
        writing: None,
        last: started,
        paused: false,
        finished: false,
        failed: false,
        attached: false,
    });
    state.catalog.downloads.shown = false;
    state.catalog.downloads.notice = None;
    let disconnect = crate::remote::local_start(state);
    crate::domains::ui::playback_ui::origin::capture(state);
    let mut result =
        update_player(state, PlayerMessage::SetStreamSource(source));
    let reduce = if reduced {
        background::back(state, false).unwrap_or_default()
    } else {
        Task::none()
    };
    result.task = Task::batch([disconnect, result.task, reduce]);
    result
}

pub(super) fn observe(state: &mut State, message: &PlayerMessage) {
    if let Some(r) = state.catalog.downloads.reader.as_mut()
        && !r.finished
        && r.input.valid()
    {
        if !r.attached {
            r.attached = r
                .input
                .subtitles
                .apply(&mut state.domains.player.state, r.attempt);
        }
        playback::observe_decoder(
            &state.domains.player.state,
            message,
            r.attempt,
            r.clock,
            &mut r.journal,
            &mut r.completed,
        );
    }
}

pub(super) fn revoke(state: &mut State) -> Task<DomainMessage> {
    state.catalog.downloads.order = None;
    if state.catalog.downloads.reader.take().is_some() && plays(state) {
        let player = &mut state.domains.player.state;
        player.stop_native_playback();
        player.current_source = None;
        player.current_url = None;
        return update_player(state, PlayerMessage::NavigateBack).task;
    }
    Task::none()
}

pub(super) fn sync(state: &mut State) -> Task<DomainMessage> {
    let owns = plays(state);
    let party = crate::remote::party::active(state);
    let reduced = background::active(state);
    let device = &mut state.catalog.downloads;
    let Some(reader) = device.reader.as_mut() else {
        return Task::none();
    };
    if !reader.input.valid() || party {
        return revoke(state);
    }
    let player = &mut state.domains.player.state;
    if !owns || player.playback_attempt != reader.attempt {
        if owns && player.current_source.is_none() {
            player.untitled = None;
        }
        reader.finished = true;
    }
    let paused = player
        .playback_snapshot()
        .is_some_and(|s| s.state == PlaybackState::Paused);
    if !reader.finished
        && let Some(order) = device.order.as_mut()
    {
        order.reduced = reduced;
        if order.due(Instant::now()) && !paused {
            return update_player(state, PlayerMessage::Pause).task;
        }
    }
    let flush = paused && !reader.paused;
    reader.paused = paused;
    if reader.writing.is_some()
        || reader.failed
        || (!reader.finished
            && !flush
            && reader.last.elapsed() < Duration::from_secs(5))
    {
        return Task::none();
    }
    reader.last = Instant::now();
    let Some(sample) = reader.journal.local_sample() else {
        if reader.finished {
            return settled(state);
        }
        return Task::none();
    };
    let settle = reader.finished;
    if sample.finished && !settle {
        return Task::none();
    }
    let input = reader.input.clone();
    let operation = Uuid::new_v4();
    reader.writing = Some(operation);
    let stamp = device.stamp;
    Task::perform(
        async move {
            let saved = input.store.clone();
            access(&saved, move |s| {
                s.checkpoint_step(
                    &input.step,
                    &input.item.permit,
                    sample.source_ms,
                    sample.played_ms,
                    sample.finished,
                    settle,
                )
            })
            .await
            .is_some()
        },
        move |ok| event(stamp, Event::Written(operation, settle, ok)),
    )
}

pub(super) fn written(
    state: &mut State,
    operation: Uuid,
    settle: bool,
    ok: bool,
) -> Task<DomainMessage> {
    let device = &mut state.catalog.downloads;
    let Some(reader) = device
        .reader
        .as_mut()
        .filter(|p| p.writing == Some(operation))
    else {
        return Task::none();
    };
    reader.writing = None;
    if !ok {
        reader.failed = true;
        device.notice = Some(
            "Could not save position. Free space or reconnect, then retry.",
        );
        device.shown = true;
        return update_player(state, PlayerMessage::NavigateBack).task;
    }
    if !settle {
        return Task::none();
    }
    settled(state)
}

fn settled(state: &mut State) -> Task<DomainMessage> {
    let device = &mut state.catalog.downloads;
    let completed = device.reader.take().is_some_and(|r| r.completed);
    device.synced = None;
    // A confirmed replacement owns the next decoder. Finishing the saved
    // write must not advance this order or reopen the shelf over its target.
    if state.orders.replacing_output() {
        device.order = None;
        device.shown = false;
        return Task::none();
    }
    if let Some(step) = device.order.as_mut().and_then(|q| q.advance(completed))
    {
        return open(state, step);
    }
    device.order = None;
    device.shown = true;
    refresh(state)
}

pub(super) fn retry(state: &mut State) -> Task<DomainMessage> {
    if let Some(reader) = state.catalog.downloads.reader.as_mut() {
        reader.failed = false;
    }
    sync(state)
}

pub(super) fn failed(device: &Device) -> bool {
    device.reader.as_ref().is_some_and(|r| r.failed)
}
