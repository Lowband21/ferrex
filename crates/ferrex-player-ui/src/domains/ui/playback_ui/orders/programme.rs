//! A projected working order for a channel is read-only. The same decoder
//! opens each occurrence but the channel owns its cursor and next-item rule.
use super::{persistence::Away, *};
use ferrex_core::api::types::{
    catalog::WorkingOrder,
    channels::{
        ChannelAdvanceReason, ChannelSessionStatus as Status,
        ProgrammeCommand as Command, programme::*,
    },
    collections::OrderedCollectionEntry as Card,
};
use ferrex_player_playback::contract::PlaybackState;
use std::time::Duration;

mod planner;
mod view;
use crate::domains::ui::channels::authoring::personal::model::ChannelRow;
pub use planner::Event;
pub(super) use planner::{directory, preview, update};
pub(super) use view::{dialog, forecast};

/// The directory and lineup editor belong to the signed-in Channels
/// surface. Starting a group replaces the personal player controller,
/// but must leave the guide and its in-flight reads intact.
#[derive(Default)]
pub(crate) struct ProgrammeGuide {
    screen: Option<planner::Screen>,
    query: Option<planner::Query>,
    rows: Vec<ChannelRow>,
    catalogue: Vec<ProgrammeSummary>,
    request: Option<Uuid>,
    refresh_failed: bool,
}

impl std::fmt::Debug for ProgrammeGuide {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProgrammeGuide")
            .field("rows", &self.rows.len())
            .field("loading", &self.request.is_some())
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
pub(super) struct Controller {
    live: Option<Live>,
}

impl Controller {
    // Resuming a retained output reissues the transport directive. Its
    // installed occurrence and the decoder's original play are unchanged.
    pub(super) fn offer(
        &self,
        queue: &Queue,
        play: Uuid,
    ) -> Option<(Uuid, Uuid)> {
        let l = self.live.as_ref()?;
        let session = &l.programme.session;
        let t = session.ticket.as_ref()?;
        let order = queue.order.state();
        let current = order.cursor?;
        (l.failure.is_none()
            && l.ending.is_none()
            && matches!(session.status, Status::Playing | Status::Paused)
            && current.play == play
            && !current.finished
            && current.occurrence == t.occurrence_id
            && order.id == session.id
            && t.server_generation == l.programme.mode.generation
            && t.channel_id == session.channel_id
            && t.session_id == session.id)
            .then_some((t.channel_id, t.directive_id))
    }

    pub(super) fn waiting(&self) -> bool {
        self.live
            .as_ref()
            .is_some_and(|l| l.sent.is_some() || l.after_sample.is_some())
    }

    pub(super) fn active(&self) -> bool {
        self.live.is_some()
    }
    /// When a command without an answer goes out again.
    pub(super) fn asks_again(&self) -> Option<Instant> {
        self.live.as_ref()?.away?.again
    }
    /// What the viewer asked for, or what comes next, waits for the server.
    pub(super) fn waits(&self) -> bool {
        self.live.as_ref().is_some_and(|l| {
            l.away.is_some()
                && (l.ending.is_some()
                    || l.sent.as_ref().is_some_and(Flight::moves))
        })
    }
    pub(super) fn independent(&self) -> bool {
        self.live
            .as_ref()
            .is_some_and(|live| live.programme.summary.independent)
    }
}

pub(super) struct Admission {
    info: Box<Programme>,
    device: Uuid,
    takeover: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    Eof,
    Previous,
    Next,
    Release,
    Failed,
}

#[derive(Clone)]
enum Flight {
    Transport(ProgrammeControl),
    Insert(ProgrammeInsertion),
}

impl Flight {
    /// It only tells how the item that plays goes on.
    fn reports(&self) -> bool {
        matches!(self, Self::Transport(control) if matches!(
            control.command,
            Command::Checkpoint { .. }
                | Command::Pause { .. }
                | Command::ResumeRetained { .. }
        ))
    }

    /// Something else plays after it, or nothing.
    fn moves(&self) -> bool {
        matches!(self, Self::Transport(_)) && !self.reports()
    }

    fn key(&self) -> Uuid {
        match self {
            Self::Transport(control) => control.command_id,
            Self::Insert(change) => change.change,
        }
    }

