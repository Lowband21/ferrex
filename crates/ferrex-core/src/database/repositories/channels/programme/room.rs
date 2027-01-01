//! The channel and the watching room share one installed cursor. Only a
//! server-held room binding can advance it. A group's temporary insertion
//! stays outside the schedule and never acquires a scheduled occurrence.
use super::*;

/// A trusted server operation. Peers cannot supply a renderer sample here.
pub enum ProgrammeSeat {
    /// Check a renderer before asking the room service to open a group.
    Preview {
        device: Uuid,
        directive: Uuid,
    },
    /// Bind the playing occurrence to the new room after resolving its cuts.
    Attach {
        device: Uuid,
        directive: Uuid,
    },
    Current,
}

/// No decoder ticket, watch authority or mode revision leaves the store.
pub struct ProgrammeSeats {
    pub session: Uuid,
    pub independent: bool,
    pub source: OrderSource,
    pub title: String,
    pub playing: Option<Uuid>,
    pub position_ms: u64,
    pub entries: Vec<(Uuid, PlayTarget)>,
}

// Do not include physical device IDs, progress or the selected programme
// in diagnostics from the authorization path.
impl std::fmt::Debug for ProgrammeSeat {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(match self {
            Self::Preview { .. } => "Preview",
            Self::Attach { .. } => "Attach",
            Self::Current => "Current",
        })
    }
}

impl std::fmt::Debug for ProgrammeSeats {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("ProgrammeSeats")
            .field("entries", &self.entries.len())
            .field("active", &self.playing.is_some())
            .finish_non_exhaustive()
    }
}

/// Held only across the server's final, in-process admission decision.
/// Dropping it releases all locks and rolls back the proposed handoff.
/// It must never be held while asking another device to do anything.
#[must_use]
pub struct ProgrammeTransfer {
    tx: Transaction<'static, Postgres>,
    room: Uuid,
    owner: Uuid,
    channel: Uuid,
    session: Uuid,
    entry: Uuid,
}

impl std::fmt::Debug for ProgrammeTransfer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ProgrammeTransfer")
    }
}

impl ProgrammeTransfer {
    pub fn room(&self) -> Uuid {
        self.room
    }

    pub fn matches(
        &self,
        owner: Uuid,
        channel: Uuid,
        session: Uuid,
        entry: Option<Uuid>,
    ) -> bool {
        (self.owner, self.channel, self.session, Some(self.entry))
            == (owner, channel, session, entry)
    }

    /// Publish the installed renderer and the first restart record together.
    pub async fn commit<Party: serde::Serialize>(
        mut self,
        party: &Party,
    ) -> Result<()> {
        use crate::database::repositories::watch_parties::WatchParties;
        WatchParties::write(&mut self.tx, &[(self.room, Some(party))]).await?;
        self.tx.commit().await?;
        Ok(())
    }
}

impl PostgresChannelRepository {
    /// Only after every other check (including delivery and the media cut)
    /// succeeded. A retained resume can rotate the directive while resolving
    /// the cut, so check the exact installed output again under the mode lock.
    pub async fn prepare_programme_transfer(
        &self,
        corpus: &AuthorizedCorpus,
        features: CatalogFeatures,
        channel: Uuid,
        room: Uuid,
        output: (Uuid, Uuid),
        preview: &ProgrammeSeats,
    ) -> Result<ProgrammeTransfer> {
        let (device, directive) = output;
        let (ready, tx) = self
            .programme_transaction(
                corpus,
                features,
                channel,
                room,
                ProgrammeSeat::Attach { device, directive },
            )
            .await?;
        if ready.session != preview.session
            || ready.playing != preview.playing
            || ready.entries != preview.entries
            || ready.independent != preview.independent
            || ready.source != preview.source
        {
            return Err(lost());
        }
        Ok(ProgrammeTransfer {
            tx,
            room,
            owner: corpus.account_id(),
            channel,
            session: ready.session,
            entry: ready.playing.ok_or_else(lost)?,
        })
    }

    pub async fn programme_seats(
        &self,
        corpus: &AuthorizedCorpus,
        features: CatalogFeatures,
        channel: Uuid,
        room: Uuid,
        request: ProgrammeSeat,
    ) -> Result<ProgrammeSeats> {
        let (seats, tx) = self
            .programme_transaction(corpus, features, channel, room, request)
            .await?;
        tx.commit().await?;
        Ok(seats)
    }

