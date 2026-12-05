//! Bounded connected command admission. Persistence/auth and native effects are
//! separate owners; no reducer action writes watch progress or grants authority.
use crate::api::types::channels::{
    ChannelPlaybackTicket, ChannelProgressPolicy,
};
use crate::api::types::companion::connected::*;
use chrono::{DateTime, Duration, Utc};
use ferrex_model::MediaID;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const VERSION: u16 = 1;
pub const COMMAND_SECONDS: i64 = 30;
pub const EXECUTION_SECONDS: i64 = 15;
pub const MAX_QUEUE_ENTRIES: u16 = 64;
pub const MAX_EVENT_PAGE: u16 = 64;
const MAX_WIRE_INTEGER: u64 = i64::MAX as u64;

#[path = "connected_queue.rs"]
pub(crate) mod queue;

#[path = "connected_selected.rs"]
mod selected;
#[cfg(feature = "database")]
pub(crate) use selected::ChannelSelection;
#[cfg(feature = "database")]
pub(crate) use selected::NextEpisodeSelection;
#[cfg(feature = "database")]
pub(crate) use selected::NowReturn;
pub(crate) use selected::OrdinaryStartCancellation;
#[path = "connected_channel_failure.rs"]
#[cfg(feature = "database")]
mod channel_failure;
#[cfg(feature = "database")]
pub(crate) use channel_failure::{
    ChannelNoDispatchHold, ChannelRecoverySelection, PlaybackNoDispatchHold,
    QueueReturnResumeSelection, QueuedEntryResumeSelection,
    QueuedPlaybackRecoverySelection, TransferRecoverySelection,
};

#[path = "connected_channel_next.rs"]
mod channel_next;
#[path = "connected_channel_source.rs"]
mod channel_source;

#[path = "connected_boundary.rs"]
pub(crate) mod boundary;
#[path = "connected_transfer.rs"]
pub(crate) mod transfer;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ConnectedError {
    #[error("invalid_request")]
    Invalid,
    #[error("unsupported_protocol")]
    UnsupportedProtocol,
    #[error("unsupported_action")]
    UnsupportedAction,
    #[error("unsupported_context")]
    UnsupportedContext,
    #[error("context_changed")]
    ContextChanged,
    #[error("command_id_reused")]
    CommandIdReused,
    #[error("execution_already_authorized")]
    AlreadyAuthorized,
    #[error("observation_mismatch")]
    ObservationMismatch,
    #[error("operation_expired")]
    Expired,
    #[error("operation_not_pending")]
    NotPending,
}
type Result<T> = std::result::Result<T, ConnectedError>;
fn require(value: bool) -> Result<()> {
    if value {
        Ok(())
    } else {
        Err(ConnectedError::Invalid)
    }
}
fn number(value: u64) -> bool {
    value <= MAX_WIRE_INTEGER
}
fn playable(media: MediaID) -> bool {
    matches!(media, MediaID::Movie(_) | MediaID::Episode(_))
        && !media.as_uuid().is_nil()
}
fn text(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && !value.chars().any(char::is_control)
}
fn ticket_valid(t: &ChannelPlaybackTicket) -> bool {
    !t.directive_id.is_nil()
        && !t.channel_id.is_nil()
        && !t.session_id.is_nil()
        && !t.occurrence_id.is_nil()
        && t.server_generation > 0
        && number(t.server_generation)
        && t.lease_epoch.is_none_or(number)
        && playable(t.media_id)
        && number(t.resume_position_ms)
}
fn fence_valid(f: &ReceiverFence) -> bool {
    !f.incarnation.is_nil()
        && number(f.control_epoch)
        && f.local_generation > 0
        && number(f.local_generation)
}
fn position_valid(p: &ConfirmedPosition) -> bool {
    p.event_sequence > 0
        && number(p.event_sequence)
        && number(p.position_ms)
        && p.duration_ms.is_none_or(number)
}
/// Admission rule for a playback context. It stays in core with the reducer;
/// `PlaybackContext` itself is a wire type in ferrex-api-types.
pub trait PlaybackContextRules {
    fn validate(&self) -> Result<()>;
}