    fn action(self, channel: Uuid, boundary: bool) -> ProgrammeAction {
        match self {
            Self::Transport(request) => {
                let stop_at_boundary = boundary
                    && matches!(
                        request.command,
                        Command::Advance {
                            reason: ChannelAdvanceReason::Eof,
                            ..
                        }
                    );
                ProgrammeAction::Control {
                    channel,
                    request,
                    stop_at_boundary,
                }
            }
            Self::Insert(change) => ProgrammeAction::Insert(change),
        }
    }
}

pub(super) fn interrupt_offer(state: &mut State, items: Selection) {
    let Some(live) = state.orders.station.live.as_ref() else {
        return;
    };
    let Some(entry) = items.entries.first() else {
        return;
    };
    let Some(ticket) = live.programme.session.ticket.as_ref() else {
        return;
    };
    let session = &live.programme.session;
    let pending = session
        .lineup
        .entries
        .iter()
        .any(|row| row.source_media_id == ProgrammeMember::Once);
    let request = if items.entries.len() != 1 {
        Err("Choose a single item to play next in a channel.")
    } else if pending {
        Err(
            "This channel already has a one-time item. Let it finish before adding another.",
        )
    } else if items.source.is_some_and(|s| !s.record_history)
        && !live.programme.summary.independent
    {
        Err("This selection has history off. The channel records playback.")
    } else if !live.can_insert()
        || !matches!(session.status, Status::Playing | Status::Paused)
    {
        Err(
            "This channel is changing items. Try Play next again when it’s ready.",
        )
    } else {
        Ok((ticket.occurrence_id, entry.target))
    };
    let title = items.titles.first().cloned().unwrap_or_default();
    let label = if items.entries.len() == 1 {
        format!("“{title}”")
    } else {
        format!("{} entries starting with “{title}”", items.entries.len())
    };
    state.orders.ask(
        state.domains.player.state.playback_attempt,
        label,
        Confirmation::ChannelNext(Box::new(items), request),
    );
}

pub(super) fn interrupt(
    state: &mut State,
    occurrence: Uuid,
    item: PlayTarget,
) -> Task<DomainMessage> {
    let Some(live) = state.orders.station.live.as_mut() else {
        return Task::none();
    };
    let session = &live.programme.session;
    if !live.can_insert()
        || session
            .ticket
            .as_ref()
            .is_none_or(|t| t.occurrence_id != occurrence)
        || session
            .lineup
            .entries
            .iter()
            .any(|e| e.source_media_id == ProgrammeMember::Once)
    {
        state.orders.notice = Some(
            "The channel is updating. Open its lineup before adding another item.",
        );
        state.orders.reveal();
        return Task::none();
    }
    // Serialize the explicit change behind an in-flight position save.
    // Wait for its revisions. A new occurrence must never receive this item.
    live.after_sample = Some((occurrence, item));
    state.orders.notice = None;
    state.orders.reveal();
    drive(state, false)
}

struct Live {
    cover_key: Uuid,
    programme: Box<Programme>,
    device: Uuid,
    sent: Option<Flight>,
    /// What was sent got no answer. It goes out again by itself.
    away: Option<Away>,
    after_sample: Option<(Uuid, PlayTarget)>,
    stop_at_boundary: bool,
    /// The viewer heard of it.
    failure: Option<Failure>,
    ending: Option<End>,
    last_sent: Option<Instant>,
    report: Option<Sample>,
    sequence: u64,
}

impl Live {
    fn can_insert(&self) -> bool {
        self.failure.is_none()
            && self.after_sample.is_none()
            && self.ending.is_none()
            && self.sent.as_ref().is_none_or(Flight::reports)
    }

