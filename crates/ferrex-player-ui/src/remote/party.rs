//! Watch parties use the normal player and its native clock observations.
//! No synthetic remote command or second playback owner is created.
use super::*;
use crate::common::messages::ContentTaskAuthority;
use ferrex_player_playback::contract::{
    PlaybackState as Native, SessionGeneration,
};
use ferrex_remote_core::{
    follow::{PartyFollower, Sample},
    party::*,
    party_client::{PartyClient, PartyEffect, PartyInput, PartyView},
};

#[cfg(test)]
mod load_tests;
#[cfg(all(test, feature = "mpv"))]
mod native_tests;
mod view;
pub(super) use view::{indicator, panel};

#[derive(Clone)]
pub enum Input {
    Open,
    Back,
    Code(String),
    Key(char),
    Erase,
    Copy,
    Start,
    Join,
    JoinOwn(Uuid),
    Toggle,
    Share,
    Transfer(Uuid),
    Details(Uuid),
    Resync,
    Leave,
    End,
    Confirm,
    Refresh,
    Hydrated {
        token: Uuid,
        authority: ContentTaskAuthority,
        response: Option<
            ferrex_player_api::media_references::ReferenceHydrationResponse,
        >,
    },
}

// A pasted or typed invitation never belongs in message diagnostics.
impl std::fmt::Debug for Input {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WatchParty")
    }
}

#[derive(Clone)]
enum Confirm {
    Replace(PartyRequest),
    Transfer {
        room: Uuid,
        revision: u64,
        member: Uuid,
    },
    End(Uuid),
}

struct Binding {
    attempt: u64,
    generation: SessionGeneration,
    speed: f64,
}

struct Loading {
    token: Uuid,
    started: Instant,
    // The old decoder may continue producing fresh reads while the ordinary
    // playback path admits a new one, even for a repeat of the same file.
    original_attempt: u64,
    previous_native: SessionGeneration,
    // A dispatched load is pinned to this attempt. Fence even a second
    // launch of the same logical movie.
    attempt: Option<u64>,
}

pub(super) struct Party {
    client: PartyClient,
    open: bool,
    code: String,
    copied: bool,
    details: Option<Uuid>,
    confirm: Option<Confirm>,
    return_focus: Option<iced::widget::Id>,
    notice: Option<&'static str>,
    loading: Option<Loading>,
    hosting: Option<(u64, SessionGeneration)>,
    bound: Option<Binding>,
    follower: Option<PartyFollower>,
    clicked: Option<(Instant, u64)>,
}

impl Default for Party {
    fn default() -> Self {
        Self {
            client: PartyClient::new(Uuid::new_v4()),
            open: false,
            code: String::new(),
            copied: false,
            details: None,
            confirm: None,
            return_focus: None,
            notice: None,
            loading: None,
            hosting: None,
            bound: None,
            follower: None,
            clicked: None,
        }
    }
}

pub fn active(state: &State) -> bool {
    current(state).is_some()
}

pub(crate) fn is_open(state: &State) -> bool {
    state.remote.party.open
}

/// Confirmation is its own focus scope. Re-enter the originating row on
/// Back, including an offscreen member of a long roster.
pub(crate) fn preferred_focus(state: &State) -> iced::widget::Id {
    let party = &state.remote.party;
    if party.confirm.is_some() || admitting(state) {
        return iced::widget::Id::from("remote-close");
    }
    party
        .return_focus
        .clone()
        .unwrap_or_else(|| iced::widget::Id::from("party-close"))
}

fn confirm(
    state: &mut State,
    decision: Confirm,
    caller: impl Into<iced::widget::Id>,
) {
    state.remote.party.return_focus = Some(caller.into());
    state.remote.party.confirm = Some(decision);
}

pub(super) fn scene(state: &State) -> &'static str {
    if state.remote.party.confirm.is_some() {
        "party-confirmation"
    } else if admitting(state) {
        "party-admission"
    } else if active(state) {
        "party-members"
    } else {
        "party-lobby"
    }
}

