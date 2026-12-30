//! A private screening has exactly one authenticated account, one channel
//! delivery and any number of physical screens. The room, not its first
//! decoder, identifies that delivery. A host change leaves the ticket, turn,
//! viewing binding and saved cursor alone. The ordinary screen ledger checks
//! the actual decoder before forwarding its observation here.
use super::*;
use crate::{
    api::types::sharing::SharingVisibility,
    database::repositories::transaction_retry::{
        TransactionIsolation, retry_transaction,
    },
    domain::{
        content_access::AuthorizedCorpus,
        watch::{OrdinaryViewingObservationRequest, OrdinaryViewingTerminal},
    },
};

type Tx<'a> = Transaction<'a, Postgres>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrivateChannelChange {
    Start,
    Current(Uuid),
    Previous(Uuid),
    Next(Uuid),
    NextTurn(Uuid),
    Finished(Uuid),
}

/// Only programme metadata crosses into Sync Play. The channel playback
/// ticket never leaves the repository via a room or a device prompt.
#[derive(Debug)]
pub enum PrivateProgramme {
    Playing {
        title: String,
        media: MediaID,
        occurrence: Uuid,
        position_ms: u64,
        previous: bool,
        next: bool,
        next_turn: bool,
    },
    Empty,
    // A solo or legacy player holds an unexpired reservation.
    Native,
    Busy,
    // The renderer's Finished and its identified EOF use separate links.
    AwaitingEof,
}

#[derive(Clone, Copy)]
enum Action {
    Start,
    Previous,
    Next,
    NextTurn,
    Finished,
    Checkpoint {
        position_ms: u64,
        duration_ms: Option<u64>,
        ended: bool,
    },
}

struct Delivery {
    room: Uuid,
    channel: Uuid,
    owner: Uuid,
    mode: ChannelMode,
    command_id: Uuid,
}

impl Delivery {
    // A logical delivery must survive revocation of a single physical
    // device. Never accept this identity or the ticket from the remote peer.
    fn device(&self) -> Uuid {
        Uuid::new_v5(&self.room, b"channel delivery")
    }

    fn occurrence(&self, ticket: &ChannelPlaybackTicket) -> Uuid {
        Uuid::new_v5(&self.room, ticket.directive_id.as_bytes())
    }

    fn check(
        &self,
        ticket: &ChannelPlaybackTicket,
        occurrence: Uuid,
    ) -> std::result::Result<(), &'static str> {
        if self.mode.active_channel_id != Some(self.channel)
            || self.mode.device_id != Some(self.device())
            || ticket.channel_id != self.channel
            || self.mode.generation != ticket.server_generation
            || self.occurrence(ticket) != occurrence
        {
            return Err("watch_channel_play_changed");
        }
        Ok(())
    }

    async fn bind(
        &self,
        tx: &mut Tx<'_>,
        mode: &ChannelMode,
        ticket: &ChannelPlaybackTicket,
        action: Action,
        prior: Option<Uuid>,
    ) -> Result<()> {
        let mut renderer = presence::Renderer::private(
            ticket,
            self.room,
            matches!(action, Action::Checkpoint { ended: true, .. }),
        );
        if !matches!(action, Action::Checkpoint { .. }) {
            renderer.advanced_from = prior;
        }
        presence::save(tx, self.owner, mode, Some(renderer)).await
    }
}

