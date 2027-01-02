//! Root transport for identified ordinary viewings. Decoder samples and their
//! immutable requests remain owned by playback; this adapter owns HTTP and
//! admission of a newly acknowledged delivery.
use crate::{
    common::messages::{
        ContentTaskAuthority, DomainMessage, DomainUpdateResult,
    },
    domains::{player::messages::PlayerMessage, ui::channels},
    state::State,
};
use ferrex_core::{
    domain::watch::*,
    player_prelude::{Media, MediaFile, MediaID, MovieLike, SeriesLike},
};
use ferrex_player_api::channels::{
    PersonalChannelApi, PersonalChannelCode, PersonalChannelError,
    PersonalDelivery, PersonalResult, PreparedPersonal, ViewingConfirmation,
};
use ferrex_player_playback::{
    channel_mode::IdentifiedPlaybackBinding, contract::BackendRequest,
};
use iced::Task;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;
mod catch_up;
pub(crate) mod cues;
pub mod finder;
pub(crate) mod finish;
pub use catch_up::CatchUp;
pub(crate) use catch_up::take_catch_up;
pub(crate) mod connected;
pub mod legacy;
pub(super) mod outage;
mod rejection;
mod shutdown;
pub use shutdown::prepare_shutdown;

#[derive(Debug, Clone)]
pub struct Start {
    pub media: MediaFile,
    pub attempt: u64,
    pub replay: bool,
    pub position: Option<f32>,
    pub duration: f64,
    pub backend: BackendRequest,
    pub start_paused: bool,
    pub(crate) catch_up: Option<Box<CatchUp>>,
    /// Admission includes the optional bookmark proof required for this start.
    pub(crate) _admitted: super::update::Admitted,
}

#[derive(Debug, Clone)]
pub enum Message {
    Finder(Box<finder::Event>),
    Cues(Box<cues::Event>),
    Finish(Box<finish::Event>),
    Legacy(legacy::Message),
    Start(Start),
    Observe(OrdinaryViewingObservationRequest),
    Observed(Uuid, PersonalResult<OrdinaryViewingReceipt>),
    Recover(OrdinaryViewingBinding),
    Ready(Uuid, PersonalResult<Option<(Uuid, u64)>>),
    Began(
        Uuid,
        PersonalResult<(OrdinaryViewingBinding, Option<ViewingConfirmation>)>,
    ),
    Watch(
        Uuid,
        Result<ferrex_core::player_prelude::UserWatchState, ()>,
    ),
    Retry,
    /// The pause is over after which a request without a decision repeats.
    Again(Uuid),
    /// Read the watch cache again after its read failed (D12).
    RefreshWatch,
    /// Reload local progress after a write that already refreshed the lists.
    ReadAfterInvalidation,
    /// Clear the item's saved progress, then read the watch cache again (D11).
    ClearProgress(ferrex_model::MediaID),
    /// Mark every episode of the series watched or unwatched (D11), then read
    /// the watch cache again.
    MarkSeries(ferrex_model::SeriesID, bool),
    /// The series write finished.
    MarkedSeries(ferrex_model::SeriesID, bool, Result<(), String>),
}

/// A series watch write (D11): in flight, or failed and retryable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SeriesWrite {
    pub(crate) series: ferrex_model::SeriesID,
    pub(crate) watched: bool,
    pub(crate) failed: bool,
}

#[derive(Debug, Clone)]
struct Scope {
    content: ContentTaskAuthority,
    auth: usize,
}
impl Scope {
    fn capture(state: &State) -> Option<Self> {
        let content = ContentTaskAuthority::capture(state)?;
        (state.domains.auth.state.is_authenticated && content.is_current(state))
            .then(|| Self {
                content,
                auth: std::sync::Arc::as_ptr(
                    &state.domains.auth.state.auth_service,
                ) as *const () as usize,
            })
    }
    fn is_current(&self, state: &State) -> bool {
        state.domains.auth.state.is_authenticated
            && self.content.is_current(state)
            && self.auth
                == std::sync::Arc::as_ptr(
                    &state.domains.auth.state.auth_service,
                ) as *const () as usize
    }
}

#[derive(Debug, Clone)]
struct Fence {
    scope: Scope,
    attempt: u64,
    focus: u64,
}
impl Fence {
    fn capture(state: &State) -> Option<Self> {
        Some(Self {
            scope: Scope::capture(state)?,
            attempt: state.domains.player.state.playback_attempt,
            focus: state.focus.input_generation(),
        })
    }
    fn is_current(&self, state: &State) -> bool {
        self.scope.is_current(state)
            && self.attempt == state.domains.player.state.playback_attempt
            && self.focus == state.focus.input_generation()
    }
}