    fn next_insert(&mut self) -> Option<ProgrammeInsertion> {
        let (occurrence, item) = self.after_sample.take()?;
        let session = &self.programme.session;
        let ticket = session
            .ticket
            .as_ref()
            .filter(|t| t.occurrence_id == occurrence)?;
        if !matches!(self.ending, None | Some(End::Next | End::Eof))
            || !matches!(session.status, Status::Playing | Status::Paused)
            || session
                .lineup
                .entries
                .iter()
                .any(|row| row.source_media_id == ProgrammeMember::Once)
        {
            return None;
        }
        Some(ProgrammeInsertion {
            ticket: ticket.clone(),
            device: self.device,
            change: Uuid::new_v4(),
            mode_revision: self.programme.mode.revision,
            session_revision: session.revision,
            definition_revision: self.programme.summary.version.revision,
            item,
        })
    }
}

#[derive(Clone, Copy)]
struct Sample {
    generation: u64,
    ms: u64,
    duration: Option<u64>,
    paused: bool,
}

pub(super) fn begin(
    state: &mut State,
    admission: Admission,
) -> Task<DomainMessage> {
    let Admission {
        info,
        device,
        takeover,
    } = admission;
    let channel_id = info.summary.version.channel;
    let command = if takeover {
        Command::TakeOver { channel_id }
    } else if info.session.status == Status::Exhausted {
        Command::Start { channel_id }
    } else {
        Command::Resume { channel_id }
    };
    state.orders.install(None);
    state.orders.station.live = Some(Live {
        cover_key: Uuid::new_v4(),
        programme: info,
        device,
        sent: None,
        away: None,
        after_sample: None,
        stop_at_boundary: false,
        ending: None,
        failure: None,
        report: None,
        last_sent: None,
        sequence: 0,
    });
    issue(state, command)
}

fn queue(info: &Programme, ticket: &ProgrammeTicket) -> Option<(Queue, Start)> {
    let session = &info.session;
    if session.ticket.as_ref() != Some(ticket)
        || session.status != Status::Playing
        || info.mode.active_channel_id != Some(session.channel_id)
        || info.mode.generation != ticket.server_generation
    {
        return None;
    }
    let mut titles = HashMap::new();
    let entries = session
        .lineup
        .entries
        .iter()
        .map(|e| {
            titles.insert(e.occurrence_id, e.title.clone());
            PlayEntry {
                occurrence: e.occurrence_id,
                target: e.media_id,
                start: EntryStart::Beginning,
                block: None,
                source_entry: match e.source_media_id {
                    ProgrammeMember::Saved(id) => Some(id),
                    ProgrammeMember::Once => None,
                },
                priority: false,
            }
        })
        .collect();
    let order = PlayOrder::restore(WorkingOrder {
        id: session.id,
        source: Some(info.source),
        entries,
        blocks: vec![],
        original: vec![],
        repeat: QueueRepeat::Off,
        cursor: Some(PlayCursor {
            occurrence: ticket.occurrence_id,
            play: ticket.directive_id,
            position_ms: ticket.resume_position_ms,
            finished: false,
        }),
    })?;
    let start = order.resume()?;
    if start.entry.target != ticket.media_id
        || order.state().current_index() != Some(session.cursor)
    {
        return None;
    }
    Some((
        Queue {
            order,
            titles,
            managed: true,
            ..Default::default()
        },
        start,
    ))
}

fn issue(
    state: &mut State,
    command: Command<PlayTarget>,
) -> Task<DomainMessage> {
    let Some(live) = &mut state.orders.station.live else {
        return Task::none();
    };
    if live.sent.is_some() {
        return Task::none();
    }
    let request = ProgrammeControl {
        command_id: Uuid::new_v4(),
        device_id: live.device,
        command,
        expected_mode_revision: live.programme.mode.revision,
        expected_session_revision: Some(live.programme.session.revision),
        expected_definition_revision: Some(
            live.programme.summary.version.revision,
        ),
    };
    live.sent = Some(Flight::Transport(request));
    send(state)
}

pub(super) fn send(state: &mut State) -> Task<DomainMessage> {
    let binding = connection(state);
    let Some(live) = &mut state.orders.station.live else {
        return Task::none();
    };
    let Some(request) = live.sent.clone() else {
        return Task::none();
    };
    let key = request.key();
    let action = request.action(
        live.programme.summary.version.channel,
        live.stop_at_boundary,
    );
    if let Some(away) = &mut live.away {
        away.again = None;
    }
    let Some((connection, grant)) = binding else {
        return received(state, key, Err(Failure::Disconnected));
    };
    Task::perform(
        async move {
            let result = connection
                .channel_programme(&grant, action)
                .await
                .map_err(Failure::from)?;
            let ProgrammeReply::Controlled(receipt) = result else {
                return Err(Failure::Retry);
            };
            Ok(receipt)
        },
        move |answer| {
            msg(Action::Station(Box::new(Event::Receipt(key, answer))))
        },
    )
}

/// Match a gallery to the foremost lineup. Previews and the running
/// channel keep distinct image demand even over a personal queue.
pub(super) fn cover_cards(state: &State) -> Option<(Uuid, Uuid, &[Card])> {
    if !player::browsing_allowed(state) {
        return None;
    }
    match &state.domains.ui.state.channels.collection_guide.screen {
        Some(planner::Screen::Plan {
            accepted: Some(p), ..
        }) => Some((p.id, p.id, &p.cards)),
        Some(planner::Screen::Channel { info, .. }) => {
            Some((info.session.id, info.session.lineup.id, &info.cards))
        }
        _ => {
            let l = state.orders.station.live.as_ref()?;
            Some((l.programme.session.id, l.cover_key, &l.programme.cards))
        }
    }
}

/// An insertion or a new run can introduce entries that were absent at
/// admission. Refresh only those lineup changes, independently of transport.
fn refresh_display(state: &mut State) -> Task<DomainMessage> {
    let Some(live) = &mut state.orders.station.live else {
        return Task::none();
    };
    let info = &mut live.programme;
    let items = &info.session.lineup.entries;
    info.cards.retain(|row| {
        items
            .iter()
            .any(|e| e.occurrence_id == row.id && row.title == e.title)
    });
    if items.len() == info.cards.len() {
        return Task::none();
    }
    let key = Uuid::new_v4();
    live.cover_key = key;
    let channel = info.summary.version.channel;
    let Some((connection, grant)) = connection(state) else {
        return Task::none();
    };
    Task::perform(
        async move {
            let Ok(ProgrammeReply::Programme(fresh)) = connection
                .channel_programme(&grant, ProgrammeAction::Read { channel })
                .await
            else {
                return None;
            };
            Some(fresh)
        },
        move |reply| msg(Action::Station(Box::new(Event::Display(key, reply)))),
    )
}

fn display_received(
    state: &mut State,
    key: Uuid,
    fresh: Option<Box<Programme>>,
) {
    let Some(live) = state
        .orders
        .station
        .live
        .as_mut()
        .filter(|l| l.cover_key == key)
    else {
        return;
    };
    let Some(fresh) = fresh else { return };
    let expected = &live.programme.session;
    let current = &fresh.session;
    if current.id == expected.id
        && current.lineup.id == expected.lineup.id
        && current
            .lineup
            .entries
            .iter()
            .map(|e| (e.occurrence_id, e.media_id, &e.title))
            .eq(expected
                .lineup
                .entries
                .iter()
                .map(|e| (e.occurrence_id, e.media_id, &e.title)))
    {
        live.programme.cards = fresh.cards;
        live.cover_key = Uuid::new_v4();
    }
}

pub(super) fn received(
    state: &mut State,
    key: Uuid,
    result: Result<Box<ProgrammeReceipt>, Failure>,
) -> Task<DomainMessage> {
    let Some(live) = &mut state.orders.station.live else {
        return Task::none();
    };
    let Some(flight) = live.sent.as_ref().filter(|f| f.key() == key) else {
        return Task::none();
    };
    let preserve = matches!(flight,Flight::Transport(control) if matches!(control.command,Command::ResumeRetained{..}));
    let exit = matches!(flight,Flight::Transport(control) if matches!(control.command,Command::Exit{..}));
    let insert = matches!(flight, Flight::Insert(_));
    if !matches!(result, Err(Failure::Disconnected | Failure::Retry)) {
        live.away = None;
        if live.failure.take().is_some() {
            state.orders.notice = None;
        }
    }
    let response = match result {
        Ok(value) => value,
        Err(failure) => {
            let lost =
                matches!(failure, Failure::Changed | Failure::Unavailable);
            // A server that restarts takes its answers along. The same
            // command finds out what became of it, and the viewer hears
            // of it once if that takes too long.
            if !lost
                && (!Away::unanswered(&mut live.away) || live.failure.is_some())
            {
                return Task::none();
            }
            if insert && lost {
                // Rejecting the proposed item may leave the running
                // authority intact. Reconcile through its own checkpoint.
                live.sent = None;
                live.last_sent = None;
                state.orders.notice = Some(
                    "Couldn’t add this item. The programme or access changed.",
                );
                state.orders.panel = Panel::Current;
                return Task::none();
            }
            live.failure = Some(failure);
            state.orders.notice = Some(if lost {
                "Channel access or playback changed. Open Channels to check it again."
            } else {
                "Couldn’t confirm the channel position. Retry to keep this exact occurrence."
            });
            state.orders.panel = Panel::Current;
            if lost {
                return player::withdraw(state, true);
            }
            return Task::none();
        }
    };
    live.sent = None;
    live.last_sent = Some(Instant::now());
    live.programme.mode = response.mode;
    if let Some(session) = response.session.as_ref() {
        // Apply the server's projection to both open views. A one-time
        // insertion can change the count without editing the definition.
        let row = &mut live.programme.summary;
        row.position = session.cursor as u16;
        row.count = session.lineup.entries.len() as u16;
        row.status = session.status;
        row.installed_revision = session.lineup.definition_revision;
        row.session_revision = session.revision;
        if let Some(item) = state
            .domains
            .ui
            .state
            .channels
            .collection_guide
            .catalogue
            .iter_mut()
            .find(|item| item.version == row.version && !item.archived)
        {
            *item = row.clone();
        }
    }
    if exit
        || (live.stop_at_boundary
            && live.programme.mode.active_channel_id.is_none())
    {
        // An explicit switch first released the channel on this device.
        // Carry only that acknowledged mode revision into the new request.
        if let Some(Launch::Channel(next)) = state.orders.pending.as_mut() {
            next.info.mode = live.programme.mode.clone();
            next.takeover = false;
        }
        let owned = player::running_here(state);
        if owned && state.orders.pending.is_some() {
            state.orders.replacing_attempt =
                Some(state.domains.player.state.playback_attempt);
        }
        state.orders.install(None);
        state.orders.station.live = None;
        state.orders.stopping = false;
        if owned && state.orders.pending.is_none() {
            return super::super::ordinary::update_player(
                state,
                PlayerMessage::Stop,
            );
        }
        return Task::none();
    }
    let Some(session) = response.session else {
        live.ending = Some(End::Release);
        return Task::none();
    };
    live.programme.session = session;
    if insert {
        state.orders.notice = Some("Added once after the current item.");
        return refresh_display(state);
    }
    let info = &live.programme;
    if let Some(directive) = response.directive {
        if preserve {
            if let Some(sample) = live.report.as_mut() {
                sample.paused = false;
            }
            return Task::none();
        }
        if let Some((order, start)) = queue(info, &directive) {
            live.report = None;
            live.sequence = 0;
            if player::running_here(state) {
                state.orders.replacing_attempt =
                    Some(state.domains.player.state.playback_attempt);
            }
            state.orders.install(Some(order));
            state.orders.pending = Some(Launch::Start(start));
            state.orders.failed = None;
            return refresh_display(state);
        }
        live.ending = Some(End::Failed);
    }
    if info.session.status == Status::NeedsAttention {
        state.orders.panel = Panel::Current;
        state.orders.notice =
            Some("This item can’t play here. Skip it or leave the channel.");
        live.report = None;
        live.ending = None;
        live.sequence = 0;
        // Next may have been pressed while a real decoder was still
        // running. A withheld successor owns no renderer. Never bind
        // the previous item's clock to its ticket or send an EOF twice.
        let stop = player::running_here(state);
        state.orders.install(None);
        state.orders.pending = None;
        state.orders.stopping = false;
        if stop {
            return super::super::ordinary::update_player(
                state,
                PlayerMessage::Stop,
            );
        }
    } else if info.session.status == Status::Exhausted {
        live.ending = Some(End::Release);
        state.orders.notice = Some("End of channel.");
        state.orders.panel = Panel::Current;
    }
    Task::none()
}

pub(super) fn observe(state: &mut State, ended: bool) {
    let stop_at_boundary = ended && bridge::sleep_after(state);
    let Some(live) = &mut state.orders.station.live else {
        return;
    };
    let p = &state.domains.player.state;
    if !state
        .orders
        .current
        .as_ref()
        .and_then(|q| q.running)
        .is_some_and(|r| r.attempt == p.playback_attempt)
    {
        return;
    }
    if let Some(s) = p.playback_snapshot()
        && s.first_playing_position.is_some()
        && s.generation == p.playback_generation
        && (ended
            || matches!(
                s.state,
                PlaybackState::Playing | PlaybackState::Paused
            ))
    {
        let duration =
            s.duration.map(|t| t.as_millis() as u64).filter(|n| *n > 0);
        let ms =
            (s.position.as_millis() as u64).min(duration.unwrap_or(u64::MAX));
        live.report = Some(Sample {
            generation: s.generation.get(),
            ms,
            duration,
            paused: s.state == PlaybackState::Paused,
        });
    }
    if ended && live.ending.is_none() {
        live.ending = Some(End::Eof);
        live.stop_at_boundary = stop_at_boundary;
        state.orders.stopping = true;
        state.orders.browsing = super::super::background::browsing(state);
    }
}

pub(super) fn failed(state: &mut State) {
    if let Some(live) = &mut state.orders.station.live {
        live.ending = Some(End::Failed);
    }
}

pub(super) fn navigate(state: &mut State, next: bool) -> Task<DomainMessage> {
    let Some(live) = &mut state.orders.station.live else {
        return Task::none();
    };
    if live.ending.is_some()
        || live.failure.is_some()
        || state.orders.pending.is_some()
        || state.orders.opening.is_some()
    {
        return Task::none();
    }
    live.ending = Some(if next { End::Next } else { End::Previous });
    drive(state, false)
}

pub(super) fn drive(state: &mut State, release: bool) -> Task<DomainMessage> {
    observe(state, false);
    let Some(live) = &mut state.orders.station.live else {
        return Task::none();
    };
    if release {
        live.ending = Some(End::Release);
    }
    if live.away.is_some_and(Away::due) {
        return send(state);
    }
    if live.sent.is_some() || live.failure.is_some() {
        return Task::none();
    }
    let ticket = live.programme.session.ticket.clone();
    let status = live.programme.session.status;
    let running = state
        .orders
        .current
        .as_ref()
        .is_some_and(|q| q.running.is_some());
    if !running
        && live.ending.is_none()
        && status != Status::NeedsAttention
        && state.orders.opening.is_none()
        && state.orders.pending.is_none()
    {
        live.ending = Some(End::Release);
    }
    if live.after_sample.is_some() {
        if let Some(change) = live.next_insert() {
            live.sent = Some(Flight::Insert(change));
            return send(state);
        }
        if !release {
            state.orders.notice =
                Some("The current item changed. Nothing was added.");
        }
    }
    // Manual navigation allocates a new viewing, including when going
    // forward again after Previous. A skip at the end can exhaust the list.
    let can_step = live.programme.session.cursor + 1
        < live.programme.session.lineup.entries.len()
        && matches!(status, Status::Playing | Status::Paused);
    let mut observation = || {
        if status != Status::Playing {
            return None;
        }
        let sample = live.report?;
        live.sequence = live.sequence.checked_add(1)?;
        Some(ProgrammeObservation {
            ticket: ticket.clone()?,
            local_engine_generation: sample.generation,
            event_sequence: live.sequence,
            position_ms: sample.ms,
            duration_ms: sample.duration,
        })
    };
    let command = match live.ending.take() {
        Some(End::Release) => Command::Exit {
            observation: observation(),
        },
        Some(End::Eof) => match (ticket.clone(), observation()) {
            (Some(ticket), Some(observation)) => Command::Advance {
                ticket,
                reason: ChannelAdvanceReason::Eof,
                observation: Some(observation),
            },
            _ => Command::Exit { observation: None },
        },
        Some(End::Next) if can_step => match ticket.clone() {
            Some(ticket) => Command::NextItem {
                ticket,
                observation: observation(),
            },
            None => return Task::none(),
        },
        Some(End::Next) => match ticket.clone() {
            Some(ticket) => Command::Advance {
                ticket,
                reason: ChannelAdvanceReason::UserSkip,
                observation: observation(),
            },
            None => return Task::none(),
        },
        Some(End::Previous) => match ticket.clone() {
            Some(ticket) => Command::PreviousItem {
                ticket,
                observation: observation(),
            },
            None => return Task::none(),
        },
        Some(End::Failed) => match ticket.clone() {
            Some(ticket) => Command::LoadFailed { ticket },
            None => Command::Exit { observation: None },
        },
        None => {
            let Some(report) = live.report.filter(|_| running) else {
                return Task::none();
            };
            if status == Status::Paused && !report.paused {
                let Some(ticket) = ticket else {
                    return Task::none();
                };
                Command::ResumeRetained { ticket }
            } else if status == Status::Playing && report.paused {
                let Some(observation) = observation() else {
                    return Task::none();
                };
                Command::Pause { observation }
            } else if status == Status::Playing
                && live
                    .last_sent
                    .is_none_or(|t| t.elapsed() >= Duration::from_secs(10))
            {
                let Some(observation) = observation() else {
                    return Task::none();
                };
                Command::Checkpoint { observation }
            } else {
                return Task::none();
            }
        }
    };
    issue(state, command)
}
pub(crate) fn guide_rows(state: &State) -> &[ChannelRow] {
    if player::browsing_allowed(state) {
        &state.domains.ui.state.channels.collection_guide.rows
    } else {
        &[]
    }
}

pub(crate) fn guide_card(state: &State, id: Uuid) -> Option<&ProgrammeSummary> {
    if !player::browsing_allowed(state) {
        return None;
    }
    if let Some(live) = state
        .orders
        .station
        .live
        .as_ref()
        .filter(|l| l.programme.summary.version.channel == id)
    {
        return Some(&live.programme.summary);
    }
    state
        .domains
        .ui
        .state
        .channels
        .collection_guide
        .catalogue
        .iter()
        .find(|item| item.version.channel == id)
}

pub(crate) fn guide_playing(state: &State, id: Uuid) -> bool {
    player::offered(state)
        && state
            .orders
            .station
            .live
            .as_ref()
            .is_some_and(|l| l.programme.summary.version.channel == id)
}

pub(crate) fn view_channel(
    state: &mut State,
    id: Uuid,
) -> Option<Task<DomainMessage>> {
    guide_card(state, id)?;
    Some(update(state, Event::Open(id)))
}

pub(crate) fn load_channels(state: &mut State) -> Task<DomainMessage> {
    if !player::browsing_allowed(state) {
        return Task::none();
    }
    let Some((connection, grant)) = connection(state) else {
        return Task::none();
    };
    let key = Uuid::new_v4();
    let guide = &mut state.domains.ui.state.channels.collection_guide;
    guide.request = Some(key);
    guide.refresh_failed = false;
    Task::perform(
        async move {
            match connection
                .channel_programme(&grant, ProgrammeAction::Directory)
                .await
                .map_err(Failure::from)?
            {
                ProgrammeReply::Directory(rows) => Ok(rows),
                _ => Err(Failure::Retry),
            }
        },
        move |result| msg(Action::Station(Box::new(Event::Guide(key, result)))),
    )
}

impl ProgrammeGuide {
    pub(crate) fn loading(&self) -> bool {
        self.request.is_some()
    }
    pub(crate) fn refresh_failed(&self) -> bool {
        self.refresh_failed
    }