impl PostgresChannelRepository {
    /// A room outlives any one screen. Only retire its logical delivery after
    /// the final seat and any in-flight observations have drained. Never clear
    /// a replacement delivery, even if it reopened the same title.
    pub async fn release_private_channel(
        &self,
        owner: Uuid,
        room: Uuid,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let selection = self.lock_selection(owner, &mut tx).await?;
        if selection.renderer.and_then(|r| r.room) == Some(room) {
            self.release_user_in_transaction(&mut tx, owner).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn private_channel(
        &self,
        viewer: &AuthorizedCorpus,
        channel: Uuid,
        room: Uuid,
        change: PrivateChannelChange,
    ) -> Result<PrivateProgramme> {
        let command_id = Uuid::now_v7();
        retry_transaction(
            &self.pool,
            TransactionIsolation::RepeatableRead,
            "channel_retry",
            |tx| {
                let repo = self.clone();
                let viewer = viewer.clone();
                Box::pin(async move {
                    let owner = viewer.account_id();
                    let selection = repo.lock_selection(owner, tx).await?;
                    if !Self::audience_on(tx, owner, &[channel])
                        .await?
                        .get(&channel)
                        .is_some_and(|a| {
                            a.is_owner
                                && a.visibility == SharingVisibility::Private
                        })
                        || repo
                            .authorized_channel_ids_in_transaction(
                                tx,
                                &viewer,
                                &[channel],
                            )
                            .await?
                            .is_empty()
                    {
                        return Err(not_found());
                    }
                    let renderer = selection.renderer;
                    let assigned = renderer.and_then(|r| r.room);
                    let same = assigned == Some(room)
                        && selection.mode.active_channel_id == Some(channel);
                    use PrivateChannelChange::*;
                    let (expected, action) = match change {
                        // A simultaneous tune for another channel lost this account's reservation.
                        Start if !same && assigned == Some(room) => {
                            return Ok(PrivateProgramme::Busy);
                        }
                        Start if !same => {
                            if assigned.is_none()
                                && selection.occupied(Utc::now().timestamp())
                            {
                                return Ok(PrivateProgramme::Native);
                            }
                            (None, Some(Action::Start))
                        }
                        _ if !same => {
                            return Err(conflict("watch_channel_play_changed"));
                        }
                        Start => (None, None),
                        Current(id) => (Some(id), None),
                        // The caller may have disconnected after COMMIT but before
                        // the hub saw the result. Give its successor the committed
                        // programme without taking another step.
                        Previous(id) | Next(id) | NextTurn(id)
                        | Finished(id)
                            if renderer.and_then(|r| r.advanced_from)
                                == Some(id) =>
                        {
                            (None, None)
                        }
                        Previous(id) => (Some(id), Some(Action::Previous)),
                        Next(id) => (Some(id), Some(Action::Next)),
                        NextTurn(id) => (Some(id), Some(Action::NextTurn)),
                        Finished(id) => {
                            if !renderer.is_some_and(|r| r.ended) {
                                return Ok(PrivateProgramme::AwaitingEof);
                            }
                            (Some(id), Some(Action::Finished))
                        }
                    };
                    let delivery = Delivery {
                        room,
                        channel,
                        owner,
                        mode: selection.mode,
                        command_id,
                    };
                    repo.private_command_on(tx, &delivery, expected, action)
                        .await
                })
            },
        )
        .await
    }

    // Called only after validating the registered physical delivery, its
    // revision and event sequence. A delayed Stop from a previous room or
    // title can close that delivery but cannot mutate the current schedule.
    pub(crate) async fn checkpoint_private_on(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        screen: ChannelScreen,
        request: &OrdinaryViewingObservationRequest,
    ) -> Result<()> {
        let owner = corpus.account_id();
        let selection = self.lock_selection(owner, tx).await?;
        let Some(renderer) = selection.renderer else {
            return Ok(());
        };
        let Some(room) = screen.private_room else {
            return Ok(());
        };
        if renderer.ended
            || selection.mode.active_channel_id != Some(screen.channel)
            || !renderer.matches_play(room, screen.occurrence)
            || !Self::audience_on(tx, owner, &[screen.channel])
                .await?
                .get(&screen.channel)
                .is_some_and(|a| {
                    a.is_owner && a.visibility == SharingVisibility::Private
                })
        {
            return Ok(());
        }
        let delivery = Delivery {
            room,
            channel: screen.channel,
            owner,
            mode: selection.mode,
            command_id: Uuid::new_v5(&room, request.command_id.as_bytes()),
        };
        let sample = Action::Checkpoint {
            position_ms: request.position_ms,
            duration_ms: request.duration_ms,
            ended: request.terminal == OrdinaryViewingTerminal::Eof,
        };
        self.private_command_on(
            tx,
            &delivery,
            Some(screen.occurrence),
            Some(sample),
        )
        .await?;
        Ok(())
    }

    async fn private_command_on(
        &self,
        tx: &mut Tx<'_>,
        d: &Delivery,
        expected: Option<Uuid>,
        action: Option<Action>,
    ) -> Result<PrivateProgramme> {
        if Self::personal_kind_on(tx, d.owner, d.channel).await? {
            self.private_personal_on(tx, d, expected, action).await
        } else {
            self.private_finite_on(tx, d, expected, action).await
        }
    }

    async fn private_finite_on(
        &self,
        tx: &mut Tx<'_>,
        d: &Delivery,
        expected: Option<Uuid>,
        action: Option<Action>,
    ) -> Result<PrivateProgramme> {
        let item = self.connected_finite_on(tx, d.owner, d.channel).await?;
        let mut session = item.session;
        if let Some(expected) = expected {
            d.check(session.ticket.as_ref().ok_or_else(not_found)?, expected)
                .map_err(conflict)?;
        }
        if let Some(action) = action {
            let channel_id = d.channel;
            let current = || session.ticket.clone().ok_or_else(not_found);
            let observation =
                |ticket: ChannelPlaybackTicket, position_ms, duration_ms| {
                    ChannelPlaybackObservation {
                        local_engine_generation: ticket.server_generation,
                        event_sequence: d.mode.revision.saturating_add(1),
                        ticket,
                        position_ms,
                        duration_ms,
                    }
                };
            let command = match action {
                // A definition edit does not opt this room into the new lineup.
                // Keep the current run until the viewer explicitly adopts it.
                Action::Start
                    if d.mode.active_channel_id.is_none()
                        && session.has_started
                        && session.status == ChannelSessionStatus::Paused =>
                {
                    ChannelCommand::Resume { channel_id }
                }
                Action::Start if d.mode.active_channel_id.is_none() => {
                    ChannelCommand::Start { channel_id }
                }
                Action::Start => ChannelCommand::TakeOver { channel_id },
                Action::Previous => ChannelCommand::PreviousItem {
                    ticket: current()?,
                    observation: None,
                },
                Action::NextTurn => {
                    return Err(conflict("watch_channel_play_changed"));
                }
                // The hub offers manual Next only with a successor. A terminal
                // report can outlive its HTTP observation on the final title.
                // End the lineup without manufacturing history in that case.
                Action::Next
                    if session.cursor + 1 == session.lineup.entries.len() =>
                {
                    ChannelCommand::Advance {
                        ticket: current()?,
                        reason: ChannelAdvanceReason::UserSkip,
                        observation: None,
                    }
                }
                Action::Next => ChannelCommand::NextItem {
                    ticket: current()?,
                    observation: None,
                },
                Action::Checkpoint {
                    position_ms,
                    duration_ms,
                    ..
                } => ChannelCommand::Checkpoint {
                    observation: observation(
                        current()?,
                        position_ms,
                        duration_ms,
                    ),
                },
                Action::Finished => ChannelCommand::Advance {
                    ticket: current()?,
                    reason: ChannelAdvanceReason::Eof,
                    observation: Some(observation(
                        current()?,
                        session.position_ms,
                        session.duration_ms,
                    )),
                },
            };
            let response = self
                .command_with_source_in_transaction(
                    tx,
                    d.owner,
                    ChannelCommandRequest {
                        command_id: d.command_id,
                        device_id: d.device(),
                        expected_mode_revision: d.mode.revision,
                        expected_session_revision: Some(session.revision),
                        expected_definition_revision: Some(
                            item.definition.revision,
                        ),
                        command,
                    },
                    Some(COLLECTION_SOURCE_VERSION),
                )
                .await?;
            session = response.session.ok_or_else(not_found)?;
            if session.status != ChannelSessionStatus::Playing {
                if response.mode.device_id == Some(d.device()) {
                    self.release_user_in_transaction(tx, d.owner).await?;
                }
                return Ok(PrivateProgramme::Empty);
            }
            d.bind(
                tx,
                &response.mode,
                session.ticket.as_ref().ok_or_else(not_found)?,
                action,
                expected,
            )
            .await?;
        }
        let ticket = session.ticket.as_ref().ok_or_else(not_found)?;
        Ok(PrivateProgramme::Playing {
            title: item.definition.preview.request.title,
            media: ticket.media_id,
            occurrence: d.occurrence(ticket),
            position_ms: session.position_ms,
            previous: session.cursor > 0,
            next: session.cursor + 1 < session.lineup.entries.len(),
            next_turn: false,
        })
    }

    async fn private_personal_on(
        &self,
        tx: &mut Tx<'_>,
        d: &Delivery,
        expected: Option<Uuid>,
        action: Option<Action>,
    ) -> Result<PrivateProgramme> {
        let item = self.load_personal_on(tx, d.owner, d.channel).await?;
        let mut session = item.session;
        if let Some(expected) = expected {
            d.check(
                &session.ticket.as_ref().ok_or_else(not_found)?.ticket,
                expected,
            )
            .map_err(conflict)?;
        }
        if let Some(action) = action {
            let current = || session.ticket.clone().ok_or_else(not_found);
            let observation = |ticket: PersonalChannelPlaybackTicket,
                               position_ms,
                               duration_ms| {
                PersonalChannelPlaybackObservation {
                    local_engine_generation: ticket.ticket.server_generation,
                    event_sequence: d.mode.revision.saturating_add(1),
                    ticket,
                    position_ms,
                    duration_ms,
                }
            };
            let command = match action {
                Action::Start => PersonalChannelCommand::TakeOver {
                    channel_id: d.channel,
                },
                Action::Previous => PersonalChannelCommand::PreviousItem {
                    ticket: current()?,
                    observation: None,
                },
                Action::NextTurn if session.can_skip_turn() => {
                    PersonalChannelCommand::SkipTurn {
                        ticket: current()?,
                        observation: None,
                    }
                }
                Action::NextTurn => {
                    return Err(conflict("watch_channel_play_changed"));
                }
                Action::Next => PersonalChannelCommand::NextItem {
                    ticket: current()?,
                    observation: None,
                },
                Action::Checkpoint {
                    position_ms,
                    duration_ms,
                    ..
                } => PersonalChannelCommand::Checkpoint {
                    observation: observation(
                        current()?,
                        position_ms,
                        duration_ms,
                    ),
                },
                Action::Finished => PersonalChannelCommand::CompleteItem {
                    ticket: current()?,
                    reason: PersonalCompletionReason::Eof,
                    observation: observation(
                        current()?,
                        session.position_ms,
                        session.duration_ms,
                    ),
                },
            };
            let response = self
                .personal_command_in_transaction(
                    tx,
                    d.owner,
                    PersonalChannelCommandRequest {
                        command_id: d.command_id,
                        device_id: d.device(),
                        expected_mode_revision: d.mode.revision,
                        expected_session_revision: Some(session.revision),
                        expected_definition_revision: Some(
                            item.definition.revision,
                        ),
                        command,
                    },
                    ChannelNegotiation {
                        collection_source_version: Some(
                            COLLECTION_SOURCE_VERSION,
                        ),
                        personal_channels_version: Some(
                            PERSONAL_CHANNELS_VERSION,
                        ),
                    },
                )
                .await?;
            session = response.session.ok_or_else(not_found)?;
            if session.status != PersonalSessionStatus::Playing {
                if response.mode.device_id == Some(d.device()) {
                    self.release_user_in_transaction(tx, d.owner).await?;
                }
                return Ok(PrivateProgramme::Empty);
            }
            d.bind(
                tx,
                &response.mode,
                &session.ticket.as_ref().ok_or_else(not_found)?.ticket,
                action,
                expected,
            )
            .await?;
        }
        let ticket = &session.ticket.as_ref().ok_or_else(not_found)?.ticket;
        if session.item_withdrawn(ticket.occurrence_id) {
            return Err(not_found());
        }
        Ok(PrivateProgramme::Playing {
            title: item.definition.title,
            media: ticket.media_id,
            occurrence: d.occurrence(ticket),
            position_ms: session.position_ms,
            previous: session.can_go_back(),
            next: true,
            next_turn: session.can_skip_turn(),
        })
    }
}