    async fn programme_transaction(
        &self,
        corpus: &AuthorizedCorpus,
        features: CatalogFeatures,
        channel: Uuid,
        room: Uuid,
        request: ProgrammeSeat,
    ) -> Result<(ProgrammeSeats, Transaction<'static, Postgres>)> {
        if room.is_nil() || channel.is_nil() {
            return Err(not_found());
        }
        let mut tx = self.source_transaction().await?;
        let owner = corpus.account_id();
        let selection = self.lock_selection(owner, &mut tx).await?;
        let catalog = PostgresCatalogRepository::new(self.pool.clone())
            .with_features(features);
        let libraries = catalog.order_audience(&mut tx, corpus).await?;
        let viewer = Viewer {
            owner,
            features,
            libraries,
            catalog,
        };
        let mut record = viewer.read(&mut tx, channel).await?;
        let mode = &selection.mode;
        let renderer = selection.renderer.ok_or_else(lost)?;
        let session = &mut record.session;
        let device = Uuid::new_v5(&room, b"channel delivery");
        if mode.active_channel_id != Some(channel) {
            return Err(lost());
        }
        let attached =
            renderer.holds_room(room) && mode.device_id == Some(device);
        let ticket = session.ticket.as_ref();
        if let Some(ticket) = ticket {
            if !matches!(
                session.status,
                ChannelSessionStatus::Playing | ChannelSessionStatus::Paused
            ) || ticket.channel_id != channel
                || ticket.session_id != session.id
                || mode.generation != ticket.server_generation
                || session.lineup.entries.get(session.cursor).is_none_or(|e| {
                    e.occurrence_id != ticket.occurrence_id
                        || e.media_id != ticket.media_id
                })
            {
                return Err(lost());
            }
        } else if !attached || session.status != ChannelSessionStatus::Exhausted
        {
            return Err(lost());
        }
        use ProgrammeSeat::*;
        let command = match request {
            Attach { .. } if attached => None,
            Preview {
                device: from,
                directive,
            }
            | Attach {
                device: from,
                directive,
            } => {
                // A retained pause can outlast presence. The live renderer
                // may still transfer its own directive if nobody took over.
                if !renderer.is_output(directive, mode.generation)
                    || (session.status != ChannelSessionStatus::Paused
                        && !selection.occupied(Utc::now().timestamp()))
                    || from.is_nil()
                    || directive.is_nil()
                    || mode.device_id != Some(from)
                    || ticket.is_none_or(|t| t.directive_id != directive)
                {
                    return Err(lost());
                }
                matches!(request, Attach { .. }).then_some(
                    ProgrammeCommand::TakeOver {
                        channel_id: channel,
                    },
                )
            }
            _ if !attached => return Err(lost()),
            Current => None,
        };
        if let Some(command) = command {
            let mut mode = mode.clone();
            transition(&mut mode, &mut record, device, command)?;
            let ticket = record.session.ticket.as_ref().ok_or_else(lost)?;
            if !interruption::playable(&mut tx, ticket.media_id).await? {
                return Err(not_found());
            }
            let active = presence::Renderer::private(ticket, room, false);
            presence::save(&mut tx, owner, &mode, Some(active)).await?;
            record.save(&mut tx, owner).await?;
        }
        let session = &record.session;
        let result = ProgrammeSeats {
            session: session.id,
            independent: record.independent,
            source: record.source,
            title: record.definition.preview.selection.title.clone(),
            playing: session.ticket.as_ref().map(|t| t.occurrence_id),
            position_ms: session.position_ms,
            entries: session
                .lineup
                .entries
                .iter()
                .map(|e| (e.occurrence_id, e.media_id))
                .collect(),
        };
        Ok((result, tx))
    }
}
fn lost() -> MediaError {
    conflict("programme_occurrence_changed")
}

/// A write-only projection of an authorized server room. Never accept this
/// from a client. The room's last ticket can outlive its connection, so a
/// late write is conditional on the schedule, session *and* renderer.
#[derive(Clone, Copy)]
pub struct ProgrammeReport {
    pub owner: Uuid,
    pub room: Uuid,
    pub channel: Uuid,
    pub session: Uuid,
    /// Stable occurrence in the installed order. None only at actual exhaustion.
    pub entry: Option<Uuid>,
    /// No sample while opening, paused without a report, or playing an insert.
    pub position_ms: Option<u64>,
    pub sequence: u64,
    pub release: bool,
}

impl std::fmt::Debug for ProgrammeReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProgrammeReport")
            .field("release", &self.release)
            .finish_non_exhaustive()
    }
}

fn transition(
    mode: &mut ChannelMode,
    record: &mut Stored,
    device: Uuid,
    command: ProgrammeCommand<PlayTarget>,
) -> Result<()> {
    let session = &mut record.session;
    let previous = session.ticket.as_ref().map(|t| t.occurrence_id);
    let control = ProgrammeControl {
        command_id: Uuid::now_v7(),
        device_id: device,
        command,
        expected_mode_revision: mode.revision,
        expected_session_revision: Some(session.revision),
        expected_definition_revision: Some(record.definition.revision),
    };
    apply_programme(
        mode,
        std::slice::from_mut(session),
        &control,
        CompletionDisposition::AdvanceNormally,
    )
    .map_err(contract_error)?;
    interruption::retire(session, previous)
}