    fn receive(
        &mut self,
        key: Uuid,
        result: Result<Vec<ProgrammeSummary>, Failure>,
    ) {
        if self.request != Some(key) {
            return;
        }
        self.request = None;
        // A pre-programme server has no companion directory. Do not show an
        // error or retain names from a directory that is no longer accessible.
        let rows = match result {
            Ok(rows) => rows,
            Err(Failure::Unavailable) => vec![],
            Err(_) => {
                self.refresh_failed = true;
                return;
            }
        };
        self.refresh_failed = false;
        self.rows = rows
            .iter()
            .map(|record| ChannelRow {
                id: record.version.channel,
                title: record.selection.title.clone(),
                personal: false,
                archived: record.archived,
            })
            .collect();
        self.catalogue = rows;
    }
}

#[cfg(test)]
mod guide_tests {
    use super::*;

    #[test]
    fn a_late_reply_cannot_empty_the_guide_or_end_a_refresh() {
        let mut guide = ProgrammeGuide::default();
        let current = Uuid::new_v4();
        guide.request = Some(current);
        guide.rows.push(ChannelRow {
            id: Uuid::new_v4(),
            title: "Signals".into(),
            personal: false,
            archived: false,
        });
        guide.receive(Uuid::new_v4(), Ok(vec![]));
        assert!(guide.loading());
        assert_eq!(guide.rows.len(), 1);
        guide.receive(current, Err(Failure::Disconnected));
        assert!(!guide.loading());
        assert!(guide.refresh_failed());
        assert_eq!(guide.rows.len(), 1);
        guide.request = Some(current);
        guide.receive(current, Err(Failure::Unavailable));
        assert!(guide.rows.is_empty());
        assert!(!guide.refresh_failed());
    }
}

#[cfg(test)]
mod outage_tests {
    use super::*;
    use serde_json::{Value, json};

