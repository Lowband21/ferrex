//! Watch parties use the normal player and its native clock observations.
//! No synthetic remote command or second playback owner is created.
use super::*;
use crate::common::messages::ContentTaskAuthority;
use crate::domains::ui::catalog::playback as guest_playback;
use ferrex_player_playback::contract::{
    PlaybackState as Native, SessionGeneration,
};
use ferrex_remote_core::{
    devices::DeviceStart,
    follow::{PartyFollower, Sample},
    party::*,
    party_client::{PartyClient, PartyEffect, PartyInput, PartyView},
};

mod channels;
mod desktop;
#[cfg(test)]
pub(crate) mod load_tests;
#[cfg(all(test, feature = "mpv"))]
mod native_tests;
pub(crate) use channels::{channel_unavailable, invitation, watch_channel};
mod programme;
mod view;
pub(super) use view::{indicator, panel, problem};

#[derive(Clone)]
pub enum Input {
    Open,
    CancelChannel(Uuid),
    Close,
    Back,
    Code(String),
    Key(char),
    Erase,
    Copy,
    Start,
    Watch,
    Stop,
    People,
    Queue,
    Find,
    Query(String),
    Letter(char),
    Catalog(PartyCatalog, u32),
    Select(PartyResult),
    Choose(bool),
    Edit(Uuid, PartyEdit),
    Join,
    JoinOwn(Uuid),
    Toggle,
    ChannelStep(LiveNavigation),
    Share,
    Transfer(Uuid),
    Details(Uuid),
    Resync,
    Leave,
    End,
    Confirm,
    ConfirmTrack(Uuid),
    Refresh,
    SelectedVideo {
        token: Uuid,
        authority: ContentTaskAuthority,
        response: Option<std::sync::Arc<guest_playback::GuestVideo>>,
    },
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
    Playlist {
        id: Uuid,
        question: String,
        request: PartyRequest,
    },
    Replace(PartyRequest),
    Transfer {
        room: Uuid,
        revision: u64,
        member: Uuid,
    },
    End(Uuid),
}

#[derive(Default)]
enum Page {
    #[default]
    People,
    Queue,
    Find,
    Results,
    Selection(PartyResult),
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
    replacing: bool,
    // Only PlayQueue can keep the current solo renderer during hydration.
    // Remember the acknowledged station and its play/pause intent.
    queue: Option<(Uuid, bool)>,
    // Only the ordinary admission that owns this attempt can advance it.
    attempt: Option<u64>,
}

/// Retiring an identified viewing and installing the accepted stream each
/// rotate the player attempt. Carry this load across those synchronous steps
/// only. Never infer ownership at the next tick, even for the very same file.
pub(crate) fn advance_admission(
    state: &mut State,
    from: u64,
    id: MediaID,
    file: Uuid,
) {
    let player = &state.domains.player.state;
    if player.playback_attempt != from
        && current(state)
            .and_then(|s| s.media.as_ref())
            .is_some_and(|m| media_id(m) == id && m.file == file)
        && let Some(load) = &mut state.remote.party.loading
        && load.attempt == Some(from)
        && load.previous_native == player.playback_generation
    {
        load.attempt = Some(player.playback_attempt);
    }
}

pub(super) struct Party {
    client: PartyClient,
    tuning: Option<Box<crate::domains::ui::channels::tuning::Pending>>,
    joining_playlist: Option<(Uuid, crate::domains::ui::catalog::Visit, Uuid)>,
    starting_queue: Option<(Uuid, bool, Uuid)>,
    open: bool,
    code: String,
    page: Page,
    query: String,
    previous_page: Option<(PartyPage, usize)>,
    show_previous: bool,
    channel_results: bool,
    /// The attempt in which the party's title came to its end here.
    ended: Option<u64>,
    from_results: bool,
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
            tuning: None,
            joining_playlist: None,
            starting_queue: None,
            open: false,
            code: String::new(),
            page: Page::People,
            query: String::new(),
            previous_page: None,
            show_previous: false,
            channel_results: false,
            ended: None,
            from_results: false,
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

pub(crate) fn continuous(state: &State) -> bool {
    current(state).is_some_and(|s| s.programme.is_some())
}

pub(crate) fn channel_occurrence(state: &State) -> Option<Uuid> {
    current(state)
        .filter(|room| !view(state).browsing && room.live().is_some())
        .and_then(PartySnapshot::occurrence)
}

pub(crate) fn tuning_channel(state: &State) -> bool {
    state.remote.party.tuning.is_some()
}

pub(crate) fn owns_renderer(state: &State) -> bool {
    let party = &state.remote.party;
    let p = &state.domains.player.state;
    party.bound.as_ref().is_some_and(|b| same_output(state, b))
        || party.loading.as_ref().is_some_and(|l| {
            l.attempt == Some(p.playback_attempt)
                || (l.replacing
                    && l.attempt.is_none()
                    && l.original_attempt == p.playback_attempt
                    && l.previous_native == p.playback_generation)
        })
}

/// Whether the title on this screen is the party's. Its end is as well, though
/// the screen counts as browsing by then: the party says what comes next.
pub(crate) fn watching(state: &State) -> bool {
    let attempt = state.domains.player.state.playback_attempt;
    active(state)
        && (!view(state).browsing || state.remote.party.ended == Some(attempt))
}

pub(super) fn exit_player(
    state: &mut State,
    ended: bool,
) -> Task<DomainMessage> {
    if !continuous(state) {
        return withdraw(state);
    }
    if view(state).browsing && !returning(state) {
        return Task::none();
    }
    state.remote.party.ended =
        ended.then_some(state.domains.player.state.playback_attempt);
    step(
        state,
        if ended {
            PartyInput::Finished
        } else {
            PartyInput::Browse
        },
    )
}

/// Observe exactly the same terminal event that the ordinary ledger will
/// consume. A later Reset or a stopped decoder isn't a natural finish.
pub(crate) fn terminal(
    state: &mut State,
    input: &PlayerMessage,
) -> Task<DomainMessage> {
    let PlayerMessage::PlaybackEnded {
        attempt,
        generation,
        sequence,
    } = input
    else {
        return Task::none();
    };
    let p = &state.domains.player.state;
    // While hydrating a replacement the previous decoder is still ours to
    // stop, but its late EOF must not advance the new occurrence.
    let party = &state.remote.party;
    let bound =
        party.bound.as_ref().is_some_and(|b| {
            b.attempt == *attempt && b.generation == *generation
        }) || party.loading.as_ref().is_some_and(|l| {
            l.attempt == Some(*attempt) && l.previous_native != *generation
        });
    if continuous(state)
        && bound
        && p.admits_playback_end(*attempt, *generation, *sequence)
    {
        return exit_player(state, true);
    }
    Task::none()
}

pub(crate) use programme::{offer_channel, offer_playback};

pub(crate) fn is_open(state: &State) -> bool {
    state.remote.party.open
}

/// Confirmation is its own focus scope. Re-enter the originating row on
/// Back, including an offscreen member of a long roster.
pub(crate) fn preferred_focus(state: &State) -> iced::widget::Id {
    let party = &state.remote.party;
    if let Page::Selection(result) = &party.page {
        let queued = matches!(result.choice, PartyChoice::Queued { .. });
        return iced::widget::Id::from(if !queued {
            "party-add"
        } else if current(state).is_some_and(PartySnapshot::host) {
            "party-play-now"
        } else {
            "remote-close"
        });
    }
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
        match state.remote.party.page {
            Page::People => "party-members",
            Page::Queue => "party-lineup",
            Page::Find => "party-find",
            Page::Results if state.remote.party.show_previous => {
                "party-parent-results"
            }
            Page::Results if view(state).searching => "party-searching",
            Page::Results => "party-results",
            Page::Selection(_) => "party-choice",
        }
    } else {
        "party-lobby"
    }
}