impl PlaybackContextRules for PlaybackContext {
    fn validate(&self) -> Result<()> {
        require(match self {
            Self::Ordinary { binding: b } => {
                b.version == 1
                    && playable(b.media_id)
                    && !b.viewing_id.is_nil()
                    && !b.device_id.is_nil()
                    && !b.delivery_id.is_nil()
                    && b.server_generation > 0
                    && number(b.server_generation)
                    && number(b.revision)
                    && b.canonical_media_key.is_valid()
                    && b.progress_policy == ChannelProgressPolicy::Ordinary
            }
            Self::FiniteChannel {
                mode_revision,
                session_revision,
                ticket,
            } => {
                number(*mode_revision)
                    && number(*session_revision)
                    && ticket_valid(ticket)
            }
            Self::PersonalChannel {
                mode_revision,
                session_revision,
                ticket,
            } => {
                let b = &ticket.viewing_binding;
                number(*mode_revision)
                    && number(*session_revision)
                    && ticket_valid(&ticket.ticket)
                    && b.version == 1
                    && !b.turn_id.is_nil()
                    && !b.source_id.is_nil()
                    && !b.viewing_id.is_nil()
                    && b.canonical_media_key.is_valid()
                    && match b.progress_policy {
                        ChannelProgressPolicy::Ordinary => {
                            b.cursor_id.is_none() && b.cursor_cycle.is_none()
                        }
                        ChannelProgressPolicy::Independent => {
                            b.cursor_id.is_some_and(|id| !id.is_nil())
                                && b.cursor_cycle.is_some_and(number)
                        }
                    }
            }
        })
    }
}
fn unique<T: PartialEq>(items: &[T]) -> bool {
    items
        .iter()
        .enumerate()
        .all(|(i, v)| !items[..i].contains(v))
}
/// Passive progress revisions may advance without changing executable identity.
fn compatible_context(
    old: &Option<PlaybackContext>,
    new: &Option<PlaybackContext>,
) -> bool {
    let mut normalized = old.clone();
    match (&mut normalized, new) {
        (
            Some(PlaybackContext::FiniteChannel {
                mode_revision: am,
                session_revision: ar,
                ..
            }),
            Some(PlaybackContext::FiniteChannel {
                mode_revision: bm,
                session_revision: br,
                ..
            }),
        )
        | (
            Some(PlaybackContext::PersonalChannel {
                mode_revision: am,
                session_revision: ar,
                ..
            }),
            Some(PlaybackContext::PersonalChannel {
                mode_revision: bm,
                session_revision: br,
                ..
            }),
        ) if bm >= am && br >= ar => {
            *am = *bm;
            *ar = *br;
        }
        _ => {}
    }
    &normalized == new
}
fn compatible_expected(
    expected: &ExpectedPlayback,
    snapshot: &ReceiverSnapshot,
) -> bool {
    expected.fence == snapshot.fence
        && expected.snapshot_sequence > 0
        && snapshot.reaches_expected_cursor(expected.snapshot_sequence)
        && compatible_context(&expected.context, &snapshot.context)
}

/// Receiver-snapshot admission. The rules stay in core with the reducer;
/// `ReceiverSnapshot` itself is a wire type in ferrex-api-types.
pub trait ReceiverSnapshotRules {
    fn validate(&self) -> Result<()>;
    /// Sequence is monotonic across generations for an incarnation. A replay
    /// with the same sequence must be byte-equivalent after typed decoding.
    fn admit_after(&self, previous: &Self) -> Result<bool>;
}

/// Snapshot ordering shared by the reducer and the companion repositories.
pub(crate) trait ReceiverSnapshotOrder {
    /// Native ordering is shared by HTTP snapshots and live observations. Their
    /// publication counters have different scopes and must never be compared.
    fn admit_native_after(&self, previous: &Self) -> Result<()>;
    /// Ordering for a domain-authorized context transition; it grants no context
    /// authority by itself. Native stamps, epochs and position watermarks remain
    /// mandatory independently of the transport cursor.
    fn admit_native_order_after(&self, previous: &Self) -> Result<()>;
    fn uses_native_order_with(&self, previous: &Self) -> bool;
    fn observed_after(&self, previous: &Self) -> bool;
    fn observed_at_least_as_recent_as(&self, previous: &Self) -> bool;
    /// A separately proven executor drain can confirm an already Paused frame
    /// without inventing another native event. Callers must match the permit,
    /// exact fence/context, drain witness and identified checkpoint themselves.
    fn observed_for_quiescence_after(&self, previous: &Self) -> bool;
    /// ExpectedPlayback carries a legacy/canonical cursor, not the receiver's
    /// native stamp. Callers still establish exact expected fence/context and
    /// validate the modern native observation against current server facts.
    fn reaches_expected_cursor(&self, cursor: u64) -> bool;
    fn advances_expected_cursor(&self, cursor: u64) -> bool;
    /// Every persistence path applies this stamp guard, including correlated
    /// operation completions whose domain admission can cross context changes.
    fn admit_native_revision_after(&self, previous: &Self) -> Result<()>;
    /// Correlated completion may settle its own immutable receipt behind a
    /// newer passive native observation. Keep exact operation fencing and check
    /// that the newer observation genuinely admits after the historical one.
    fn superseded_native_observation_by(&self, newer: &Self) -> Result<bool>;
}

impl ReceiverSnapshotRules for ReceiverSnapshot {
    fn validate(&self) -> Result<()> {
        if self.version != VERSION {
            return Err(ConnectedError::UnsupportedProtocol);
        }
        require(
            fence_valid(&self.fence)
                && self
                    .native_observation_revision
                    .is_none_or(|r| r > 0 && number(r))
                && self.sequence > 0
                && number(self.sequence),
        )?;
        require(
            self.position.as_ref().is_none_or(position_valid)
                && self.volume.as_ref().is_none_or(|v| v.level <= 1000),
        )?;
        require(
            self.audio_tracks.len() <= 64 && self.subtitle_tracks.len() <= 64,
        )?;
        for (tracks, selected) in [
            (&self.audio_tracks, &self.selected_audio),
            (&self.subtitle_tracks, &self.selected_subtitle),
        ] {
            require(tracks.iter().all(|t| {
                text(&t.id, 128)
                    && text(&t.label, 256)
                    && t.language.as_ref().is_none_or(|v| text(v, 32))
            }))?;
            let ids: Vec<_> = tracks.iter().map(|t| &t.id).collect();
            require(
                unique(&ids)
                    && selected
                        .as_ref()
                        .is_none_or(|id| tracks.iter().any(|t| &t.id == id)),
            )?;
        }
        require(
            unique(&self.capabilities.contexts)
                && unique(&self.capabilities.actions),
        )?;
        match &self.context {
            Some(context) => {
                context.validate()?;
                require(self.state != RuntimeState::Idle)?;
                if !self.capabilities.contexts.contains(&context.kind()) {
                    return Err(ConnectedError::UnsupportedContext);
                }
            }
            None => require(
                self.state == RuntimeState::Idle && self.position.is_none(),
            )?,
        }
        Ok(())
    }

