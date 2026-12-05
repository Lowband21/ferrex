//! Stable session facts and native evidence for connected transfer version two.
use super::*;

pub const RELIABLE_TRANSFER_VERSION: u16 = 2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaybackSession {
    pub id: Uuid,
    pub ownership_revision: u64,
    pub owner_client_device_id: Uuid,
    pub owner_incarnation: Uuid,
    pub context: PlaybackContext,
    pub queue_revision: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SemanticTrackPreferences {
    pub audio_language: Option<String>,
    pub subtitle_language: Option<String>,
    pub subtitles_disabled: bool,
}
impl SemanticTrackPreferences {
    pub fn from_snapshot(snapshot: &ReceiverSnapshot) -> Self {
        let language = |tracks: &[Track], selected: &Option<String>| {
            tracks
                .iter()
                .find(|t| Some(&t.id) == selected.as_ref())
                .and_then(|t| t.language.clone())
        };
        Self {
            audio_language: language(
                &snapshot.audio_tracks,
                &snapshot.selected_audio,
            ),
            subtitle_language: language(
                &snapshot.subtitle_tracks,
                &snapshot.selected_subtitle,
            ),
            subtitles_disabled: snapshot.selected_subtitle.is_none(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferRecovery {
    None,
    WaitForSourceClosure,
    WaitForDestinationClosure,
    SourceResumeAvailable,
    ChooseFreshPlayback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReliableTransferFacts {
    pub session: PlaybackSession,
    pub destination_ready: bool,
    pub desired_state: RuntimeState,
    pub track_preferences: SemanticTrackPreferences,
    pub recovery: TransferRecovery,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compensation: Option<TransferCompensationReceipt>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterReceiverExecutor {
    pub request_id: Uuid,
    pub issued_at: DateTime<Utc>,
    pub executor_instance_id: Uuid,
    pub reliable_transfer_version: u16,
    /// Executor fences every human/platform mutation before effect and withholds
    /// publication until server epoch reconciliation. No implication from stamps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passive_quiescence_version: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadyTransferDestination {
    pub request_id: Uuid,
    pub issued_at: DateTime<Utc>,
    pub preparation_id: Uuid,
    pub runtime: ReceiverSnapshot,
    pub replaced: Option<ClosedTransferDestination>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExecutorClosureProof {
    /// A native attestation: the old process has positively terminated and the
    /// caller holds the device-wide OS receiver lock, including its decoder.
    /// Network liveness and heartbeat replacement cannot produce this witness.
    ExclusiveProcessLock {
        witness_id: Uuid,
        exclusive_lock_id: Uuid,
        terminated_executor_instance_id: Option<Uuid>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClosePreviousExecutor {
    pub version: u16,
    pub request_id: Uuid,
    pub issued_at: DateTime<Utc>,
    pub previous_incarnation: Uuid,
    pub expected: ReceiverFence,
    pub executor_instance_id: Uuid,
    pub proof: ExecutorClosureProof,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutorClosureFacts {
    pub authority_retired: bool,
    pub effect_unknown: bool,
    pub requires_fresh_selection: bool,
    pub retired_operations: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaybackSessionFence {
    pub id: Uuid,
    pub ownership_revision: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplacePlaybackConsent {
    pub session: PlaybackSessionFence,
    pub expected: ExpectedPlayback,
    pub expected_queue_revision: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubmitReliableTransfer {
    pub transfer: SubmitTransfer,
    pub source_session: PlaybackSessionFence,
    pub desired_state: RuntimeState,
    pub track_preferences: SemanticTrackPreferences,
    pub automatic_source_resume: bool,
    pub replacement: Option<ReplacePlaybackConsent>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClosedTransferDestination {
    pub snapshot: ReceiverSnapshot,
    pub closed_executor: RetiredExecutorQuiescence,
    pub heartbeat: IdentifiedObservation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompensationState {
    Authorized,
    Unknown,
    Observed,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferCompensationReceipt {
    pub operation_id: Uuid,
    pub execution_id: Uuid,
    pub state: CompensationState,
    pub ownership_revision: u64,
    pub expires_at: DateTime<Utc>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoreTransferSource {
    pub request_id: Uuid,
    pub issued_at: DateTime<Utc>,
    pub expected_sequence: u64,
    pub runtime: ReceiverSnapshot,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferSourceReturnPermit {
    pub operation_id: Uuid,
    pub successor_operation_id: Uuid,
    pub execution_id: Uuid,
    pub expires_at: DateTime<Utc>,
    pub expected: ExpectedPlayback,
    pub prepared: PreparedPlayback,
    pub reliable: ReliableTransferFacts,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TransferSourceReturnReply {
    Prepare {
        receipt: TransferReceipt,
        permit: TransferSourceReturnPermit,
    },
    Facts {
        receipt: TransferReceipt,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackRecoveryAction {
    WaitForSourceClosure,
    WaitForDestinationClosure,
    RestoreSource,
    ChooseFreshPlayback,
    ConfirmReplacement,
    UpgradeReceiver,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaybackBlocker {
    pub operation_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_sequence: Option<u64>,
    pub client_device_id: Option<Uuid>,
    pub incarnation: Option<Uuid>,
    pub recovery_actions: Vec<PlaybackRecoveryAction>,
}

/// Read-only media authorization descriptor. No viewing/load/progress authority.
/// Resolve ticket_path with this receiver's existing Full authentication, then
/// use the playback bearer header with stream_path for silent native preparation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferPreflightDescriptor {
    pub version: u16,
    pub operation_id: Uuid,
    pub preparation_id: Uuid,
    pub media_id: MediaID,
    pub file_id: Uuid,
    pub ticket_path: String,
    pub stream_path: String,
    pub expires_at: DateTime<Utc>,
    pub desired_state: RuntimeState,
    pub track_preferences: SemanticTrackPreferences,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiverPlaybackAuthority {
    pub incarnation: Uuid,
    pub control_epoch: u64,
    pub session: Option<PlaybackSessionFence>,
    pub context: Option<PlaybackContext>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoppedReceiverPlayback {
    pub version: u16,
    pub request_id: Uuid,
    pub issued_at: DateTime<Utc>,
    pub expected: ReceiverFence,
    pub snapshot: ReceiverSnapshot,
    pub closed_executor: RetiredExecutorQuiescence,
}

/// Fresh explicit intent. This is not a move, closure proof, retry or automatic
/// compensation; the prior physical output is explicitly allowed to be unknown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubmitSeparatePlayback {
    pub command: SubmitCommand,
    pub blocker_operation_id: Uuid,
    pub expected_blocker_sequence: u64,
    pub acknowledge_previous_output_may_continue: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReconcileExecutorClosure {
    pub request_id: Uuid,
    pub issued_at: DateTime<Utc>,
    pub original_endpoint_incarnation: Uuid,
    pub original_request: ClosePreviousExecutor,
    pub replacement: Option<ClosePreviousExecutor>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExecutorClosureReconciliation {
    Facts {
        facts: ExecutorClosureFacts,
    },
    Fenced {
        original_request_id: Uuid,
        previous_incarnation: Uuid,
        original_endpoint_incarnation: Uuid,
        current_incarnation: Uuid,
        replacement_required: bool,
    },
}

/// Opted-in executor semantics for accepting factual quiescence behind passive
/// native telemetry, never behind an authority-changing local input.
pub const PASSIVE_QUIESCENCE_VERSION: u16 = 1;