#[derive(Debug, Clone)]
struct Begin {
    request: BeginOrdinaryViewingRequest,
    channel_occurrence: Option<Uuid>,
    require_identified: bool,
    start: Start,
    fence: Fence,
    api: PersonalChannelApi,
    device: Option<Uuid>,
    item_revision: Option<u64>,
    prepared: Option<PreparedPersonal<OrdinaryViewingBinding>>,
    sending: bool,
    /// The last attempt failed. Only Retry or the end of a pause repeats it.
    held: bool,
    deliver: bool,
    previous: Option<OrdinaryViewingBinding>,
}
#[derive(Debug, Clone)]
struct Write {
    request: OrdinaryViewingObservationRequest,
    prepared: PreparedPersonal<OrdinaryViewingReceipt>,
    api: PersonalChannelApi,
    sending: bool,
}
#[derive(Debug, Clone)]
enum Deferred {
    Personal {
        authority: channels::authoring::personal::model::Authority,
        id: Uuid,
        intent: channels::authoring::personal::PlaybackIntent,
        receiver: bool,
    },
    Finite(
        ferrex_core::api::types::channels::ChannelCommand,
        Option<Uuid>,
    ),
}
#[derive(Debug, Clone, Copy)]
struct WatchRead {
    id: Uuid,
    revision: u64,
    projections: Projections,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Projections {
    AlreadyInvalidated,
    RefreshOnSuccess,
}

#[derive(Debug, Default)]
pub(crate) struct Controller {
    cues: cues::Controller,
    finish: finish::Controller,
    finder: Option<Box<finder::Picker>>,
    restore: Option<finder::Restore>,
    catch_up: Option<Box<CatchUp>>,
    scope: Option<Scope>,
    api: Option<PersonalChannelApi>,
    begin: Option<Begin>,
    writes: HashMap<Uuid, Write>,
    deferred: Option<(Fence, Deferred)>,
    watch_read: Option<WatchRead>,
    watch_revision: u64,
    /// The series watch write, while in flight or after it failed (D11).
    pub(crate) series_write: Option<SeriesWrite>,
    identified_media: HashSet<ferrex_model::MediaID>,
    // Immutable delivery issuance, separate from advancing watch-row revisions.
    connected_issued: Option<OrdinaryViewingBinding>,
    pub(crate) connected:
        Option<crate::companion_receiver_root::normal::Boundary>,
    pub(crate) connected_eof:
        Option<crate::companion_receiver_root::normal::DeferredEof>,
    legacy: legacy::Registry,
    // A private working order retains its own place. This attempt must
    // produce neither a library viewing nor compatibility checkpoints.
    independent_attempt: Option<u64>,
    outage: Option<outage::Outage>,
    pub error: Option<PersonalChannelError>,
}
impl Controller {
    pub(crate) fn catch_up_pending(&self) -> bool {
        self.catch_up.is_some()
    }

    /// A different kind of player must not reset this attempt while the
    /// ordinary ticket is pending or waiting for its previous delivery.
    pub(crate) fn starting(&self) -> bool {
        self.begin.is_some() || self.deferred.is_some()
    }

    /// A queue can wait for the existing viewing transaction. Retrying
    /// must reuse this command even after a timeout on the network.
    pub(super) fn queued_begin(
        &self,
        attempt: u64,
        media: ferrex_model::MediaID,
    ) -> Option<Uuid> {
        let b = self.begin.as_ref()?;
        (b.deliver
            && b.previous.is_none()
            && b.start.attempt == attempt
            && b.request.media_id == media)
            .then_some(b.request.command_id)
    }

    pub fn retry_available(&self) -> bool {
        self.error.is_some()
            && (self.begin.is_some() || !self.writes.is_empty())
    }

