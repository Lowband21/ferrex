//! Deterministic channel transitions. Persistence/authorization belong to the repository.
use crate::api::types::channels::*;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelContractError {
    Invalid(String),
    Conflict(String),
    NotFound(String),
}
impl std::fmt::Display for ChannelContractError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(s) | Self::Conflict(s) | Self::NotFound(s) => {
                f.write_str(s)
            }
        }
    }
}
impl std::error::Error for ChannelContractError {}
#[derive(Debug, Clone)]
pub struct ChannelTransition {
    pub response: ChannelCommandResponse,
    /// Only actual confirmed observations; skip/unavailable/preview never invent watch events.
    pub watch_observation: Option<ChannelPlaybackObservation>,
}

/// Recursive object-key normalization; array order remains meaningful.
pub fn channel_content_hash(
    value: &impl serde::Serialize,
) -> Result<String, ChannelContractError> {
    fn normalize(v: serde_json::Value) -> serde_json::Value {
        match v {
            serde_json::Value::Object(values) => {
                let ordered = values
                    .into_iter()
                    .collect::<std::collections::BTreeMap<_, _>>();
                serde_json::Value::Object(
                    ordered
                        .into_iter()
                        .map(|(k, v)| (k, normalize(v)))
                        .collect(),
                )
            }
            serde_json::Value::Array(values) => serde_json::Value::Array(
                values.into_iter().map(normalize).collect(),
            ),
            other => other,
        }
    }
    let value = serde_json::to_value(value)
        .map_err(|e| ChannelContractError::Invalid(e.to_string()))?;
    let bytes = serde_json::to_vec(&normalize(value))
        .map_err(|e| ChannelContractError::Invalid(e.to_string()))?;
    Ok(format!("sha256:{:x}", Sha256::digest(bytes)))
}

/// Semantic lineup hash excludes fresh occurrence UUIDs and runtime cursor state.
/// Equivalent desktop/Lab materializations can therefore compare content honestly.
pub fn channel_lineup_hash(
    entries: &[ChannelEntry],
) -> Result<String, ChannelContractError> {
    let content = entries
        .iter()
        .map(|entry| {
            serde_json::json!({
                "media_id": entry.media_id,
                "title": entry.title,
                "duration_ms": entry.duration_ms,
                "resume_position_ms": entry.resume_position_ms,
                "source_media_id": entry.source_media_id,
                "locked": entry.locked,
            })
        })
        .collect::<Vec<_>>();
    channel_content_hash(
        &serde_json::json!({"lineup_schema_version": CHANNEL_SCHEMA_VERSION, "entries": content}),
    )
}

pub fn new_channel_session(definition: &ChannelDefinition) -> ChannelSession {
    let first = definition.preview.entries.first();
    ChannelSession {
        id: Uuid::now_v7(),
        channel_id: definition.id,
        revision: 0,
        lineup: ChannelLineup {
            id: Uuid::now_v7(),
            definition_revision: definition.revision,
            content_hash: channel_lineup_hash(&definition.preview.entries)
                .expect("typed lineup is serializable"),
            entries: definition.preview.entries.clone(),
        },
        cursor: 0,
        has_started: false,
        position_ms: first.map_or(0, |e| e.resume_position_ms),
        duration_ms: first.and_then(|e| e.duration_ms),
        status: ChannelSessionStatus::Paused,
        ticket: None,
        last_engine_generation: None,
        last_event_sequence: None,
    }
}