    fn admit_after(&self, previous: &Self) -> Result<bool> {
        self.validate()?;
        if self.uses_native_order_with(previous) {
            self.admit_native_after(previous)?;
            let mut normalized = self.clone();
            normalized.sequence = previous.sequence;
            return Ok(normalized != *previous);
        }
        if self.fence.incarnation != previous.fence.incarnation
            || self.fence.control_epoch < previous.fence.control_epoch
            || self.sequence < previous.sequence
        {
            return Err(ConnectedError::ContextChanged);
        }
        if self.sequence == previous.sequence {
            if self == previous {
                return Ok(false);
            }
            return Err(ConnectedError::ContextChanged);
        }
        self.admit_native_after(previous)?;
        Ok(true)
    }
}

impl ReceiverSnapshotOrder for ReceiverSnapshot {
    fn admit_native_after(&self, previous: &Self) -> Result<()> {
        self.admit_native_order_after(previous)?;
        if self.fence == previous.fence
            && !compatible_context(&previous.context, &self.context)
        {
            return Err(ConnectedError::ContextChanged);
        }
        Ok(())
    }

    fn admit_native_order_after(&self, previous: &Self) -> Result<()> {
        self.validate()?;
        if self.fence.incarnation != previous.fence.incarnation
            || self.fence.control_epoch < previous.fence.control_epoch
            || self.fence.local_generation < previous.fence.local_generation
        {
            return Err(ConnectedError::ContextChanged);
        }
        self.admit_native_revision_after(previous)?;
        if self.fence.local_generation == previous.fence.local_generation {
            match (&previous.position, &self.position) {
                // Retain the last actual sample through gaps/seeking. Accepting
                // None here would erase this generation's freshness watermark.
                (Some(_), None) => return Err(ConnectedError::ContextChanged),
                (Some(old), Some(new))
                    if new.event_sequence < old.event_sequence
                        || (new.event_sequence == old.event_sequence
                            && new != old) =>
                {
                    return Err(ConnectedError::ContextChanged);
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn uses_native_order_with(&self, previous: &Self) -> bool {
        self.native_observation_revision.is_some()
            && previous.native_observation_revision.is_some()
    }

    fn observed_after(&self, previous: &Self) -> bool {
        if self.uses_native_order_with(previous) {
            self.admit_native_order_after(previous).is_ok()
                && (self.fence != previous.fence
                    || self.native_observation_revision
                        != previous.native_observation_revision)
        } else {
            self.sequence > previous.sequence
        }
    }

    fn observed_at_least_as_recent_as(&self, previous: &Self) -> bool {
        if self.uses_native_order_with(previous) {
            self.admit_native_order_after(previous).is_ok()
        } else {
            self.sequence >= previous.sequence
        }
    }

    fn observed_for_quiescence_after(&self, previous: &Self) -> bool {
        if self.uses_native_order_with(previous) {
            self.observed_at_least_as_recent_as(previous)
        } else {
            self.observed_after(previous)
        }
    }

    fn reaches_expected_cursor(&self, cursor: u64) -> bool {
        cursor > 0
            && number(cursor)
            && (self.native_observation_revision.is_some()
                || self.sequence >= cursor)
    }

    fn advances_expected_cursor(&self, cursor: u64) -> bool {
        cursor > 0
            && number(cursor)
            && (self.native_observation_revision.is_some()
                || self.sequence > cursor)
    }

    fn admit_native_revision_after(&self, previous: &Self) -> Result<()> {
        if self.fence.incarnation != previous.fence.incarnation
            || self.fence.local_generation < previous.fence.local_generation
        {
            return Err(ConnectedError::ContextChanged);
        }
        match (
            self.native_observation_revision,
            previous.native_observation_revision,
        ) {
            (None, Some(_)) => return Err(ConnectedError::ContextChanged),
            (Some(new), Some(old))
                if self.fence.local_generation
                    == previous.fence.local_generation =>
            {
                if new < old
                    || (new == old && !same_native_facts(self, previous))
                {
                    return Err(ConnectedError::ContextChanged);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn superseded_native_observation_by(&self, newer: &Self) -> Result<bool> {
        if self.fence == newer.fence
            && matches!((self.native_observation_revision, newer.native_observation_revision), (Some(old), Some(new)) if old < new)
        {
            newer.admit_native_after(self)?;
            return Ok(true);
        }
        Ok(false)
    }
}

fn same_native_facts(
    this: &ReceiverSnapshot,
    other: &ReceiverSnapshot,
) -> bool {
    this.context == other.context
        && this.state == other.state
        && this.position == other.position
        && this.volume == other.volume
        && this.audio_tracks == other.audio_tracks
        && this.subtitle_tracks == other.subtitle_tracks
        && this.selected_audio == other.selected_audio
        && this.selected_subtitle == other.selected_subtitle
}

/// This validator is not a grant/corpus check. The repository must hold and
/// recheck real authenticated authority and hooks in the transaction.
pub fn admit_action(
    action: &Action,
    snapshot: &ReceiverSnapshot,
    service: &ReceiverCapabilities,
) -> Result<()> {
    snapshot.validate()?;
    if !service.actions.contains(&action.kind())
        || !snapshot.capabilities.actions.contains(&action.kind())
    {
        return Err(ConnectedError::UnsupportedAction);
    }
    if snapshot
        .context
        .as_ref()
        .is_some_and(|c| !service.contexts.contains(&c.kind()))
    {
        return Err(ConnectedError::UnsupportedContext);
    }
    let bound = || {
        snapshot
            .context
            .as_ref()
            .ok_or(ConnectedError::UnsupportedContext)
    };
    match action {
        Action::Play | Action::Pause => {
            bound()?;
            require(matches!(
                snapshot.state,
                RuntimeState::Playing | RuntimeState::Paused
            ))?;
        }
        Action::Seek { position_ms } => {
            bound()?;
            require(number(*position_ms))?;
            require(matches!(
                snapshot.state,
                RuntimeState::Playing | RuntimeState::Paused
            ))?;
            require(snapshot.position.as_ref().is_some_and(|p| {
                p.duration_ms.is_none_or(|d| *position_ms <= d)
            }))?;
        }
        Action::NextEpisode => require(
            matches!(bound()?, PlaybackContext::Ordinary { binding } if matches!(binding.media_id, MediaID::Episode(_))),
        )?,
        Action::NextItem => {
            require(matches!(bound()?, PlaybackContext::FiniteChannel { .. }))?
        }
        Action::NextTurn => require(matches!(
            bound()?,
            PlaybackContext::PersonalChannel { .. }
        ))?,
        Action::SetVolume { level } => {
            require(*level <= 1000 && snapshot.volume.is_some())?;
        }
        Action::SetMuted { .. } => require(snapshot.volume.is_some())?,
        Action::SelectAudio { track_id } => {
            require(snapshot.audio_tracks.iter().any(|t| &t.id == track_id))?
        }
        Action::SelectSubtitle { track_id } => {
            require(track_id.as_ref().is_none_or(|id| {
                snapshot.subtitle_tracks.iter().any(|t| &t.id == id)
            }))?
        }
        Action::PlaySelected { target, placement } => {
            if *placement == Placement::Next
                && (!snapshot
                    .capabilities
                    .contexts
                    .contains(&ContextKind::Ordinary)
                    || !snapshot
                        .capabilities
                        .actions
                        .contains(&ActionKind::QueueMove)
                    || !snapshot
                        .capabilities
                        .actions
                        .contains(&ActionKind::QueueRemove))
            {
                return Err(ConnectedError::UnsupportedAction);
            }
            if *placement == Placement::Next
                && !matches!(target, StartTarget::OrdinaryMedia { .. })
            {
                return Err(ConnectedError::UnsupportedAction);
            }
            match target {
                StartTarget::OrdinaryMedia { media_id, .. } => {
                    require(playable(*media_id))?
                }
                StartTarget::FiniteChannel { channel_id }
                | StartTarget::PersonalChannel { channel_id } => {
                    require(!channel_id.is_nil())?
                }
            }
        }
        Action::QueueRemove {
            entry_id,
            expected_queue_revision,
        } => require(!entry_id.is_nil() && number(*expected_queue_revision))?,
        Action::QueueMove {
            entry_id,
            before_entry_id,
            expected_queue_revision,
        } => require(
            !entry_id.is_nil()
                && before_entry_id
                    .is_none_or(|id| !id.is_nil() && id != *entry_id)
                && number(*expected_queue_revision),
        )?,
    }
    Ok(())
}

/// Owned durable request/receipt state. Serialization belongs to the repository;
/// authorization tokens are deliberately not reconstructed from a receipt.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectedOperation {
    request: SubmitCommand,
    receipt: CommandReceipt,
    authorization_snapshot: Option<ReceiverSnapshot>,
    execution_deadline: Option<DateTime<Utc>>,
    report: Option<ObservedCommand>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retirement: Option<RetireReceiverCommand>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prepared_start: Option<PreparedPlayback>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    replacement: Option<AuthorizeOrdinaryReplacement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    replacement_target_before_effect: Option<ReplacementTargetBeforeEffect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    start_cancellation: Option<selected::OrdinaryStartCancellation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    channel_start: Option<AuthorizeCommand>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    channel_start_outcome: Option<ChannelStartOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg(feature = "database")]
    channel_selection: Option<selected::ChannelSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg(feature = "database")]
    now_return: Option<selected::NowReturn>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg(feature = "database")]
    channel_no_dispatch: Option<ChannelNoDispatchHold>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg(feature = "database")]
    channel_recovery: Option<ChannelRecoverySelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg(feature = "database")]
    queue_return_resume: Option<QueueReturnResumeSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg(feature = "database")]
    next_episode: Option<selected::NextEpisodeSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg(feature = "database")]
    queued_playback_recovery: Option<QueuedPlaybackRecoverySelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg(feature = "database")]
    queued_entry_resume: Option<QueuedEntryResumeSelection>,
    /// Monotonic private consumption; public receipt/first facts stay unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg(feature = "database")]
    queued_recovery_successor: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg(feature = "database")]
    transfer_recovery: Option<Box<TransferRecoverySelection>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg(feature = "database")]
    playback_no_dispatch: Option<Box<PlaybackNoDispatchHold>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg(feature = "database")]
    playback_recovery_successor: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    channel_source_replacement: Option<AuthorizeChannelSourceReplacement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    channel_next: Option<Box<AuthorizeChannelNext>>,
}
impl ConnectedOperation {
    pub fn accept(
        request: SubmitCommand,
        snapshot: &ReceiverSnapshot,
        service: &ReceiverCapabilities,
        now: DateTime<Utc>,
    ) -> Result<Self> {
        if request.version != VERSION {
            return Err(ConnectedError::UnsupportedProtocol);
        }
        require(
            !request.operation_id.is_nil()
                && !request.grant_id.is_nil()
                && request.grant_revision > 0
                && number(request.grant_revision),
        )?;
        require(
            request.expires_at > request.issued_at
                && request.expires_at - request.issued_at
                    <= Duration::seconds(COMMAND_SECONDS)
                && request.issued_at <= now + Duration::seconds(5),
        )?;
        if request.expires_at <= now {
            return Err(ConnectedError::Expired);
        }
        if !compatible_expected(&request.expected, snapshot) {
            return Err(ConnectedError::ContextChanged);
        }
        admit_action(&request.action, snapshot, service)?;
        let receipt = CommandReceipt {
            version: VERSION,
            operation_id: request.operation_id,
            sequence: 1,
            accepted_at: now,
            expires_at: request.expires_at,
            expected: request.expected.clone(),
            action: request.action.clone(),
            execution: Execution::Pending,
            execution_id: None,
            observed: None,
            reason: None,
        };
        Ok(Self {
            request,
            receipt,
            authorization_snapshot: None,
            execution_deadline: None,
            report: None,
            retirement: None,
            prepared_start: None,
            replacement: None,
            replacement_target_before_effect: None,
            start_cancellation: None,
            channel_start: None,
            channel_start_outcome: None,
            #[cfg(feature = "database")]
            channel_selection: None,
            #[cfg(feature = "database")]
            now_return: None,
            #[cfg(feature = "database")]
            channel_no_dispatch: None,
            #[cfg(feature = "database")]
            channel_recovery: None,
            #[cfg(feature = "database")]
            queue_return_resume: None,
            #[cfg(feature = "database")]
            next_episode: None,
            #[cfg(feature = "database")]
            queued_playback_recovery: None,
            #[cfg(feature = "database")]
            queued_entry_resume: None,
            #[cfg(feature = "database")]
            queued_recovery_successor: None,
            #[cfg(feature = "database")]
            transfer_recovery: None,
            #[cfg(feature = "database")]
            playback_no_dispatch: None,
            #[cfg(feature = "database")]
            playback_recovery_successor: None,
            channel_source_replacement: None,
            channel_next: None,
        })
    }
    pub(crate) fn request(&self) -> &SubmitCommand {
        &self.request
    }
    pub(crate) fn target_failed_before_effect(
        &self,
    ) -> Option<&ReplacementTargetBeforeEffect> {
        self.replacement_target_before_effect.as_ref()
    }
    pub(crate) fn prepared_start(&self) -> Option<&PreparedPlayback> {
        self.prepared_start.as_ref()
    }
    pub(crate) fn fail(
        &mut self,
        report: &ReportFailure,
    ) -> Result<&CommandReceipt> {
        if self.receipt.execution_id != Some(report.execution_id) {
            return Err(ConnectedError::ObservationMismatch);
        }
        if !matches!(
            self.receipt.execution,
            Execution::Authorized | Execution::Unknown
        ) && !matches!(
            (self.receipt.execution, report.kind),
            (Execution::FailedBeforeEffect, FailureKind::BeforeEffect)
        ) {
            return Err(ConnectedError::NotPending);
        }
        #[cfg(feature = "database")]
        let resumed_history = self.transfer_recovery.is_some();
        #[cfg(not(feature = "database"))]
        let resumed_history = false;
        let domain_started = resumed_history
            || self.replacement.is_some()
            || self.channel_source_replacement.is_some()
            || self.channel_start_outcome
                == Some(ChannelStartOutcome::Prepared);
        let new_target_fact = if domain_started
            && report.kind == FailureKind::BeforeEffect
            && self.replacement_target_before_effect.is_none()
        {
            Some(ReplacementTargetBeforeEffect {
                execution_id: report.execution_id,
                expected: self
                    .authorization_snapshot
                    .as_ref()
                    .ok_or(ConnectedError::ObservationMismatch)?
                    .fence
                    .clone(),
            })
        } else {
            None
        };
        let state = match report.kind {
            // Source close or canonical channel Start has already committed.
            // A target load failure cannot certify no domain effect.
            FailureKind::BeforeEffect if domain_started => Execution::Unknown,
            FailureKind::BeforeEffect => Execution::FailedBeforeEffect,
            FailureKind::Unknown => Execution::Unknown,
        };
        if self.receipt.execution == state {
            if new_target_fact.is_some() {
                self.advance(Execution::Unknown)?;
                self.replacement_target_before_effect = new_target_fact;
                self.receipt.reason = Some(
                    if self.channel_source_replacement.is_some() {
                        "channel_source_suspended_target_load_failed_before_effect"
                    } else if self.replacement.is_some() {
                        "replacement_source_closed_load_failed_before_effect"
                    } else {
                        "channel_started_load_failed_before_effect"
                    }
                    .into(),
                );
            }
            return Ok(&self.receipt);
        }
        if !matches!(
            self.receipt.execution,
            Execution::Authorized | Execution::Unknown
        ) {
            return Err(ConnectedError::NotPending);
        }
        self.advance(state)?;
        if new_target_fact.is_some() {
            self.replacement_target_before_effect = new_target_fact;
        }
        if self.channel_source_replacement.is_some() {
            self.receipt.reason = Some(match report.kind {
                FailureKind::BeforeEffect => "channel_source_suspended_target_load_failed_before_effect",
                FailureKind::Unknown => "channel_source_suspended_target_load_unconfirmed",
            }.into());
        } else if self.replacement.is_some() {
            self.receipt.reason = Some(
                match report.kind {
                    FailureKind::BeforeEffect => {
                        "replacement_source_closed_load_failed_before_effect"
                    }
                    FailureKind::Unknown => {
                        "replacement_source_closed_load_unconfirmed"
                    }
                }
                .into(),
            );
        } else if domain_started {
            self.receipt.reason = Some(
                match report.kind {
                    FailureKind::BeforeEffect => {
                        "channel_started_load_failed_before_effect"
                    }
                    FailureKind::Unknown => "channel_started_load_unconfirmed",
                }
                .into(),
            );
        }
        Ok(&self.receipt)
    }
    pub(crate) fn invalidate(
        &mut self,
        local_control: bool,
    ) -> Result<&CommandReceipt> {
        let next = match self.receipt.execution {
            Execution::Pending => Some(Execution::Superseded),
            Execution::Authorized | Execution::Unknown if local_control => {
                Some(Execution::Superseded)
            }
            Execution::Authorized => Some(Execution::Unknown),
            _ => None,
        };
        if let Some(next) = next {
            self.advance(next)?;
            self.receipt.reason = Some(
                if self.receipt.execution_id.is_some() {
                    "authority_or_local_control_effect_unknown"
                } else {
                    "authority_or_local_control_changed"
                }
                .into(),
            );
        }
        Ok(&self.receipt)
    }
    pub fn receipt(&self) -> &CommandReceipt {
        &self.receipt
    }
    pub(crate) fn retirement(&self) -> Option<&RetireReceiverCommand> {
        self.retirement.as_ref()
    }
    /// Records future-executor quiescence without deciding its past effect.
    /// Repository authority proves the retired receiver endpoint separately.
    pub(crate) fn retire_receiver(
        &mut self,
        request: RetireReceiverCommand,
    ) -> Result<bool> {
        if let Some(first) = &self.retirement {
            return if first == &request {
                Ok(false)
            } else {
                Err(ConnectedError::CommandIdReused)
            };
        }
        require(
            request.version == VERSION
                && request.request_id.get_version_num() == 7
                && !request.original_auth_session_id.is_nil()
                && !request.execution_id.is_nil()
                && request.quiescence.witness_id.get_version_num() == 7
                && !request.quiescence.executor_instance_id.is_nil()
                && number(request.quiescence.dispatch_barrier)
                && request.quiescence.drained_through
                    == request.quiescence.dispatch_barrier,
        )?;
        if self.receipt.execution_id != Some(request.execution_id)
            || self
                .authorization_snapshot
                .as_ref()
                .is_none_or(|s| s.fence != request.expected)
        {
            return Err(ConnectedError::ObservationMismatch);
        }
        if self.replacement.as_ref().is_some_and(|old| {
            old.closed_executor.witness_id == request.quiescence.witness_id
                || old.closed_executor.executor_instance_id
                    == request.quiescence.executor_instance_id
        }) || self.channel_source_replacement.as_ref().is_some_and(|old| {
            old.closed_executor.witness_id == request.quiescence.witness_id
                || old.closed_executor.executor_instance_id
                    == request.quiescence.executor_instance_id
        }) {
            return Err(ConnectedError::ObservationMismatch);
        }
        if !matches!(
            self.receipt.execution,
            Execution::Observed | Execution::FailedBeforeEffect
        ) {
            self.advance(Execution::Superseded)?;
            self.receipt.reason =
                Some("retired_authority_effect_unknown".into());
        }
        self.retirement = Some(request);
        Ok(true)
    }
    pub(crate) fn record_queue_fact(
        &mut self,
        revision: u64,
        entry_id: Uuid,
    ) -> Result<()> {
        require(revision > 0 && number(revision) && !entry_id.is_nil())?;
        if self.receipt.execution != Execution::Pending
            || self.receipt.execution_id.is_some()
            || !matches!(
                self.request.action,
                Action::PlaySelected {
                    placement: Placement::Next,
                    ..
                } | Action::QueueRemove { .. }
                    | Action::QueueMove { .. }
            )
        {
            return Err(ConnectedError::NotPending);
        }
        self.advance(Execution::Observed)?;
        self.receipt.observed =
            Some(ObservedEffect::QueueChanged { revision, entry_id });
        self.receipt.reason = Some("queue_updated".into());
        Ok(())
    }
    pub fn replay(&self, request: &SubmitCommand) -> Result<&CommandReceipt> {
        if request != &self.request {
            return Err(ConnectedError::CommandIdReused);
        }
        Ok(&self.receipt)
    }
    fn advance(&mut self, state: Execution) -> Result<()> {
        let next = self
            .receipt
            .sequence
            .checked_add(1)
            .filter(|v| number(*v))
            .ok_or(ConnectedError::Invalid)?;
        self.receipt.sequence = next;
        self.receipt.execution = state;
        Ok(())
    }
    pub(crate) fn current_fence(&self) -> &ReceiverFence {
        self.authorization_snapshot
            .as_ref()
            .map(|s| &s.fence)
            .unwrap_or(&self.request.expected.fence)
    }