// The server can have admitted this screen while the client still
// resolves its authorized reference. Back must cancel both phases.
fn admitting(state: &State) -> bool {
    (view(state).joining && !active(state))
        || state
            .remote
            .party
            .loading
            .as_ref()
            .is_some_and(|l| l.attempt.is_none())
}

fn view(state: &State) -> &PartyView {
    state.remote.party.client.view()
}

fn current(state: &State) -> Option<&PartySnapshot> {
    view(state).current.as_ref()
}

fn source(state: &State) -> Option<PartyTarget> {
    let p = &state.domains.player.state;
    let id = p.current_media_id?;
    if !matches!(id, MediaID::Episode(_) | MediaID::Movie(_))
        || channel_playback::descriptor(state).is_some()
        || series_queue_follower(state)
        || p.video_opt.is_none()
    {
        return None;
    }
    Some(PartyTarget {
        item: *id.as_uuid(),
        file: p.current_media.as_ref()?.id,
        episode: matches!(id, MediaID::Episode(_)),
    })
}

fn playing_here(state: &State) -> Option<(PartyTarget, u64)> {
    let p = &state.domains.player.state;
    let native = p.playback_snapshot()?;
    if !matches!(native.state, Native::Playing | Native::Paused)
        || native.generation != p.playback_generation
        || p.is_loading_video
        || p.is_resolving_stream_url
        || state.remote.pending.is_some()
    {
        return None;
    }
    Some((source(state)?, native.position.as_micros() as u64))
}

fn same_output(state: &State, binding: &Binding) -> bool {
    let p = &state.domains.player.state;
    p.playback_attempt == binding.attempt
        && p.playback_generation == binding.generation
        && p.playback_snapshot()
            .is_some_and(|s| s.generation == binding.generation)
}

fn release(
    state: &mut State,
    pause: bool,
    tasks: &mut Vec<Task<DomainMessage>>,
) {
    state.remote.party.clicked = None;
    let Some(binding) = state.remote.party.bound.as_ref() else {
        return;
    };
    let same = same_output(state, binding);
    let speed = binding.speed;
    state.remote.party.follower = None;
    if same {
        restore_output(state);
        if state.domains.player.state.dragging {
            tasks.push(player(state, PlayerMessage::SeekDragCancelled));
        }
        if pause {
            tasks.push(player(state, PlayerMessage::Pause));
        }
        if state.domains.player.state.playback_speed != speed {
            tasks.push(player(state, PlayerMessage::SetPlaybackSpeed(speed)));
        }
    } else {
        // The old output is gone. Do not send a gain command to its replacement.
        state.remote.fade = None;
        state.remote.muted_output = false;
    }
}

pub(super) fn withdraw(state: &mut State) -> Task<DomainMessage> {
    if !active(state) && !view(state).joining {
        return Task::none();
    }
    step(state, PartyInput::Withdraw)
}

pub(super) fn disconnect(state: &mut State) -> Task<DomainMessage> {
    step(state, PartyInput::Disconnected)
}

pub(super) fn welcome(
    state: &mut State,
    boot: Uuid,
    version: Option<u16>,
) -> Task<DomainMessage> {
    step(state, PartyInput::Welcome { boot, version })
}

pub(super) fn receive(
    state: &mut State,
    event: PartyEvent,
) -> Task<DomainMessage> {
    step(state, PartyInput::Received { event })
}

fn request(state: &mut State, request: PartyRequest) -> Task<DomainMessage> {
    step(state, PartyInput::Request { request })
}

fn fail_load(state: &mut State) -> Task<DomainMessage> {
    let task = if let Some(room) = current(state).map(|r| r.room) {
        request(state, PartyRequest::Leave { room })
    } else {
        withdraw(state)
    };
    state.remote.party.notice = Some(
        "This screen couldn’t open the party’s copy. Check access and try joining again.",
    );
    state.remote.party.open = true;
    state.remote.controller.open = true;
    task
}