    /// The server did not answer, and is asked again.
    pub(crate) fn server_away(&self) -> bool {
        self.outage.is_some()
    }
}
/// What is on screen waits for the server to admit it.
pub(super) fn awaited(state: &State) -> bool {
    let ctl = &state.ordinary_playback;
    let wanted = |fence: &Fence| fence.is_current(state);
    ctl.begin
        .as_ref()
        .is_some_and(|begin| begin.deliver && wanted(&begin.fence))
        || ctl
            .deferred
            .as_ref()
            .is_some_and(|(fence, _)| wanted(fence))
}
/// Cancel the ordinary request before replacement or Stop. Existing attempt checks
/// reject asynchronous completions; outgoing progress writes remain owned here.
pub(crate) fn cancel_pending(state: &mut State) {
    state.ordinary_playback.catch_up = None;
    state.ordinary_playback.restore = None;
    state.ordinary_playback.begin = None;
    state.ordinary_playback.deferred = None;
    state.ordinary_playback.watch_read = None;
    // A cancelled start no longer has a Retry target. Keep a failed
    // observation or connected delivery in place for its original writer.
    if state.ordinary_playback.writes.is_empty()
        && state.ordinary_playback.connected.is_none()
        && state.ordinary_playback.connected_eof.is_none()
        && !pending_samples(state)
    {
        state.ordinary_playback.error = None;
    }
}

fn message(value: Message) -> DomainMessage {
    DomainMessage::Ui(super::PlaybackMessage::Ordinary(value).into())
}
fn invalid(delivery: PersonalDelivery) -> PersonalChannelError {
    PersonalChannelError::protocol(delivery)
}
fn result(task: Task<DomainMessage>) -> DomainUpdateResult {
    DomainUpdateResult::task(task)
}
fn failed(
    state: &mut State,
    error: PersonalChannelError,
) -> Task<DomainMessage> {
    if outage::undecided(&error) {
        return outage::wait(state, error, false);
    }
    state.ordinary_playback.error = Some(error);
    Task::none()
}
/// The connection is back, so nothing has to sit out its pause.
pub(crate) fn server_answers(state: &mut State) -> Task<DomainMessage> {
    hurry(state)
}
/// Somebody waits for the next playback. Ask a server that did not answer
/// now, instead of after the current pause.
fn hurry(state: &mut State) -> Task<DomainMessage> {
    if state.ordinary_playback.server_away() {
        outage::resend(state)
    } else {
        drain(state)
    }
}
fn active(state: &State) -> bool {
    matches!(
        state.domains.player.state.identified_playback,
        Some(IdentifiedPlaybackBinding::Ordinary(_))
    )
}
fn pending_samples(state: &State) -> bool {
    state
        .domains
        .player
        .state
        .ordinary_observations
        .values()
        .any(|queue| queue.pending().is_some())
}
pub(super) fn update_player(
    state: &mut State,
    value: PlayerMessage,
) -> Task<DomainMessage> {
    let update = crate::domains::player::update::update_player(state, value);
    let mut tasks = vec![update.task];
    for event in update.events {
        tasks.push(crate::common::messages::cross_domain::handle_event(
            state, event,
        ));
    }
    Task::batch(tasks)
}

/// Pending requests have an account/content scope, independent of the channel
/// delivery epoch. A mode switch must not discard an outgoing ordinary sample.
pub(crate) fn synchronize(state: &mut State) -> Task<DomainMessage> {
    catch_up::synchronize(state);
    finder::synchronize(state);
    if state
        .ordinary_playback
        .scope
        .as_ref()
        .is_some_and(|scope| !scope.is_current(state))
    {
        state.ordinary_playback = Controller::default();
        if active(state) {
            ferrex_player_playback::video::close_video(
                &mut state.domains.player.state,
            );
            state.domains.player.state.reset();
        }
        state.domains.player.state.ordinary_observations.clear();
        state
            .domains
            .player
            .state
            .accepted_ordinary_deliveries
            .clear();
        return Task::none();
    }
    outage::settle(&mut state.ordinary_playback);
    // Discover queued outgoing samples even when their original task was
    // cancelled by scene navigation. Refused writes are retried only
    // explicitly, and those without an answer after a pause.
    let samples: Vec<_> = state
        .domains
        .player
        .state
        .ordinary_observations
        .values()
        .filter_map(|queue| queue.pending().cloned())
        .collect();
    let mut tasks = Vec::new();
    for request in samples {
        if !state
            .ordinary_playback
            .writes
            .contains_key(&request.binding.delivery_id)
        {
            tasks.push(observe(state, request));
        }
    }
    tasks.push(drain(state));
    tasks.push(cues::synchronize(state));
    Task::batch(tasks)
}

fn capture_api(state: &mut State) -> PersonalResult<PersonalChannelApi> {
    if let Some(api) = &state.ordinary_playback.api {
        api.check_current()?;
        return Ok(api.clone());
    }
    let scope = Scope::capture(state)
        .ok_or_else(|| invalid(PersonalDelivery::NotDispatched))?;
    let api = state.api_service.personal_channel_api()?;
    state.ordinary_playback.scope = Some(scope);
    state.ordinary_playback.api = Some(api.clone());
    Ok(api)
}

fn install(
    state: &mut State,
    mut start: Start,
    binding: Option<OrdinaryViewingBinding>,
    confirmation: Option<ViewingConfirmation>,
) -> Task<DomainMessage> {
    start.position = start._admitted.position(start.position, confirmation);
    if let Some(request) = &start.catch_up
        && !request.accepts(state, &start)
    {
        return Task::none();
    }
    state.domains.player.state.start_paused = start.start_paused;
    state.domains.player.state.backend_request = start.backend;
    state.domains.player.state.last_valid_position =
        start.position.unwrap_or(0.0) as f64;
    state.domains.player.state.last_valid_duration = start.duration;
    state.domains.media.state.pending_resume_position = start.position;
    state.domains.player.state.pending_resume_position = start.position;
    let media_id = start.media.media_id;
    let file = start.media.id;
    let task = update_player(
        state,
        if let Some(binding) = binding {
            PlayerMessage::PlayIdentifiedOrdinary {
                binding,
                media: start.media,
            }
        } else {
            PlayerMessage::ContinueMediaIfCurrent {
                media: start.media,
                media_id,
                attempt: start.attempt,
            }
        },
    );
    crate::remote::party::advance_admission(
        state,
        start.attempt,
        media_id,
        file,
    );
    // The decoder gets its own attempt when the ordinary start is installed.
    // Bind only after that transition, never to an earlier lookup attempt.
    state.orders.installed(
        start.attempt,
        media_id,
        file,
        state.domains.player.state.playback_attempt,
    );
    finder::advance_admission(state, start.attempt, media_id, file, true);
    catch_up::installed(state, start.catch_up);
    task
}
pub(crate) fn catalog_title(state: &State, id: MediaID) -> Option<String> {
    let repo = &state.domains.ui.state.repo_accessor;
    match repo.get(&id).ok()? {
        Media::Movie(movie) => {
            (!movie.title().trim().is_empty()).then(|| movie.title().to_owned())
        }
        Media::Episode(episode) => {
            let context = format!(
                "S{:02} E{:02}",
                episode.season_number.value(),
                episode.episode_number.value()
            );
            let name = episode.details.name.trim();
            let episode_label = if name.is_empty() {
                context
            } else {
                format!("{context} · {name}")
            };
            Some(match repo.get(&MediaID::Series(episode.series_id)).ok() {
                Some(Media::Series(series))
                    if !series.title().trim().is_empty() =>
                {
                    format!("{} · {episode_label}", series.title)
                }
                _ => episode_label,
            })
        }
        _ => None,
    }
}

fn start(
    state: &mut State,
    mut start: Start,
    recovery: Option<Uuid>,
) -> Task<DomainMessage> {
    if !state.is_authenticated
        || start.attempt != state.domains.player.state.playback_attempt
        || start
            .catch_up
            .as_ref()
            .is_some_and(|r| !r.accepts(state, &start))
    {
        return Task::none();
    }
    if state.ordinary_playback.begin.is_some()
        || state.ordinary_playback.deferred.is_some()
    {
        return failed(state, invalid(PersonalDelivery::NotDispatched));
    }
    let mut tasks = Vec::new();
    if recovery.is_none() && active(state) {
        // Capture the real final engine sample synchronously before replacement.
        tasks.push(update_player(state, PlayerMessage::ResetAfterStop));
        crate::remote::party::advance_admission(
            state,
            start.attempt,
            start.media.media_id,
            start.media.id,
        );
        finder::advance_admission(
            state,
            start.attempt,
            start.media.media_id,
            start.media.id,
            false,
        );
        start.attempt = state.domains.player.state.playback_attempt;
    }
    let Some(fence) = Fence::capture(state) else {
        return Task::batch(tasks);
    };
    // A channel's library policy is bound to the identified delivery at
    // Begin. Legacy progress writes would bypass it, also in TV mode.
    let channel_occurrence = crate::remote::party::channel_occurrence(state);
    let require_identified = recovery.is_some() || channel_occurrence.is_some();
    if !require_identified
        && state.orders.independent_video(start.media.media_id)
    {
        tasks.push(install(state, start, None, None));
        state.ordinary_playback.independent_attempt =
            Some(state.domains.player.state.playback_attempt);
        return Task::batch(tasks);
    }
    let api = match capture_api(state) {
        Ok(api) => api,
        Err(error)
            if !require_identified
                && error.code == PersonalChannelCode::Unsupported
                && !pending_samples(state) =>
        {
            tasks.push(install(state, start, None, None));
            return Task::batch(tasks);
        }
        Err(error) => {
            tasks.push(failed(state, error));
            return Task::batch(tasks);
        }
    };
    let previous = if recovery.is_some() {
        match &state.domains.player.state.identified_playback {
            Some(IdentifiedPlaybackBinding::Ordinary(binding)) => {
                Some(binding.clone())
            }
            _ => {
                return failed(state, invalid(PersonalDelivery::NotDispatched));
            }
        }
    } else {
        None
    };
    state.ordinary_playback.begin = Some(Begin {
        require_identified,
        channel_occurrence,
        request: BeginOrdinaryViewingRequest {
            intent: if start.replay {
                OrdinaryViewingStartIntent::ReplayFromBeginning
            } else {
                OrdinaryViewingStartIntent::Resume
            },
            command_id: Uuid::new_v4(),
            media_id: start.media.media_id,
            resume_viewing_id: recovery,
        },
        start,
        fence,
        api,
        device: None,
        item_revision: None,
        prepared: None,
        sending: false,
        held: false,
        deliver: true,
        previous,
    });
    tasks.push(hurry(state));
    Task::batch(tasks)
}

fn known_legacy_account(error: &PersonalChannelError) -> bool {
    error.delivery == PersonalDelivery::ReadOnly
        && (error.code == PersonalChannelCode::Unsupported
            || matches!(&error.code, PersonalChannelCode::OtherServer(code)
                if code == "watch_state_initialization_required"))
}
fn drain(state: &mut State) -> Task<DomainMessage> {
    if pending_samples(state) || !state.ordinary_playback.writes.is_empty() {
        return Task::none();
    }
    if state.ordinary_playback.begin.is_none() {
        let Some((fence, next)) = state.ordinary_playback.deferred.take()
        else {
            return Task::none();
        };
        if !fence.is_current(state) {
            match &next {
                Deferred::Personal { id, .. } => {
                    channels::personal_playback::retire_home_operation(
                        state, *id,
                    )
                }
                Deferred::Finite(command, _) => {
                    channels::retire_home_transition(state, command)
                }
            }
            return Task::none();
        }
        return match next {
            Deferred::Personal {
                authority,
                id,
                intent,
                receiver,
            } => channels::personal_playback::control_with_origin(
                state, authority, id, intent, receiver,
            ),
            Deferred::Finite(command, id) => Task::done(DomainMessage::Ui(
                id.map_or_else(
                    || channels::ChannelsMessage::Command(command.clone()),
                    |id| {
                        channels::ChannelsMessage::CommandWithId(
                            id,
                            command.clone(),
                        )
                    },
                )
                .into(),
            )),
        };
    }
    let begin = state.ordinary_playback.begin.as_mut().unwrap();
    if begin.sending || begin.held {
        return Task::none();
    }
    let id = begin.request.command_id;
    let api = begin.api.clone();
    begin.sending = true;
    if let Some(prepared) = begin.prepared.clone() {
        return Task::perform(
            async move { api.execute_viewing(&prepared).await },
            move |value| message(Message::Began(id, value)),
        );
    }
    let media_id = begin.request.media_id;
    let tenfoot = state.interface_mode.is_tenfoot();
    let require_identified = begin.require_identified;
    let auth = state.domains.auth.state.auth_service.clone();
    Task::perform(
        async move {
            // Both implementation support and this account's ready global-watch
            // projection are required. Capability alone never enables fresh writes.
            if tenfoot && !require_identified {
                return Ok(None);
            }
            let capabilities = match api.capabilities().await {
                Err(error)
                    if !require_identified
                        && (known_legacy_account(&error)
                            || error.delivery
                                == PersonalDelivery::ReadOnly
                                && matches!(error.status, Some(404 | 501))) =>
                {
                    return Ok(None);
                }
                value => value?,
            };
            if capabilities
                .personal_channels
                .is_none_or(|c| !c.identified_ordinary_viewings
                    || c.version != ferrex_core::api::types::channels::PERSONAL_CHANNELS_VERSION)
            {
                return if require_identified {
                    Err(PersonalChannelError::unsupported())
                } else {
                    Ok(None)
                };
            }
            let global = match api.global_watch(vec![media_id]).await {
                Err(error)
                    if !require_identified && known_legacy_account(&error) =>
                {
                    return Ok(None);
                }
                value => value?,
            };
            if global.version != GLOBAL_WATCH_VERSION
                || global.items.len() != 1
                || global.items[0].media_id != media_id
                || !global.items[0].canonical_media_key.is_valid()
            {
                return Err(invalid(PersonalDelivery::ReadOnly));
            }
            let device = auth
                .current_device_id()
                .await
                .map_err(|_| invalid(PersonalDelivery::ReadOnly))?;
            api.check_current()?;
            if device.is_nil() {
                return Err(invalid(PersonalDelivery::ReadOnly));
            }
            Ok(Some((device, global.items[0].revision)))
        },
        move |value| message(Message::Ready(id, value)),
    )
}

fn observe(
    state: &mut State,
    request: OrdinaryViewingObservationRequest,
) -> Task<DomainMessage> {
    if state
        .domains
        .player
        .state
        .ordinary_observations
        .get(&request.binding.delivery_id)
        .and_then(|queue| queue.pending())
        != Some(&request)
    {
        return Task::none();
    }
    if connected::holds(state, &request) {
        return Task::none();
    }
    let delivery = request.binding.delivery_id;
    if state.ordinary_playback.writes.contains_key(&delivery) {
        return Task::none();
    }
    if state.ordinary_playback.writes.values().any(|write| {
        write.request.binding.viewing_id == request.binding.viewing_id
    }) {
        return Task::none();
    }
    let api = match capture_api(state) {
        Ok(api) => api,
        Err(error) => return failed(state, error),
    };
    let prepared = match api.prepare_ordinary_observation(&request) {
        Ok(value) => value,
        Err(error) => return failed(state, error),
    };
    state.ordinary_playback.writes.insert(
        delivery,
        Write {
            request,
            prepared,
            api,
            sending: false,
        },
    );
    submit_sample(state, delivery)
}
fn submit_sample(state: &mut State, delivery: Uuid) -> Task<DomainMessage> {
    let boundary_owned = state
        .ordinary_playback
        .writes
        .get(&delivery)
        .is_some_and(|write| connected::holds(state, &write.request));
    if boundary_owned {
        return connected::submit(state);
    }
    let Some(write) = state.ordinary_playback.writes.get_mut(&delivery) else {
        return Task::none();
    };
    if write.sending {
        return Task::none();
    }
    write.sending = true;
    let api = write.api.clone();
    let prepared = write.prepared.clone();
    Task::perform(async move { api.execute(&prepared).await }, move |value| {
        message(Message::Observed(delivery, value))
    })
}

pub(crate) fn update(state: &mut State, value: Message) -> DomainUpdateResult {
    let housekeeping = synchronize(state);
    let task = match value {
        Message::Cues(event) => cues::update(state, *event),
        Message::Finish(event) => finish::update(state, *event),
        Message::Finder(event) => {
            let mut outcome = finder::update(state, *event);
            outcome.task = Task::batch([housekeeping, outcome.task]);
            return outcome;
        }
        Message::Legacy(value) => {
            let mut update = legacy::update(state, value);
            update.task = Task::batch([housekeeping, update.task]);
            return update;
        }
        Message::Start(value) => start(state, value, None),
        Message::Observe(request) => observe(state, request),
        Message::Recover(binding) => {
            if state.domains.player.state.identified_playback
                != Some(IdentifiedPlaybackBinding::Ordinary(binding.clone()))
            {
                return result(housekeeping);
            }
            // A rejected observation can arrive before this queued recovery.
            // A retired delivery may never be used to open a new decoder.
            if !state
                .domains
                .player
                .state
                .ordinary_observations
                .contains_key(&binding.delivery_id)
            {
                return result(Task::batch([
                    housekeeping,
                    rejection::abandon_recovery(state),
                ]));
            }
            let Some(media) = state.domains.player.state.current_media.clone()
            else {
                return result(housekeeping);
            };
            let player = &state.domains.player.state;
            let recovered = Start {
                media,
                attempt: player.playback_attempt,
                replay: false,
                position: player
                    .pending_resume_position
                    .or(Some(player.last_valid_position as f32)),
                duration: player.last_valid_duration,
                backend: player.backend_request,
                start_paused: player.start_paused,
                catch_up: None,
                _admitted: super::update::Admitted::recovered(),
            };
            start(state, recovered, Some(binding.viewing_id))
        }
        Message::Ready(id, value) => {
            if state
                .ordinary_playback
                .begin
                .as_ref()
                .is_none_or(|b| b.request.command_id != id)
            {
                return result(housekeeping);
            }
            let mut begin = state.ordinary_playback.begin.take().unwrap();
            begin.sending = false;
            if !begin.fence.is_current(state) || !begin.deliver {
                return result(Task::batch([housekeeping, drain(state)]));
            }
            let others = if value.is_ok() {
                state.ordinary_playback.error = None;
                outage::answered(state)
            } else {
                Task::none()
            };
            // Preflight has no uncertain mutation to recover. A new Play
            // must re-check the audience and current title.
            if let Some(id) = begin.channel_occurrence
                && !matches!(&value, Ok(Some(_)))
            {
                return result(Task::batch([
                    housekeeping,
                    others,
                    crate::remote::party::channel_launch_failed(state, id),
                ]));
            }
            let task = match value {
                Ok(None) => install(state, begin.start, None, None),
                Ok(Some((device, revision))) => {
                    begin.device = Some(device);
                    let prepared = if begin.channel_occurrence.is_none()
                        && cues::can_bind_file(
                            state,
                            begin.start.media.media_id,
                        ) {
                        begin.item_revision = Some(revision);
                        begin.api.prepare_file_viewing(
                            &begin.request,
                            begin.start.media.id,
                            begin.start._admitted.resume_ms(),
                        )
                    } else {
                        begin.api.prepare_viewing(
                            &begin.request,
                            begin.channel_occurrence,
                        )
                    };
                    match prepared {
                        Ok(prepared) => {
                            begin.prepared = Some(prepared);
                            state.ordinary_playback.begin = Some(begin);
                            drain(state)
                        }
                        Err(error) => {
                            begin.held = true;
                            state.ordinary_playback.begin = Some(begin);
                            failed(state, error)
                        }
                    }
                }
                Err(error) => {
                    begin.held = true;
                    state.ordinary_playback.begin = Some(begin);
                    failed(state, error)
                }
            };
            Task::batch([others, task])
        }
        Message::Began(id, value) => {
            if state
                .ordinary_playback
                .begin
                .as_ref()
                .is_none_or(|b| b.request.command_id != id)
            {
                return result(housekeeping);
            }
            let mut begin = state.ordinary_playback.begin.take().unwrap();
            begin.sending = false;
            match value {
                Ok((binding, confirmation))
                    if valid_binding(&begin, &binding) =>
                {
                    state.ordinary_playback.error = None;
                    let others = outage::answered(state);
                    retain_identified_item(state, binding.media_id);
                    let task = if begin.deliver && begin.fence.is_current(state)
                    {
                        state.ordinary_playback.connected_issued =
                            Some(binding.clone());
                        let confirmation = confirmation.unwrap_or_default();
                        if let Some(revision) = begin.item_revision {
                            finish::opened(
                                state,
                                &binding,
                                confirmation.item_revision.unwrap_or(revision),
                                confirmation.completion_recorded,
                            );
                        }
                        install(
                            state,
                            begin.start,
                            Some(binding),
                            Some(confirmation),
                        )
                    } else {
                        drain(state)
                    };
                    Task::batch([others, task])
                }
                value => {
                    let error = value.err().unwrap_or_else(|| {
                        invalid(PersonalDelivery::Uncertain)
                    });
                    if let Some(id) = begin.channel_occurrence
                        && error.delivery == PersonalDelivery::Rejected
                    {
                        return result(Task::batch([
                            housekeeping,
                            crate::remote::party::channel_launch_failed(
                                state, id,
                            ),
                        ]));
                    }
                    if rejection::terminal(&error, rejection::Stage::Begin) {
                        let others = outage::answered(state);
                        let task = rejection::begin(state, begin, error);
                        Task::batch([others, task])
                    } else {
                        begin.held = true;
                        state.ordinary_playback.begin = Some(begin);
                        failed(state, error)
                    }
                }
            }
        }
        Message::Observed(delivery, value) => {
            let Some(mut write) =
                state.ordinary_playback.writes.remove(&delivery)
            else {
                return result(housekeeping);
            };
            write.sending = false;
            let accepted = value.as_ref().ok().is_some_and(|receipt| {
                state
                    .domains
                    .player
                    .state
                    .ordinary_observations
                    .get(&delivery)
                    .cloned()
                    .is_some_and(|mut queue| {
                        queue.acknowledge(&write.request, receipt)
                    })
            });
            if accepted {
                let others = outage::answered(state);
                if state.ordinary_playback.writes.values().all(|w| w.sending) {
                    state.ordinary_playback.error = None;
                }
                let receipt = value.unwrap();
                let finish = finish::observed(state, &write.request, &receipt);
                state.ordinary_playback.watch_revision = state
                    .ordinary_playback
                    .watch_revision
                    .max(receipt.ordinary_watch_revision);
                let task = update_player(
                    state,
                    PlayerMessage::OrdinaryViewingAcknowledged {
                        request: write.request,
                        receipt,
                    },
                );
                // Refresh projections without treating global facts as ordinary
                // resume data. The existing media loader fetches its own state.
                crate::domains::ui::library_ui::all_libraries::invalidate(
                    state,
                );
                let refresh = channels::personal_root::invalidate(state);
                let watch =
                    refresh_watch(state, Projections::AlreadyInvalidated);
                let next = drain(state);
                Task::batch([others, task, refresh, watch, finish, next])
            } else {
                let error = value
                    .err()
                    .unwrap_or_else(|| invalid(PersonalDelivery::Uncertain));
                if rejection::terminal(&error, rejection::Stage::Observation) {
                    let others = outage::answered(state);
                    let task =
                        rejection::observation(state, &write.request.binding);
                    Task::batch([others, task])
                } else {
                    state.ordinary_playback.writes.insert(delivery, write);
                    failed(state, error)
                }
            }
        }
        Message::Retry => {
            if let Some(b) = state.ordinary_playback.connected.as_mut() {
                b.submit = true;
            }
            state.ordinary_playback.error = None;
            outage::resend(state)
        }
        Message::Again(pause) => outage::again(state, pause),
        Message::RefreshWatch => refresh_projection(state),
        Message::ReadAfterInvalidation => read_after_invalidation(state),
        Message::ClearProgress(media) => clear_progress(state, media),
        Message::MarkSeries(series, watched) => {
            mark_series(state, series, watched)
        }
        Message::MarkedSeries(series, watched, outcome) => {
            let write = &mut state.ordinary_playback.series_write;
            if *write
                != Some(SeriesWrite {
                    series,
                    watched,
                    failed: false,
                })
            {
                return result(housekeeping);
            }
            *write = outcome.is_err().then_some(SeriesWrite {
                series,
                watched,
                failed: true,
            });
            refresh_projection(state)
        }
        Message::Watch(id, value) => {
            let Some(read) = state.ordinary_playback.watch_read else {
                return result(housekeeping);
            };
            if read.id != id {
                return result(housekeeping);
            }
            state.ordinary_playback.watch_read = None;
            state.domains.ui.state.watch_status_unavailable = value.is_err()
                && state.domains.media.state.user_watch_state.is_none();
            if let Ok(watch) = value {
                state.domains.media.state.user_watch_state = Some(watch);
                // The acknowledged server write already dirtied Home and the
                // indices. Installing its local progress copy is not a second
                // change. A standalone refresh can still reveal other writes.
                if read.projections == Projections::RefreshOnSuccess {
                    crate::domains::ui::library_ui::all_libraries::invalidate(
                        state,
                    );
                }
            }
            if read.revision < state.ordinary_playback.watch_revision {
                refresh_watch(state, Projections::AlreadyInvalidated)
            } else {
                Task::none()
            }
        }
    };
    result(Task::batch([housekeeping, task]))
}
fn refresh_watch(
    state: &mut State,
    projections: Projections,
) -> Task<DomainMessage> {
    if state.ordinary_playback.watch_read.is_some() {
        return Task::none();
    }
    let Some(lineage) = state.ordinary_playback.api.clone() else {
        return Task::none();
    };
    let api = state.api_service.clone();
    let id = Uuid::new_v4();
    state.ordinary_playback.watch_read = Some(WatchRead {
        id,
        revision: state.ordinary_playback.watch_revision,
        projections,
    });
    Task::perform(
        async move {
            lineage.check_current().map_err(|_| ())?;
            let watch = api.get_watch_state().await.map_err(|_| ())?;
            lineage.check_current().map_err(|_| ())?;
            Ok(watch)
        },
        move |watch| message(Message::Watch(id, watch)),
    )
}
/// D11's Clear progress: one delete under the current lineage, then the
/// watch cache is read again whatever the outcome, so the page shows what the
/// server holds. A write from an older lineage is never sent.
fn clear_progress(
    state: &mut State,
    media: ferrex_model::MediaID,
) -> Task<DomainMessage> {
    let Ok(lineage) = capture_api(state) else {
        return Task::none();
    };
    let api = state.api_service.clone();
    let id = *media.as_uuid();
    Task::perform(
        async move {
            if lineage.check_current().is_ok() {
                let _ = api.clear_progress(id).await;
            }
        },
        |()| message(Message::RefreshWatch),
    )
}

/// D11's series watch toggle: one write to the server's series route under
/// the current lineage, then the watch cache is read again. One write at a
/// time; a write from an older lineage is never sent.
fn mark_series(
    state: &mut State,
    series: ferrex_model::SeriesID,
    watched: bool,
) -> Task<DomainMessage> {
    if state
        .ordinary_playback
        .series_write
        .is_some_and(|write| !write.failed)
    {
        return Task::none();
    }
    let Ok(lineage) = capture_api(state) else {
        return Task::none();
    };
    let Ok(tmdb) = state
        .domains
        .ui
        .state
        .repo_accessor
        .get_series_yoke(&ferrex_model::MediaID::Series(series))
        .map(|yoke| yoke.get().tmdb_id.to_native())
    else {
        return Task::none();
    };
    state.ordinary_playback.series_write = Some(SeriesWrite {
        series,
        watched,
        failed: false,
    });
    let api = state.api_service.clone();
    Task::perform(
        async move {
            lineage
                .check_current()
                .map_err(|_| "The session changed.".to_string())?;
            api.mark_series_watched(tmdb, watched)
                .await
                .map_err(|e| e.to_string())
        },
        move |outcome| message(Message::MarkedSeries(series, watched, outcome)),
    )
}

fn refresh_projection(state: &mut State) -> Task<DomainMessage> {
    restart_watch(state, Projections::RefreshOnSuccess)
}

/// A manual write or a reconnect refreshed the server-owned projections.
/// Bring local progress up to date without scheduling the same reads again.
pub(crate) fn read_after_invalidation(
    state: &mut State,
) -> Task<DomainMessage> {
    restart_watch(state, Projections::AlreadyInvalidated)
}

fn restart_watch(
    state: &mut State,
    projections: Projections,
) -> Task<DomainMessage> {
    if capture_api(state).is_err() {
        return Task::none();
    }
    // A later manual receipt invalidates any older ordinary readback.
    state.ordinary_playback.watch_read = None;
    refresh_watch(state, projections)
}
fn valid_ledger_range(binding: &OrdinaryViewingBinding) -> bool {
    binding.revision > 0
        && binding.revision <= i64::MAX as u64
        && binding.server_generation > 0
        && binding.server_generation <= i64::MAX as u64
}
fn valid_binding(begin: &Begin, binding: &OrdinaryViewingBinding) -> bool {
    binding.version == 1
        && binding.media_id == begin.request.media_id
        && binding.canonical_media_key.is_valid()
        && Some(binding.device_id) == begin.device
        && !binding.viewing_id.is_nil()
        && !binding.delivery_id.is_nil()
        && valid_ledger_range(binding)
        && binding.progress_policy == ChannelProgressPolicy::Ordinary
        && begin
            .request
            .resume_viewing_id
            .is_none_or(|id| id == binding.viewing_id)
        && begin.previous.as_ref().is_none_or(|old| {
            binding.delivery_id != old.delivery_id
                && binding.server_generation > old.server_generation
                && binding.revision > old.revision
                && binding.canonical_media_key == old.canonical_media_key
        })
}

pub(crate) enum TransitionAdmission {
    Continue,
    Deferred(Task<DomainMessage>),
    Refused(Option<Task<DomainMessage>>),
}
impl TransitionAdmission {
    fn legacy(self) -> Option<Task<DomainMessage>> {
        match self {
            Self::Continue => None,
            Self::Deferred(work) => Some(work),
            Self::Refused(work) => work,
        }
    }
}
fn stage_admitted(state: &mut State, next: Deferred) -> TransitionAdmission {
    if !active(state)
        && !pending_samples(state)
        && state.ordinary_playback.begin.is_none()
    {
        return TransitionAdmission::Continue;
    }
    if state.ordinary_playback.deferred.is_some() {
        return TransitionAdmission::Refused(Some(Task::none()));
    }
    let mut tasks = Vec::new();
    if active(state) {
        tasks.push(update_player(state, PlayerMessage::ResetAfterStop));
    }
    if state
        .ordinary_playback
        .begin
        .as_ref()
        .is_some_and(|b| b.prepared.is_none())
    {
        // Only observational readiness work exists; no Begin mutation was
        // prepared or dispatched. Its delayed callback cannot start playback.
        state.ordinary_playback.begin = None;
        state.ordinary_playback.error = None;
    } else if let Some(begin) = &mut state.ordinary_playback.begin {
        begin.deliver = false;
    }
    let Some(fence) = Fence::capture(state) else {
        return TransitionAdmission::Refused(None);
    };
    state.ordinary_playback.deferred = Some((fence, next));
    tasks.push(hurry(state));
    TransitionAdmission::Deferred(Task::batch(tasks))
}
pub(crate) fn before_personal(
    state: &mut State,
    authority: channels::authoring::personal::model::Authority,
    id: Uuid,
    intent: channels::authoring::personal::PlaybackIntent,
) -> Option<Task<DomainMessage>> {
    before_personal_with_origin(state, authority, id, intent, false)
}
pub(crate) fn before_personal_with_origin(
    state: &mut State,
    authority: channels::authoring::personal::model::Authority,
    id: Uuid,
    intent: channels::authoring::personal::PlaybackIntent,
    receiver: bool,
) -> Option<Task<DomainMessage>> {
    stage_admitted(
        state,
        Deferred::Personal {
            authority,
            id,
            intent,
            receiver,
        },
    )
    .legacy()
}
pub(crate) fn before_finite(
    state: &mut State,
    command: ferrex_core::api::types::channels::ChannelCommand,
) -> Option<Task<DomainMessage>> {
    before_finite_with_id(state, command, None)
}
pub(crate) fn before_finite_with_id(
    state: &mut State,
    command: ferrex_core::api::types::channels::ChannelCommand,
    id: Option<Uuid>,
) -> Option<Task<DomainMessage>> {
    stage_admitted(state, Deferred::Finite(command, id)).legacy()
}

pub(crate) fn before_personal_admitted(
    state: &mut State,
    authority: channels::authoring::personal::model::Authority,
    id: Uuid,
    intent: channels::authoring::personal::PlaybackIntent,
) -> TransitionAdmission {
    // The legacy optional-task contract also uses None/Task::none for refusal.
    // Home must know the real owner decision without touching prior deferral.
    if state.ordinary_playback.deferred.is_some() {
        return TransitionAdmission::Refused(Some(Task::none()));
    }
    if Fence::capture(state).is_none() {
        return TransitionAdmission::Refused(None);
    }

    stage_admitted(
        state,
        Deferred::Personal {
            authority,
            id,
            intent,
            receiver: false,
        },
    )
}
pub(crate) fn before_finite_admitted(
    state: &mut State,
    command: ferrex_core::api::types::channels::ChannelCommand,
) -> TransitionAdmission {
    // The legacy optional-task contract also uses None/Task::none for refusal.
    // Home must know the real owner decision without touching prior deferral.
    if state.ordinary_playback.deferred.is_some() {
        return TransitionAdmission::Refused(Some(Task::none()));
    }
    if Fence::capture(state).is_none() {
        return TransitionAdmission::Refused(None);
    }

    stage_admitted(state, Deferred::Finite(command, None))
}
/// Compatibility progress messages have no attempt or viewing identity. Once
/// an identified delivery owns an item, a queued unkeyed write cannot be
/// admitted as evidence for it. Account replacement clears this set.
pub(crate) fn refuses_unkeyed_progress(
    state: &State,
    media: ferrex_model::MediaID,
) -> bool {
    state.ordinary_playback.identified_media.contains(&media)
        || [
            &state.domains.player.state.identified_playback,
            &state.domains.player.state.pending_identified_playback,
        ]
        .into_iter()
        .flatten()
        .any(|binding| match binding {
            IdentifiedPlaybackBinding::Ordinary(binding) => {
                binding.media_id == media
            }
            IdentifiedPlaybackBinding::PersonalChannel(ticket) => {
                ticket.ticket.media_id == media
            }
        })
}
pub(crate) fn retain_identified_item(
    state: &mut State,
    media: ferrex_model::MediaID,
) {
    if state.ordinary_playback.scope.is_none() {
        state.ordinary_playback.scope = Scope::capture(state);
    }
    state.ordinary_playback.identified_media.insert(media);
    state.ordinary_playback.legacy.revoke(media);
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(super) async fn uncertain_viewing() -> (State, ferrex_model::MediaID, Uuid)
{
    let (mut state, begin, _) = tests::fixture().await;
    let id = begin.request.command_id;
    let media = begin.request.media_id;
    state.ordinary_playback.begin = Some(begin);
    let _ = update(
        &mut state,
        Message::Began(id, Err(invalid(PersonalDelivery::Uncertain))),
    );
    (state, media, id)
}

/// Project only the acknowledged delivery and original reporter request.
/// Snapshot/native and watch counters retain their independent owners.
pub(crate) fn connected_inputs(
    state: &State,
) -> (
    Option<ferrex_core::api::types::companion::connected::PlaybackContext>,
    Option<
        ferrex_core::api::types::companion::connected::IdentifiedObservation,
    >,
) {
    use ferrex_core::api::types::companion::connected::{
        IdentifiedObservation, PlaybackContext,
    };
    let Some(scope) = state.ordinary_playback.scope.as_ref() else {
        return (None, None);
    };
    let Some(issued) = state.ordinary_playback.connected_issued.as_ref() else {
        return (None, None);
    };
    let player = &state.domains.player.state;
    let Some(IdentifiedPlaybackBinding::Ordinary(current)) =
        player.identified_playback.as_ref()
    else {
        return (None, None);
    };
    if !scope.is_current(state)
        || player.current_media_id != Some(issued.media_id)
        || player.pending_identified_playback.is_some()
        || player.channel_suspended
    {
        return (None, None);
    }
    // Ledger binding.revision is the immutable delivery revision. The reporter
    // keeps its independent row CAS in expected_viewing_revision only.
    if current != issued {
        return (None, None);
    }
    let progress = state
        .ordinary_playback
        .writes
        .get(&issued.delivery_id)
        .and_then(|write| {
            let sample = player.playback_snapshot()?;
            let request = &write.request;
            (request.binding == *issued
                && request.terminal == OrdinaryViewingTerminal::Heartbeat
                && request.local_engine_generation == sample.generation.get()
                && sample
                    .last_position_sequence
                    .is_some_and(|seq| seq.get() == request.event_sequence))
            .then(|| IdentifiedObservation::Ordinary {
                request: request.clone(),
            })
        });
    (
        Some(PlaybackContext::Ordinary {
            binding: issued.clone(),
        }),
        progress,
    )
}

/// Adopt only the receiver's once-consumed correlated Started acknowledgement.
/// Playback has installed its one reporter using the actual initial row revision.
/// This adapter retains issuance identity and its existing scoped API; no Begin.
pub(crate) fn accept_connected_start(
    state: &mut State,
    start: crate::domains::companion_receiver::runtime::StartedOrdinary,
) -> bool {
    let Some(IdentifiedPlaybackBinding::Ordinary(current)) =
        state.domains.player.state.identified_playback.as_ref()
    else {
        return false;
    };
    if !valid_ledger_range(&start.binding)
        || start.initial_viewing_revision < start.binding.revision
        || start.initial_viewing_revision > i64::MAX as u64
        || current != &start.binding
        || state.domains.player.state.current_media_id
            != Some(start.binding.media_id)
        || state
            .domains
            .player
            .state
            .pending_identified_playback
            .is_some()
        || state
            .domains
            .player
            .state
            .ordinary_observations
            .get(&start.binding.delivery_id)
            .is_none_or(|queue| {
                queue.binding() != &start.binding
                    || queue.viewing_revision()
                        != start.initial_viewing_revision
            })
        || state.ordinary_playback.begin.is_some()
        || state.ordinary_playback.deferred.is_some()
        || state
            .ordinary_playback
            .scope
            .as_ref()
            .is_some_and(|scope| !scope.is_current(state))
    {
        return false;
    }
    if capture_api(state).is_err() {
        return false;
    }
    retain_identified_item(state, start.binding.media_id);
    state.ordinary_playback.connected_issued = Some(start.binding);
    true
}
