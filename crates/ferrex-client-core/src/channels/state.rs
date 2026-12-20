//! Passive mode and session inspection. A reading host receives no playback
//! directive and cannot move an active channel to this device by opening it.
use super::*;

/// State of one saved session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelPhase {
    /// Actively selected.
    Playing,
    /// Can be resumed after fresh verification.
    Paused,
    /// The fixed lineup ran out.
    Exhausted,
    /// Personal programming has no ready item.
    Waiting,
    /// An unavailable occurrence or another server-side issue.
    NeedsAttention,
}

/// A channel's own progress. Never infer ordinary watch state from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelSessionView {
    /// Session revision used when the server checks a command.
    pub revision: u64,
    /// Definition from which the lineup or schedule came.
    pub definition_revision: u64,
    /// Channel this session belongs to.
    pub channel_id: String,
    /// Definition kind.
    pub kind: ChannelKind,
    /// Current playback state.
    pub phase: ChannelPhase,
    /// Current item, if available. No ticket or media file crosses.
    pub item: Option<ContentId>,
    /// Current title only. Check the media reference before display or local search.
    pub current_title: Option<String>,
    /// Observed by the server.
    pub position_ms: u64,
    /// Known duration.
    pub duration_ms: Option<u64>,
}

/// Selected-channel mode and a bounded set of saved sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelModeView {
    /// Optimistic revision.
    pub revision: u64,
    /// Monotonic server playback generation.
    pub generation: u64,
    /// Currently selected channel.
    pub active: Option<String>,
    /// True only for the local verified client registration.
    pub on_this_device: bool,
    /// Different channels can each keep one saved cursor.
    pub sessions: Vec<ChannelSessionView>,
}

impl ChannelClient {
    /// Read the user's mode without claiming any session.
    pub fn mode(&self) -> FeatureRequest {
        self.negotiate(FeatureRequest::new(FeatureMethod::Get, MODE, MAX_BYTES))
    }