fn step(state: &mut State, input: PartyInput) -> Task<DomainMessage> {
    let replacing = matches!(input, PartyInput::Withdraw);
    let before = current(state).map(|s| (s.room, s.revision));
    let now = state.remote.us(Instant::now());
    let update = state.remote.party.client.step(input, now);
    if !update.view.joining && update.view.current.is_none() {
        state.remote.party.hosting = None;
    }
    for frame in update.outgoing {
        state.remote.send(frame);
    }
    let mut tasks = Vec::new();
    if before.is_some() && update.view.current.is_none() {
        release(
            state,
            matches!(update.effect, Some(PartyEffect::Pause)),
            &mut tasks,
        );
        // Retire only the party's own prepared attempt. A local replacement
        // already goes through the ordinary cancellation path itself.
        if !replacing
            && state.remote.party.loading.as_ref().and_then(|l| l.attempt)
                == Some(state.domains.player.state.playback_attempt)
        {
            tasks.push(stop(state));
        }
        state.remote.party.details = None;
        state.remote.party.bound = None;
        state.remote.party.return_focus = None;
        state.remote.party.loading = None;
        state.remote.party.confirm = None;
        state.remote.party.copied = false;
        if update.view.problem.is_some() {
            state.remote.party.open = true;
            state.remote.controller.open = true;
        }
    }
    if update.view.reconnecting {
        if matches!(update.effect, Some(PartyEffect::Pause)) {
            release(state, true, &mut tasks);
            if let Some(load) = &mut state.remote.party.loading
                && load.attempt.is_none()
            {
                load.token = Uuid::nil();
            }
        }
        return Task::batch(tasks);
    }
    if let Some(room) = update.view.current {
        let starting = before.is_none();
        if starting {
            state.remote.party.code.clear();
            state.remote.party.return_focus = None;
            state.remote.party.confirm = None;
            state.remote.party.notice = None;
            state.remote.controller.followed = None;
            state.remote.template = None;
            state.remote.continuation = None;
        }
        if matches!(update.effect, Some(PartyEffect::Load { .. }))
            || state
                .remote
                .party
                .loading
                .as_ref()
                .is_some_and(|load| load.token.is_nil())
        {
            return hydrate(state, &room.media);
        }
        if starting {
            let p = &state.domains.player.state;
            if state.remote.party.hosting.take()
                != Some((p.playback_attempt, p.playback_generation))
                || source(state) != Some(room.media.target())
            {
                return fail_load(state);
            }
            bind(state);
        }
        if let Some(follower) = &mut state.remote.party.follower {
            if before != Some((room.room, room.revision)) {
                follower.retarget(room.timeline);
            }
        } else if state.remote.party.bound.is_some() {
            state.remote.party.follower = Some(PartyFollower::new(
                room.timeline,
                state.remote.lead,
                true,
            ));
        }
        // Respect an explicit Pause even when a slow output is still
        // buffering, before a new position observation is available.
        if (starting || before != Some((room.room, room.revision)))
            && room.timeline.rate_ppm == 0
            && state
                .remote
                .party
                .bound
                .as_ref()
                .is_some_and(|b| same_output(state, b))
        {
            tasks.push(player(state, PlayerMessage::Pause));
        }
    }
    Task::batch(tasks)
}

fn bind(state: &mut State) {
    let p = &state.domains.player.state;
    state.remote.party.bound = Some(Binding {
        attempt: p.playback_attempt,
        generation: p.playback_generation,
        speed: p.playback_speed,
    });
    state.remote.party.loading = None;
    state.remote.party.follower = current(state)
        .map(|s| PartyFollower::new(s.timeline, state.remote.lead, true));
}

fn media_id(media: &PartyMedia) -> MediaID {
    if media.episode {
        MediaID::Episode(EpisodeID(media.item))
    } else {
        MediaID::Movie(MovieID(media.item))
    }
}