/// Errors leave both supplied values unchanged, including failure late in a switch/edit.
pub fn apply_channel_command(
    mode: &mut ChannelMode,
    sessions: &mut [ChannelSession],
    request: &ChannelCommandRequest,
) -> Result<ChannelTransition, ChannelContractError> {
    let mut next_mode = mode.clone();
    let mut next_sessions = sessions.to_vec();
    let transition = transition(&mut next_mode, &mut next_sessions, request)?;
    *mode = next_mode;
    sessions.clone_from_slice(&next_sessions);
    Ok(transition)
}
fn invalid(message: &str) -> ChannelContractError {
    ChannelContractError::Invalid(message.into())
}
fn conflict(message: &str) -> ChannelContractError {
    ChannelContractError::Conflict(message.into())
}
fn index(
    sessions: &[ChannelSession],
    id: Uuid,
) -> Result<usize, ChannelContractError> {
    sessions
        .iter()
        .position(|s| s.channel_id == id)
        .ok_or_else(|| {
            ChannelContractError::NotFound("channel session not found".into())
        })
}
fn check_revision(
    session: &ChannelSession,
    request: &ChannelCommandRequest,
) -> Result<(), ChannelContractError> {
    if request.expected_session_revision != Some(session.revision) {
        return Err(conflict(
            "channel session revision changed; reload before retrying",
        ));
    }
    Ok(())
}
fn check_ticket_binding(
    mode: &ChannelMode,
    session: &ChannelSession,
    ticket: &ChannelPlaybackTicket,
) -> Result<(), ChannelContractError> {
    if mode.active_channel_id != Some(session.channel_id)
        || session.ticket.as_ref() != Some(ticket)
        || ticket.server_generation != mode.generation
        || ticket.lease_epoch.is_some()
    {
        return Err(conflict("stale channel playback ticket"));
    }
    Ok(())
}
fn check_ticket(
    mode: &ChannelMode,
    session: &ChannelSession,
    ticket: &ChannelPlaybackTicket,
) -> Result<(), ChannelContractError> {
    check_ticket_binding(mode, session, ticket)?;
    if !matches!(
        session.status,
        ChannelSessionStatus::Playing | ChannelSessionStatus::NeedsAttention
    ) {
        return Err(conflict("stale channel playback ticket"));
    }
    Ok(())
}
fn observe(
    mode: &ChannelMode,
    session: &mut ChannelSession,
    observation: &ChannelPlaybackObservation,
    allow_confirmed_control: bool,
) -> Result<bool, ChannelContractError> {
    check_ticket(mode, session, &observation.ticket)?;
    if session.status != ChannelSessionStatus::Playing {
        return Err(conflict(
            "no confirmed observation is accepted from a failed load",
        ));
    }
    if session
        .last_engine_generation
        .is_some_and(|g| g != observation.local_engine_generation)
    {
        return Err(conflict(
            "engine generation changed without an acknowledged ticket",
        ));
    }
    if allow_confirmed_control
        && session.last_engine_generation
            == Some(observation.local_engine_generation)
        && session.last_event_sequence == Some(observation.event_sequence)
        && session.position_ms == observation.position_ms
        && session.duration_ms
            == observation.duration_ms.or(session.duration_ms)
    {
        return Ok(false);
    }
    if session
        .last_event_sequence
        .is_some_and(|s| observation.event_sequence <= s)
    {
        return Err(conflict("duplicate or out-of-order channel observation"));
    }
    if observation.duration_ms == Some(0)
        || observation
            .duration_ms
            .is_some_and(|d| observation.position_ms > d.saturating_add(1000))
    {
        return Err(invalid("invalid confirmed playback duration or position"));
    }
    session.position_ms = observation.position_ms;
    session.duration_ms = observation.duration_ms.or(session.duration_ms);
    session.last_engine_generation = Some(observation.local_engine_generation);
    session.last_event_sequence = Some(observation.event_sequence);
    Ok(true)
}
fn play(
    mode: &mut ChannelMode,
    session: &mut ChannelSession,
    device_id: Uuid,
) -> Result<ChannelPlaybackTicket, ChannelContractError> {
    let entry =
        session.lineup.entries.get(session.cursor).ok_or_else(|| {
            invalid("channel has no playable upcoming entries")
        })?;
    mode.generation = mode
        .generation
        .checked_add(1)
        .ok_or_else(|| conflict("channel generation exhausted"))?;
    mode.active_channel_id = Some(session.channel_id);
    mode.device_id = Some(device_id);
    let ticket = ChannelPlaybackTicket {
        directive_id: Uuid::now_v7(),
        channel_id: session.channel_id,
        session_id: session.id,
        occurrence_id: entry.occurrence_id,
        server_generation: mode.generation,
        lease_epoch: None,
        media_id: entry.media_id,
        resume_position_ms: session.position_ms,
    };
    session.ticket = Some(ticket.clone());
    session.has_started = true;
    session.last_engine_generation = None;
    session.last_event_sequence = None;
    session.status = ChannelSessionStatus::Playing;
    Ok(ticket)
}
fn transition(
    mode: &mut ChannelMode,
    sessions: &mut [ChannelSession],
    r: &ChannelCommandRequest,
) -> Result<ChannelTransition, ChannelContractError> {
    if mode.revision != r.expected_mode_revision {
        return Err(conflict(
            "channel mode revision changed; reload before retrying",
        ));
    }
    if mode.device_id.is_some_and(|d| d != r.device_id) {
        return Err(conflict(
            "channels are active on another device; takeover is not supported",
        ));
    }
    let mut watch = None;
    let mut directive = None;
    let response_index;
    match &r.command {
        ChannelCommand::Start { channel_id }
        | ChannelCommand::Resume { channel_id } => {
            let i = index(sessions, *channel_id)?;
            check_revision(&sessions[i], r)?;
            if mode.active_channel_id.is_some_and(|id| id != *channel_id) {
                return Err(conflict(
                    "use switch to preserve the active channel cursor",
                ));
            }
            if sessions[i].status == ChannelSessionStatus::Exhausted {
                if matches!(&r.command, ChannelCommand::Resume { .. }) {
                    return Err(invalid(
                        "channel is exhausted; start again explicitly",
                    ));
                }
                sessions[i].lineup.id = Uuid::now_v7();
                for entry in &mut sessions[i].lineup.entries {
                    entry.occurrence_id = Uuid::now_v7();
                    entry.resume_position_ms = 0;
                }
                sessions[i].lineup.content_hash =
                    channel_lineup_hash(&sessions[i].lineup.entries)?;
                sessions[i].cursor = 0;
                sessions[i].position_ms = 0;
                sessions[i].duration_ms = sessions[i]
                    .lineup
                    .entries
                    .first()
                    .and_then(|e| e.duration_ms);
            }
            directive = Some(play(mode, &mut sessions[i], r.device_id)?);
            sessions[i].revision += 1;
            response_index = Some(i);
        }
        ChannelCommand::Switch {
            channel_id,
            observation,
        } => {
            let active = mode
                .active_channel_id
                .ok_or_else(|| conflict("channel mode is not active"))?;
            if active == *channel_id {
                return Err(invalid("destination channel is already selected"));
            }
            let old = index(sessions, active)?;
            let target = index(sessions, *channel_id)?;
            check_revision(&sessions[old], r)?;
            if let Some(observation) = observation {
                if observe(mode, &mut sessions[old], observation, true)? {
                    watch = Some(observation.clone());
                }
            }
            // After process restart or an unconfirmed seek, a same-device switch
            // may freeze the last acknowledged cursor without inventing an observation.
            sessions[old].status = ChannelSessionStatus::Paused;
            sessions[old].revision += 1;
            directive = Some(play(mode, &mut sessions[target], r.device_id)?);
            sessions[target].revision += 1;
            response_index = Some(target);
        }
        ChannelCommand::Checkpoint { observation }
        | ChannelCommand::Pause { observation } => {
            let i = index(sessions, observation.ticket.channel_id)?;
            check_revision(&sessions[i], r)?;
            if observe(
                mode,
                &mut sessions[i],
                observation,
                matches!(&r.command, ChannelCommand::Pause { .. }),
            )? {
                watch = Some(observation.clone());
            }
            if matches!(&r.command, ChannelCommand::Pause { .. }) {
                sessions[i].status = ChannelSessionStatus::Paused;
            }
            sessions[i].revision += 1;
            response_index = Some(i);
        }
        ChannelCommand::Exit { observation } => {
            if let Some(id) = mode.active_channel_id {
                let i = index(sessions, id)?;
                check_revision(&sessions[i], r)?;
                if let Some(observation) = observation {
                    if observe(mode, &mut sessions[i], observation, true)? {
                        watch = Some(observation.clone());
                    }
                }
                // Exit without a final observation is allowed after crash/logout; retain last acknowledged cursor.
                if sessions[i].status == ChannelSessionStatus::Playing {
                    sessions[i].status = ChannelSessionStatus::Paused;
                }
                sessions[i].ticket = None;
                sessions[i].revision += 1;
                response_index = Some(i);
            } else {
                response_index = None;
            }
            mode.active_channel_id = None;
            mode.device_id = None;
            mode.generation = mode
                .generation
                .checked_add(1)
                .ok_or_else(|| conflict("channel generation exhausted"))?;
        }
        ChannelCommand::Advance {
            ticket,
            reason,
            observation,
        } => {
            let i = index(sessions, ticket.channel_id)?;
            check_revision(&sessions[i], r)?;
            // A deliberate Next after acknowledged Pause starts the next item.
            // It uses the retained ticket, never a new observation from a
            // suspended decoder. EOF and load events keep their stricter gate.
            if sessions[i].status == ChannelSessionStatus::Paused
                && *reason == ChannelAdvanceReason::UserSkip
            {
                check_ticket_binding(mode, &sessions[i], ticket)?;
                if observation.is_some() {
                    return Err(invalid(
                        "paused skip cannot supply a playback observation",
                    ));
                }
            } else {
                check_ticket(mode, &sessions[i], ticket)?;
            }
            if let Some(observation) = observation {
                if &observation.ticket != ticket {
                    return Err(invalid(
                        "advance observation has a different ticket",
                    ));
                }
                observe(
                    mode,
                    &mut sessions[i],
                    observation,
                    *reason != ChannelAdvanceReason::Eof,
                )?;
                if *reason == ChannelAdvanceReason::Eof {
                    watch = Some(observation.clone());
                }
            } else if *reason == ChannelAdvanceReason::Eof {
                return Err(invalid(
                    "EOF requires confirmed final observation",
                ));
            }
            // Unavailable must additionally be checked against library state by the repository.
            sessions[i].cursor += 1;
            sessions[i].position_ms = 0;
            sessions[i].ticket = None;
            if let Some(entry) =
                sessions[i].lineup.entries.get(sessions[i].cursor)
            {
                sessions[i].position_ms = entry.resume_position_ms;
                sessions[i].duration_ms = entry.duration_ms;
                directive = Some(play(mode, &mut sessions[i], r.device_id)?);
            } else {
                sessions[i].status = ChannelSessionStatus::Exhausted;
                sessions[i].duration_ms = None;
            }
            sessions[i].revision += 1;
            response_index = Some(i);
        }
        ChannelCommand::LoadFailed { ticket } => {
            let i = index(sessions, ticket.channel_id)?;
            check_revision(&sessions[i], r)?;
            check_ticket(mode, &sessions[i], ticket)?;
            sessions[i].status = ChannelSessionStatus::NeedsAttention;
            sessions[i].revision += 1;
            response_index = Some(i);
        }
        ChannelCommand::ApplyUpcoming {
            channel_id,
            occurrence_ids,
        } => {
            let i = index(sessions, *channel_id)?;
            check_revision(&sessions[i], r)?;
            let session = &mut sessions[i];
            let protected = if !session.has_started {
                0
            } else {
                (session.cursor + 1).min(session.lineup.entries.len())
            };
            let mut seen = HashSet::new();
            let mut entries = session.lineup.entries[..protected].to_vec();
            for id in occurrence_ids {
                if !seen.insert(*id) {
                    return Err(invalid(
                        "upcoming occurrence appears more than once",
                    ));
                }
                let entry=session.lineup.entries[protected..].iter().find(|e|e.occurrence_id==*id)
                    .ok_or_else(||invalid("only unplayed upcoming occurrences may be reordered or removed"))?;
                entries.push(entry.clone());
            }
            if session.lineup.entries[protected..].iter().any(|entry| {
                entry.locked && !seen.contains(&entry.occurrence_id)
            }) {
                return Err(invalid(
                    "locked upcoming selections must be retained",
                ));
            }
            session.lineup.id = Uuid::now_v7();
            session.lineup.content_hash = channel_lineup_hash(&entries)?;
            session.lineup.entries = entries;
            if protected == 0 {
                session.position_ms = session
                    .lineup
                    .entries
                    .first()
                    .map_or(0, |e| e.resume_position_ms);
                session.duration_ms =
                    session.lineup.entries.first().and_then(|e| e.duration_ms);
            }
            session.revision += 1;
            response_index = Some(i);
        }
    }
    mode.revision = mode
        .revision
        .checked_add(1)
        .ok_or_else(|| conflict("channel mode revision exhausted"))?;
    Ok(ChannelTransition {
        response: ChannelCommandResponse {
            mode: mode.clone(),
            session: response_index.map(|i| sessions[i].clone()),
            directive,
        },
        watch_observation: watch,
    })
}