    /// Compare to the login's client device UUID, not the server's device
    /// session UUID. A read never returns another device's identity.
    pub fn decode_mode(
        &self,
        device: &str,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<ChannelModeView, Refusal> {
        let device = id(device).map_err(|_| Refusal::Malformed)?;
        let wire: NegotiatedChannelModeResponse = if self.support().personal {
            response::decode(status, retry_after, body, MAX_BYTES)?
        } else {
            let old: ChannelModeResponse =
                response::decode(status, retry_after, body, MAX_BYTES)?;
            NegotiatedChannelModeResponse {
                mode: old.mode,
                sessions: old
                    .sessions
                    .into_iter()
                    .map(ChannelSessionDocument::Finite)
                    .collect(),
            }
        };
        let mode = wire.mode;
        if !valid_mode(&mode) || wire.sessions.len() > WINDOW_MAX {
            return Err(Refusal::Malformed);
        }
        let mut seen = HashSet::new();
        let sessions = wire
            .sessions
            .into_iter()
            .map(|s| {
                let view = project_session(s)?;
                if !seen.insert(view.channel_id.clone()) {
                    return Err(Refusal::Malformed);
                }
                Ok(view)
            })
            .collect::<Result<_, _>>()?;
        Ok(ChannelModeView {
            revision: mode.revision,
            generation: mode.generation,
            active: mode.active_channel_id.map(|id| id.to_string()),
            on_this_device: mode.active_channel_id.is_some()
                && mode.device_id == Some(device),
            sessions,
        })
    }

    /// Read one channel's saved position.
    pub fn session(&self, channel: &str) -> Result<FeatureRequest, Error> {
        id(channel)?;
        Ok(self.negotiate(FeatureRequest::new(
            FeatureMethod::Get,
            format!("{ROOT}/{channel}/session"),
            MAX_BYTES,
        )))
    }

    /// Correlate the exact session target, including its current occurrence.
    pub fn decode_session(
        &self,
        channel: &str,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<ChannelSessionView, Refusal> {
        self.session_document(channel, status, retry_after, body)
            .map(|(_, view)| view)
    }
}

pub(super) fn valid_mode(mode: &ChannelMode) -> bool {
    mode.active_channel_id
        .is_none_or(|id| !id.is_nil() && mode.device_id.is_some())
        && mode.device_id.is_none_or(|id| !id.is_nil())
}

fn valid_ticket(
    t: &ChannelPlaybackTicket,
    channel: Uuid,
    session: Uuid,
    occurrence: Uuid,
    media: MediaID,
) -> bool {
    !t.directive_id.is_nil()
        && t.channel_id == channel
        && t.session_id == session
        && t.occurrence_id == occurrence
        && t.media_id == media
}

fn finite(s: ChannelSession) -> Result<ChannelSessionView, Refusal> {
    let rows = &s.lineup.entries;
    let mut ids = HashSet::new();
    if s.channel_id.is_nil()
        || s.id.is_nil()
        || s.lineup.id.is_nil()
        || rows.len() > CHANNEL_MAX_ENTRIES
        || s.cursor > rows.len()
        || !rows
            .iter()
            .all(|r| valid_entry(r) && ids.insert(r.occurrence_id))
    {
        return Err(Refusal::Malformed);
    }
    let current = rows.get(s.cursor);
    if let Some(ticket) = &s.ticket
        && !current.is_some_and(|r| {
            valid_ticket(
                ticket,
                s.channel_id,
                s.id,
                r.occurrence_id,
                r.media_id,
            )
        })
    {
        return Err(Refusal::Malformed);
    }
    let phase = match s.status {
        ChannelSessionStatus::Playing => ChannelPhase::Playing,
        ChannelSessionStatus::Paused => ChannelPhase::Paused,
        ChannelSessionStatus::Exhausted => ChannelPhase::Exhausted,
        ChannelSessionStatus::NeedsAttention => ChannelPhase::NeedsAttention,
    };
    let item = current
        .filter(|_| {
            matches!(phase, ChannelPhase::Paused | ChannelPhase::Playing)
        })
        .map(|r| r.media_id.into());
    Ok(ChannelSessionView {
        channel_id: s.channel_id.to_string(),
        revision: s.revision,
        definition_revision: s.lineup.definition_revision,
        kind: ChannelKind::Finite,
        phase,
        current_title: current
            .filter(|_| item.is_some())
            .map(|r| r.title.clone()),
        item,
        position_ms: s.position_ms,
        duration_ms: s.duration_ms,
    })
}

fn personal(
    s: PersonalChannelSessionV2,
) -> Result<ChannelSessionView, Refusal> {
    let round = &s.round;
    let mut ids = HashSet::new();
    if s.schema_version != PERSONAL_CHANNEL_SCHEMA_VERSION
        || s.id.is_nil()
        || s.channel_id.is_nil()
        || s.source_states.len() > PERSONAL_MAX_SOURCES
        || round.round_id.is_nil()
        || round.source_ids.len() > PERSONAL_MAX_SOURCES
        || usize::from(round.next_index) > round.source_ids.len()
        || !round
            .source_ids
            .iter()
            .all(|id| !id.is_nil() && ids.insert(id))
    {
        return Err(Refusal::Malformed);
    }
    let phase = match s.status {
        PersonalSessionStatus::Playing => ChannelPhase::Playing,
        PersonalSessionStatus::Paused => ChannelPhase::Paused,
        PersonalSessionStatus::Waiting => ChannelPhase::Waiting,
        PersonalSessionStatus::NeedsAttention => ChannelPhase::NeedsAttention,
    };
    let mut current_title = None;
    let item = if let Some(turn) = &s.current_turn {
        let index = usize::from(s.item_index);
        let mut occurrences = HashSet::new();
        if turn.turn_id.is_nil()
            || turn.source_id.is_nil()
            || turn.round_id_at_commit.is_nil()
            || !(1..=PERSONAL_MAX_TURN_ITEMS).contains(&turn.items.len())
            || index > turn.items.len()
            || !turn.items.iter().all(|r| {
                !r.occurrence_id.is_nil()
                    && !r.viewing_id.is_nil()
                    && occurrences.insert(r.occurrence_id)
                    && r.progress_policy == turn.progress_policy
                    && valid_media(r.media_id, r.canonical_media_key)
            })
        {
            return Err(Refusal::Malformed);
        }
        let current = turn.items.get(index);
        if let Some(t) = &s.ticket {
            let entry = current.ok_or(Refusal::Malformed)?;
            let binding = &t.viewing_binding;
            if !valid_ticket(
                &t.ticket,
                s.channel_id,
                s.id,
                entry.occurrence_id,
                entry.media_id,
            ) || binding.version != 1
                || binding.turn_id != turn.turn_id
                || binding.source_id != turn.source_id
                || binding.viewing_id != entry.viewing_id
                || binding.canonical_media_key != entry.canonical_media_key
                || binding.progress_policy != entry.progress_policy
                || binding.cursor_id != entry.cursor_id
                || binding.cursor_cycle != entry.cursor_cycle
            {
                return Err(Refusal::Malformed);
            }
        }
        current
            .filter(|r| {
                !s.item_withdrawn(r.occurrence_id)
                    && matches!(
                        phase,
                        ChannelPhase::Playing | ChannelPhase::Paused
                    )
            })
            .map(|r| {
                if present(&r.title, 4096) {
                    current_title = Some(r.title.clone());
                }
                r.media_id.into()
            })
    } else {
        if s.ticket.is_some() {
            return Err(Refusal::Malformed);
        }
        None
    };
    Ok(ChannelSessionView {
        channel_id: s.channel_id.to_string(),
        revision: s.revision,
        definition_revision: s.definition_revision,
        kind: ChannelKind::Personal,
        phase,
        current_title,
        item,
        position_ms: s.position_ms,
        duration_ms: s.duration_ms,
    })
}

pub(super) fn project_session(
    doc: ChannelSessionDocument,
) -> Result<ChannelSessionView, Refusal> {
    match doc {
        ChannelSessionDocument::Finite(s) => finite(s),
        ChannelSessionDocument::Personal(s) => personal(s),
    }
}