fn hydrate(state: &mut State, media: &PartyMedia) -> Task<DomainMessage> {
    let Some(authority) = ContentTaskAuthority::capture(state) else {
        return fail_load(state);
    };
    let Some(receipt) = authority.snapshot.clone() else {
        return fail_load(state);
    };
    let token = Uuid::new_v4();
    let request =
        ferrex_player_api::media_references::ReferenceHydrationRequest {
            request_id: token,
            authority: receipt,
            media_ids: vec![media_id(media)],
        };
    let read = state.api_service.hydrate_media_references(request);
    let player = &state.domains.player.state;
    state.remote.party.loading = Some(Loading {
        token,
        started: Instant::now(),
        original_attempt: player.playback_attempt,
        previous_native: player.playback_generation,
        attempt: None,
    });
    let run = state.remote.run;
    Task::perform(async move { read.await.ok() }, move |response| {
        DomainMessage::Remote(Message::Transport {
            run,
            message: Box::new(Message::Party(Box::new(Input::Hydrated {
                token,
                authority: authority.clone(),
                response,
            }))),
        })
    })
}

fn launch(
    state: &mut State,
    token: Uuid,
    authority: ContentTaskAuthority,
    response: Option<
        ferrex_player_api::media_references::ReferenceHydrationResponse,
    >,
) -> Task<DomainMessage> {
    if view(state).reconnecting
        || !state
            .remote
            .party
            .loading
            .as_ref()
            .is_some_and(|load| load.token == token && load.attempt.is_none())
    {
        return Task::none();
    }
    if state.remote.party.loading.as_ref().is_some_and(|load| {
        let player = &state.domains.player.state;
        load.original_attempt != player.playback_attempt
            || load.previous_native != player.playback_generation
    }) {
        return withdraw(state);
    }
    let Some(room) = current(state) else {
        return Task::none();
    };
    let id = media_id(&room.media);
    let file = room.media.file;
    let at = server_now(state).map_or(room.timeline.position_us, |now| {
        room.timeline.position_at(now)
    });
    let position = at as f32 / 1_000_000.0;
    // Revalidate the native session and the current library grant here.
    // A response may wait in the UI queue across logout or a policy change.
    let Some(grant) = state
        .content_access
        .clone()
        .filter(|_| authority.is_current(state))
    else {
        return fail_load(state);
    };
    let lookup =
        ferrex_player_api::media_references::ReferenceHydrationRequest {
            request_id: token,
            authority: grant,
            media_ids: vec![id],
        };
    let Some((media, library)) = response
        .filter(|r| lookup.validate_response(r).is_ok())
        .and_then(|r| r.items.into_iter().find(|i| i.media_id == id))
        .and_then(|item| item.media.zip(item.library_id))
    else {
        return fail_load(state);
    };
    let matches = match &media {
        Media::Movie(m) => {
            !room.media.episode
                && m.file.id == file
                && m.id.0 == room.media.item
        }
        Media::Episode(e) => {
            room.media.episode && e.file.id == file && e.id.0 == room.media.item
        }
        _ => false,
    };
    if !matches
        || state
            .domains
            .library
            .state
            .repo_accessor
            .upsert(media, &library)
            .is_err()
    {
        return fail_load(state);
    }
    let before = state.domains.player.state.playback_attempt;
    let result = crate::domains::ui::playback_ui::update::update_playback_ui(
        state,
        PlaybackMessage::PlayMediaWithOptions {
            id,
            position,
            start_paused: true,
        },
    );
    let attempt = state.domains.player.state.playback_attempt;
    if before == attempt {
        return fail_load(state);
    }
    if let Some(load) = &mut state.remote.party.loading {
        load.attempt = Some(attempt);
    }
    state.remote.party.open = false;
    state.remote.controller.open = false;
    result.task
}