impl PostgresChannelRepository {
    /// The hub serializes and coalesces these with its restart snapshots.
    /// It may pass several short entries between two successful saves.
    /// Reconcile only forwards. Repeated recordings are distinct here.
    /// Applying a cursor grants no access and creates no watch/listen history.
    pub async fn report_programme(
        &self,
        report: ProgrammeReport,
    ) -> Result<bool> {
        let mut tx = self.source_transaction().await?;
        let saved = self.report_programme_on(&mut tx, report).await?;
        tx.commit().await?;
        Ok(saved)
    }

    pub(crate) async fn report_programme_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        report: ProgrammeReport,
    ) -> Result<bool> {
        let ProgrammeReport {
            owner,
            room,
            channel,
            session,
            entry,
            position_ms,
            sequence,
            release,
        } = report;
        let selection = match self.lock_selection(owner, tx).await {
            Ok(selection) => selection,
            Err(MediaError::NotFound(_)) => return Ok(false),
            Err(error) => return Err(error),
        };
        let mut mode = selection.mode;
        let device = Uuid::new_v5(&room, b"channel delivery");
        if room.is_nil()
            || mode.active_channel_id != Some(channel)
            || mode.device_id != Some(device)
            || selection.renderer.is_none_or(|r| !r.holds_room(room))
        {
            return Ok(false);
        }
        let Some(mut record) = load(&mut **tx, owner, channel).await? else {
            return Ok(false);
        };
        let saved = &record.session;
        if saved.id != session
            || saved.channel_id != channel
            || saved.ticket.as_ref().is_some_and(|t| {
                t.server_generation != mode.generation
                    || t.session_id != session
                    || t.channel_id != channel
            })
        {
            return Ok(false);
        }
        let remaining = &saved.lineup.entries
            [saved.cursor.min(saved.lineup.entries.len())..];
        let count = match entry {
            Some(id) => {
                let Some(at) =
                    remaining.iter().position(|slot| slot.occurrence_id == id)
                else {
                    return Ok(false);
                };
                at
            }
            // The scheduled portion may end before a final one-time
            // request does. Hold the room without making that request a
            // scheduled occurrence, or inheriting its clock.
            None if position_ms.is_none() => remaining.len(),
            None => return Ok(false),
        };
        let initial = record.session.revision;
        let mut tail = selection.renderer.ok_or_else(lost)?;
        for _ in 0..count {
            let ticket = record.session.ticket.clone().ok_or_else(lost)?;
            if entry.is_none() {
                tail = presence::Renderer::private(&ticket, room, true);
            }
            // Confirmed room history follows its own receipts, even at EOF.
            transition(
                &mut mode,
                &mut record,
                device,
                ProgrammeCommand::Advance {
                    ticket,
                    reason: ChannelAdvanceReason::UserSkip,
                    observation: None,
                },
            )?;
        }
        let current = &record.session;
        if current.ticket.as_ref().map(|t| t.occurrence_id) != entry {
            return Ok(false);
        }
        if let Some(ms) = position_ms
            && sequence != 0
            && current.last_event_sequence.is_none_or(|s| s < sequence)
        {
            let ticket = current.ticket.clone().ok_or_else(lost)?;
            let observation = ProgrammeObservation {
                local_engine_generation: ticket.server_generation,
                ticket,
                event_sequence: sequence,
                position_ms: current.duration_ms.map_or(ms, |d| ms.min(d)),
                duration_ms: None,
            };
            transition(
                &mut mode,
                &mut record,
                device,
                ProgrammeCommand::Checkpoint { observation },
            )?;
        }
        let active = if release {
            transition(
                &mut mode,
                &mut record,
                device,
                ProgrammeCommand::Exit { observation: None },
            )?;
            None
        } else {
            let mut renderer = match record.session.ticket.as_ref() {
                Some(ticket) => {
                    presence::Renderer::private(ticket, room, false)
                }
                None if record.session.status
                    == ChannelSessionStatus::Exhausted
                    && tail.ended =>
                {
                    tail
                }
                None => return Err(lost()),
            };
            if !renderer.renew_room(room) {
                return Ok(false);
            }
            Some(renderer)
        };
        if record.session.revision != initial {
            record.save(tx, owner).await?;
        }
        presence::save(tx, owner, &mode, active).await?;
        Ok(true)
    }
}