    /// The first of two songs plays in a channel that was made of a collection.
    fn state() -> State {
        let entry = || {
            json!({
                "title": "Song",
                "duration_ms": null,
                "resume_position_ms": 0,
                "occurrence_id": Uuid::new_v4(),
                "media_id": PlayTarget::catalog(ItemRef {
                    library: LibraryId(Uuid::new_v4()),
                    item: ferrex_core::api::types::catalog::ItemId(
                        Uuid::new_v4(),
                    ),
                }),
                "source_media_id": { "saved": Uuid::new_v4() },
            })
        };
        let channel = Uuid::new_v4();
        let programme: Value = json!({
            "summary": {
                "archived": false,
                "version": { "channel": channel, "revision": 1 },
                "selection": {
                    "title": "Evening",
                    "collection": Uuid::new_v4(),
                    "revision": 1,
                    "offset": 0,
                    "limit": 2,
                    "independent": false,
                },
                "independent": false,
                "position": 0,
                "count": 2,
                "status": "playing",
                "installed_revision": 1,
                "session_revision": 1,
            },
            "source": {
                "collection": null, "revision": null, "record_history": true,
            },
            "session": {
                "id": Uuid::new_v4(),
                "channel_id": channel,
                "revision": 1,
                "lineup": {
                    "id": Uuid::new_v4(),
                    "definition_revision": 1,
                    "content_hash": "",
                    "entries": [entry(), entry()],
                },
                "cursor": 0,
                "position_ms": 0,
                "duration_ms": null,
                "status": "playing",
                "ticket": null,
                "last_engine_generation": null,
                "last_event_sequence": null,
            },
            "mode": {
                "revision": 1,
                "active_channel_id": channel,
                "device_id": null,
                "generation": 1,
            },
        });
        let mut state = State::new("http://127.0.0.1:9".into());
        drop(begin(
            &mut state,
            Admission {
                info: Box::new(serde_json::from_value(programme).unwrap()),
                device: Uuid::new_v4(),
                takeover: false,
            },
        ));
        state
    }