// A renderer's actual sample stays separate from both the timeline estimate
// and the state advertised for ordinary remote control.
pub(super) fn tick(state: &mut State, tasks: &mut Vec<Task<DomainMessage>>) {
    if !state.remote.linked && view(state).available {
        tasks.push(disconnect(state));
    }
    if view(state).joining {
        tasks.push(step(state, PartyInput::Tick));
    }
    if !active(state) || view(state).reconnecting {
        return;
    }
    if let Some(load) = state.remote.party.loading.as_ref() {
        let p = &state.domains.player.state;
        if load.started.elapsed() >= Duration::from_secs(45)
            || load.attempt.is_some_and(|a| {
                a != p.playback_attempt
                    || p.stream_url_resolution_failed
                    || matches!(
                        state.domains.ui.state.view,
                        crate::domains::ui::types::ViewState::VideoError { .. }
                    )
            })
        {
            tasks.push(fail_load(state));
            return;
        }
        if load.attempt.is_none()
            || load.previous_native == p.playback_generation
            || p.is_loading_video
            || p.is_resolving_stream_url
            || !p.playback_snapshot().is_some_and(|s| {
                s.generation == p.playback_generation
                    && matches!(
                        s.state,
                        Native::Playing | Native::Paused | Native::Buffering
                    )
            })
        {
            return;
        }
        if source(state) != current(state).map(|s| s.media.target()) {
            tasks.push(fail_load(state));
            return;
        }
        bind(state);
    }
    let Some(room) = current(state) else {
        return;
    };
    if !state
        .remote
        .party
        .bound
        .as_ref()
        .is_some_and(|b| same_output(state, b))
        || source(state) != Some(room.media.target())
    {
        tasks.push(withdraw(state));
        return;
    }
    let (room, revision) = (room.room, room.revision);
    // Wait out the double-click interval. Sending an immediate toggle and
    // undoing it locally would still pause every other viewer.
    if let Some((at, rev)) = state.remote.party.clicked
        && at.elapsed() >= Duration::from_millis(300)
    {
        state.remote.party.clicked = None;
        if revision == rev {
            tasks.push(update(state, Input::Toggle));
        }
    }
    let Some(now) = server_now(state) else {
        return;
    };
    let p = &state.domains.player.state;
    let Some(snapshot) = p.playback_snapshot() else {
        return;
    };
    let rendering = match snapshot.state {
        Native::Playing => Rendering::Playing,
        Native::Paused => Rendering::Paused,
        Native::Buffering | Native::Seeking => Rendering::Buffering,
        Native::Loading => Rendering::Loading,
        // Leave the ordinary player in charge of the correlated EOF and
        // progress checkpoint, including asynchronous completion.
        Native::Ended if p.pending_eof.is_some() => return,
        Native::Failed => {
            tasks.push(fail_load(state));
            return;
        }
        _ => {
            tasks.push(withdraw(state));
            return;
        }
    };
    let owner = &state.remote;
    let sample = snapshot.native_sample.as_ref().and_then(|s| {
        Some(Sample {
            requested_us: owner.clock.server_us(owner.us(s.requested_at))?,
            server_us: owner.clock.server_us(owner.us(s.sampled_at))?,
            position_us: s.position.as_micros() as u64,
            rendering,
            rate_ppm: (snapshot.speed * 1_000_000.).round() as i32,
            uncertainty_us: owner
                .clock
                .uncertainty_us()?
                .saturating_add(s.uncertainty.as_micros() as u64),
        })
    });
    let Some(follower) = state.remote.party.follower.as_mut() else {
        return;
    };
    let step = follower.advance(now, sample);
    apply_acts(state, step.actions, tasks);
    if let Some(health) = step.report {
        tasks.push(request(
            state,
            PartyRequest::Report {
                room,
                revision,
                health,
            },
        ));
    }
}

fn focus(id: &'static str) -> Task<DomainMessage> {
    iced::advanced::widget::operate(
        iced::advanced::widget::operation::focusable::focus(
            iced::widget::Id::from(id),
        ),
    )
}

fn open(state: &mut State) -> Task<DomainMessage> {
    state.remote.controller.open = true;
    state.remote.controller.queue_open = false;
    state.remote.party.open = true;
    state.remote.party.return_focus = None;
    state.remote.party.confirm = None;
    state.remote.party.copied = false;
    state.remote.party.notice = None;
    if !active(state) && view(state).available && !view(state).joining {
        let first = if playing_here(state).is_some() {
            "party-start"
        } else if state.interface_mode.is_tenfoot() {
            "party-key-A"
        } else {
            "party-code"
        };
        Task::batch([request(state, PartyRequest::Discover), focus(first)])
    } else {
        Task::none()
    }
}