fn returning(state: &State) -> bool {
    let v = view(state);
    v.joining && v.browsing && !v.reconnecting
}

// The server can have admitted this screen while the client still
// resolves its authorized reference. Back must cancel both phases.
pub(super) fn admitting(state: &State) -> bool {
    (view(state).joining && !active(state))
        || returning(state)
        || state
            .remote
            .party
            .loading
            .as_ref()
            .is_some_and(|l| l.attempt.is_none())
}

pub(super) fn view(state: &State) -> &PartyView {
    state.remote.party.client.view()
}

fn current(state: &State) -> Option<&PartySnapshot> {
    view(state).current.as_ref()
}

pub(crate) fn transport(
    state: &State,
) -> ferrex_player_playback::controls::Transport {
    use ferrex_player_playback::controls::Transport;
    let Some((room, link)) =
        current(state).and_then(|room| Some((room, room.live()?)))
    else {
        return Transport::Local;
    };
    if view(state).reconnecting {
        Transport::Reconnecting
    } else if (room.shared || link.playlist.is_some()) && room.can_control() {
        Transport::Shared {
            previous: link.previous,
            next: link.next,
        }
    } else {
        Transport::Following
    }
}

fn source(state: &State) -> Option<PartyTarget> {
    if let Some(selection) = guest_playback::party_target(state) {
        return Some(selection);
    }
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct StoryRoom {
    pub room: Uuid,
    pub revision: u64,
    pub clock_id: Uuid,
    pub ready: bool,
    occurrence: Uuid,
}

/// Record the ordinary player's actual observations even while following.
/// The clock and other screens' positions are never evidence of viewing.
pub(crate) fn story_room(state: &State) -> Option<StoryRoom> {
    let room = current(state)?;
    let remote = &state.remote;
    let programme = room.programme.as_ref()?;
    if programme.live.is_some() {
        return None;
    }
    if !remote.linked
        || view(state).reconnecting
        || view(state).browsing
        || programme.channel.is_some()
        || programme.blocked
        || remote.party.loading.is_some()
        || remote.pending.is_some()
        || remote.source_exit.is_some()
        || remote.continuation.is_some()
        || room.media.is_none()
        || room.target() != source(state)
        || !same_output(state, remote.party.bound.as_ref()?)
    {
        return None;
    }
    let ready = room.timeline.rate_ppm == 0
        && room.members.len() >= 2
        && room.members.iter().all(|m| {
            matches!(m.health, PartyHealth::Ready | PartyHealth::BestEffort)
        })
        && remote.fade.is_none()
        && !remote.muted_output
        && remote.party.clicked.is_none()
        && !controller::is_open(state)
        && server_now(state).is_some();
    Some(StoryRoom {
        room: room.room,
        revision: room.revision,
        clock_id: room.timeline.clock_id,
        ready,
        occurrence: room.occurrence()?,
    })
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
    let speed = if view(state).reconnecting && !pause {
        1.0
    } else {
        binding.speed
    };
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

pub(super) fn revoke(state: &mut State) -> Task<DomainMessage> {
    let mut tasks = Vec::new();
    release(state, true, &mut tasks);
    Task::batch(tasks)
}

pub(super) fn welcome(
    state: &mut State,
    boot: Uuid,
    version: Option<u16>,
) -> Task<DomainMessage> {
    let start = place(state);
    let told = step(state, PartyInput::Place { start });
    Task::batch([told, step(state, PartyInput::Welcome { boot, version })])
}

/// Where the party's title is on this screen, also if it ran out of picture
/// while the server was away.
fn place(state: &mut State) -> Option<DeviceStart> {
    if let Some(video) = state.domains.player.state.video_opt.as_mut() {
        video.synchronize_snapshot();
    }
    let bound = state.remote.party.bound.as_ref()?;
    if !same_output(state, bound) {
        return None;
    }
    let native = state.domains.player.state.playback_snapshot()?;
    let playing = match native.state {
        Native::Playing => true,
        Native::Paused | Native::Buffering => false,
        _ => return None,
    };
    Some(DeviceStart {
        target: source(state)?,
        position_us: native.position.as_micros() as u64,
        playing,
    })
}

/// Exercise the deferred frame on the same path as a fresh socket.
#[cfg(test)]
pub(crate) async fn expect_test_channel_join(
    state: &mut State,
    channel: Uuid,
) -> Uuid {
    assert!(tuning_channel(state));
    drop(welcome(state, Uuid::new_v4(), Some(LISTENING_VERSION)));
    let frames = super::test_protocol_frames(state);
    loop {
        if let ClientFrame::Intent {
            id,
            intent:
                Intent::Party {
                    request:
                        PartyRequest::WatchChannel {
                            channel: target,
                            alone: false,
                        },
                },
        } = frames
            .lock()
            .await
            .try_recv()
            .expect("channel admission frame")
        {
            assert_eq!(target, channel);
            return id;
        }
    }
}

/// Complete the correlated decision before checking a native command.
#[cfg(test)]
pub(crate) async fn admit_test_channel(state: &mut State, channel: Uuid) {
    admit_test_channel_with_presence(state, channel, false).await;
}

#[cfg(test)]
pub(crate) async fn admit_test_channel_with_presence(
    state: &mut State,
    channel: Uuid,
    idle: bool,
) {
    let request = expect_test_channel_join(state, channel).await;
    drop(receive(
        state,
        PartyEvent::ChannelReady {
            request,
            channel,
            publish: true,
            idle,
        },
    ));
    assert!(!tuning_channel(state));
}

pub(super) fn receive(
    state: &mut State,
    event: PartyEvent,
) -> Task<DomainMessage> {
    if let PartyEvent::PrepareDevice { prompt } = event {
        // The ordinary roster can sample a quarter second apart. Drain any
        // pending position and pause events before anchoring a running room.
        if let Some(video) = state.domains.player.state.video_opt.as_mut() {
            video.synchronize_snapshot();
        }
        let p = &state.domains.player.state;
        let start = prompt.hosting.then(|| playing_here(state)).flatten().map(
            |(target, position_us)| DeviceStart {
                target,
                position_us,
                playing: p
                    .playback_snapshot()
                    .is_some_and(|s| s.state == Native::Playing),
            },
        );
        if start.is_some() && !view(state).joining && !active(state) {
            state.remote.party.hosting =
                Some((p.playback_attempt, p.playback_generation));
        }
        // A local selection can replace a renderer before its next published
        // sample. A prompt about the old title cannot replace the new one.
        let available = state.remote.pending.is_none()
            && !p.is_loading_video
            && !p.is_resolving_stream_url;
        let session = state
            .remote
            .state
            .session
            .as_ref()
            .filter(|s| {
                available
                    && p.current_media_id
                        .is_some_and(|id| *id.as_uuid() == s.item.id)
                    && p.playback_snapshot().is_some_and(|native| {
                        native.generation == p.playback_generation
                    })
            })
            .cloned();
        let input = PartyInput::Prepare {
            prompt,
            accepting: available && state.remote.state.accepts_remote_start,
            occupied: !available
                || p.current_media_id.is_some()
                || guest_playback::party_target(state).is_some(),
            session,
            start,
        };
        return step(state, input);
    }
    step(state, PartyInput::Received { event })
}

pub(super) fn route(
    state: &mut State,
    route: ferrex_remote_core::devices::DeviceRoute,
) -> Task<DomainMessage> {
    request(state, PartyRequest::Route { route })
}

fn request(state: &mut State, request: PartyRequest) -> Task<DomainMessage> {
    step(state, PartyInput::Request { request })
}

pub(crate) fn listening_here(state: &State, station: Uuid) -> bool {
    current(state)
        .and_then(|v| v.live())
        .is_some_and(|v| v.channel == station && v.playlist.is_some())
}

pub(crate) fn playlist_buttons(state: &State) -> Option<(bool, bool)> {
    let room = current(state)?;
    let live = room.live()?;
    live.playlist?;
    let allowed = room.can_control() && !view(state).reconnecting;
    Some((allowed && live.previous, allowed && live.next))
}

pub(crate) fn playlist_control(
    state: &mut State,
    input: Input,
) -> Task<DomainMessage> {
    if playlist_buttons(state).is_some() {
        update(state, input)
    } else {
        Task::none()
    }
}

fn pending_listener(state: &State) -> Option<(Uuid, &'static str)> {
    let pending = &state.remote.party;
    if let Some((_, _, token)) = &pending.starting_queue {
        Some((*token, "Connecting queue to Devices… Cancel"))
    } else {
        pending
            .joining_playlist
            .as_ref()
            .map(|(_, _, token)| (*token, "Joining playlist… Cancel"))
    }
}

pub(crate) fn queue_devices(state: &mut State) -> Task<DomainMessage> {
    if current(state).is_some() {
        return controller::update(state, Message::OpenController);
    }
    if view(state).joining {
        return Task::none();
    }
    let Some((station, position_us, playing)) =
        guest_playback::device_order(state)
    else {
        return Task::none();
    };
    state.remote.party.starting_queue =
        Some((station, playing, Uuid::new_v4()));
    request(
        state,
        PartyRequest::PlayQueue {
            station,
            position_us,
            playing,
        },
    )
}

fn same_station(room: &PartySnapshot, station: Uuid) -> bool {
    room.live().is_some_and(|link| {
        link.channel == station
            && link.playlist.is_some_and(|p| p.personal_queue)
    })
}

fn queue_matches(
    state: &State,
    room: &PartySnapshot,
    station: Uuid,
    playing: bool,
) -> bool {
    same_station(room, station)
        && guest_playback::device_order(state).is_some_and(
            |(current, at, live)| {
                current==station && live==playing &&
                ferrex_remote_core::party_client::remote_queue_start_matches(
                    room.timeline.position_us,at,playing)
            },
        )
}

fn queue_changed(state: &mut State) -> Task<DomainMessage> {
    let task = withdraw(state);
    let panel = open(state);
    state.remote.party.notice = Some(
        "The queue changed while connecting. Try Devices again from the current track.",
    );
    Task::batch([task, panel])
}

/// Keep the original lease alive only through this device's own PlayQueue
/// admission. It cannot report group progress or bind as the new output.
pub(crate) fn adopting_queue(state: &State) -> bool {
    let Some(load) = &state.remote.party.loading else {
        return false;
    };
    let Some((station, _)) = load.queue else {
        return false;
    };
    let p = &state.domains.player.state;
    load.attempt.is_none()
        && load.original_attempt == p.playback_attempt
        && load.previous_native == p.playback_generation
        && current(state).is_some_and(|room| same_station(room, station))
}

pub(crate) fn listen_together(
    state: &mut State,
    station: Uuid,
    visit: crate::domains::ui::catalog::Visit,
) -> Task<DomainMessage> {
    if view(state).joining || current(state).is_some() {
        return open(state);
    }
    state.remote.party.joining_playlist =
        Some((station, visit, Uuid::new_v4()));
    request(
        state,
        PartyRequest::WatchChannel {
            channel: station,
            alone: false,
        },
    )
}

pub(crate) fn channel_launch_failed(
    state: &mut State,
    occurrence: Uuid,
) -> Task<DomainMessage> {
    if channel_occurrence(state) != Some(occurrence) {
        return Task::none();
    }
    fail_load(state)
}

fn fail_load(state: &mut State) -> Task<DomainMessage> {
    let playlist = current(state)
        .and_then(PartySnapshot::live)
        .is_some_and(|l| l.playlist.is_some());
    let channel = channel_occurrence(state).is_some();
    let keep = continuous(state);
    let task = if keep {
        let owned = owns_renderer(state);
        let browse = exit_player(state, false);
        if owned && !channel {
            Task::batch([browse, stop(state)])
        } else {
            browse
        }
    } else if let Some(room) = current(state).map(|r| r.room) {
        request(state, PartyRequest::Leave { room })
    } else {
        withdraw(state)
    };
    state.remote.party.notice = Some(if playlist {
        "Couldn’t open the current track. Check your access and connection, then try joining again."
    } else if channel {
        "Couldn’t open this channel’s current title. Refresh the guide and choose Play to join again."
    } else if keep {
        "This screen couldn’t open this title. Check access and try Return to playback."
    } else {
        "This screen couldn’t open the party’s copy. Check access and try joining again."
    });
    state.remote.party.open = true;
    state.remote.controller.open = true;
    task
}

fn step(state: &mut State, input: PartyInput) -> Task<DomainMessage> {
    let replacing = matches!(input, PartyInput::Withdraw);
    let local_exit = matches!(input, PartyInput::Browse | PartyInput::Finished);
    let chosen = matches!(
        &input,
        PartyInput::Received {
            event: PartyEvent::Selected { .. }
        }
    ) && view(state).choosing;
    let owned = owns_renderer(state);
    let reconnecting = view(state).reconnecting;
    let old_play = current(state).and_then(PartySnapshot::occurrence);
    let before = current(state).map(|s| (s.room, s.revision));
    let now = state.remote.us(Instant::now());
    let music = current(state)
        .and_then(PartySnapshot::live)
        .is_some_and(|live| live.playlist.is_some());
    let update = state.remote.party.client.step(input, now);
    if let Some(outcome) = update.restart {
        restart::party(state, outcome, music);
    } else if reconnecting && !update.view.reconnecting {
        restart::settled(state);
    }
    if state.domains.player.state.story.shared
        && (local_exit
            || update.view.reconnecting
            || before
                != update.view.current.as_ref().map(|s| (s.room, s.revision)))
    {
        crate::domains::player::story::release_for_control(state);
    }
    if let Some(device) = update.selected_device {
        controller::routed(state, device);
    }
    if !update.view.joining && update.view.current.is_none() {
        state.remote.party.hosting = None;
    }
    for frame in update.outgoing {
        state.remote.send(frame);
    }
    let mut tasks = Vec::new();
    let mut queue = None;
    if !update.view.joining
        && let Some((station, playing, _)) =
            state.remote.party.starting_queue.take()
    {
        if let Some(room) = update.view.current.as_ref() {
            if !queue_matches(state, room, station, playing) {
                return queue_changed(state);
            }
            queue = Some((station, playing));
        } else if !replacing {
            let task = open(state);
            state.remote.party.notice = Some(
                "Couldn’t put this queue on Devices. Check the connection and Sync Play permissions, then try again.",
            );
            return task;
        }
    }
    if !update.view.joining
        && let Some((station, visit, _)) =
            state.remote.party.joining_playlist.take()
    {
        if let Some(room) = update.view.current.as_ref() {
            if crate::domains::ui::catalog::playlist_station(state, visit)
                != Some(station)
                || room.live().is_none_or(|live| {
                    live.channel != station || live.playlist.is_none()
                })
            {
                return withdraw(state);
            }
        } else if !replacing {
            let task = open(state);
            state.remote.party.notice = Some(match update.view.problem {
                Some(PartyProblem::NoProgramme) => {
                    "This playlist has no available tracks."
                }
                _ => {
                    "Couldn’t join the playlist. Check access, Sync Play permissions and the server connection."
                }
            });
            return task;
        }
    }
    if !update.view.joining
        && let Some(start) = state.remote.party.tuning.take()
    {
        if let Some(channel) = update.local_channel {
            if !start.current(state, channel) {
                return step(state, PartyInput::CancelChannelStart);
            }
            if let Some(reason) =
                start.local_refusal(state, update.idle_channel)
            {
                let cancel = step(state, PartyInput::CancelChannelStart);
                let panel = open(state);
                state.remote.party.notice = Some(reason);
                return Task::batch([cancel, panel]);
            }
            return start.play(state, update.idle_channel);
        } else if let Some(live) =
            update.view.current.as_ref().and_then(PartySnapshot::live)
        {
            if !start.current(state, live.channel) {
                return withdraw(state);
            }
        } else if update.view.problem.is_some() && !replacing {
            return channel_unavailable(state);
        }
    }
    if chosen && !update.view.choosing {
        state.remote.party.page = Page::Queue;
        state.remote.party.return_focus = Some("party-find".into());
        state.remote.party.previous_page = None;
    }
    if local_exit {
        release(state, false, &mut tasks);
        state.remote.party.bound = None;
        state.remote.party.loading = None;
    }
    if before.is_some() && update.view.current.is_none() {
        release(
            state,
            matches!(update.effect, Some(PartyEffect::Pause)),
            &mut tasks,
        );
        // Retire only the party's own prepared attempt. A local replacement
        // already goes through the ordinary cancellation path itself.
        if (owned && matches!(update.effect, Some(PartyEffect::Stop)))
            || (!replacing
                && state.remote.party.loading.as_ref().and_then(|l| l.attempt)
                    == Some(state.domains.player.state.playback_attempt))
        {
            tasks.push(stop(state));
        }
        state.remote.party.details = None;
        state.remote.party.page = Page::People;
        state.remote.party.query.clear();
        state.remote.party.previous_page = None;
        state.remote.party.ended = None;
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
        if !reconnecting {
            release(
                state,
                matches!(update.effect, Some(PartyEffect::Pause)),
                &mut tasks,
            );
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
        if room.live().is_some_and(|live| live.playlist.is_some())
            && old_play != room.occurrence()
        {
            state.remote.party.confirm = None;
            state.remote.party.page = Page::People;
        }
        if starting {
            state.remote.party.code.clear();
            state.remote.party.page = Page::People;
            state.remote.party.return_focus = None;
            state.remote.party.confirm = None;
            state.remote.party.notice = None;
            state.remote.controller.followed = None;
            state.remote.template = None;
            state.remote.continuation = None;
        }
        if matches!(update.effect, Some(PartyEffect::Stop)) {
            release(state, false, &mut tasks);
            let party = &mut state.remote.party;
            party.loading = None;
            party.bound = None;
            party.hosting = None;
            party.confirm = None;
            if owned || party.ended.is_some() || starting {
                party.page = Page::People;
                party.return_focus = Some("party-queue".into());
                party.open = true;
                state.remote.controller.open = true;
            }
            party.ended = None;
            if owned
                || (starting
                    && state.domains.player.state.current_media_id.is_some())
            {
                tasks.push(stop(state));
            }
        }
        let Some(media) = room.media.as_ref().filter(|_| !update.view.browsing)
        else {
            return Task::batch(tasks);
        };
        if matches!(update.effect, Some(PartyEffect::Load { .. }))
            || state
                .remote
                .party
                .loading
                .as_ref()
                .is_some_and(|load| load.token.is_nil())
        {
            release(state, true, &mut tasks);
            state.remote.party.bound = None;
            state.remote.party.ended = None;
            state.remote.party.confirm = None;
            // A reconnect may have invalidated the pending response.
            if let Some(load) = state.remote.party.loading.as_ref()
                && load.token.is_nil()
                && adopting_queue(state)
            {
                queue = load.queue;
            }
            tasks.push(hydrate(state, media, owned, queue));
            return Task::batch(tasks);
        }
        if starting {
            let p = &state.domains.player.state;
            if state.remote.party.hosting.take()
                != Some((p.playback_attempt, p.playback_generation))
                || source(state) != room.target()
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

/// Reset follower drift measurements without replacing the party's
/// original engine binding or its speed.
pub(crate) fn restored_story(state: &mut State) {
    let Some(binding) = state.remote.party.bound.as_ref() else {
        return;
    };
    let p = &state.domains.player.state;
    if binding.attempt == p.playback_attempt
        && binding.generation == p.playback_generation
        && p.video_opt
            .as_ref()
            .is_some_and(|video| video.story_snapshot().is_none())
    {
        state.remote.party.follower = current(state)
            .map(|s| PartyFollower::new(s.timeline, state.remote.lead, true));
    }
}

fn media_id(media: &PartyMedia) -> MediaID {
    if media.episode {
        MediaID::Episode(EpisodeID(media.item))
    } else {
        MediaID::Movie(MovieID(media.item))
    }
}

/// Only the room that requested this exact transition may open the new
/// decoder. A superseding channel, a leave or a replacement invalidates it.
pub(crate) fn resume_after_channel(
    state: &mut State,
    token: Uuid,
    exited: bool,
) -> Task<DomainMessage> {
    let Some(load) = state
        .remote
        .party
        .loading
        .as_ref()
        .filter(|load| load.token == token && load.attempt.is_none())
    else {
        return Task::none();
    };
    let replacing = load.replacing;
    if !exited || view(state).reconnecting || view(state).browsing {
        return fail_load(state);
    }
    let Some(media) = current(state).and_then(|room| room.media.clone()) else {
        return Task::none();
    };
    let queue = load.queue;
    hydrate(state, &media, replacing, queue)
}

fn hydrate(
    state: &mut State,
    media: &PartyMedia,
    replacing: bool,
    queue: Option<(Uuid, bool)>,
) -> Task<DomainMessage> {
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
    let player = &state.domains.player.state;
    state.remote.party.loading = Some(Loading {
        token,
        started: Instant::now(),
        original_attempt: player.playback_attempt,
        previous_native: player.playback_generation,
        replacing,
        queue,
        attempt: None,
    });
    // A native personal channel owns a ticket and must confirm its final
    // observation before an ordinary party Begin. Keep the group load token
    // through that acknowledgement instead of treating it as a failed launch.
    if let Some(task) =
        crate::domains::ui::channels::personal_playback::exit_for_party(
            state, token,
        )
    {
        return task;
    }
    if let Some((link, occurrence)) =
        current(state).and_then(|r| Some((r.live()?, r.occurrence()?)))
        && link.playlist.is_some()
    {
        let Ok(connection) =
            state.companion_api.catalog_connection(authority.account_id)
        else {
            return fail_load(state);
        };
        let run = state.remote.run;
        return Task::perform(
            guest_playback::guest_video(
                connection,
                media.target(),
                Some((link, occurrence)),
                crate::domains::ui::catalog::playlist_bitrate(state),
            ),
            move |response| {
                DomainMessage::Remote(Message::Transport {
                    run,
                    message: Box::new(Message::Party(Box::new(
                        Input::SelectedVideo {
                            token,
                            authority: authority.clone(),
                            response,
                        },
                    ))),
                })
            },
        );
    }
    let read = state.api_service.hydrate_media_references(request);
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

fn selected_video(
    state: &mut State,
    token: Uuid,
    authority: ContentTaskAuthority,
    response: Option<std::sync::Arc<guest_playback::GuestVideo>>,
) -> Task<DomainMessage> {
    let Some(load) = state
        .remote
        .party
        .loading
        .as_ref()
        .filter(|l| l.token == token && l.attempt.is_none())
    else {
        return Task::none();
    };
    if view(state).reconnecting || view(state).browsing {
        return Task::none();
    }
    let player = &state.domains.player.state;
    if load.original_attempt != player.playback_attempt
        || load.previous_native != player.playback_generation
    {
        return exit_player(state, false);
    }
    let Some(room) = current(state) else {
        return Task::none();
    };
    let Some(target) = room.target() else {
        return Task::none();
    };
    let at = server_now(state).map_or(room.timeline.position_us, |now| {
        room.timeline.position_at(now)
    });
    // Opening the authorized file can take time. A later pause, seek,
    // queue edit or a different occurrence still wins up to the swap.
    if let Some((station, playing)) = load.queue
        && !queue_matches(state, room, station, playing)
    {
        return queue_changed(state);
    }
    let show_devices = adopting_queue(state);
    let Some(task) = response.and_then(|guest| {
        guest_playback::start_guest(state, authority, &guest, target, at / 1000)
    }) else {
        return fail_load(state);
    };
    state.remote.party.open = false;
    state.remote.party.page = Page::People;
    state.remote.controller.open = false;
    if show_devices {
        Task::batch([task, controller::update(state, Message::OpenController)])
    } else {
        task
    }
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
        return exit_player(state, false);
    }
    let Some(room) = current(state) else {
        return Task::none();
    };
    let Some(target) = room.media.as_ref().filter(|_| !view(state).browsing)
    else {
        return Task::none();
    };
    let id = media_id(target);
    let file = target.file;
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
        // Only a non-authorizing name UUID can describe a catalog cut.
        // Ordinary files are still checked first, including named ones.
        if file.get_version_num() != 5 {
            return fail_load(state);
        }
        let wanted = target.target();
        let Ok(connection) =
            state.companion_api.catalog_connection(authority.account_id)
        else {
            return fail_load(state);
        };
        let run = state.remote.run;
        return Task::perform(
            guest_playback::guest_video(connection, wanted, None, None),
            move |response| {
                DomainMessage::Remote(Message::Transport {
                    run,
                    message: Box::new(Message::Party(Box::new(
                        Input::SelectedVideo {
                            token,
                            authority: authority.clone(),
                            response,
                        },
                    ))),
                })
            },
        );
    };
    let matches = match &media {
        Media::Movie(m) => {
            !target.episode && m.file.id == file && m.id.0 == target.item
        }
        Media::Episode(e) => {
            target.episode && e.file.id == file && e.id.0 == target.item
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
    let result = crate::domains::ui::playback_ui::update::start(
        state,
        PlaybackMessage::PlayMediaWithOptions {
            id,
            position,
            start_paused: true,
        },
        crate::domains::ui::playback_ui::Starter::Party,
    );
    if before == state.domains.player.state.playback_attempt {
        return fail_load(state);
    }
    state.remote.party.open = false;
    state.remote.party.page = Page::People;
    state.remote.controller.open = false;
    result.task
}

/// Whether the panel asks what the party should do with a chosen title, or
/// which episode of a chosen series it should have.
#[cfg(test)]
pub(crate) fn offered(state: &State) -> bool {
    state.remote.party.open
        && matches!(state.remote.party.page, Page::Selection(_) | Page::Results)
}

/// Whether this screen still opens the party's title.
pub(crate) fn opening(state: &State) -> bool {
    state.remote.party.loading.is_some()
}

/// The attempt that just began opens the party's title.
pub(crate) fn started(state: &mut State) {
    let attempt = state.domains.player.state.playback_attempt;
    if let Some(load) = &mut state.remote.party.loading {
        load.attempt = Some(attempt);
    }
}

// A renderer's actual sample stays separate from both the timeline estimate
// and the state advertised for ordinary remote control.
pub(super) fn needs_tick(state: &State) -> bool {
    let v = view(state);
    (!state.remote.linked && v.available)
        || v.joining
        || v.publishing.is_some()
        || (v.channels && channels::has_renderer(state))
        || v.searching
        || v.choosing
        || v.routing.is_some()
        || active(state)
}

pub(super) fn tick(state: &mut State, tasks: &mut Vec<Task<DomainMessage>>) {
    if !state.remote.linked && view(state).available {
        tasks.push(disconnect(state));
    }
    if view(state).joining
        || view(state).searching
        || view(state).choosing
        || view(state).routing.is_some()
    {
        tasks.push(step(state, PartyInput::Tick));
    }
    channels::publish(state);
    if !active(state) || view(state).reconnecting || view(state).browsing {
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
        if source(state) != current(state).and_then(PartySnapshot::target) {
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
        || source(state) != room.target()
    {
        tasks.push(exit_player(state, false));
        return;
    }
    let (room, revision) = (room.room, room.revision);
    let story = &state.domains.player.state.story;
    if story.shared && story.open {
        // The frozen parent produces no fresh clock samples during a replay.
        // Never issue a correction intended for it to the temporary decoder.
        return;
    }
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
            tasks.push(exit_player(state, false));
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
    // The cache can run dry before the next position query completes.
    // A buffering state invalidates progress even with a retained sample.
    let step = if snapshot.state == Native::Buffering {
        follower.buffering(now, now)
    } else {
        let ahead = snapshot
            .buffer
            .cached_duration
            .filter(|_| {
                p.current_source
                    .as_ref()
                    .is_some_and(|s| s.uri().scheme() != "file")
            })
            .map(|value| value.as_micros() as u64);
        follower.advance_with_buffer(now, sample, ahead)
    };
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
    // Device lists and party pages share the pinned panel layout. Re-enter
    // at the tabs rather than inheriting a previous roster's scroll offset.
    let top = iced::widget::operation::scroll_to(
        "party-body",
        iced::widget::scrollable::AbsoluteOffset { x: 0., y: 0. },
    );
    if !active(state) && view(state).available && !view(state).joining {
        let first = if playing_here(state).is_some() {
            "party-start"
        } else if state.interface_mode.is_tenfoot() {
            "party-key-A"
        } else {
            "party-code"
        };
        Task::batch([top, request(state, PartyRequest::Discover), focus(first)])
    } else {
        top
    }
}

fn join(state: &mut State, input: PartyRequest) -> Task<DomainMessage> {
    if state.domains.player.state.current_media_id.is_some()
        || guest_playback::party_target(state).is_some()
    {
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
        Input::CancelChannel(token) => {
            return if state
                .remote
                .party
                .tuning
                .as_ref()
                .is_some_and(|t| t.token == token)
                || pending_listener(state).is_some_and(|(id, _)| id == token)
            {
                withdraw(state)
            } else {
                Task::none()
            };
        }
        Input::ChannelStep(step) => return channels::navigate(state, step),
        Input::Queue
            if current(state).and_then(PartySnapshot::live).is_some() =>
        {
            return open(state);
        }
        Input::Queue if active(state) && !is_open(state) => {
            state.remote.party.open = true;
            return programme::update(state, Input::Queue);
        }
        Input::Close => {
            state.remote.party.page = Page::People;
            return controller::update(state, Message::CloseController);
        }
        Input::SelectedVideo {
            token,
            authority,
            response,
        } => return selected_video(state, token, authority, response),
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
                let owned = owns_renderer(state);
                let task = exit_player(state, false);
                return if owned {
                    Task::batch([task, stop(state)])
                } else {
                    task
                };
            }
            if programme::back(state) {
                return Task::none();
            }
            hide(state);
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
            if view(state).continuous
                && state.domains.player.state.current_media_id.is_none()
            {
                return request(state, PartyRequest::Open { shared: true });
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
        // A stale button press queued by an earlier dialog is not a
        // confirmation of the track currently displayed.
        Input::ConfirmTrack(clicked) if !matches!(&state.remote.party.confirm,Some(Confirm::Playlist{id,..}) if *id==clicked) =>
        {
            return Task::none();
        }
        Input::Confirm
            if matches!(
                &state.remote.party.confirm,
                Some(Confirm::Playlist { .. })
            ) =>
        {
            return Task::none();
        }
        Input::Confirm | Input::ConfirmTrack(_) => {
            match state.remote.party.confirm.take() {
                Some(Confirm::End(room)) => {
                    return request(state, PartyRequest::End { room });
                }
                Some(Confirm::Playlist {
                    request: action, ..
                }) => {
                    // The question belongs to the exact programme the user saw.
                    let (room, occurrence, revision) = match &action {
                        PartyRequest::PlaylistPick {
                            room,
                            occurrence,
                            revision,
                            ..
                        }
                        | PartyRequest::ChannelStep {
                            room,
                            occurrence,
                            revision,
                            ..
                        } => (*room, *occurrence, *revision),
                        _ => return Task::none(),
                    };
                    if current(state).is_some_and(|r| {
                        r.room == room
                            && r.occurrence() == Some(occurrence)
                            && r.revision == revision
                            && r.can_control()
                            && r.live().is_some_and(|l| l.playlist.is_some())
                    }) && !view(state).reconnecting
                    {
                        state.remote.party.page = Page::People;
                        return request(state, action);
                    }
                    state.remote.party.notice =
                        Some("Playback changed. Select the track again.");
                    return Task::none();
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
            }
        }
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
                Input::Watch => return step(state, PartyInput::Watch),
                Input::Stop if room.can_stop() => {
                    return request(
                        state,
                        PartyRequest::Stop { room: id, revision },
                    );
                }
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
                Input::Share if room.code.is_some() => {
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
                Input::Transfer(member) if room.code.is_some() => confirm(
                    state,
                    Confirm::Transfer {
                        room: id,
                        revision,
                        member,
                    },
                    format!("party-host-{member}"),
                ),
                Input::End if room.code.is_some() => {
                    confirm(state, Confirm::End(id), "party-end")
                }
                Input::Leave
                    if room.code.is_some()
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
                other => return programme::update(state, other),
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
    let story = &state.domains.player.state.story;
    if view(state).browsing || (story.shared && story.open) {
        return None;
    }
    let item = room.media.as_ref()?.item;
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
        PlayerMessage::NextEpisode | PlayerMessage::PreviousEpisode
            if room.live().is_some() =>
        {
            let step = if matches!(input, PlayerMessage::PreviousEpisode) {
                LiveNavigation::Previous
            } else {
                LiveNavigation::Next
            };
            return Some(channels::navigate(state, step));
        }
        PlayerMessage::SetPlaybackSpeed(_)
        | PlayerMessage::EditionSelected(_)
        | PlayerMessage::NextEpisode
        | PlayerMessage::PreviousEpisode
        | PlayerMessage::SkipChannelTurn(_)
        | PlayerMessage::FinishLineup(_)
        | PlayerMessage::QueueJump(..)
        | PlayerMessage::ToggleShuffle
        | PlayerMessage::ToggleRepeat => {
            if room.live().is_some() {
                return Some(open(state));
            }
            let task = open(state);
            state.remote.party.notice = Some(
                "Choose titles in the party queue. Leave to change edition or speed.",
            );
            return Some(task);
        }
        _ => return None,
    };
    Some(control(state, action))
}

pub(super) fn open_controller(state: &mut State) {
    state.remote.party.open = false;
}

pub(super) fn hide(state: &mut State) {
    if is_open(state) && admitting(state) {
        let _ = exit_player(state, false);
    }
    state.remote.party.open = false;
    state.remote.party.return_focus = None;
    state.remote.party.details = None;
    state.remote.party.page = Page::People;
    state.remote.party.previous_page = None;
    state.remote.party.confirm = None;
    state.remote.party.code.clear();
}

pub(super) fn close_controller(state: &mut State) -> bool {
    if is_open(state)
        && (state.remote.party.confirm.take().is_some()
            || programme::back(state))
    {
        return true;
    }
    hide(state);
    false
}

#[cfg(test)]
pub(crate) fn test_client(state: &mut State) -> &mut PartyClient {
    &mut state.remote.party.client
}

/// The disposable server holds this player's real WebSocket. Deliver its
/// admitted snapshot to a decoder already paused at the party position.
#[cfg(all(test, feature = "mpv"))]
pub(crate) fn test_story_admission(
    state: &mut State,
    request: PartyRequest,
    snapshot: PartySnapshot,
    server_us: u64,
) {
    let remote = &mut state.remote;
    let boot = snapshot.timeline.clock_id;
    remote.boot = boot;
    remote.linked = true;
    let now = remote.us(Instant::now());
    assert!(remote.clock.observe(boot, now, server_us, server_us, now));
    let client = &mut remote.party.client;
    client.step(
        PartyInput::Welcome {
            boot,
            version: Some(PARTY_VERSION),
        },
        now,
    );
    let handshake = client.step(PartyInput::Request { request }, now);
    let ClientFrame::Intent { id: request, .. } = handshake.outgoing[0] else {
        panic!("admission");
    };
    client.step(
        PartyInput::Received {
            event: PartyEvent::Joined { request, snapshot },
        },
        now,
    );
    bind(state);
    assert!(story_room(state).is_some_and(|room| room.ready));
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

/// Observations for the native loopback test. Control and admission use the
/// live transport, including the confirmation ID generated by the view.
#[cfg(all(test, feature = "mpv", target_os = "linux"))]
pub(crate) fn test_listening(
    state: &State,
) -> (&PartyView, Option<Uuid>, Option<&'static str>) {
    let prompt = match &state.remote.party.confirm {
        Some(Confirm::Playlist { id, .. }) => Some(*id),
        _ => None,
    };
    (view(state), prompt, state.remote.party.notice)
}
