//! Deterministic channel transitions. Persistence/authorization belong to the repository.
use crate::api::types::channels::*;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use uuid::Uuid;

#[cfg(feature = "database")]
mod programming;
#[cfg(feature = "database")]
pub(crate) use programming::{initialize_cursors, next_round};
#[cfg(feature = "database")]
pub(crate) mod shared_run;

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
pub struct ChannelTransition<
    M = ferrex_model::MediaID,
    S = ferrex_model::MediaID,
> {
    pub response: ChannelCommandResponse<M, S>,
    /// Only actual confirmed observations; skip/unavailable/preview never invent watch events.
    pub watch_observation: Option<ChannelPlaybackObservation<M>>,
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
    programme_lineup_hash(entries)
}

pub(crate) fn programme_lineup_hash<
    M: serde::Serialize,
    S: serde::Serialize,
>(
    entries: &[ChannelEntry<M, S>],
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
    new_programme_session(
        definition.id,
        definition.revision,
        &definition.preview.entries,
    )
}

/// Source identities and playback identities have independent types. Keep
/// cursor ownership, handoff and exhaustion identical for both generations.
pub fn new_programme_session<
    M: Copy + serde::Serialize,
    S: Copy + serde::Serialize,
>(
    channel_id: Uuid,
    revision: u64,
    entries: &[ChannelEntry<M, S>],
) -> ChannelSession<M, S> {
    let first = entries.first();
    ChannelSession {
        id: Uuid::now_v7(),
        channel_id,
        revision: 0,
        lineup: ChannelLineup {
            id: Uuid::now_v7(),
            definition_revision: revision,
            content_hash: programme_lineup_hash(entries)
                .expect("typed lineup is serializable"),
            entries: entries.to_vec(),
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

/// Connected EOF may retain the committed remainder before issuing another load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CompletionDisposition {
    AdvanceNormally,
    RetainContinuation,
}

/// Errors leave both supplied values unchanged, including failure late in a switch/edit.
pub fn apply_channel_command(
    mode: &mut ChannelMode,
    sessions: &mut [ChannelSession],
    request: &ChannelCommandRequest,
) -> Result<ChannelTransition, ChannelContractError> {
    apply_channel_command_with_disposition(
        mode,
        sessions,
        request,
        CompletionDisposition::AdvanceNormally,
    )
}

pub(crate) fn apply_channel_command_with_disposition(
    mode: &mut ChannelMode,
    sessions: &mut [ChannelSession],
    request: &ChannelCommandRequest,
    disposition: CompletionDisposition,
) -> Result<ChannelTransition, ChannelContractError> {
    apply_programme(mode, sessions, request, disposition)
}

pub(crate) fn apply_programme<
    M: Copy + Eq + serde::Serialize,
    S: Copy + Eq + serde::Serialize,
>(
    mode: &mut ChannelMode,
    sessions: &mut [ChannelSession<M, S>],
    request: &ChannelCommandRequest<M>,
    disposition: CompletionDisposition,
) -> Result<ChannelTransition<M, S>, ChannelContractError> {
    if disposition == CompletionDisposition::RetainContinuation
        && !matches!(
            request.command,
            ProgrammeCommand::Advance {
                reason: ChannelAdvanceReason::Eof,
                ..
            }
        )
    {
        return Err(invalid("retained completion requires EOF"));
    }
    let mut next_mode = mode.clone();
    let mut next_sessions = sessions.to_vec();
    let mut request = request.clone();
    if let ProgrammeCommand::Advance {
        ticket,
        reason: ChannelAdvanceReason::Eof,
        observation: Some(observation),
    } = &mut request.command
    {
        let duration = observation.duration_ms.or_else(|| {
            sessions
                .iter()
                .find(|s| s.id == ticket.session_id)
                .and_then(|s| s.duration_ms)
        });
        if let Some(duration) = duration {
            observation.position_ms = observation.position_ms.min(duration);
        }
    }
    let transition =
        transition(&mut next_mode, &mut next_sessions, &request, disposition)?;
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
fn index<M: Copy + Eq + serde::Serialize, S: Copy + Eq + serde::Serialize>(
    sessions: &[ChannelSession<M, S>],
    id: Uuid,
) -> Result<usize, ChannelContractError> {
    sessions
        .iter()
        .position(|s| s.channel_id == id)
        .ok_or_else(|| {
            ChannelContractError::NotFound("channel session not found".into())
        })
}
fn check_revision<
    M: Copy + Eq + serde::Serialize,
    S: Copy + Eq + serde::Serialize,
>(
    session: &ChannelSession<M, S>,
    request: &ChannelCommandRequest<M>,
) -> Result<(), ChannelContractError> {
    if request.expected_session_revision != Some(session.revision) {
        return Err(conflict(
            "channel session revision changed; reload before retrying",
        ));
    }
    Ok(())
}
fn check_ticket_binding<
    M: Copy + Eq + serde::Serialize,
    S: Copy + Eq + serde::Serialize,
>(
    mode: &ChannelMode,
    session: &ChannelSession<M, S>,
    ticket: &ChannelPlaybackTicket<M>,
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
fn check_ticket<
    M: Copy + Eq + serde::Serialize,
    S: Copy + Eq + serde::Serialize,
>(
    mode: &ChannelMode,
    session: &ChannelSession<M, S>,
    ticket: &ChannelPlaybackTicket<M>,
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
fn observe<M: Copy + Eq + serde::Serialize, S: Copy + Eq + serde::Serialize>(
    mode: &ChannelMode,
    session: &mut ChannelSession<M, S>,
    observation: &ChannelPlaybackObservation<M>,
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
            .or(session.duration_ms)
            .is_some_and(|d| observation.position_ms > d)
    {
        return Err(invalid("invalid confirmed playback duration or position"));
    }
    session.position_ms = observation.position_ms;
    session.duration_ms = observation.duration_ms.or(session.duration_ms);
    session.last_engine_generation = Some(observation.local_engine_generation);
    session.last_event_sequence = Some(observation.event_sequence);
    Ok(true)
}
fn play<M: Copy + Eq + serde::Serialize, S: Copy + Eq + serde::Serialize>(
    mode: &mut ChannelMode,
    session: &mut ChannelSession<M, S>,
    device_id: Uuid,
) -> Result<ChannelPlaybackTicket<M>, ChannelContractError> {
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
fn transition<
    M: Copy + Eq + serde::Serialize,
    S: Copy + Eq + serde::Serialize,
>(
    mode: &mut ChannelMode,
    sessions: &mut [ChannelSession<M, S>],
    r: &ChannelCommandRequest<M>,
    disposition: CompletionDisposition,
) -> Result<ChannelTransition<M, S>, ChannelContractError> {
    if mode.revision != r.expected_mode_revision {
        return Err(conflict(
            "channel mode revision changed; reload before retrying",
        ));
    }
    let takeover = matches!(r.command, ProgrammeCommand::TakeOver { .. });
    if !takeover && mode.device_id.is_some_and(|d| d != r.device_id) {
        return Err(conflict("channel_playback_owned_by_another_device"));
    }
    let mut watch = None;
    let mut directive = None;
    let response_index;
    match &r.command {
        // Only the repository can turn an idle claim into a takeover, while
        // holding the account's mode lock and checking renderer presence.
        ProgrammeCommand::AcquireIdle { .. } => {
            return Err(conflict("channel_idle_check_required"));
        }
        ProgrammeCommand::Start { channel_id }
        | ProgrammeCommand::Resume { channel_id }
        | ProgrammeCommand::TakeOver { channel_id } => {
            let i = index(sessions, *channel_id)?;
            check_revision(&sessions[i], r)?;
            if !takeover
                && mode.active_channel_id.is_some_and(|id| id != *channel_id)
            {
                return Err(conflict(
                    "use switch to preserve the active channel cursor",
                ));
            }
            if sessions[i].status == ChannelSessionStatus::Exhausted {
                if matches!(&r.command, ProgrammeCommand::Resume { .. }) {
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
                    programme_lineup_hash(&sessions[i].lineup.entries)?;
                sessions[i].cursor = 0;
                sessions[i].position_ms = 0;
                sessions[i].duration_ms = sessions[i]
                    .lineup
                    .entries
                    .first()
                    .and_then(|e| e.duration_ms);
            }
            if takeover {
                for (index, session) in sessions.iter_mut().enumerate() {
                    if index != i
                        && mode.active_channel_id == Some(session.channel_id)
                    {
                        session.ticket = None;
                        if session.status == ChannelSessionStatus::Playing {
                            session.status = ChannelSessionStatus::Paused;
                        }
                        session.revision = session
                            .revision
                            .checked_add(1)
                            .ok_or_else(|| {
                                conflict("channel session revision exhausted")
                            })?;
                    }
                }
            }
            directive = Some(play(mode, &mut sessions[i], r.device_id)?);
            sessions[i].revision += 1;
            response_index = Some(i);
        }
        ProgrammeCommand::ResumeRetained { ticket } => {
            let i = index(sessions, ticket.channel_id)?;
            check_revision(&sessions[i], r)?;
            if sessions[i].status != ChannelSessionStatus::Paused {
                return Err(conflict(
                    "retained resume requires the current paused occurrence",
                ));
            }
            check_ticket_binding(mode, &sessions[i], ticket)?;
            directive = Some(play(mode, &mut sessions[i], r.device_id)?);
            sessions[i].revision += 1;
            response_index = Some(i);
        }
        ProgrammeCommand::Switch {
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
        ProgrammeCommand::Checkpoint { observation }
        | ProgrammeCommand::Pause { observation } => {
            let i = index(sessions, observation.ticket.channel_id)?;
            check_revision(&sessions[i], r)?;
            if observe(
                mode,
                &mut sessions[i],
                observation,
                matches!(&r.command, ProgrammeCommand::Pause { .. }),
            )? {
                watch = Some(observation.clone());
            }
            if matches!(&r.command, ProgrammeCommand::Pause { .. }) {
                sessions[i].status = ChannelSessionStatus::Paused;
            }
            sessions[i].revision += 1;
            response_index = Some(i);
        }
        ProgrammeCommand::Exit { observation } => {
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
        ProgrammeCommand::Advance {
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
                if disposition == CompletionDisposition::AdvanceNormally {
                    directive =
                        Some(play(mode, &mut sessions[i], r.device_id)?);
                } else {
                    sessions[i].status = ChannelSessionStatus::Paused;
                }
            } else {
                sessions[i].status = ChannelSessionStatus::Exhausted;
                sessions[i].duration_ms = None;
            }
            if disposition == CompletionDisposition::RetainContinuation {
                mode.active_channel_id = None;
                mode.device_id = None;
                mode.generation = mode
                    .generation
                    .checked_add(1)
                    .ok_or_else(|| conflict("channel generation exhausted"))?;
            }
            sessions[i].revision += 1;
            response_index = Some(i);
        }
        ProgrammeCommand::NextItem {
            ticket,
            observation,
        }
        | ProgrammeCommand::PreviousItem {
            ticket,
            observation,
        } => {
            let i = index(sessions, ticket.channel_id)?;
            check_revision(&sessions[i], r)?;
            if sessions[i].status == ChannelSessionStatus::Paused {
                check_ticket_binding(mode, &sessions[i], ticket)?;
                if observation.is_some() {
                    return Err(invalid(
                        "paused navigation cannot supply a playback observation",
                    ));
                }
            } else {
                check_ticket(mode, &sessions[i], ticket)?;
            }
            if let Some(observation) = observation {
                if observation.ticket != *ticket {
                    return Err(invalid(
                        "navigation observation has a different ticket",
                    ));
                }
                if observe(mode, &mut sessions[i], observation, true)? {
                    watch = Some(observation.clone());
                }
            }
            let previous =
                matches!(&r.command, ProgrammeCommand::PreviousItem { .. });
            let target = if previous {
                sessions[i].cursor.checked_sub(1)
            } else {
                sessions[i]
                    .cursor
                    .checked_add(1)
                    .filter(|at| *at < sessions[i].lineup.entries.len())
            }
            .ok_or_else(|| invalid("channel_item_navigation_unavailable"))?;
            let departed = sessions[i].cursor;
            sessions[i].lineup.entries[departed].resume_position_ms = 0;
            sessions[i].cursor = target;
            // A deliberate replay gets a new occurrence/viewing. Completed original bindings
            // remain immutable; repeated titles still follow their actual lineup positions.
            let entry = &mut sessions[i].lineup.entries[target];
            entry.occurrence_id = Uuid::now_v7();
            if previous {
                entry.resume_position_ms = 0;
            }
            sessions[i].position_ms = entry.resume_position_ms;
            sessions[i].duration_ms =
                sessions[i].lineup.entries[target].duration_ms;
            // Lineup documents are immutable, including occurrence identity and resume
            // positions. Navigation versions the whole snapshot before persistence.
            sessions[i].lineup.id = Uuid::now_v7();
            sessions[i].lineup.content_hash =
                programme_lineup_hash(&sessions[i].lineup.entries)?;
            directive = Some(play(mode, &mut sessions[i], r.device_id)?);
            sessions[i].revision += 1;
            response_index = Some(i);
        }
        ProgrammeCommand::LoadFailed { ticket } => {
            let i = index(sessions, ticket.channel_id)?;
            check_revision(&sessions[i], r)?;
            check_ticket(mode, &sessions[i], ticket)?;
            sessions[i].status = ChannelSessionStatus::NeedsAttention;
            sessions[i].revision += 1;
            response_index = Some(i);
        }
        ProgrammeCommand::ApplyUpcoming {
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
            session.lineup.content_hash = programme_lineup_hash(&entries)?;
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

/// Durable scheduler input/state. Repository resolution supplies complete,
/// authorized canonical members; the scheduler never trusts a forecast as input.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PersonalProgrammingItem {
    pub item: ForecastItem,
    pub ordinary_completed: bool,
}
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PersonalProgrammingMember {
    pub canonical_key: String,
    pub items: Vec<PersonalProgrammingItem>,
}
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PersonalProgrammingSource {
    pub entry: SourceEntry,
    pub evidence: SourceEvidence,
    pub members: Vec<PersonalProgrammingMember>,
}
#[derive(
    Debug, Clone, Default, serde::Serialize, serde::Deserialize, PartialEq, Eq,
)]
pub struct PersonalTraversal {
    pub revision: u64,
    pub member_keys: Vec<String>,
    pub next_member: usize,
}
#[derive(
    Debug, Clone, Default, serde::Serialize, serde::Deserialize, PartialEq, Eq,
)]
pub struct PersonalItemProgress {
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub completed: bool,
    pub viewing_id: Option<Uuid>,
    pub viewing_open: bool,
}
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PersonalCursorSnapshot {
    pub cursor_id: Uuid,
    pub canonical_key: String,
    pub cycle: u64,
    pub revision: u64,
    pub initialized_from: IndependentStart,
    pub items: std::collections::BTreeMap<String, PersonalItemProgress>,
}
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ScheduledPersonalItem {
    pub item: ForecastItem,
    pub member_key: String,
    pub cursor_id: Option<Uuid>,
    pub cursor_cycle: Option<u64>,
    pub existing_viewing_id: Option<Uuid>,
    pub traversal_after: PersonalTraversal,
}
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ScheduledPersonalTurn {
    pub source_id: Uuid,
    pub items: Vec<ScheduledPersonalItem>,
    pub repeat_keys: Vec<String>,
    pub partial: bool,
}

pub fn validate_personal_draft(
    draft: &PersonalChannelDraft,
) -> Result<(), ChannelContractError> {
    validate_personal_draft_for_edit(draft, false)
}

/// Existing channels may keep their identity/settings when their final future
/// source is removed. New creation retains the nonempty-source admission rule.
pub(crate) fn validate_personal_update_draft(
    draft: &PersonalChannelDraft,
) -> Result<(), ChannelContractError> {
    validate_personal_draft_for_edit(draft, true)
}

fn validate_personal_draft_for_edit(
    draft: &PersonalChannelDraft,
    existing: bool,
) -> Result<(), ChannelContractError> {
    if draft.title.trim().is_empty()
        || draft.title.len() > 200
        || (!existing && draft.sources.is_empty())
        || draft.sources.len() > PERSONAL_MAX_SOURCES
    {
        return Err(invalid("channel_personal_definition_invalid"));
    }
    match draft.turn_length {
        TurnLength::EpisodeCount { episodes }
            if episodes == 0 || episodes as usize > PERSONAL_MAX_TURN_ITEMS =>
        {
            return Err(invalid("channel_turn_limit_exceeded"));
        }
        TurnLength::ApproximateTime { target_ms }
            if target_ms == 0 || target_ms > i64::MAX as u64 =>
        {
            return Err(invalid("channel_turn_limit_exceeded"));
        }
        _ => {}
    }
    let mut ids = HashSet::new();
    for source in &draft.sources {
        if source.source_id.is_nil() || !ids.insert(source.source_id) {
            return Err(invalid("channel_duplicate_source_id"));
        }
        if matches!(source.source,PersonalChannelSource::Series{media_id} if !matches!(media_id,ferrex_model::MediaID::Series(_)))
        {
            return Err(invalid("channel_source_series_required"));
        }
        if source.progress_policy == ChannelProgressPolicy::Ordinary
            && (source.independent_start.is_some()
                || source.caught_up == CaughtUpBehavior::Repeat)
        {
            return Err(invalid("channel_ordinary_repeat_unsupported"));
        }
    }
    Ok(())
}
fn scheduler_increment(value: u64) -> Result<u64, ChannelContractError> {
    value
        .checked_add(1)
        .filter(|v| *v <= i64::MAX as u64)
        .ok_or_else(|| conflict("channel_revision_exhausted"))
}
fn shuffle_sources(ids: &mut [Uuid]) {
    use rand::seq::SliceRandom;
    ids.shuffle(&mut rand::rng());
}
pub fn new_personal_round(
    sources: &[SourceEntry],
    order: SourceOrder,
    number: u64,
) -> RoundState {
    let mut source_ids =
        sources.iter().map(|s| s.source_id).collect::<Vec<_>>();
    if order == SourceOrder::ShuffledRounds {
        shuffle_sources(&mut source_ids);
    }
    RoundState {
        round_id: Uuid::now_v7(),
        number,
        source_ids,
        next_index: 0,
        visited_source_ids: Vec::new(),
    }
}
/// Applied once in the accepted edit transaction. The visited set and active
/// whole turn survive. Policy-only edits preserve surviving future order.
pub fn reconcile_personal_round(
    round: &mut RoundState,
    old: &PersonalChannelDefinitionV2,
    new: &PersonalChannelDefinitionV2,
) {
    let authored = new.sources.iter().map(|s| s.source_id).collect::<Vec<_>>();
    let old_authored =
        old.sources.iter().map(|s| s.source_id).collect::<Vec<_>>();
    let visited = round
        .visited_source_ids
        .iter()
        .copied()
        .collect::<HashSet<_>>();
    let mut remainder = round
        .source_ids
        .iter()
        .skip(round.next_index as usize)
        .copied()
        .filter(|id| authored.contains(id) && !visited.contains(id))
        .collect::<Vec<_>>();
    for id in &authored {
        if !visited.contains(id) && !remainder.contains(id) {
            remainder.push(*id);
        }
    }
    if old.source_order != new.source_order || old_authored != authored {
        if new.source_order == SourceOrder::Ordered {
            remainder.sort_by_key(|id| authored.iter().position(|x| x == id));
        } else {
            shuffle_sources(&mut remainder);
        }
    }
    let mut prefix = round
        .visited_source_ids
        .iter()
        .copied()
        .filter(|id| authored.contains(id))
        .collect::<Vec<_>>();
    round.next_index = prefix.len() as u16;
    prefix.extend(remainder);
    round.source_ids = prefix;
}
pub fn reconcile_personal_traversal(
    traversal: &mut PersonalTraversal,
    source: &PersonalProgrammingSource,
) -> Result<(), ChannelContractError> {
    let current = traversal.member_keys.get(traversal.next_member).cloned();
    let keys = source
        .members
        .iter()
        .map(|m| m.canonical_key.clone())
        .collect::<Vec<_>>();
    let mut reconciled = traversal
        .member_keys
        .iter()
        .filter(|k| keys.contains(k))
        .cloned()
        .collect::<Vec<_>>();
    for key in keys {
        if !reconciled.contains(&key) {
            reconciled.push(key);
        }
    }
    if reconciled != traversal.member_keys {
        traversal.member_keys = reconciled;
        traversal.next_member = current
            .and_then(|k| traversal.member_keys.iter().position(|x| *x == k))
            .unwrap_or(0);
        traversal.revision = scheduler_increment(traversal.revision)?;
    }
    Ok(())
}
fn effective_item(
    item: &PersonalProgrammingItem,
    policy: ChannelProgressPolicy,
    cursors: &std::collections::BTreeMap<String, PersonalCursorSnapshot>,
    simulated: &HashSet<String>,
) -> Option<(ForecastItem, Option<Uuid>, Option<u64>, Option<Uuid>)> {
    let key = item.item.canonical_media_key.storage_key();
    if simulated.contains(&key) {
        return None;
    }
    if policy == ChannelProgressPolicy::Ordinary {
        return (!item.ordinary_completed)
            .then(|| (item.item.clone(), None, None, None));
    }
    let cursor = cursors.get(&item.item.canonical_media_key.cursor_key())?;
    let state = cursor.items.get(&key);
    if state.is_some_and(|p| p.completed && !p.viewing_open) {
        return None;
    }
    let mut forecast = item.item.clone();
    forecast.resume_position_ms = state.map_or(0, |p| p.position_ms);
    forecast.duration_ms =
        state.and_then(|p| p.duration_ms).or(forecast.duration_ms);
    Some((
        forecast,
        Some(cursor.cursor_id),
        Some(cursor.cycle),
        state.and_then(|p| p.viewing_id),
    ))
}
/// Plan a whole turn on copies. Only item completion later applies its captured
/// traversal transition; Skip leaves the unfinished item/traversal untouched.
pub fn schedule_personal_turn(
    source: &PersonalProgrammingSource,
    traversal: &PersonalTraversal,
    cursors: &std::collections::BTreeMap<String, PersonalCursorSnapshot>,
    length: TurnLength,
) -> Result<Option<ScheduledPersonalTurn>, ChannelContractError> {
    let mut next = traversal.clone();
    reconcile_personal_traversal(&mut next, source)?;
    if next.member_keys.is_empty() {
        return Ok(None);
    }
    let mut simulated = HashSet::new();
    let mut cursors = cursors.clone();
    let mut repeat_keys = Vec::new();
    let has_eligible = source.members.iter().any(|m| {
        m.items.iter().any(|i| {
            effective_item(
                i,
                source.entry.progress_policy,
                &cursors,
                &simulated,
            )
            .is_some()
        })
    });
    if !has_eligible
        && source.entry.caught_up == CaughtUpBehavior::Repeat
        && source.entry.progress_policy == ChannelProgressPolicy::Independent
    {
        for member in &source.members {
            if let Some(cursor) = cursors.get_mut(&member.canonical_key) {
                if !member.items.is_empty()
                    && !cursor.items.values().any(|p| p.viewing_open)
                {
                    cursor.cycle = scheduler_increment(cursor.cycle)?;
                    cursor.items.clear();
                    repeat_keys.push(member.canonical_key.clone());
                }
            }
        }
    }
    let mut selected: Vec<ScheduledPersonalItem> = Vec::new();
    let mut remaining_total = 0u64;
    let mut crossed = false;
    let requested = match length {
        TurnLength::OneItem => 1,
        TurnLength::EpisodeCount { episodes } => episodes as usize,
        TurnLength::ApproximateTime { .. } => PERSONAL_MAX_TURN_ITEMS + 1,
    };
    let mut fixed_member: Option<String> = None;
    for _ in 0..requested {
        let mut found = None;
        for offset in 0..next.member_keys.len() {
            let at = (next.next_member + offset) % next.member_keys.len();
            let member_key = &next.member_keys[at];
            if fixed_member.as_ref().is_some_and(|key| key != member_key) {
                continue;
            }
            let Some(member) = source
                .members
                .iter()
                .find(|m| m.canonical_key == *member_key)
            else {
                continue;
            };
            if let Some(item) = member.items.iter().find_map(|i| {
                effective_item(
                    i,
                    source.entry.progress_policy,
                    &cursors,
                    &simulated,
                )
            }) {
                found = Some((at, member_key.clone(), item));
                break;
            }
        }
        let Some((
            at,
            member_key,
            (item, cursor_id, cursor_cycle, existing_viewing_id),
        )) = found
        else {
            break;
        };
        let movie =
            matches!(item.canonical_media_key, CanonicalMediaKey::Movie { .. });
        if !selected.is_empty()
            && matches!(length, TurnLength::EpisodeCount { .. })
            && movie
        {
            break;
        }
        if !selected.is_empty()
            && matches!(length, TurnLength::ApproximateTime { .. })
            && item.duration_ms.is_none()
        {
            break;
        }
        let remaining = item
            .duration_ms
            .map(|d| d.saturating_sub(item.resume_position_ms));
        let key = item.canonical_media_key.storage_key();
        simulated.insert(key);
        next.next_member = at;
        match source.entry.collection_processing {
            CollectionProcessing::AfterEpisode => {
                next.next_member = (at + 1) % next.member_keys.len()
            }
            CollectionProcessing::AfterTurn => {
                fixed_member = Some(member_key.clone())
            }
            CollectionProcessing::AfterSeries => {
                let member = source
                    .members
                    .iter()
                    .find(|m| m.canonical_key == member_key)
                    .expect("resolved member");
                if !member.items.iter().any(|i| {
                    effective_item(
                        i,
                        source.entry.progress_policy,
                        &cursors,
                        &simulated,
                    )
                    .is_some()
                }) {
                    next.next_member = (at + 1) % next.member_keys.len();
                }
            }
        }
        next.revision = scheduler_increment(next.revision)?;
        selected.push(ScheduledPersonalItem {
            item,
            member_key,
            cursor_id,
            cursor_cycle,
            existing_viewing_id,
            traversal_after: next.clone(),
        });
        if movie && matches!(length, TurnLength::EpisodeCount { .. }) {
            break;
        }
        if let TurnLength::ApproximateTime { target_ms } = length {
            let Some(remaining) = remaining else {
                crossed = true;
                break;
            };
            let previous = remaining_total;
            remaining_total = remaining_total
                .checked_add(remaining)
                .ok_or_else(|| invalid("channel_turn_limit_exceeded"))?;
            if remaining_total >= target_ms {
                crossed = true;
                if selected.len() > 1
                    && target_ms.abs_diff(previous)
                        <= target_ms.abs_diff(remaining_total)
                {
                    selected.pop();
                }
                break;
            }
        }
    }
    if selected.is_empty() {
        return Ok(None);
    }
    if selected.len() > PERSONAL_MAX_TURN_ITEMS
        || (!crossed && selected.len() == PERSONAL_MAX_TURN_ITEMS + 1)
    {
        return Err(invalid("channel_turn_limit_exceeded"));
    }
    if source.entry.collection_processing == CollectionProcessing::AfterTurn {
        let last = selected.last_mut().expect("nonempty");
        let at = last
            .traversal_after
            .member_keys
            .iter()
            .position(|k| k == &last.member_key)
            .unwrap_or(0);
        last.traversal_after.next_member =
            (at + 1) % last.traversal_after.member_keys.len();
    }
    let partial = match length {
        TurnLength::EpisodeCount { episodes } => {
            selected.len() < episodes as usize
                && !matches!(
                    selected[0].item.canonical_media_key,
                    CanonicalMediaKey::Movie { .. }
                )
        }
        _ => false,
    };
    Ok(Some(ScheduledPersonalTurn {
        source_id: source.entry.source_id,
        items: selected,
        repeat_keys,
        partial,
    }))
}