fn join(state: &mut State, input: PartyRequest) -> Task<DomainMessage> {
    if state.domains.player.state.current_media_id.is_some() {
        let caller = match &input {
            PartyRequest::JoinOwn { room } => {
                iced::widget::Id::from(format!("party-own-{room}"))
            }
            _ => iced::widget::Id::from("party-join"),
        };
        confirm(state, Confirm::Replace(input), caller);
        return Task::none();
    }
    request(state, input)
}

fn control(state: &mut State, action: Action) -> Task<DomainMessage> {
    let Some(room) = current(state) else {
        return Task::none();
    };
    if !room.can_control() || view(state).reconnecting {
        return open(state);
    }
    let request = PartyRequest::Control {
        room: room.room,
        revision: room.revision,
        action,
    };
    self::request(state, request)
}

pub(super) fn update(state: &mut State, input: Input) -> Task<DomainMessage> {
    state.remote.party.notice = None;
    match input {
        Input::Open => return open(state),
        Input::Hydrated {
            token,
            authority,
            response,
        } => return launch(state, token, authority, response),
        Input::Back => {
            if state.remote.party.confirm.take().is_some() {
                return Task::none();
            }
            if admitting(state) {
                return withdraw(state);
            }
            state.remote.party.open = false;
            state.remote.party.code.clear();
            return focus("party-open");
        }
        Input::Refresh => return request(state, PartyRequest::Discover),
        Input::Code(value) => {
            state.remote.party.code = value
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .take(6)
                .map(|c| c.to_ascii_uppercase())
                .collect();
        }
        Input::Key(key) => {
            if state.remote.party.code.len() < 6 {
                state.remote.party.code.push(key);
                if state.remote.party.code.len() == 6 {
                    return focus("party-join");
                }
            }
        }
        Input::Erase => {
            state.remote.party.code.pop();
        }
        Input::Copy => {
            if let Some(code) = current(state).and_then(|s| s.code.as_ref()) {
                let value = code.as_str().to_owned();
                state.remote.party.copied = true;
                return iced::clipboard::write(value);
            }
        }
        Input::Start => {
            if let Some((target, position_us)) = playing_here(state) {
                if active(state) || view(state).joining {
                    return Task::none();
                }
                let p = &state.domains.player.state;
                state.remote.party.hosting =
                    Some((p.playback_attempt, p.playback_generation));
                return request(
                    state,
                    PartyRequest::Create {
                        target,
                        position_us,
                        shared: true,
                    },
                );
            }
            state.remote.party.notice =
                Some("Start a movie or episode on this screen first.");
        }
        Input::Join => {
            if let Some(code) = normalized_code(&state.remote.party.code)
                .and_then(|value| Text::new(value).ok())
            {
                return join(state, PartyRequest::Join { code });
            }
            state.remote.party.notice =
                Some("Enter all six characters. Codes don’t use I, O, 0 or 1.");
        }
        Input::JoinOwn(room) => {
            return join(state, PartyRequest::JoinOwn { room });
        }
        Input::Confirm => match state.remote.party.confirm.take() {
            Some(Confirm::End(room)) => {
                return request(state, PartyRequest::End { room });
            }
            Some(Confirm::Replace(r)) => return request(state, r),
            Some(Confirm::Transfer {
                room,
                revision,
                member,
            }) => {
                return request(
                    state,
                    PartyRequest::Transfer {
                        room,
                        revision,
                        member,
                    },
                );
            }
            None => {}
        },
        Input::Resync => {
            if let Some(follower) = &mut state.remote.party.follower {
                follower.resync();
            }
        }
        command => {
            let Some(room) = current(state) else {
                return Task::none();
            };
            let (id, revision) = (room.room, room.revision);
            match command {
                Input::Toggle => {
                    return control(
                        state,
                        if room.timeline.rate_ppm > 0 {
                            Action::Pause
                        } else {
                            Action::Play
                        },
                    );
                }
                Input::Share => {
                    return request(
                        state,
                        PartyRequest::Share {
                            room: id,
                            revision,
                            shared: !room.shared,
                        },
                    );
                }
                Input::Details(member) => {
                    state.remote.party.details = (state.remote.party.details
                        != Some(member))
                    .then_some(member);
                }
                Input::Transfer(member) => confirm(
                    state,
                    Confirm::Transfer {
                        room: id,
                        revision,
                        member,
                    },
                    format!("party-host-{member}"),
                ),
                Input::End => confirm(state, Confirm::End(id), "party-end"),
                Input::Leave
                    if room.host()
                        && room.members.len() > 1
                        && !room
                            .members
                            .iter()
                            .any(|m| !m.yours && m.can_host)
                        && !view(state).reconnecting =>
                {
                    confirm(state, Confirm::End(id), "party-leave")
                }
                Input::Leave => {
                    return request(state, PartyRequest::Leave { room: id });
                }
                _ => {}
            }
        }
    }
    Task::none()
}