    fn live(state: &mut State) -> &mut Live {
        state.orders.station.live.as_mut().unwrap()
    }

    #[tokio::test]
    async fn a_command_without_an_answer_goes_out_again_by_itself() {
        let mut state = state();
        // Nothing can answer it, as there is no connection.
        let key = live(&mut state).sent.as_ref().unwrap().key();
        for failure in [Failure::Retry, Failure::Disconnected] {
            assert!(live(&mut state).failure.is_none());
            assert!(state.orders.notice.is_none());
            assert_eq!(state.orders.panel, Panel::Closed);
            assert!(state.orders.waits(), "the channel does not begin");
            let again = state.orders.station.asks_again().unwrap();
            drop(drive(&mut state, false));
            let same = state.orders.station.asks_again();
            assert_eq!(same, Some(again), "the pause is not over yet");
            live(&mut state).away.as_mut().unwrap().again =
                Some(Instant::now());
            drop(drive(&mut state, false));
            assert!(state.orders.station.asks_again().unwrap() > again);
            drop(received(&mut state, key, Err(failure)));
            assert_eq!(live(&mut state).sent.as_ref().unwrap().key(), key);
        }

        // That takes too long. The viewer hears of it once.
        let away = live(&mut state).away.as_mut().unwrap();
        away.since = away.since.checked_sub(PATIENCE).unwrap();
        drop(received(&mut state, key, Err(Failure::Retry)));
        assert!(live(&mut state).failure.is_some());
        assert!(state.orders.notice.is_some());
        assert_eq!(state.orders.panel, Panel::Current);
        state.orders.panel = Panel::Closed;
        drop(received(&mut state, key, Err(Failure::Retry)));
        assert_eq!(state.orders.panel, Panel::Closed);

        // It still goes on by itself, and an answer ends it.
        assert!(state.orders.station.asks_again().is_some());
        let info = &live(&mut state).programme;
        let receipt = ProgrammeReceipt {
            mode: info.mode.clone(),
            session: Some(info.session.clone()),
            directive: None,
        };
        drop(received(&mut state, key, Ok(Box::new(receipt))));
        assert!(live(&mut state).sent.is_none());
        assert!(live(&mut state).failure.is_none());
        assert!(state.orders.notice.is_none());
        assert!(state.orders.station.asks_again().is_none());
        assert!(!state.orders.waits());
    }

    #[tokio::test]
    async fn a_report_of_what_plays_keeps_nobody_waiting() {
        let mut state = state();
        let live = live(&mut state);
        let session = &live.programme.session;
        let item = &session.lineup.entries[0];
        let ticket = ProgrammeTicket {
            directive_id: Uuid::new_v4(),
            channel_id: session.channel_id,
            session_id: session.id,
            occurrence_id: item.occurrence_id,
            server_generation: 1,
            lease_epoch: None,
            media_id: item.media_id,
            resume_position_ms: 0,
        };
        let Some(Flight::Transport(control)) = &mut live.sent else {
            panic!("the channel begins");
        };
        control.command = Command::Checkpoint {
            observation: ProgrammeObservation {
                ticket,
                local_engine_generation: 1,
                event_sequence: 1,
                position_ms: 9_000,
                duration_ms: None,
            },
        };
        assert!(live.away.is_some() && !state.orders.waits());
        // Now the item has ended, and the next one waits behind that report.
        self::live(&mut state).ending = Some(End::Eof);
        assert!(state.orders.waits());
    }
}