    /// An idle selected start binds an actual newly allocated empty runtime.
    /// Only the transaction owner may supply the acknowledged domain start.
    pub(crate) fn authorize_idle_start(
        &mut self,
        execution_id: Uuid,
        snapshot: &ReceiverSnapshot,
        service: &ReceiverCapabilities,
        prepared: PreparedPlayback,
        now: DateTime<Utc>,
        authority_expires_at: DateTime<Utc>,
    ) -> Result<ExecutionPermit> {
        if self.receipt.execution_id.is_some() {
            return Err(ConnectedError::AlreadyAuthorized);
        }
        if self.receipt.execution != Execution::Pending {
            return Err(ConnectedError::NotPending);
        }
        let Action::PlaySelected {
            target,
            placement: Placement::Now,
        } = &self.request.action
        else {
            return Err(ConnectedError::UnsupportedAction);
        };
        let context = prepared.context();
        let initial_viewing_revision = match &prepared {
            PreparedPlayback::Ordinary {
                initial_viewing_revision,
                ..
            }
            | PreparedPlayback::FiniteChannel {
                initial_viewing_revision,
                ..
            }
            | PreparedPlayback::PersonalChannel {
                initial_viewing_revision,
                ..
            } => *initial_viewing_revision,
        };
        context.validate()?;
        let target_matches = match (target, &context) {
            (
                StartTarget::OrdinaryMedia { media_id, .. },
                PlaybackContext::Ordinary { binding },
            ) => *media_id == binding.media_id,
            (
                StartTarget::FiniteChannel { channel_id },
                PlaybackContext::FiniteChannel { ticket, .. },
            ) => *channel_id == ticket.channel_id,
            (
                StartTarget::PersonalChannel { channel_id },
                PlaybackContext::PersonalChannel { ticket, .. },
            ) => *channel_id == ticket.ticket.channel_id,
            _ => false,
        };
        snapshot.validate()?;
        let old = &self.request.expected;
        if old.context.is_some()
            || snapshot.context.is_some()
            || snapshot.state != RuntimeState::Idle
            || snapshot.fence.incarnation != old.fence.incarnation
            || snapshot.fence.control_epoch != old.fence.control_epoch
            || snapshot.fence.local_generation <= old.fence.local_generation
            || !snapshot.advances_expected_cursor(old.snapshot_sequence)
            || !target_matches
            || !snapshot.capabilities.contexts.contains(&context.kind())
            || !service.contexts.contains(&context.kind())
            || initial_viewing_revision == 0
            || !number(initial_viewing_revision)
        {
            return Err(ConnectedError::ContextChanged);
        }
        admit_action(&self.request.action, snapshot, service)?;
        require(!execution_id.is_nil())?;
        let deadline = (now + Duration::seconds(EXECUTION_SECONDS))
            .min(self.request.expires_at)
            .min(authority_expires_at);
        if deadline <= now {
            return Err(ConnectedError::Expired);
        }
        self.advance(Execution::Authorized)?;
        self.receipt.execution_id = Some(execution_id);
        self.authorization_snapshot = Some(snapshot.clone());
        self.execution_deadline = Some(deadline);
        self.prepared_start = Some(prepared.clone());
        Ok(ExecutionPermit {
            execution_id,
            operation_id: self.request.operation_id,
            expires_at: deadline,
            expected: snapshot.expected(),
            action: self.request.action.clone(),
            prepared: Some(prepared),
        })
    }