/// Only explicit UI inputs are sent to the room. Native actions use the
/// ordinary reducer directly, so a correction can never become another seek.
pub fn intercept(
    state: &mut State,
    input: &PlayerMessage,
) -> Option<Task<DomainMessage>> {
    let room = current(state)?;
    let item = room.media.item;
    let playing = room.timeline.rate_ppm > 0;
    let position = server_now(state).map_or(room.timeline.position_us, |now| {
        room.timeline.position_at(now)
    });
    let allowed = room.can_control() && !view(state).reconnecting;
    let seek = |seconds: f64| Action::Seek {
        item,
        us: (seconds.max(0.0) * 1_000_000.0) as u64,
    };
    let action = match input {
        PlayerMessage::VideoClicked => {
            let click = (Instant::now(), room.revision);
            if state.remote.party.clicked.replace(click).is_some_and(
                |(at, _)| {
                    click.0.duration_since(at) < Duration::from_millis(300)
                },
            ) {
                state.remote.party.clicked = None;
                return Some(player(state, PlayerMessage::ToggleFullscreen));
            }
            return Some(Task::none());
        }
        PlayerMessage::VideoDoubleClicked => {
            state.remote.party.clicked = None;
            return Some(player(state, PlayerMessage::ToggleFullscreen));
        }
        PlayerMessage::PlayPause => {
            if playing {
                Action::Pause
            } else {
                Action::Play
            }
        }
        PlayerMessage::Play => Action::Play,
        PlayerMessage::Pause => Action::Pause,
        PlayerMessage::SeekTo(at) => Action::Seek {
            item,
            us: at.as_micros() as u64,
        },
        PlayerMessage::SeekRelative(delta)
        | PlayerMessage::SeekRelativeWithoutControls(delta)
            if delta.is_finite() =>
        {
            seek(position as f64 / 1_000_000.0 + delta)
        }
        PlayerMessage::Seek(at) => {
            if !allowed {
                return Some(open(state));
            }
            if at.is_finite() {
                let p = &mut state.domains.player.state;
                p.dragging = true;
                p.last_valid_position = at.max(0.0);
                p.last_seek_position = Some(p.last_valid_position);
                p.pending_seek_position = p.last_seek_position;
                p.update_controls(true);
            }
            return Some(Task::none());
        }
        PlayerMessage::SeekBarPressed => {
            return if allowed { None } else { Some(open(state)) };
        }
        PlayerMessage::SeekRelease => {
            let p = &mut state.domains.player.state;
            if !p.dragging {
                return Some(Task::none());
            }
            p.dragging = false;
            p.last_seek_time = None;
            let preview = p
                .pending_seek_position
                .take()
                .or(p.last_seek_position.take());
            p.last_valid_position = p
                .playback_snapshot()
                .map_or(position as f64 / 1_000_000.0, |s| {
                    s.position.as_secs_f64()
                });
            let Some(at) = preview else {
                return Some(Task::none());
            };
            seek(at)
        }
        PlayerMessage::ChapterSelected(id) => {
            let Some(chapter) = state
                .domains
                .player
                .state
                .playback_snapshot()
                .and_then(|p| p.chapters.iter().find(|c| c.id == *id))
            else {
                return Some(Task::none());
            };
            Action::Seek {
                item,
                us: chapter.start.as_micros() as u64,
            }
        }
        PlayerMessage::SetPlaybackSpeed(_)
        | PlayerMessage::EditionSelected(_)
        | PlayerMessage::NextEpisode
        | PlayerMessage::PreviousEpisode
        | PlayerMessage::QueueJump(..)
        | PlayerMessage::PlayExternal
        | PlayerMessage::ToggleShuffle
        | PlayerMessage::ToggleRepeat => {
            let task = open(state);
            state.remote.party.notice = Some(
                "Leave the party to change titles, editions or playback speed.",
            );
            return Some(task);
        }
        _ => return None,
    };
    Some(control(state, action))
}

pub(super) fn open_controller(state: &mut State) {
    state.remote.party.open = active(state);
}

pub(super) fn hide(state: &mut State) {
    if is_open(state) && admitting(state) {
        let _ = withdraw(state);
    }
    state.remote.party.open = false;
    state.remote.party.return_focus = None;
    state.remote.party.details = None;
    state.remote.party.confirm = None;
    state.remote.party.code.clear();
}

pub(super) fn close_controller(state: &mut State) -> bool {
    if is_open(state) && state.remote.party.confirm.take().is_some() {
        return true;
    }
    hide(state);
    false
}

#[cfg(test)]
pub(crate) fn test_client(state: &mut State) -> &mut PartyClient {
    &mut state.remote.party.client
}

#[tokio::test]
async fn watch_party_network_outage_retires_the_socket_and_preserves_the_exact_pending_join()
 {
    use crate::connection::{
        presentation::connection_lifecycle::ConnectionFailure, testing,
    };
    let mut state = Box::new(State::new("http://127.0.0.1:9".into()));
    testing::sign_in(&mut state);
    let grant = state.content_access.as_deref().unwrap().clone();
    let boot = Uuid::new_v4();
    let old = state.remote.run;
    drop(super::update(&mut state, Message::Connected));
    drop(welcome(&mut state, boot, Some(PARTY_VERSION)));
    let input = PartyRequest::Join {
        code: Text::new("ABC234").unwrap(),
    };
    drop(request(&mut state, input.clone()));
    let next_intent = |state: &State| {
        let mut rx = state.remote.rx.try_lock().unwrap();
        while let Ok(frame) = rx.try_recv() {
            if let ClientFrame::Intent {
                id,
                intent: Intent::Party { request },
            } = frame
            {
                return (id, request);
            }
        }
        panic!("missing party admission")
    };
    let original = next_intent(&state);
    assert_eq!(original.1, input);
    drop(testing::reverify(
        &mut state,
        Err(ConnectionFailure::Network),
    ));
    assert!(!state.connection.network_actions());
    assert!(!state.remote.linked && !view(&state).available);
    drop(testing::reverify(&mut state, Ok(grant)));
    assert!(state.connection.network_actions());
    drop(super::update(&mut state, Message::Connected));
    drop(welcome(&mut state, boot, Some(PARTY_VERSION)));
    assert_eq!(next_intent(&state), original);
    // This refusal was still in Iced's event queue for the dropped socket.
    drop(super::update(
        &mut state,
        Message::Transport {
            run: old,
            message: Box::new(Message::Wire {
                received: Instant::now(),
                frame: ServerFrame::Party(PartyEvent::Refused {
                    request: original.0,
                    problem: PartyProblem::Unavailable,
                }),
            }),
        },
    ));
    assert!(view(&state).available && view(&state).joining);
    assert!(view(&state).problem.is_none());
}