    /// Only the correlated Started path may bind a prepared context to its empty
    /// runtime. Passive status cannot perform this transition by itself.
    pub(crate) fn admits_started_transition(
        &self,
        report: &ObservedCommand,
        latest: &ReceiverSnapshot,
    ) -> bool {
        self.prepared_start.is_some()
            && latest.context.is_none()
            && latest.state == RuntimeState::Idle
            && latest.fence == report.snapshot.fence
            && report.snapshot.observed_after(latest)
            && self.authorization_snapshot.as_ref().is_some_and(|s| {
                s.fence == latest.fence
                    && latest.observed_at_least_as_recent_as(s)
            })
    }

    pub fn authorize(
        &mut self,
        execution_id: Uuid,
        snapshot: &ReceiverSnapshot,
        service: &ReceiverCapabilities,
        now: DateTime<Utc>,
    ) -> Result<ExecutionPermit> {
        self.authorize_until(
            execution_id,
            snapshot,
            service,
            now,
            self.request.expires_at,
        )
    }
    /// Repository authorization supplies current effective grant/authority expiry.
    pub(crate) fn authorize_until(
        &mut self,
        execution_id: Uuid,
        snapshot: &ReceiverSnapshot,
        service: &ReceiverCapabilities,
        now: DateTime<Utc>,
        authority_expires_at: DateTime<Utc>,
    ) -> Result<ExecutionPermit> {
        if self.receipt.execution_id.is_some() {
            return Err(ConnectedError::AlreadyAuthorized);
        }
        if self.receipt.execution != Execution::Pending {
            return Err(ConnectedError::NotPending);
        }
        if self.request.expires_at <= now {
            return Err(ConnectedError::Expired);
        }
        require(!execution_id.is_nil())?;
        if !compatible_expected(&self.request.expected, snapshot) {
            return Err(ConnectedError::ContextChanged);
        }
        admit_action(&self.request.action, snapshot, service)?;
        if matches!(
            self.request.action,
            Action::PlaySelected { .. }
                | Action::NextEpisode
                | Action::NextItem
                | Action::NextTurn
                | Action::QueueMove { .. }
                | Action::QueueRemove { .. }
        ) {
            // These require a prepared transactional context/queue effect from
            // their owner. No DTO implementation silently authorizes a start.
            return Err(ConnectedError::UnsupportedAction);
        }
        let deadline = (now + Duration::seconds(EXECUTION_SECONDS))
            .min(self.request.expires_at)
            .min(authority_expires_at);
        if deadline <= now {
            return Err(ConnectedError::Expired);
        }
        self.advance(Execution::Authorized)?;
        self.receipt.execution_id = Some(execution_id);
        self.authorization_snapshot = Some(snapshot.clone());
        self.execution_deadline = Some(deadline);
        Ok(ExecutionPermit {
            execution_id,
            operation_id: self.request.operation_id,
            expires_at: deadline,
            expected: snapshot.expected(),
            action: self.request.action.clone(),
            prepared: None,
        })
    }
    pub fn cancel(&mut self) -> Result<&CommandReceipt> {
        if self.receipt.execution == Execution::Cancelled {
            return Ok(&self.receipt);
        }
        if self.receipt.execution != Execution::Pending {
            return Err(ConnectedError::NotPending);
        }
        self.advance(Execution::Cancelled)?;
        Ok(&self.receipt)
    }
    pub fn expire(&mut self, now: DateTime<Utc>) -> Result<&CommandReceipt> {
        let deadline =
            self.execution_deadline.unwrap_or(self.request.expires_at);
        if now >= deadline {
            match self.receipt.execution {
                Execution::Pending => self.advance(Execution::Expired)?,
                Execution::Authorized => self.advance(Execution::Unknown)?,
                _ => {}
            }
        }
        Ok(&self.receipt)
    }
    pub fn observe(
        &mut self,
        report: ObservedCommand,
    ) -> Result<&CommandReceipt> {
        if let Some(old) = &self.report {
            if old == &report {
                return Ok(&self.receipt);
            }
            return Err(ConnectedError::ObservationMismatch);
        }
        if self.replacement_target_before_effect.is_some() {
            return Err(ConnectedError::ObservationMismatch);
        }
        if !matches!(
            self.receipt.execution,
            Execution::Authorized | Execution::Unknown
        ) || self.receipt.execution_id != Some(report.execution_id)
        {
            return Err(ConnectedError::ObservationMismatch);
        }
        let baseline = self
            .authorization_snapshot
            .as_ref()
            .ok_or(ConnectedError::ObservationMismatch)?;
        report.snapshot.validate()?;
        let selected_context =
            self.prepared_start.as_ref().map(PreparedPlayback::context);
        let selected_start = selected_context.is_some();
        if report.snapshot.fence != baseline.fence
            || !report.snapshot.observed_after(baseline)
            || if selected_start {
                report.snapshot.context != selected_context
            } else {
                !compatible_context(&baseline.context, &report.snapshot.context)
            }
        {
            return Err(ConnectedError::ObservationMismatch);
        }
        if !selected_start {
            report.snapshot.admit_after(baseline)?;
        }
        let matches = match (&self.request.action, &report.effect) {
            (
                Action::PlaySelected {
                    placement: Placement::Now,
                    ..
                }
                | Action::NextEpisode
                | Action::NextItem
                | Action::NextTurn,
                ObservedEffect::Started {
                    context,
                    first_position,
                },
            ) => {
                selected_start
                    && Some(context) == report.snapshot.context.as_ref()
                    && first_position == &report.snapshot.position
                    && matches!(
                        report.snapshot.state,
                        RuntimeState::Playing | RuntimeState::Paused
                    )
            }
            (Action::Play, ObservedEffect::PlaybackState { playing: true }) => {
                report.snapshot.state == RuntimeState::Playing
            }
            (
                Action::Pause,
                ObservedEffect::PlaybackState { playing: false },
            ) => report.snapshot.state == RuntimeState::Paused,
            (
                Action::Seek { position_ms },
                ObservedEffect::Seek { position },
            ) => {
                report.snapshot.position.as_ref() == Some(position)
                    && position_valid(position)
                    && baseline.position.as_ref().is_some_and(|p| {
                        position.event_sequence > p.event_sequence
                    })
                    && position.position_ms.abs_diff(*position_ms) <= 2000
                    && matches!(
                        report.snapshot.state,
                        RuntimeState::Playing | RuntimeState::Paused
                    )
            }
            (
                Action::SetVolume { level },
                ObservedEffect::Volume { volume },
            ) => {
                volume.level == *level
                    && report.snapshot.volume.as_ref() == Some(volume)
            }
            (Action::SetMuted { muted }, ObservedEffect::Volume { volume }) => {
                volume.muted == *muted
                    && report.snapshot.volume.as_ref() == Some(volume)
            }
            (
                Action::SelectAudio { track_id },
                ObservedEffect::Audio { track_id: actual },
            ) => {
                actual == track_id
                    && report.snapshot.selected_audio.as_ref() == Some(actual)
            }
            (
                Action::SelectSubtitle { track_id },
                ObservedEffect::Subtitle { track_id: actual },
            ) => {
                actual == track_id
                    && &report.snapshot.selected_subtitle == actual
            }
            _ => false,
        };
        if !matches {
            return Err(ConnectedError::ObservationMismatch);
        }
        self.advance(Execution::Observed)?;
        self.receipt.observed = Some(report.effect.clone());
        self.report = Some(report);
        Ok(&self.receipt)
    }
}

/// No storage/receiver transaction is enabled merely by publishing DTOs.
pub fn service_capabilities() -> ConnectedServiceCapabilities {
    ConnectedServiceCapabilities {
        version: VERSION,
        contexts: vec![],
        actions: vec![],
        target_state: false,
        command_lifecycle: false,
        queue: false,
        transfer: false,
        reliable_transfer_version: None,
        playback_session_version: None,
        native_observation_version: None,
        passive_quiescence_version: None,
        max_queue_entries: MAX_QUEUE_ENTRIES,
        max_event_page: MAX_EVENT_PAGE,
        command_seconds: COMMAND_SECONDS,
        execution_seconds: EXECUTION_SECONDS,
    }
}

#[cfg(test)]
#[path = "connected_tests.rs"]
mod tests;
