//! Domain-only caller-transaction continuation and redelivery. Services owns
//! queue/attempt/permit records and validates registered endpoints before calls.
use super::*;
use crate::{
    database::repositories::{
        collections::channel_source::corpus_on,
        watch_status::ledger::{self, ViewingRow},
    },
    domain::{content_access::AuthorizedCorpus, watch::*},
};

type Tx<'a> = Transaction<'a, Postgres>;
type DomainResult<T> = std::result::Result<T, DomainHookError>;

#[derive(Debug)]
pub(crate) enum DomainHookError {
    Superseded,
    Consumed,
    Unsupported,
    InvalidRequest,
    Domain(MediaError),
}
impl std::fmt::Display for DomainHookError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Superseded => f.write_str("playback_domain_superseded"),
            Self::Consumed => f.write_str("playback_continuation_consumed"),
            Self::Unsupported => f.write_str("playback_domain_unsupported"),
            Self::InvalidRequest => {
                f.write_str("playback_domain_invalid_request")
            }
            Self::Domain(e) => e.fmt(f),
        }
    }
}
impl std::error::Error for DomainHookError {}
impl From<MediaError> for DomainHookError {
    fn from(e: MediaError) -> Self {
        match &e {
            MediaError::Conflict(s) if s == "playback_domain_superseded" => {
                Self::Superseded
            }
            MediaError::Conflict(s) if s == "playback_domain_unsupported" => {
                Self::Unsupported
            }
            _ => Self::Domain(e),
        }
    }
}
impl From<sqlx::Error> for DomainHookError {
    fn from(e: sqlx::Error) -> Self {
        MediaError::Database(e).into()
    }
}
impl From<serde_json::Error> for DomainHookError {
    fn from(e: serde_json::Error) -> Self {
        Self::Domain(MediaError::InvalidMedia(e.to_string()))
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct ContinuationRef {
    pub token_id: Uuid,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum DomainContext {
    Ordinary {
        binding: OrdinaryViewingBinding,
        viewing_revision: u64,
    },
    Finite {
        ticket: ChannelPlaybackTicket,
        mode_revision: u64,
        session_revision: u64,
        viewing_revision: u64,
    },
    Personal {
        ticket: PersonalChannelPlaybackTicket,
        mode_revision: u64,
        session_revision: u64,
        viewing_revision: u64,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum ProgressIdentity {
    Ordinary {
        request: OrdinaryViewingObservationRequest,
        receipt: Option<OrdinaryViewingReceipt>,
    },
    Finite {
        request: ChannelCommandRequest,
        receipt: Option<ChannelCommandResponse>,
    },
    Personal {
        request: PersonalChannelCommandRequest,
        receipt: Option<PersonalChannelCommandResponse>,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct FinishRequest {
    pub command_id: Uuid,
    pub source_device_id: Uuid,
    pub expected: DomainContext,
    pub eof: ProgressIdentity,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct SuspendRequest {
    pub command_id: Uuid,
    pub source_device_id: Uuid,
    pub expected: DomainContext,
    pub heartbeat: ProgressIdentity,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct ResumeRequest {
    pub command_id: Uuid,
    pub destination_device_id: Uuid,
    pub continuation: ContinuationRef,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum StartChannelTarget {
    Finite { channel_id: Uuid },
    Personal { channel_id: Uuid },
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct StartChannelRequest {
    pub command_id: Uuid,
    pub destination_device_id: Uuid,
    pub target: StartChannelTarget,
    pub expected_mode_revision: u64,
    pub expected_session_revision: u64,
    pub expected_definition_revision: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct TransferRequest {
    pub command_id: Uuid,
    pub source_device_id: Uuid,
    pub destination_device_id: Uuid,
    pub expected: DomainContext,
    pub quiescent_heartbeat: ProgressIdentity,
    pub retained_continuation: Option<ContinuationRef>,
}
/// Services supplies this evidence only after checking the original immutable
/// move and positively withdrawing destination execution authority.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum TransferReturnEvidence {
    DestinationNotAuthorized,
    NoDispatchProven { proof: ChannelNoDispatchProof },
    ExecutorClosed { incarnation: Uuid, witness_id: Uuid },
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReturnTransferRequest {
    pub command_id: Uuid,
    pub original: Option<TransferRequest>,
    pub source_device_id: Uuid,
    pub destination_device_id: Uuid,
    pub expected: DomainContext,
    pub retained_continuation: Option<ContinuationRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_heartbeat: Option<ProgressIdentity>,
    pub evidence: TransferReturnEvidence,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum ChannelIssuanceOrigin {
    Start { request: StartChannelRequest },
    Resume { request: ResumeRequest },
}
impl ChannelIssuanceOrigin {
    fn command_id(&self) -> Uuid {
        match self {
            Self::Start { request } => request.command_id,
            Self::Resume { request } => request.command_id,
        }
    }
    fn device_id(&self) -> Uuid {
        match self {
            Self::Start { request } => request.destination_device_id,
            Self::Resume { request } => request.destination_device_id,
        }
    }
    fn continuation(&self) -> Option<ContinuationRef> {
        match self {
            Self::Start { .. } => None,
            Self::Resume { request } => Some(request.continuation),
        }
    }
    fn input(&self, negotiation: ChannelNegotiation) -> Value {
        match self {
            Self::Start { request } => {
                json!({"playback_domain":{"start":request,"negotiation":negotiation}})
            }
            Self::Resume { request } => {
                json!({"playback_domain":{"resume":request,"negotiation":negotiation}})
            }
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChannelNoDispatchProof {
    pub operation_id: Uuid,
    pub execution_id: Uuid,
    pub receiver_incarnation: Uuid,
    pub control_epoch: u64,
    pub local_generation: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum ChannelIssueDispatchEvidence {
    NoDispatchProven { proof: ChannelNoDispatchProof },
    EffectUnknown,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct RetainNoDispatchChannelRequest {
    pub command_id: Uuid,
    pub device_id: Uuid,
    pub origin: ChannelIssuanceOrigin,
    pub expected: DomainContext,
    pub dispatch_evidence: ChannelIssueDispatchEvidence,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct RetainNoDispatchTransferRequest {
    pub command_id: Uuid,
    pub device_id: Uuid,
    pub origin: TransferRequest,
    pub expected: DomainContext,
    pub dispatch_evidence: ChannelIssueDispatchEvidence,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum PlaybackIssuanceOrigin {
    OrdinaryResume {
        request: ResumeRequest,
    },
    FiniteNext {
        expected: DomainContext,
        request: ChannelCommandRequest,
    },
    PersonalSkip {
        expected: DomainContext,
        request: PersonalChannelCommandRequest,
    },
}
impl PlaybackIssuanceOrigin {
    fn command_id(&self) -> Uuid {
        match self {
            Self::OrdinaryResume { request } => request.command_id,
            Self::FiniteNext { request, .. } => request.command_id,
            Self::PersonalSkip { request, .. } => request.command_id,
        }
    }
    fn device_id(&self) -> Uuid {
        match self {
            Self::OrdinaryResume { request } => request.destination_device_id,
            Self::FiniteNext { request, .. } => request.device_id,
            Self::PersonalSkip { request, .. } => request.device_id,
        }
    }
    fn source_context(&self) -> Option<&DomainContext> {
        match self {
            Self::OrdinaryResume { .. } => None,
            Self::FiniteNext { expected, .. }
            | Self::PersonalSkip { expected, .. } => Some(expected),
        }
    }
    fn continuation(&self) -> Option<ContinuationRef> {
        match self {
            Self::OrdinaryResume { request } => Some(request.continuation),
            _ => None,
        }
    }
    fn observation_command_id(&self) -> Option<Uuid> {
        match self {
            Self::PersonalSkip { request, .. }
                if matches!(
                    request.command,
                    PersonalChannelCommand::SkipTurn {
                        observation: Some(_),
                        ..
                    }
                ) =>
            {
                Some(request.command_id)
            }
            _ => None,
        }
    }
    fn input(&self, negotiation: ChannelNegotiation) -> Value {
        match self {
            Self::OrdinaryResume { request } => {
                json!({"playback_domain":{"resume":request,"negotiation":negotiation}})
            }
            Self::FiniteNext { expected, request } => {
                json!({"playback_domain":{"next_finite_item":{"expected":expected,"request":request},"negotiation":negotiation}})
            }
            Self::PersonalSkip { expected, request } => {
                json!({"playback_domain":{"skip_personal_turn":{"expected":expected,"request":request},"negotiation":negotiation}})
            }
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct RetainNoDispatchPlaybackRequest {
    pub command_id: Uuid,
    pub device_id: Uuid,
    pub origin: PlaybackIssuanceOrigin,
    pub expected: DomainContext,
    pub dispatch_evidence: ChannelIssueDispatchEvidence,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct SupersedeChannelReturnRequest {
    pub command_id: Uuid,
    pub device_id: Uuid,
    pub continuation: ContinuationRef,
    pub expected_mode_revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum PreparedDomainPlayback {
    Ordinary {
        binding: OrdinaryViewingBinding,
        resume_position_ms: u64,
        initial_viewing_revision: u64,
    },
    Finite {
        ticket: ChannelPlaybackTicket,
        mode_revision: u64,
        session_revision: u64,
        resume_position_ms: u64,
        initial_viewing_revision: u64,
    },
    Personal {
        ticket: PersonalChannelPlaybackTicket,
        mode_revision: u64,
        session_revision: u64,
        resume_position_ms: u64,
        initial_viewing_revision: u64,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct DeliveryFact {
    pub viewing_id: Uuid,
    pub device_id: Uuid,
    pub delivery_id: Uuid,
    pub server_generation: u64,
    pub initial_viewing_revision: u64,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) enum DomainOutcome {
    Retained,
    Prepared,
    Waiting,
    NeedsAttention,
    Exhausted,
    Transferred,
    ReturnSuperseded,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct DomainReceipt {
    pub command_id: Uuid,
    pub outcome: DomainOutcome,
    pub observation_command_id: Option<Uuid>,
    pub continuation: Option<ContinuationRef>,
    pub issued: Option<DeliveryFact>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DomainHookResult {
    Applied {
        receipt: DomainReceipt,
        prepared: Option<PreparedDomainPlayback>,
    },
    Replayed {
        receipt: DomainReceipt,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum TokenKind {
    AfterEof,
    OpenItem,
}
#[derive(Clone, Serialize, Deserialize)]
enum ChannelFence {
    Finite {
        channel_id: Uuid,
        session: ChannelSession,
        source_identity: Value,
        definition_revision: u64,
    },
    Personal {
        channel_id: Uuid,
        state: Value,
        sources: Vec<(Uuid, PersonalChannelSource)>,
        definition_revision: u64,
    },
}
#[derive(Clone, Serialize, Deserialize)]
struct TokenPayload {
    kind: TokenKind,
    eligible_device: Uuid,
    mode: ChannelMode,
    channel: Option<ChannelFence>,
    original_viewing: Uuid,
    viewings: Vec<(Uuid, Value)>,
    mutations: Vec<(String, i64)>,
    cursors: Vec<Value>,
}
fn channel_id(context: &DomainContext) -> Option<Uuid> {
    match context {
        DomainContext::Ordinary { .. } => None,
        DomainContext::Finite { ticket, .. } => Some(ticket.channel_id),
        DomainContext::Personal { ticket, .. } => {
            Some(ticket.ticket.channel_id)
        }
    }
}
fn token_channel(payload: &TokenPayload) -> Option<Uuid> {
    match &payload.channel {
        None => None,
        Some(
            ChannelFence::Finite { channel_id, .. }
            | ChannelFence::Personal { channel_id, .. },
        ) => Some(*channel_id),
    }
}
fn personal_state(s: &PersonalChannelSessionV2) -> Value {
    json!({"id":s.id,"revision":s.revision,"status":s.status,"turn":s.current_turn,"index":s.item_index,"position":s.position_ms,"duration":s.duration_ms,"ticket":s.ticket,"round_id":s.round.round_id,"round_number":s.round.number,"visited":s.round.visited_source_ids})
}
fn finite_source(source: &ChannelSource) -> Value {
    match source {
        ChannelSource::Collection { collection_id } => {
            json!({"collection":collection_id})
        }
        ChannelSource::Proposal { proposal_id } => {
            json!({"proposal":proposal_id})
        }
        ChannelSource::Manual { .. } => json!("manual"),
        ChannelSource::Filter { .. } => json!("filter"),
    }
}
async fn require_domain_ready_on(
    tx: &mut Tx<'_>,
    owner: Uuid,
    finite: bool,
) -> DomainResult<()> {
    match ledger::require_ready_on(tx, owner).await {
        Err(MediaError::Conflict(code))
            if finite && code == "watch_state_initialization_required" =>
        {
            Err(DomainHookError::Unsupported)
        }
        result => result.map_err(DomainHookError::from),
    }
}
fn bump_counter(value: &mut u64) -> DomainResult<()> {
    *value = value
        .checked_add(1)
        .filter(|v| *v <= i64::MAX as u64)
        .ok_or(DomainHookError::Superseded)?;
    Ok(())
}
fn context_revision(c: &DomainContext) -> u64 {
    match c {
        DomainContext::Ordinary {
            viewing_revision, ..
        }
        | DomainContext::Finite {
            viewing_revision, ..
        }
        | DomainContext::Personal {
            viewing_revision, ..
        } => *viewing_revision,
    }
}
fn binding_on(
    row: &ViewingRow,
    key: CanonicalMediaKey,
) -> Result<OrdinaryViewingBinding> {
    Ok(OrdinaryViewingBinding {
        version: 1,
        viewing_id: row.viewing_id,
        media_id: serde_json::from_value(row.media_id.clone())?,
        canonical_media_key: key,
        device_id: row.device_id.ok_or_else(not_found)?,
        delivery_id: row.delivery_id.ok_or_else(not_found)?,
        server_generation: ledger::unsigned(row.server_generation)?,
        revision: ledger::unsigned(row.delivery_revision)?,
        progress_policy: ChannelProgressPolicy::Ordinary,
    })
}
fn fact(row: &ViewingRow) -> Result<DeliveryFact> {
    Ok(DeliveryFact {
        viewing_id: row.viewing_id,
        device_id: row.device_id.ok_or_else(not_found)?,
        delivery_id: row.delivery_id.ok_or_else(not_found)?,
        server_generation: ledger::unsigned(row.server_generation)?,
        initial_viewing_revision: ledger::unsigned(row.revision)?,
    })
}

impl PostgresChannelRepository {
    pub(super) async fn connected_finite_on(
        &self,
        tx: &mut Tx<'_>,
        owner: Uuid,
        id: Uuid,
    ) -> Result<StoredChannel> {
        let value: Value = sqlx::query_scalar!("SELECT document AS \"document!\" FROM readable_channels WHERE owner_id=$1 AND id=$2 AND COALESCE(document->>'kind','finite')='finite'",
            owner, id).fetch_optional(&mut **tx).await?.ok_or_else(not_found)?;
        Ok(serde_json::from_value(value)?)
    }
    async fn domain_locks_on(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        ids: &[Uuid],
    ) -> DomainResult<ChannelMode> {
        self.lock_connected_sources_in_transaction(tx, corpus, ids, &[])
            .await
    }

    /// Preflight the full composed operation before its first watch-account lock.
    /// Caller holds users/auth/device/receiver/grant locks and owns commit. Token
    /// reads are owner-scoped immutable evidence, not consumption or execution.
    pub(crate) async fn lock_connected_sources_in_transaction(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        channel_ids: &[Uuid],
        continuations: &[ContinuationRef],
    ) -> DomainResult<ChannelMode> {
        let owner = corpus.account_id();
        let mode = self.lock_mode(owner, tx).await?;
        let current = corpus_on(tx, owner).await?;
        if current.server_id() != corpus.server_id()
            || current.policy_revision() != corpus.policy_revision()
            || current.corpus_revision() != corpus.corpus_revision()
            || current.library_ids() != corpus.library_ids()
        {
            return Err(
                MediaError::NotFound("content access changed".into()).into()
            );
        }
        let mut ids = channel_ids.to_vec();
        let mut collections = Vec::new();
        let mut retained = Vec::new();
        let mut histories = Vec::new();
        let mut tokens = continuations.to_vec();
        tokens.sort_by_key(|token| token.token_id);
        tokens.dedup();
        for token in tokens {
            let (payload, _) =
                self.saved_token_on(tx, owner, token, false).await?;
            if let Some(id) = token_channel(&payload) {
                ids.push(id);
            }
            match payload.channel {
                Some(ChannelFence::Personal {
                    channel_id,
                    state,
                    sources,
                    ..
                }) => {
                    for (_, source) in sources {
                        if let PersonalChannelSource::Collection {
                            collection_id,
                        } = source
                        {
                            retained.push(collection_id.0);
                        }
                    }
                    if !state["turn"].is_null() {
                        let turn: CommittedTurn =
                            serde_json::from_value(state["turn"].clone())?;
                        histories.push((
                            channel_id,
                            turn.definition_revision,
                            Some(turn.source_id),
                        ));
                    }
                }
                Some(ChannelFence::Finite {
                    channel_id,
                    session,
                    source_identity,
                    ..
                }) => {
                    if let Some(id) = source_identity.get("collection") {
                        retained.push(
                            serde_json::from_value::<CollectionId>(id.clone())?
                                .0,
                        );
                    }
                    histories.push((
                        channel_id,
                        session.lineup.definition_revision,
                        None,
                    ));
                }
                None => {}
            }
        }
        ids.sort_unstable();
        ids.dedup();
        if ids.iter().any(Uuid::is_nil) {
            return Err(DomainHookError::InvalidRequest);
        }
        for id in ids {
            let value: Option<Value> = sqlx::query_scalar!(
                "SELECT document AS \"document!\" FROM readable_channels WHERE owner_id=$1 AND id=$2",
                owner,
                id,
            )
            .fetch_optional(&mut **tx)
            .await?;
            let value = value.ok_or(DomainHookError::Superseded)?;
            if value["kind"] == "personal" {
                let stored: personal::StoredPersonal =
                    serde_json::from_value(value)?;
                for entry in stored.definition.sources {
                    if let PersonalChannelSource::Collection { collection_id } =
                        entry.source
                    {
                        collections.push(collection_id.0);
                    }
                }
                if let Some(turn) = stored.session.current_turn {
                    histories.push((
                        id,
                        turn.definition_revision,
                        Some(turn.source_id),
                    ));
                }
            } else {
                let stored: StoredChannel = serde_json::from_value(value)?;
                if let ChannelSource::Collection { collection_id } =
                    stored.definition.preview.request.source
                {
                    collections.push(collection_id.0);
                }
                if stored.session.has_started
                    && stored.session.status != ChannelSessionStatus::Exhausted
                {
                    histories.push((
                        id,
                        stored.session.lineup.definition_revision,
                        None,
                    ));
                }
            }
        }
        histories.sort_unstable();
        histories.dedup();
        for (id, revision, source_id) in histories {
            let value: Option<Value> = sqlx::query_scalar!("SELECT document FROM channel_definition_versions WHERE owner_id=$1 AND channel_id=$2 AND revision=$3 FOR SHARE",
                owner, id, ledger::signed(revision)?).fetch_optional(&mut **tx).await?;
            let value = value.ok_or(DomainHookError::Superseded)?;
            if let Some(source_id) = source_id {
                let definition: PersonalChannelDefinitionV2 =
                    serde_json::from_value(value)?;
                let source = definition
                    .sources
                    .into_iter()
                    .find(|entry| entry.source_id == source_id)
                    .ok_or(DomainHookError::Superseded)?;
                if let PersonalChannelSource::Collection { collection_id } =
                    source.source
                {
                    retained.push(collection_id.0);
                }
            } else {
                let definition: ChannelDefinition =
                    serde_json::from_value(value)?;
                if let ChannelSource::Collection { collection_id } =
                    definition.preview.request.source
                {
                    retained.push(collection_id.0);
                }
            }
        }
        retained.sort_unstable();
        retained.dedup();
        collections.extend(&retained);
        collections.sort_unstable();
        collections.dedup();
        // Every source is acquired in one stable set before the watch fence.
        // Missing mutable future sources retain existing unavailable semantics;
        // missing sealed/committed evidence cannot reconstruct authority.
        let locked: Vec<Uuid> = sqlx::query_scalar!("SELECT id FROM collection_definitions WHERE id=ANY($1) ORDER BY id FOR SHARE",
            &collections).fetch_all(&mut **tx).await?;
        if retained.iter().any(|id| !locked.contains(id)) {
            return Err(DomainHookError::Superseded);
        }
        PostgresWatchStatusRepository::lock_watch_account(tx, owner).await?;
        Ok(mode)
    }

    /// Canonical Start plus a retained domain fact in the caller's transaction.
    /// Services preflights its COMPLETE source set before this or any context
    /// lookup, and owns Full endpoint/empty-runtime proof and the eventual commit.
    pub(crate) async fn start_channel_in_transaction(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        request: &StartChannelRequest,
        negotiation: ChannelNegotiation,
    ) -> DomainResult<DomainHookResult> {
        if request.command_id.is_nil() || request.destination_device_id.is_nil()
        {
            return Err(DomainHookError::InvalidRequest);
        }
        let id = match request.target {
            StartChannelTarget::Finite { channel_id }
            | StartChannelTarget::Personal { channel_id } => channel_id,
        };
        let owner = corpus.account_id();
        let mode = self.domain_locks_on(tx, corpus, &[id]).await?;
        let input = json!({"playback_domain":{"start":request,"negotiation":negotiation}});
        if let Some(receipt) =
            ledger::receipt_on(tx, owner, request.command_id, &input).await?
        {
            return Ok(DomainHookResult::Replayed { receipt });
        }
        // A raw normal Start receipt cannot become a first connected issuance.
        let historical: bool = sqlx::query_scalar!(r#"SELECT EXISTS(SELECT 1 FROM channel_receipts WHERE owner_id=$1 AND command_id=$2) AS "historical!""#,
            owner, request.command_id).fetch_one(&mut **tx).await?;
        if historical || mode.revision != request.expected_mode_revision {
            return Err(DomainHookError::Superseded);
        }
        let personal =
            matches!(request.target, StartChannelTarget::Personal { .. });
        if Self::personal_kind_on(tx, owner, id).await? != personal {
            return Err(DomainHookError::Superseded);
        }
        require_domain_ready_on(tx, owner, !personal).await?;
        let (prepared, row, outcome) = if personal {
            let stored = self.load_personal_on(tx, owner, id).await?;
            if stored.definition.archived
                || stored.definition.revision
                    != request.expected_definition_revision
                || stored.session.revision != request.expected_session_revision
            {
                return Err(DomainHookError::Superseded);
            }
            let response = self
                .personal_command_in_transaction(
                    tx,
                    owner,
                    PersonalChannelCommandRequest {
                        command_id: request.command_id,
                        device_id: request.destination_device_id,
                        expected_mode_revision: request.expected_mode_revision,
                        expected_session_revision: Some(
                            request.expected_session_revision,
                        ),
                        expected_definition_revision: Some(
                            request.expected_definition_revision,
                        ),
                        command: PersonalChannelCommand::Start {
                            channel_id: id,
                        },
                    },
                    negotiation,
                )
                .await?;
            if response.receipt.replayed {
                return Err(DomainHookError::Superseded);
            }
            let session =
                response.session.ok_or(DomainHookError::Superseded)?;
            if let Some(ticket) = response.directive {
                let row = ledger::acknowledge_channel_issue_on(
                    tx,
                    owner,
                    ticket.viewing_binding.viewing_id,
                )
                .await?;
                let prepared = PreparedDomainPlayback::Personal {
                    mode_revision: response.mode.revision,
                    session_revision: session.revision,
                    resume_position_ms: ticket.ticket.resume_position_ms,
                    ticket,
                    initial_viewing_revision: ledger::unsigned(row.revision)?,
                };
                (Some(prepared), Some(row), DomainOutcome::Prepared)
            } else {
                let outcome = match session.status {
                    PersonalSessionStatus::Waiting => DomainOutcome::Waiting,
                    PersonalSessionStatus::NeedsAttention => {
                        DomainOutcome::NeedsAttention
                    }
                    _ => return Err(DomainHookError::Superseded),
                };
                (None, None, outcome)
            }
        } else {
            let stored = self.connected_finite_on(tx, owner, id).await?;
            if stored.definition.archived
                || stored.definition.revision
                    != request.expected_definition_revision
                || stored.session.revision != request.expected_session_revision
            {
                return Err(DomainHookError::Superseded);
            }
            let response = self
                .command_with_source_in_transaction(
                    tx,
                    owner,
                    ChannelCommandRequest {
                        command_id: request.command_id,
                        device_id: request.destination_device_id,
                        expected_mode_revision: request.expected_mode_revision,
                        expected_session_revision: Some(
                            request.expected_session_revision,
                        ),
                        expected_definition_revision: Some(
                            request.expected_definition_revision,
                        ),
                        command: ChannelCommand::Start { channel_id: id },
                    },
                    negotiation.collection_source_version,
                )
                .await?;
            let session =
                response.session.ok_or(DomainHookError::Superseded)?;
            if let Some(ticket) = response.directive {
                let row = ledger::open_finite_viewing_on(
                    tx,
                    owner,
                    &session,
                    &ticket,
                    request.destination_device_id,
                )
                .await?;
                let row = ledger::acknowledge_channel_issue_on(
                    tx,
                    owner,
                    row.viewing_id,
                )
                .await?;
                let prepared = PreparedDomainPlayback::Finite {
                    mode_revision: response.mode.revision,
                    session_revision: session.revision,
                    resume_position_ms: ticket.resume_position_ms,
                    ticket,
                    initial_viewing_revision: ledger::unsigned(row.revision)?,
                };
                (Some(prepared), Some(row), DomainOutcome::Prepared)
            } else {
                let outcome = match session.status {
                    ChannelSessionStatus::Exhausted => DomainOutcome::Exhausted,
                    ChannelSessionStatus::NeedsAttention => {
                        DomainOutcome::NeedsAttention
                    }
                    _ => return Err(DomainHookError::Superseded),
                };
                (None, None, outcome)
            }
        };
        let receipt = DomainReceipt {
            command_id: request.command_id,
            outcome,
            observation_command_id: None,
            continuation: None,
            issued: row.as_ref().map(fact).transpose()?,
        };
        ledger::store_receipt_on(
            tx,
            corpus,
            request.command_id,
            input,
            &receipt,
        )
        .await?;
        Ok(DomainHookResult::Applied { receipt, prepared })
    }

    /// Lookup and validate existing identified context; never creates/rebinds.
    pub(crate) async fn current_domain_context_in_transaction(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        device: Uuid,
        expected: &DomainContext,
    ) -> DomainResult<DomainContext> {
        let ids = channel_id(expected).into_iter().collect::<Vec<_>>();
        let mode = self.domain_locks_on(tx, corpus, &ids).await?;
        let row = self
            .validate_domain_on(tx, corpus, device, expected, &mode, true)
            .await?;
        let mut context = expected.clone();
        match &mut context {
            DomainContext::Finite {
                mode_revision,
                session_revision,
                ticket,
                ..
            } => {
                *mode_revision = mode.revision;
                *session_revision = self
                    .connected_finite_on(
                        tx,
                        corpus.account_id(),
                        ticket.channel_id,
                    )
                    .await?
                    .session
                    .revision;
            }
            DomainContext::Personal {
                mode_revision,
                session_revision,
                ticket,
                ..
            } => {
                *mode_revision = mode.revision;
                *session_revision = self
                    .load_personal_on(
                        tx,
                        corpus.account_id(),
                        ticket.ticket.channel_id,
                    )
                    .await?
                    .session
                    .revision;
            }
            _ => {}
        }
        match &mut context {
            DomainContext::Ordinary {
                viewing_revision, ..
            }
            | DomainContext::Finite {
                viewing_revision, ..
            }
            | DomainContext::Personal {
                viewing_revision, ..
            } => *viewing_revision = ledger::unsigned(row.revision)?,
        }
        Ok(context)
    }
    async fn validate_domain_on(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        device: Uuid,
        expected: &DomainContext,
        mode: &ChannelMode,
        linked: bool,
    ) -> DomainResult<ViewingRow> {
        if device.is_nil() {
            return Err(DomainHookError::InvalidRequest);
        }
        require_domain_ready_on(
            tx,
            corpus.account_id(),
            matches!(expected, DomainContext::Finite { .. }),
        )
        .await?;
        let owner = corpus.account_id();
        let (row, media) = match expected {
            DomainContext::Ordinary { binding, .. } => {
                let row =
                    ledger::viewing_on(tx, owner, binding.viewing_id).await?;
                if binding.version != 1
                    || binding.progress_policy
                        != ChannelProgressPolicy::Ordinary
                    || binding.device_id != device
                    || row.channel_id.is_some()
                    || row.playback_closed
                    || binding_on(&row, binding.canonical_media_key)?
                        != *binding
                    || row.canonical_media_key
                        != binding.canonical_media_key.storage_key()
                {
                    return Err(DomainHookError::Superseded);
                }
                (row, binding.media_id)
            }
            DomainContext::Finite {
                ticket,
                mode_revision,
                session_revision,
                ..
            } => {
                let stored = self
                    .connected_finite_on(tx, owner, ticket.channel_id)
                    .await?;
                if stored.definition.archived
                    || mode.active_channel_id != Some(ticket.channel_id)
                    || mode.device_id != Some(device)
                    || stored.session.ticket.as_ref() != Some(ticket)
                    || (!linked
                        && (mode.revision != *mode_revision
                            || stored.session.revision != *session_revision))
                {
                    return Err(DomainHookError::Superseded);
                }
                let row = ledger::open_finite_viewing_on(
                    tx,
                    owner,
                    &stored.session,
                    ticket,
                    device,
                )
                .await?;
                (row, ticket.media_id)
            }
            DomainContext::Personal {
                ticket,
                mode_revision,
                session_revision,
                ..
            } => {
                let stored = self
                    .load_personal_on(tx, owner, ticket.ticket.channel_id)
                    .await?;
                if stored.definition.archived
                    || mode.active_channel_id != Some(ticket.ticket.channel_id)
                    || mode.device_id != Some(device)
                    || stored.session.ticket.as_ref() != Some(ticket)
                    || (!linked
                        && (mode.revision != *mode_revision
                            || stored.session.revision != *session_revision))
                {
                    return Err(DomainHookError::Superseded);
                }
                let turn = stored
                    .session
                    .current_turn
                    .as_ref()
                    .ok_or(DomainHookError::Superseded)?;
                self.committed_source_on(
                    tx,
                    owner,
                    stored.definition.id,
                    turn,
                    &stored.definition,
                )
                .await?;
                let item = turn
                    .items
                    .get(stored.session.item_index as usize)
                    .ok_or(DomainHookError::Superseded)?;
                let row =
                    ledger::viewing_on(tx, owner, item.viewing_id).await?;
                if turn.turn_id != ticket.viewing_binding.turn_id
                    || turn.source_id != ticket.viewing_binding.source_id
                    || item.viewing_id != ticket.viewing_binding.viewing_id
                    || item.occurrence_id != ticket.ticket.occurrence_id
                    || item.canonical_media_key
                        != ticket.viewing_binding.canonical_media_key
                    || item.progress_policy
                        != ticket.viewing_binding.progress_policy
                    || row.channel_id != Some(ticket.ticket.channel_id)
                    || row.cursor_id != item.cursor_id
                    || row.cursor_cycle
                        != item.cursor_cycle.map(ledger::signed).transpose()?
                    || row.progress_policy
                        != match item.progress_policy {
                            ChannelProgressPolicy::Ordinary => "ordinary",
                            ChannelProgressPolicy::Independent => "independent",
                        }
                    || row.playback_closed
                    || row.device_id != Some(device)
                    || row.delivery_id != Some(ticket.ticket.directive_id)
                    || row.server_generation
                        != ledger::signed(ticket.ticket.server_generation)?
                {
                    return Err(DomainHookError::Superseded);
                }
                (row, item.media_id)
            }
        };
        let (_, key) = ledger::resolve_on(tx, corpus, media).await?;
        if key.storage_key() != row.canonical_media_key
            || (!linked
                && ledger::unsigned(row.revision)?
                    != context_revision(expected))
        {
            return Err(DomainHookError::Superseded);
        }
        Ok(row)
    }
}

impl ProgressIdentity {
    fn command_id(&self) -> Uuid {
        match self {
            Self::Ordinary { request, .. } => request.command_id,
            Self::Finite { request, .. } => request.command_id,
            Self::Personal { request, .. } => request.command_id,
        }
    }
    fn sample(&self) -> DomainResult<(u64, u64, u64, Option<u64>)> {
        match self {
            Self::Ordinary { request, .. } => Ok((
                request.local_engine_generation,
                request.event_sequence,
                request.position_ms,
                request.duration_ms,
            )),
            Self::Finite { request, .. } => {
                let o = match &request.command {
                    ChannelCommand::Checkpoint { observation }
                    | ChannelCommand::Pause { observation } => observation,
                    ChannelCommand::Advance {
                        observation: Some(o),
                        ..
                    } => o,
                    _ => return Err(DomainHookError::InvalidRequest),
                };
                Ok((
                    o.local_engine_generation,
                    o.event_sequence,
                    o.position_ms,
                    o.duration_ms,
                ))
            }
            Self::Personal { request, .. } => {
                let o = match &request.command {
                    PersonalChannelCommand::Checkpoint { observation }
                    | PersonalChannelCommand::Pause { observation }
                    | PersonalChannelCommand::CompleteItem {
                        observation,
                        ..
                    } => observation,
                    _ => return Err(DomainHookError::InvalidRequest),
                };
                Ok((
                    o.local_engine_generation,
                    o.event_sequence,
                    o.position_ms,
                    o.duration_ms,
                ))
            }
        }
    }
    fn matches_context(
        &self,
        context: &DomainContext,
        device: Uuid,
        eof: bool,
        linked: bool,
    ) -> bool {
        match (self, context) {
            (
                Self::Ordinary { request, .. },
                DomainContext::Ordinary {
                    binding,
                    viewing_revision,
                },
            ) => {
                request.binding == *binding
                    && binding.device_id == device
                    && (request.expected_viewing_revision == *viewing_revision
                        || linked
                            && request.expected_viewing_revision.checked_add(1)
                                == Some(*viewing_revision))
                    && request.terminal
                        == if eof {
                            OrdinaryViewingTerminal::Eof
                        } else {
                            OrdinaryViewingTerminal::Heartbeat
                        }
            }
            (
                Self::Finite { request, .. },
                DomainContext::Finite {
                    ticket,
                    mode_revision,
                    session_revision,
                    ..
                },
            ) => {
                request.device_id == device
                    && (request.expected_mode_revision == *mode_revision
                        || linked
                            && request.expected_mode_revision < *mode_revision)
                    && (request.expected_session_revision
                        == Some(*session_revision)
                        || linked
                            && request
                                .expected_session_revision
                                .is_some_and(|r| r < *session_revision))
                    && match &request.command {
                        ChannelCommand::Advance {
                            ticket: t,
                            reason: ChannelAdvanceReason::Eof,
                            observation: Some(o),
                        } if eof => t == ticket && o.ticket == *ticket,
                        ChannelCommand::Checkpoint { observation } if !eof => {
                            observation.ticket == *ticket
                        }
                        _ => false,
                    }
            }
            (
                Self::Personal { request, .. },
                DomainContext::Personal {
                    ticket,
                    mode_revision,
                    session_revision,
                    ..
                },
            ) => {
                request.device_id == device
                    && (request.expected_mode_revision == *mode_revision
                        || linked
                            && request.expected_mode_revision < *mode_revision)
                    && (request.expected_session_revision
                        == Some(*session_revision)
                        || linked
                            && request
                                .expected_session_revision
                                .is_some_and(|r| r < *session_revision))
                    && match &request.command {
                        PersonalChannelCommand::CompleteItem {
                            ticket: t,
                            observation,
                            reason: PersonalCompletionReason::Eof,
                        } if eof => {
                            t == ticket && observation.ticket == *ticket
                        }
                        PersonalChannelCommand::Checkpoint { observation }
                            if !eof =>
                        {
                            observation.ticket == *ticket
                        }
                        _ => false,
                    }
            }
            _ => false,
        }
    }
}

impl PostgresChannelRepository {
    async fn linked_progress_on(
        &self,
        tx: &mut Tx<'_>,
        owner: Uuid,
        progress: &ProgressIdentity,
        mode: &ChannelMode,
    ) -> DomainResult<bool> {
        match progress {
            ProgressIdentity::Ordinary {
                request,
                receipt: provided,
            } => {
                let input = json!({"ordinary_observation":request,"device_id":request.binding.device_id,"viewing_id":request.binding.viewing_id});
                let stored: Option<OrdinaryViewingReceipt> =
                    ledger::receipt_on(tx, owner, request.command_id, &input)
                        .await?;
                if provided
                    .as_ref()
                    .is_some_and(|p| Some(p) != stored.as_ref())
                {
                    return Err(DomainHookError::InvalidRequest);
                }
                if let Some(receipt) = stored {
                    let row = ledger::viewing_on(tx, owner, receipt.viewing_id)
                        .await?;
                    if row.revision != ledger::signed(receipt.viewing_revision)?
                    {
                        return Err(DomainHookError::Superseded);
                    }
                    return Ok(true);
                }
            }
            ProgressIdentity::Finite {
                request,
                receipt: provided,
            } => {
                let stored = receipt(
                    owner,
                    request.command_id,
                    &json!({"command":request}),
                    tx,
                )
                .await?;
                let stored: Option<ChannelCommandResponse> =
                    stored.map(serde_json::from_value).transpose()?;
                if provided
                    .as_ref()
                    .is_some_and(|p| Some(p) != stored.as_ref())
                {
                    return Err(DomainHookError::InvalidRequest);
                }
                if let Some(response) = stored {
                    if response.mode != *mode {
                        return Err(DomainHookError::Superseded);
                    }
                    return Ok(true);
                }
            }
            ProgressIdentity::Personal {
                request,
                receipt: provided,
            } => {
                let stored = receipt(
                    owner,
                    request.command_id,
                    &json!({"personal_command":request}),
                    tx,
                )
                .await?;
                let stored: Option<PersonalChannelCommandResponse> =
                    stored.map(serde_json::from_value).transpose()?;
                if provided
                    .as_ref()
                    .is_some_and(|p| Some(p) != stored.as_ref())
                {
                    return Err(DomainHookError::InvalidRequest);
                }
                if let Some(response) = stored {
                    if response.mode != *mode {
                        return Err(DomainHookError::Superseded);
                    }
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
    async fn admit_progress_on(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        expected: &DomainContext,
        device: Uuid,
        progress: &ProgressIdentity,
        eof: bool,
        negotiation: ChannelNegotiation,
    ) -> DomainResult<Uuid> {
        let mode = self.lock_mode(corpus.account_id(), tx).await?;
        // EOF already advanced by a legacy/public path cannot become a hold.
        let linked = self
            .linked_progress_on(tx, corpus.account_id(), progress, &mode)
            .await?;
        if eof && linked {
            return Err(DomainHookError::Superseded);
        }
        if !progress.matches_context(expected, device, eof, linked) {
            return Err(DomainHookError::InvalidRequest);
        }
        let row = self
            .validate_domain_on(tx, corpus, device, expected, &mode, linked)
            .await?;
        if linked {
            let (generation, sequence, position, duration) =
                progress.sample()?;
            if row.local_engine_generation != Some(ledger::signed(generation)?)
                || row.event_sequence != Some(ledger::signed(sequence)?)
                || row.position_ms != ledger::signed(position)?
                || duration
                    .is_some_and(|d| row.duration_ms != i64::try_from(d).ok())
            {
                return Err(DomainHookError::Superseded);
            }
            // The exact admitted checkpoint must still be the current sample.
            if !matches!(progress, ProgressIdentity::Ordinary { .. })
                && row.revision != ledger::signed(context_revision(expected))?
                && row.revision
                    != ledger::signed(context_revision(expected))?
                        .checked_add(1)
                        .ok_or(DomainHookError::Superseded)?
            {
                return Err(DomainHookError::Superseded);
            }
            return Ok(row.viewing_id);
        }
        match progress {
            ProgressIdentity::Ordinary { request, .. } => {
                ledger::observe_ordinary_viewing_in_transaction(
                    tx,
                    corpus,
                    device,
                    row.viewing_id,
                    request,
                )
                .await?;
            }
            ProgressIdentity::Finite { request, .. } => {
                self.command_with_source_disposition_in_transaction(
                    tx,
                    corpus.account_id(),
                    request.clone(),
                    negotiation.collection_source_version,
                    if eof {
                        CompletionDisposition::RetainContinuation
                    } else {
                        CompletionDisposition::AdvanceNormally
                    },
                )
                .await?;
            }
            ProgressIdentity::Personal { request, .. } => {
                self.personal_command_with_disposition_in_transaction(
                    tx,
                    corpus.account_id(),
                    request.clone(),
                    negotiation,
                    if eof {
                        CompletionDisposition::RetainContinuation
                    } else {
                        CompletionDisposition::AdvanceNormally
                    },
                )
                .await?;
            }
        }
        Ok(row.viewing_id)
    }
    async fn saved_token_on(
        &self,
        tx: &mut Tx<'_>,
        owner: Uuid,
        reference: ContinuationRef,
        lock: bool,
    ) -> DomainResult<(TokenPayload, bool)> {
        // Two static statements: the lock clause cannot be a bind parameter.
        let row: Option<(Value, Option<Uuid>)> = if lock {
            sqlx::query!(
                "SELECT payload,consumed_command_id FROM playback_continuations WHERE owner_id=$1 AND token_id=$2 FOR UPDATE",
                owner,
                reference.token_id,
            )
            .fetch_optional(&mut **tx)
            .await?
            .map(|r| (r.payload, r.consumed_command_id))
        } else {
            sqlx::query!(
                "SELECT payload,consumed_command_id FROM playback_continuations WHERE owner_id=$1 AND token_id=$2",
                owner,
                reference.token_id,
            )
            .fetch_optional(&mut **tx)
            .await?
            .map(|r| (r.payload, r.consumed_command_id))
        };
        let (payload, consumed_command_id) =
            row.ok_or(DomainHookError::Superseded)?;
        Ok((
            serde_json::from_value(payload)?,
            consumed_command_id.is_some(),
        ))
    }
    async fn create_token_on(
        &self,
        tx: &mut Tx<'_>,
        owner: Uuid,
        command: Uuid,
        payload: &TokenPayload,
    ) -> DomainResult<ContinuationRef> {
        let reference = ContinuationRef {
            token_id: Uuid::now_v7(),
        };
        sqlx::query!("INSERT INTO playback_continuations(owner_id,token_id,kind,payload,created_command_id) VALUES($1,$2,$3,$4,$5)",
            owner, reference.token_id, match payload.kind {TokenKind::AfterEof=>"after_eof",TokenKind::OpenItem=>"open_item"}, serde_json::to_value(payload)?, command).execute(&mut **tx).await?;
        Ok(reference)
    }
    async fn consume_token_on(
        &self,
        tx: &mut Tx<'_>,
        owner: Uuid,
        reference: ContinuationRef,
        command: Uuid,
    ) -> DomainResult<()> {
        let changed=sqlx::query!("UPDATE playback_continuations SET consumed_command_id=$3,consumed_at=now() WHERE owner_id=$1 AND token_id=$2 AND consumed_command_id IS NULL",
            owner, reference.token_id, command).execute(&mut **tx).await?.rows_affected();
        if changed != 1 {
            return Err(DomainHookError::Consumed);
        }
        Ok(())
    }
    async fn committed_source_on(
        &self,
        tx: &mut Tx<'_>,
        owner: Uuid,
        channel: Uuid,
        turn: &CommittedTurn,
        current: &PersonalChannelDefinitionV2,
    ) -> DomainResult<SourceEntry> {
        let value: Value=sqlx::query_scalar!("SELECT document FROM channel_definition_versions WHERE owner_id=$1 AND channel_id=$2 AND revision=$3",
            owner, channel, ledger::signed(turn.definition_revision)?).fetch_optional(&mut **tx).await?.ok_or(DomainHookError::Superseded)?;
        let definition: PersonalChannelDefinitionV2 =
            serde_json::from_value(value)?;
        let original = definition
            .sources
            .into_iter()
            .find(|s| s.source_id == turn.source_id)
            .ok_or(DomainHookError::Superseded)?;
        if current
            .sources
            .iter()
            .find(|s| s.source_id == turn.source_id)
            .is_some_and(|s| s.source != original.source)
        {
            return Err(DomainHookError::Superseded);
        }
        Ok(original)
    }
    async fn capture_token_on(
        &self,
        tx: &mut Tx<'_>,
        owner: Uuid,
        kind: TokenKind,
        device: Uuid,
        id: Uuid,
        channel: Option<Uuid>,
    ) -> DomainResult<TokenPayload> {
        let mode = self.lock_mode(owner, tx).await?;
        let mut ids = vec![id];
        let mut cursor_ids = Vec::new();
        let channel = if let Some(channel_id) = channel {
            if Self::personal_kind_on(tx, owner, channel_id).await? {
                let stored =
                    self.load_personal_on(tx, owner, channel_id).await?;
                let mut sources = Vec::new();
                if let Some(turn) = &stored.session.current_turn {
                    let source = self
                        .committed_source_on(
                            tx,
                            owner,
                            channel_id,
                            turn,
                            &stored.definition,
                        )
                        .await?;
                    sources.push((source.source_id, source.source.clone()));
                    for item in turn
                        .items
                        .iter()
                        .skip(stored.session.item_index as usize)
                    {
                        ids.push(item.viewing_id);
                        if let Some(cursor) = item.cursor_id {
                            cursor_ids.push(cursor);
                        }
                    }
                } else {
                    sources.extend(
                        stored
                            .definition
                            .sources
                            .iter()
                            .filter(|s| {
                                stored
                                    .session
                                    .round
                                    .visited_source_ids
                                    .contains(&s.source_id)
                            })
                            .map(|s| (s.source_id, s.source.clone())),
                    );
                    cursor_ids=sqlx::query_scalar!("SELECT cursor_id FROM channel_shared_cursors WHERE owner_id=$1 AND channel_id=$2 ORDER BY cursor_id", owner, channel_id).fetch_all(&mut **tx).await?;
                }
                Some(ChannelFence::Personal {
                    channel_id,
                    state: personal_state(&stored.session),
                    sources,
                    definition_revision: stored.definition.revision,
                })
            } else {
                let stored =
                    self.connected_finite_on(tx, owner, channel_id).await?;
                // Capture already identified pending occurrences; no creation here.
                let pending: Vec<Uuid>=sqlx::query_scalar!("SELECT viewing_id FROM watch_viewings WHERE owner_id=$1 AND finite_session_id=$2 AND finite_lineup_id=$3 AND NOT playback_closed ORDER BY viewing_id",
                    owner, stored.session.id, stored.session.lineup.id).fetch_all(&mut **tx).await?;
                ids.extend(pending);
                Some(ChannelFence::Finite {
                    channel_id,
                    source_identity: finite_source(
                        &stored.definition.preview.request.source,
                    ),
                    definition_revision: stored.definition.revision,
                    session: stored.session,
                })
            }
        } else {
            None
        };
        ids.sort_unstable();
        ids.dedup();
        cursor_ids.sort_unstable();
        cursor_ids.dedup();
        let mut viewings = Vec::new();
        let mut mutations = Vec::new();
        for id in ids {
            let value: Value=sqlx::query_scalar!(r#"SELECT to_jsonb(v) AS "value!" FROM watch_viewings v WHERE owner_id=$1 AND viewing_id=$2 FOR UPDATE"#, owner, id).fetch_optional(&mut **tx).await?.ok_or(DomainHookError::Superseded)?;
            let key = value["canonical_media_key"]
                .as_str()
                .ok_or(DomainHookError::Unsupported)?
                .to_owned();
            let revision: i64=sqlx::query_scalar!(r#"SELECT COALESCE((SELECT revision FROM watch_ordinary_mutations WHERE owner_id=$1 AND canonical_media_key=$2),0) AS "revision!""#, owner, &key).fetch_one(&mut **tx).await?;
            if value["playback_closed"] != true {
                mutations.push((key, revision));
            }
            viewings.push((id, value));
        }
        if let Some(ChannelFence::Finite { session, .. }) = &channel {
            let corpus = corpus_on(tx, owner).await?;
            for entry in session.lineup.entries.iter().skip(session.cursor) {
                let (_, key) =
                    ledger::resolve_on(tx, &corpus, entry.media_id).await?;
                let key = key.storage_key();
                let revision: i64 = sqlx::query_scalar!(r#"SELECT COALESCE((SELECT revision FROM watch_ordinary_mutations WHERE owner_id=$1 AND canonical_media_key=$2),0) AS "revision!""#,
                    owner, &key).fetch_one(&mut **tx).await?;
                if !mutations.iter().any(|(old, _)| old == &key) {
                    mutations.push((key, revision));
                }
            }
        }
        let mut cursors = Vec::new();
        for id in cursor_ids {
            let value: Value=sqlx::query_scalar!(r#"SELECT to_jsonb(c) AS "value!" FROM channel_shared_cursors c WHERE owner_id=$1 AND cursor_id=$2 FOR UPDATE"#, owner, id).fetch_one(&mut **tx).await?;
            cursors.push(value);
        }
        Ok(TokenPayload {
            kind,
            eligible_device: device,
            mode,
            channel,
            original_viewing: id,
            viewings,
            mutations,
            cursors,
        })
    }
    async fn validate_token_on(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        payload: &TokenPayload,
        device: Uuid,
    ) -> DomainResult<()> {
        if device.is_nil()
            || payload.eligible_device != device
            || self.lock_mode(corpus.account_id(), tx).await? != payload.mode
        {
            return Err(DomainHookError::Superseded);
        }
        if let Some(channel) = &payload.channel {
            match channel {
                ChannelFence::Finite {
                    channel_id,
                    session,
                    source_identity,
                    ..
                } => {
                    let stored = self
                        .connected_finite_on(
                            tx,
                            corpus.account_id(),
                            *channel_id,
                        )
                        .await?;
                    if stored.definition.archived
                        || stored.session != *session
                        || finite_source(
                            &stored.definition.preview.request.source,
                        ) != *source_identity
                    {
                        return Err(DomainHookError::Superseded);
                    }
                }
                ChannelFence::Personal {
                    channel_id,
                    state,
                    sources,
                    ..
                } => {
                    let stored = self
                        .load_personal_on(tx, corpus.account_id(), *channel_id)
                        .await?;
                    if stored.definition.archived
                        || personal_state(&stored.session) != *state
                    {
                        return Err(DomainHookError::Superseded);
                    }
                    for (id, source) in sources {
                        let current = stored
                            .definition
                            .sources
                            .iter()
                            .find(|s| s.source_id == *id);
                        if current.is_some_and(|c| c.source != *source) {
                            return Err(DomainHookError::Superseded);
                        }
                    }
                }
            }
        }
        for (id, value) in &payload.viewings {
            let current: Option<Value>=sqlx::query_scalar!(r#"SELECT to_jsonb(v) AS "value!" FROM watch_viewings v WHERE owner_id=$1 AND viewing_id=$2 FOR UPDATE"#, corpus.account_id(), id).fetch_optional(&mut **tx).await?;
            if current.as_ref() != Some(value) {
                return Err(DomainHookError::Superseded);
            }
            if value["playback_closed"] != true {
                let media: MediaID =
                    serde_json::from_value(value["media_id"].clone())?;
                let (_, key) = ledger::resolve_on(tx, corpus, media).await?;
                if key.storage_key()
                    != value["canonical_media_key"]
                        .as_str()
                        .ok_or(DomainHookError::Unsupported)?
                {
                    return Err(DomainHookError::Superseded);
                }
            }
        }
        for (key, revision) in &payload.mutations {
            let current: i64=sqlx::query_scalar!(r#"SELECT COALESCE((SELECT revision FROM watch_ordinary_mutations WHERE owner_id=$1 AND canonical_media_key=$2),0) AS "revision!""#, corpus.account_id(), key).fetch_one(&mut **tx).await?;
            if current != *revision {
                return Err(DomainHookError::Superseded);
            }
        }
        for value in &payload.cursors {
            let id: Uuid = serde_json::from_value(value["cursor_id"].clone())?;
            let current: Option<Value>=sqlx::query_scalar!(r#"SELECT to_jsonb(c) AS "value!" FROM channel_shared_cursors c WHERE owner_id=$1 AND cursor_id=$2 FOR UPDATE"#, corpus.account_id(), id).fetch_optional(&mut **tx).await?;
            if current.as_ref() != Some(value) {
                return Err(DomainHookError::Superseded);
            }
        }
        require_domain_ready_on(
            tx,
            corpus.account_id(),
            matches!(payload.channel, Some(ChannelFence::Finite { .. })),
        )
        .await?;
        Ok(())
    }
}

enum ParkReason {
    Suspended,
    Waiting,
    NoDispatch,
}

impl PostgresChannelRepository {
    async fn park_channel_on(
        &self,
        tx: &mut Tx<'_>,
        owner: Uuid,
        id: Uuid,
        reason: ParkReason,
    ) -> DomainResult<()> {
        let mut mode = self.lock_mode(owner, tx).await?;
        mode.active_channel_id = None;
        mode.device_id = None;
        mode.generation = mode
            .generation
            .checked_add(1)
            .ok_or(DomainHookError::Superseded)?;
        mode.revision = mode
            .revision
            .checked_add(1)
            .ok_or(DomainHookError::Superseded)?;
        if Self::personal_kind_on(tx, owner, id).await? {
            let mut stored = self.load_personal_on(tx, owner, id).await?;
            stored.session.ticket = None;
            stored.session.status = match reason {
                ParkReason::Waiting => PersonalSessionStatus::Waiting,
                ParkReason::Suspended => PersonalSessionStatus::Paused,
                ParkReason::NoDispatch => {
                    stored.mark_current_interrupted();
                    PersonalSessionStatus::Paused
                }
            };
            bump_counter(&mut stored.session.revision)?;
            bump_counter(&mut stored.session.scheduler_revision)?;
            self.store_personal_on(tx, owner, &stored).await?;
        } else {
            let mut stored = self.connected_finite_on(tx, owner, id).await?;
            stored.session.ticket = None;
            if stored.session.status != ChannelSessionStatus::Exhausted {
                stored.session.status = ChannelSessionStatus::Paused;
            }
            bump_counter(&mut stored.session.revision)?;
            self.store(owner, &stored, tx).await?;
        }
        sqlx::query!("UPDATE channel_modes SET document=$2,updated_at=now() WHERE owner_id=$1", owner, serde_json::to_value(mode)?).execute(&mut **tx).await?;
        Ok(())
    }
    /// EOF closes only this viewing and retains committed continuation before load.
    pub(crate) async fn finish_and_retain_in_transaction(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        request: &FinishRequest,
        negotiation: ChannelNegotiation,
    ) -> DomainResult<DomainHookResult> {
        let ids = channel_id(&request.expected)
            .into_iter()
            .collect::<Vec<_>>();
        self.domain_locks_on(tx, corpus, &ids).await?;
        let input = json!({"playback_domain":{"finish":request,"negotiation":negotiation,"disposition":"retain_continuation"}});
        if let Some(receipt) = ledger::receipt_on(
            tx,
            corpus.account_id(),
            request.command_id,
            &input,
        )
        .await?
        {
            return Ok(DomainHookResult::Replayed { receipt });
        }
        if request.command_id.is_nil()
            || request.command_id == request.eof.command_id()
        {
            return Err(DomainHookError::InvalidRequest);
        }
        let id = self
            .admit_progress_on(
                tx,
                corpus,
                &request.expected,
                request.source_device_id,
                &request.eof,
                true,
                negotiation,
            )
            .await?;
        if !ledger::viewing_on(tx, corpus.account_id(), id)
            .await?
            .playback_closed
        {
            return Err(DomainHookError::InvalidRequest);
        }
        let continuation = if let Some(channel) = channel_id(&request.expected)
        {
            let payload = self
                .capture_token_on(
                    tx,
                    corpus.account_id(),
                    TokenKind::AfterEof,
                    request.source_device_id,
                    id,
                    Some(channel),
                )
                .await?;
            Some(
                self.create_token_on(
                    tx,
                    corpus.account_id(),
                    request.command_id,
                    &payload,
                )
                .await?,
            )
        } else {
            None
        };
        let receipt = DomainReceipt {
            command_id: request.command_id,
            outcome: DomainOutcome::Retained,
            observation_command_id: Some(request.eof.command_id()),
            continuation,
            issued: None,
        };
        ledger::store_receipt_on(
            tx,
            corpus,
            request.command_id,
            input,
            &receipt,
        )
        .await?;
        Ok(DomainHookResult::Applied {
            receipt,
            prepared: None,
        })
    }
    /// Native stop/pause is quiescence, not a ledger terminal.
    pub(crate) async fn suspend_open_in_transaction(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        request: &SuspendRequest,
        negotiation: ChannelNegotiation,
    ) -> DomainResult<DomainHookResult> {
        let ids = channel_id(&request.expected)
            .into_iter()
            .collect::<Vec<_>>();
        self.domain_locks_on(tx, corpus, &ids).await?;
        let input = json!({"playback_domain":{"suspend":request,"negotiation":negotiation}});
        if let Some(receipt) = ledger::receipt_on(
            tx,
            corpus.account_id(),
            request.command_id,
            &input,
        )
        .await?
        {
            return Ok(DomainHookResult::Replayed { receipt });
        }
        if request.command_id.is_nil()
            || request.command_id == request.heartbeat.command_id()
        {
            return Err(DomainHookError::InvalidRequest);
        }
        let id = self
            .admit_progress_on(
                tx,
                corpus,
                &request.expected,
                request.source_device_id,
                &request.heartbeat,
                false,
                negotiation,
            )
            .await?;
        ledger::suspend_viewing_on(tx, corpus.account_id(), id).await?;
        if let Some(channel) = channel_id(&request.expected) {
            self.park_channel_on(
                tx,
                corpus.account_id(),
                channel,
                ParkReason::Suspended,
            )
            .await?;
        }
        let payload = self
            .capture_token_on(
                tx,
                corpus.account_id(),
                TokenKind::OpenItem,
                request.source_device_id,
                id,
                channel_id(&request.expected),
            )
            .await?;
        let continuation = Some(
            self.create_token_on(
                tx,
                corpus.account_id(),
                request.command_id,
                &payload,
            )
            .await?,
        );
        let receipt = DomainReceipt {
            command_id: request.command_id,
            outcome: DomainOutcome::Retained,
            observation_command_id: Some(request.heartbeat.command_id()),
            continuation,
            issued: None,
        };
        ledger::store_receipt_on(
            tx,
            corpus,
            request.command_id,
            input,
            &receipt,
        )
        .await?;
        Ok(DomainHookResult::Applied {
            receipt,
            prepared: None,
        })
    }
    pub(crate) async fn resume_continuation_in_transaction(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        request: &ResumeRequest,
        negotiation: ChannelNegotiation,
    ) -> DomainResult<DomainHookResult> {
        let (payload, _) = self
            .saved_token_on(
                tx,
                corpus.account_id(),
                request.continuation,
                false,
            )
            .await?;
        let ids = token_channel(&payload).into_iter().collect::<Vec<_>>();
        self.lock_connected_sources_in_transaction(
            tx,
            corpus,
            &ids,
            &[request.continuation],
        )
        .await?;
        let input = json!({"playback_domain":{"resume":request,"negotiation":negotiation}});
        if let Some(receipt) = ledger::receipt_on(
            tx,
            corpus.account_id(),
            request.command_id,
            &input,
        )
        .await?
        {
            return Ok(DomainHookResult::Replayed { receipt });
        }
        if request.command_id.is_nil() {
            return Err(DomainHookError::InvalidRequest);
        }
        let (payload, consumed) = self
            .saved_token_on(tx, corpus.account_id(), request.continuation, true)
            .await?;
        if consumed {
            return Err(DomainHookError::Consumed);
        }
        self.validate_token_on(
            tx,
            corpus,
            &payload,
            request.destination_device_id,
        )
        .await?;
        let (prepared, row, outcome) = self
            .resume_payload_on(
                tx,
                corpus,
                &payload,
                request.destination_device_id,
                request.command_id,
                negotiation,
            )
            .await?;
        self.consume_token_on(
            tx,
            corpus.account_id(),
            request.continuation,
            request.command_id,
        )
        .await?;
        let continuation = if outcome == DomainOutcome::Waiting {
            let payload = self
                .capture_token_on(
                    tx,
                    corpus.account_id(),
                    payload.kind,
                    request.destination_device_id,
                    payload.original_viewing,
                    token_channel(&payload),
                )
                .await?;
            Some(
                self.create_token_on(
                    tx,
                    corpus.account_id(),
                    request.command_id,
                    &payload,
                )
                .await?,
            )
        } else {
            None
        };
        let receipt = DomainReceipt {
            command_id: request.command_id,
            outcome,
            observation_command_id: None,
            continuation,
            issued: row.as_ref().map(fact).transpose()?,
        };
        ledger::store_receipt_on(
            tx,
            corpus,
            request.command_id,
            input,
            &receipt,
        )
        .await?;
        Ok(DomainHookResult::Applied { receipt, prepared })
    }
    async fn resume_payload_on(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        payload: &TokenPayload,
        device: Uuid,
        command_id: Uuid,
        negotiation: ChannelNegotiation,
    ) -> DomainResult<(
        Option<PreparedDomainPlayback>,
        Option<ViewingRow>,
        DomainOutcome,
    )> {
        let owner = corpus.account_id();
        match &payload.channel {
            None => {
                if payload.kind != TokenKind::OpenItem {
                    return Err(DomainHookError::Unsupported);
                }
                let row = ledger::rotate_delivery_on(
                    tx,
                    owner,
                    payload.original_viewing,
                    device,
                    None,
                )
                .await?;
                let media: MediaID =
                    serde_json::from_value(row.media_id.clone())?;
                let (_, key) = ledger::resolve_on(tx, corpus, media).await?;
                let prepared = PreparedDomainPlayback::Ordinary {
                    binding: binding_on(&row, key)?,
                    resume_position_ms: ledger::unsigned(row.position_ms)?,
                    initial_viewing_revision: ledger::unsigned(row.revision)?,
                };
                Ok((Some(prepared), Some(row), DomainOutcome::Prepared))
            }
            Some(ChannelFence::Finite { channel_id, .. }) => {
                let stored =
                    self.connected_finite_on(tx, owner, *channel_id).await?;
                if stored.session.status == ChannelSessionStatus::Exhausted {
                    return Ok((None, None, DomainOutcome::Exhausted));
                }
                // Resume uses the retained lineup; Start could adopt/restart it.
                let response = self
                    .command_with_source_in_transaction(
                        tx,
                        owner,
                        ChannelCommandRequest {
                            command_id,
                            expected_mode_revision: payload.mode.revision,
                            expected_session_revision: Some(
                                stored.session.revision,
                            ),
                            expected_definition_revision: Some(
                                stored.definition.revision,
                            ),
                            device_id: device,
                            command: ChannelCommand::Resume {
                                channel_id: *channel_id,
                            },
                        },
                        negotiation.collection_source_version,
                    )
                    .await?;
                let ticket =
                    response.directive.ok_or(DomainHookError::Superseded)?;
                let session =
                    response.session.ok_or(DomainHookError::Superseded)?;
                let row = ledger::open_finite_viewing_on(
                    tx, owner, &session, &ticket, device,
                )
                .await?;
                let row = ledger::acknowledge_channel_issue_on(
                    tx,
                    owner,
                    row.viewing_id,
                )
                .await?;
                let prepared = PreparedDomainPlayback::Finite {
                    mode_revision: response.mode.revision,
                    session_revision: session.revision,
                    resume_position_ms: ticket.resume_position_ms,
                    ticket,
                    initial_viewing_revision: ledger::unsigned(row.revision)?,
                };
                Ok((Some(prepared), Some(row), DomainOutcome::Prepared))
            }
            Some(ChannelFence::Personal { channel_id, .. }) => {
                let stored =
                    self.load_personal_on(tx, owner, *channel_id).await?;
                let response = self
                    .personal_command_in_transaction(
                        tx,
                        owner,
                        PersonalChannelCommandRequest {
                            command_id,
                            expected_mode_revision: payload.mode.revision,
                            expected_session_revision: Some(
                                stored.session.revision,
                            ),
                            expected_definition_revision: Some(
                                stored.definition.revision,
                            ),
                            device_id: device,
                            command: PersonalChannelCommand::Resume {
                                channel_id: *channel_id,
                            },
                        },
                        negotiation,
                    )
                    .await?;
                if let Some(ticket) = response.directive {
                    let row = ledger::acknowledge_channel_issue_on(
                        tx,
                        owner,
                        ticket.viewing_binding.viewing_id,
                    )
                    .await?;
                    let prepared = PreparedDomainPlayback::Personal {
                        mode_revision: response.mode.revision,
                        session_revision: response
                            .receipt
                            .session_revision
                            .ok_or(DomainHookError::Superseded)?,
                        resume_position_ms: ticket.ticket.resume_position_ms,
                        ticket,
                        initial_viewing_revision: ledger::unsigned(
                            row.revision,
                        )?,
                    };
                    Ok((Some(prepared), Some(row), DomainOutcome::Prepared))
                } else {
                    let current =
                        self.load_personal_on(tx, owner, *channel_id).await?;
                    if current.session.current_turn.is_some() {
                        return Err(DomainHookError::Superseded);
                    }
                    self.park_channel_on(
                        tx,
                        owner,
                        *channel_id,
                        ParkReason::Waiting,
                    )
                    .await?;
                    Ok((None, None, DomainOutcome::Waiting))
                }
            }
        }
    }
    /// Services has positively observed source quiescence and validated the pair.
    /// Compensating ownership return uses the latest actual persisted position;
    /// it never replays a source heartbeat or manufactures destination progress.
    pub(crate) async fn return_transfer_in_transaction(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        request: &ReturnTransferRequest,
        negotiation: ChannelNegotiation,
    ) -> DomainResult<DomainHookResult> {
        let owner = corpus.account_id();
        let refs = request
            .retained_continuation
            .into_iter()
            .collect::<Vec<_>>();
        let mut ids = channel_id(&request.expected)
            .into_iter()
            .collect::<Vec<_>>();
        let retained = if let Some(reference) = request.retained_continuation {
            let (payload, consumed) =
                self.saved_token_on(tx, owner, reference, true).await?;
            if consumed {
                return Err(DomainHookError::Consumed);
            }
            ids.extend(token_channel(&payload));
            Some((reference, payload))
        } else {
            None
        };
        let mode = self
            .lock_connected_sources_in_transaction(tx, corpus, &ids, &refs)
            .await?;
        let input = json!({"playback_domain":{"return_transfer":request,"negotiation":negotiation}});
        if let Some(receipt) =
            ledger::receipt_on(tx, owner, request.command_id, &input).await?
        {
            return Ok(DomainHookResult::Replayed { receipt });
        }
        if request.command_id.is_nil() || request.destination_device_id.is_nil()
        {
            return Err(DomainHookError::InvalidRequest);
        }
        let row = self
            .validate_domain_on(
                tx,
                corpus,
                request.source_device_id,
                &request.expected,
                &mode,
                false,
            )
            .await?;
        match (&request.original, &request.evidence) {
            (None, TransferReturnEvidence::DestinationNotAuthorized)
                if request.source_device_id
                    == request.destination_device_id =>
            {
                // Ownership never moved, so the normal transfer phase has
                // not yet persisted the actual paused source position.
                // Reuse its exact reporter identity; normal-first replay
                // remains factual and cannot contribute progress twice.
                let heartbeat = request
                    .source_heartbeat
                    .as_ref()
                    .ok_or(DomainHookError::InvalidRequest)?;
                let viewing = self
                    .admit_progress_on(
                        tx,
                        corpus,
                        &request.expected,
                        request.source_device_id,
                        heartbeat,
                        false,
                        negotiation,
                    )
                    .await?;
                if viewing != row.viewing_id {
                    return Err(DomainHookError::Superseded);
                }
            }
            (Some(original), evidence) => {
                if original.source_device_id != request.destination_device_id
                    || original.destination_device_id
                        != request.source_device_id
                {
                    return Err(DomainHookError::InvalidRequest);
                }
                let original_fact: DomainReceipt = ledger::receipt_on(tx, owner, original.command_id,
                    &json!({"playback_domain":{"transfer":original,"negotiation":negotiation}}))
                    .await?.ok_or(DomainHookError::Superseded)?;
                let fact =
                    original_fact.issued.ok_or(DomainHookError::Superseded)?;
                if original_fact.outcome != DomainOutcome::Transferred
                    || fact.viewing_id != row.viewing_id
                    || Some(fact.delivery_id) != row.delivery_id
                    || fact.server_generation
                        != ledger::unsigned(row.server_generation)?
                {
                    return Err(DomainHookError::Superseded);
                }
                match evidence {
                    TransferReturnEvidence::NoDispatchProven { proof }
                        if !proof.execution_id.is_nil()
                            && !proof.operation_id.is_nil()
                            && !proof.receiver_incarnation.is_nil()
                            && row.local_engine_generation.is_none()
                            && row.event_sequence.is_none() => {}
                    TransferReturnEvidence::ExecutorClosed {
                        incarnation,
                        witness_id,
                    } if !incarnation.is_nil()
                        && witness_id.get_version_num() == 7 => {}
                    _ => return Err(DomainHookError::Unsupported),
                }
            }
            _ => return Err(DomainHookError::InvalidRequest),
        }
        let continuation = if let Some((reference, mut payload)) = retained {
            self.validate_token_on(
                tx,
                corpus,
                &payload,
                request.source_device_id,
            )
            .await?;
            if request.source_device_id == request.destination_device_id {
                Some(reference)
            } else {
                if payload.kind == TokenKind::OpenItem {
                    ledger::supersede_inactive_ordinary_slot_on(
                        tx,
                        owner,
                        payload.original_viewing,
                        request.destination_device_id,
                    )
                    .await?;
                    sqlx::query!("UPDATE watch_viewings SET device_id=$3,server_generation=server_generation+1,revision=revision+1 WHERE owner_id=$1 AND viewing_id=$2 AND delivery_id IS NULL AND NOT playback_closed",
                        owner, payload.original_viewing, request.destination_device_id).execute(&mut **tx).await?;
                    for (id, value) in &mut payload.viewings {
                        *value = sqlx::query_scalar!(r#"SELECT to_jsonb(v) AS "value!" FROM watch_viewings v WHERE owner_id=$1 AND viewing_id=$2"#,
                            owner, *id).fetch_one(&mut **tx).await?;
                    }
                }
                payload.eligible_device = request.destination_device_id;
                self.consume_token_on(tx, owner, reference, request.command_id)
                    .await?;
                Some(
                    self.create_token_on(
                        tx,
                        owner,
                        request.command_id,
                        &payload,
                    )
                    .await?,
                )
            }
        } else {
            None
        };
        let (prepared, row) = self
            .transfer_context_on(
                tx,
                corpus,
                &request.expected,
                row.viewing_id,
                request.destination_device_id,
            )
            .await?;
        let receipt = DomainReceipt {
            command_id: request.command_id,
            outcome: DomainOutcome::Transferred,
            observation_command_id: None,
            continuation,
            issued: Some(fact(&row)?),
        };
        ledger::store_receipt_on(
            tx,
            corpus,
            request.command_id,
            input,
            &receipt,
        )
        .await?;
        Ok(DomainHookResult::Applied {
            receipt,
            prepared: Some(prepared),
        })
    }

    pub(crate) async fn transfer_open_in_transaction(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        request: &TransferRequest,
        negotiation: ChannelNegotiation,
    ) -> DomainResult<DomainHookResult> {
        let retained = if let Some(reference) = request.retained_continuation {
            Some((
                reference,
                self.saved_token_on(tx, corpus.account_id(), reference, false)
                    .await?
                    .0,
            ))
        } else {
            None
        };
        let mut ids = channel_id(&request.expected)
            .into_iter()
            .collect::<Vec<_>>();
        if let Some((_, payload)) = &retained {
            ids.extend(token_channel(payload));
        }
        self.lock_connected_sources_in_transaction(
            tx,
            corpus,
            &ids,
            &request
                .retained_continuation
                .into_iter()
                .collect::<Vec<_>>(),
        )
        .await?;
        let input = json!({"playback_domain":{"transfer":request,"negotiation":negotiation}});
        if let Some(receipt) = ledger::receipt_on(
            tx,
            corpus.account_id(),
            request.command_id,
            &input,
        )
        .await?
        {
            return Ok(DomainHookResult::Replayed { receipt });
        }
        if request.command_id.is_nil()
            || request.command_id == request.quiescent_heartbeat.command_id()
            || request.destination_device_id.is_nil()
            || request.source_device_id == request.destination_device_id
        {
            return Err(DomainHookError::InvalidRequest);
        }
        if let Some((reference, payload)) = &retained {
            if channel_id(&request.expected).is_some() {
                return Err(DomainHookError::Unsupported);
            }
            if self
                .saved_token_on(tx, corpus.account_id(), *reference, true)
                .await?
                .1
            {
                return Err(DomainHookError::Consumed);
            }
            self.validate_token_on(
                tx,
                corpus,
                payload,
                request.source_device_id,
            )
            .await?;
        }
        let id = self
            .admit_progress_on(
                tx,
                corpus,
                &request.expected,
                request.source_device_id,
                &request.quiescent_heartbeat,
                false,
                negotiation,
            )
            .await?;
        let continuation = if let Some((reference, mut payload)) = retained {
            // A linked/fresh sample must not invalidate the retained item fence.
            self.validate_token_on(
                tx,
                corpus,
                &payload,
                request.source_device_id,
            )
            .await?;
            if payload.kind == TokenKind::OpenItem {
                ledger::supersede_inactive_ordinary_slot_on(
                    tx,
                    corpus.account_id(),
                    payload.original_viewing,
                    request.destination_device_id,
                )
                .await?;
                sqlx::query!("UPDATE watch_viewings SET device_id=$3,server_generation=server_generation+1,revision=revision+1 WHERE owner_id=$1 AND viewing_id=$2 AND delivery_id IS NULL AND NOT playback_closed",
                    corpus.account_id(), payload.original_viewing, request.destination_device_id).execute(&mut **tx).await?;
                for (id, value) in &mut payload.viewings {
                    *value=sqlx::query_scalar!(r#"SELECT to_jsonb(v) AS "value!" FROM watch_viewings v WHERE owner_id=$1 AND viewing_id=$2"#, corpus.account_id(), *id).fetch_one(&mut **tx).await?;
                }
            }
            payload.eligible_device = request.destination_device_id;
            self.consume_token_on(
                tx,
                corpus.account_id(),
                reference,
                request.command_id,
            )
            .await?;
            Some(
                self.create_token_on(
                    tx,
                    corpus.account_id(),
                    request.command_id,
                    &payload,
                )
                .await?,
            )
        } else {
            None
        };
        let (prepared, row) = self
            .transfer_context_on(
                tx,
                corpus,
                &request.expected,
                id,
                request.destination_device_id,
            )
            .await?;
        let receipt = DomainReceipt {
            command_id: request.command_id,
            outcome: DomainOutcome::Transferred,
            observation_command_id: Some(
                request.quiescent_heartbeat.command_id(),
            ),
            continuation,
            issued: Some(fact(&row)?),
        };
        ledger::store_receipt_on(
            tx,
            corpus,
            request.command_id,
            input,
            &receipt,
        )
        .await?;
        Ok(DomainHookResult::Applied {
            receipt,
            prepared: Some(prepared),
        })
    }
    async fn transfer_context_on(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        context: &DomainContext,
        id: Uuid,
        device: Uuid,
    ) -> DomainResult<(PreparedDomainPlayback, ViewingRow)> {
        let owner = corpus.account_id();
        if matches!(context, DomainContext::Ordinary { .. }) {
            ledger::supersede_inactive_ordinary_slot_on(tx, owner, id, device)
                .await?;
            let row =
                ledger::rotate_delivery_on(tx, owner, id, device, None).await?;
            let media: MediaID = serde_json::from_value(row.media_id.clone())?;
            let (_, key) = ledger::resolve_on(tx, corpus, media).await?;
            return Ok((
                PreparedDomainPlayback::Ordinary {
                    binding: binding_on(&row, key)?,
                    resume_position_ms: ledger::unsigned(row.position_ms)?,
                    initial_viewing_revision: ledger::unsigned(row.revision)?,
                },
                row,
            ));
        }
        let mut mode = self.lock_mode(owner, tx).await?;
        mode.generation = mode
            .generation
            .checked_add(1)
            .ok_or(DomainHookError::Superseded)?;
        bump_counter(&mut mode.revision)?;
        mode.device_id = Some(device);
        let row = ledger::rotate_delivery_on(
            tx,
            owner,
            id,
            device,
            Some(mode.generation),
        )
        .await?;
        let mut inner = match context {
            DomainContext::Finite { ticket, .. } => ticket.clone(),
            DomainContext::Personal { ticket, .. } => ticket.ticket.clone(),
            _ => unreachable!(),
        };
        inner.directive_id =
            row.delivery_id.ok_or(DomainHookError::Superseded)?;
        inner.server_generation = ledger::unsigned(row.server_generation)?;
        inner.resume_position_ms = ledger::unsigned(row.position_ms)?;
        let prepared = match context {
            DomainContext::Finite { ticket, .. } => {
                let mut stored = self
                    .connected_finite_on(tx, owner, ticket.channel_id)
                    .await?;
                stored.session.ticket = Some(inner.clone());
                stored.session.position_ms = inner.resume_position_ms;
                stored.session.duration_ms =
                    row.duration_ms.map(ledger::unsigned).transpose()?;
                stored.session.last_engine_generation = None;
                stored.session.last_event_sequence = None;
                bump_counter(&mut stored.session.revision)?;
                self.store(owner, &stored, tx).await?;
                PreparedDomainPlayback::Finite {
                    ticket: inner,
                    mode_revision: mode.revision,
                    session_revision: stored.session.revision,
                    resume_position_ms: ledger::unsigned(row.position_ms)?,
                    initial_viewing_revision: ledger::unsigned(row.revision)?,
                }
            }
            DomainContext::Personal { ticket, .. } => {
                let mut stored = self
                    .load_personal_on(tx, owner, ticket.ticket.channel_id)
                    .await?;
                let mut ticket = ticket.clone();
                ticket.ticket = inner;
                stored.session.ticket = Some(ticket.clone());
                stored.session.position_ms = ledger::unsigned(row.position_ms)?;
                stored.session.duration_ms =
                    row.duration_ms.map(ledger::unsigned).transpose()?;
                bump_counter(&mut stored.session.revision)?;
                bump_counter(&mut stored.session.scheduler_revision)?;
                self.store_personal_on(tx, owner, &stored).await?;
                PreparedDomainPlayback::Personal {
                    ticket,
                    mode_revision: mode.revision,
                    session_revision: stored.session.revision,
                    resume_position_ms: ledger::unsigned(row.position_ms)?,
                    initial_viewing_revision: ledger::unsigned(row.revision)?,
                }
            }
            _ => unreachable!(),
        };
        sqlx::query!("UPDATE channel_modes SET document=$2,updated_at=now() WHERE owner_id=$1", owner, serde_json::to_value(mode)?).execute(&mut **tx).await?;
        Ok((prepared, row))
    }
}

impl PostgresChannelRepository {
    /// A normal raw acknowledgement cannot be promoted into first connected
    /// preparation. Wrapper replay is reconciled before this check.
    async fn require_fresh_channel_command_on(
        &self,
        tx: &mut Tx<'_>,
        owner: Uuid,
        command: Uuid,
    ) -> DomainResult<()> {
        let historical: bool = sqlx::query_scalar!(r#"SELECT EXISTS(SELECT 1 FROM channel_receipts WHERE owner_id=$1 AND command_id=$2) AS "historical!""#,
            owner, command).fetch_one(&mut **tx).await?;
        if historical {
            return Err(DomainHookError::Superseded);
        }
        Ok(())
    }

    /// Preserve canonical skipped viewings, but fence the retired decoder. A
    /// scheduler may already have redelivered the same viewing under a NEW
    /// delivery; in that case its old delivery is already fenced.
    async fn retire_previous_delivery_on(
        &self,
        tx: &mut Tx<'_>,
        owner: Uuid,
        previous: &ViewingRow,
    ) -> DomainResult<()> {
        let row = ledger::viewing_on(tx, owner, previous.viewing_id).await?;
        if !row.playback_closed && row.delivery_id == previous.delivery_id {
            ledger::suspend_viewing_on(tx, owner, row.viewing_id).await?;
        }
        Ok(())
    }

    /// Explicit canonical UserSkip, not EOF. Services owns queue ordering,
    /// source quiescence and first-load admission in this same transaction.
    pub(crate) async fn next_finite_item_in_transaction(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        expected: &DomainContext,
        request: &ChannelCommandRequest,
        negotiation: ChannelNegotiation,
    ) -> DomainResult<DomainHookResult> {
        let DomainContext::Finite {
            ticket,
            mode_revision,
            session_revision,
            ..
        } = expected
        else {
            return Err(DomainHookError::Unsupported);
        };
        let ChannelCommand::Advance {
            ticket: raw_ticket,
            reason: ChannelAdvanceReason::UserSkip,
            observation,
        } = &request.command
        else {
            return Err(DomainHookError::InvalidRequest);
        };
        if request.command_id.is_nil()
            || request.device_id.is_nil()
            || raw_ticket != ticket
            || observation.as_ref().is_some_and(|o| o.ticket != *ticket)
            || request.expected_mode_revision != *mode_revision
            || request.expected_session_revision != Some(*session_revision)
        {
            return Err(DomainHookError::InvalidRequest);
        }
        let owner = corpus.account_id();
        let mode = self
            .domain_locks_on(tx, corpus, &[ticket.channel_id])
            .await?;
        let input = json!({"playback_domain":{"next_finite_item":{"expected":expected,"request":request},"negotiation":negotiation}});
        if let Some(receipt) =
            ledger::receipt_on(tx, owner, request.command_id, &input).await?
        {
            return Ok(DomainHookResult::Replayed { receipt });
        }
        self.require_fresh_channel_command_on(tx, owner, request.command_id)
            .await?;
        let previous = self
            .validate_domain_on(
                tx,
                corpus,
                request.device_id,
                expected,
                &mode,
                false,
            )
            .await?;
        let response = self
            .command_with_source_in_transaction(
                tx,
                owner,
                request.clone(),
                negotiation.collection_source_version,
            )
            .await?;
        self.retire_previous_delivery_on(tx, owner, &previous)
            .await?;
        let session = response.session.ok_or(DomainHookError::Superseded)?;
        let (prepared, issued, outcome) = if let Some(ticket) =
            response.directive
        {
            let row = ledger::open_finite_viewing_on(
                tx,
                owner,
                &session,
                &ticket,
                request.device_id,
            )
            .await?;
            let row =
                ledger::acknowledge_channel_issue_on(tx, owner, row.viewing_id)
                    .await?;
            (
                Some(PreparedDomainPlayback::Finite {
                    resume_position_ms: ticket.resume_position_ms,
                    ticket,
                    mode_revision: response.mode.revision,
                    session_revision: session.revision,
                    initial_viewing_revision: ledger::unsigned(row.revision)?,
                }),
                Some(fact(&row)?),
                DomainOutcome::Prepared,
            )
        } else {
            let outcome = match session.status {
                ChannelSessionStatus::Exhausted => DomainOutcome::Exhausted,
                ChannelSessionStatus::NeedsAttention => {
                    DomainOutcome::NeedsAttention
                }
                _ => return Err(DomainHookError::Superseded),
            };
            (None, None, outcome)
        };
        let receipt = DomainReceipt {
            command_id: request.command_id,
            outcome,
            // Canonical finite UserSkip validates a sample in its reducer but
            // does not write a watch observation. A preceding normal Checkpoint
            // keeps its own receipt; do not claim this skip reported one.
            observation_command_id: None,
            continuation: None,
            issued,
        };
        ledger::store_receipt_on(
            tx,
            corpus,
            request.command_id,
            input,
            &receipt,
        )
        .await?;
        Ok(DomainHookResult::Applied { receipt, prepared })
    }

    /// Explicit canonical SkipTurn retains its resumable turn/cursor semantics.
    /// A real supplied observation keeps its normal Skip intent and identity.
    pub(crate) async fn skip_personal_turn_in_transaction(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        expected: &DomainContext,
        request: &PersonalChannelCommandRequest,
        negotiation: ChannelNegotiation,
    ) -> DomainResult<DomainHookResult> {
        let DomainContext::Personal {
            ticket,
            mode_revision,
            session_revision,
            ..
        } = expected
        else {
            return Err(DomainHookError::Unsupported);
        };
        let PersonalChannelCommand::SkipTurn {
            ticket: raw_ticket,
            observation,
        } = &request.command
        else {
            return Err(DomainHookError::InvalidRequest);
        };
        if request.command_id.is_nil()
            || request.device_id.is_nil()
            || raw_ticket != ticket
            || observation.as_ref().is_some_and(|o| o.ticket != *ticket)
            || request.expected_mode_revision != *mode_revision
            || request.expected_session_revision != Some(*session_revision)
        {
            return Err(DomainHookError::InvalidRequest);
        }
        let owner = corpus.account_id();
        let mode = self
            .domain_locks_on(tx, corpus, &[ticket.ticket.channel_id])
            .await?;
        let input = json!({"playback_domain":{"skip_personal_turn":{"expected":expected,"request":request},"negotiation":negotiation}});
        if let Some(receipt) =
            ledger::receipt_on(tx, owner, request.command_id, &input).await?
        {
            return Ok(DomainHookResult::Replayed { receipt });
        }
        self.require_fresh_channel_command_on(tx, owner, request.command_id)
            .await?;
        let previous = self
            .validate_domain_on(
                tx,
                corpus,
                request.device_id,
                expected,
                &mode,
                false,
            )
            .await?;
        let response = self
            .personal_command_in_transaction(
                tx,
                owner,
                request.clone(),
                negotiation,
            )
            .await?;
        if response.receipt.replayed {
            return Err(DomainHookError::Superseded);
        }
        self.retire_previous_delivery_on(tx, owner, &previous)
            .await?;
        let session = response.session.ok_or(DomainHookError::Superseded)?;
        let (prepared, issued, outcome) = if let Some(ticket) =
            response.directive
        {
            let row = ledger::acknowledge_channel_issue_on(
                tx,
                owner,
                ticket.viewing_binding.viewing_id,
            )
            .await?;
            (
                Some(PreparedDomainPlayback::Personal {
                    resume_position_ms: ticket.ticket.resume_position_ms,
                    ticket,
                    mode_revision: response.mode.revision,
                    session_revision: session.revision,
                    initial_viewing_revision: ledger::unsigned(row.revision)?,
                }),
                Some(fact(&row)?),
                DomainOutcome::Prepared,
            )
        } else {
            let outcome = match session.status {
                PersonalSessionStatus::Waiting => DomainOutcome::Waiting,
                PersonalSessionStatus::NeedsAttention => {
                    DomainOutcome::NeedsAttention
                }
                _ => return Err(DomainHookError::Superseded),
            };
            (None, None, outcome)
        };
        let receipt = DomainReceipt {
            command_id: request.command_id,
            outcome,
            observation_command_id: observation
                .as_ref()
                .map(|_| request.command_id),
            continuation: None,
            issued,
        };
        ledger::store_receipt_on(
            tx,
            corpus,
            request.command_id,
            input,
            &receipt,
        )
        .await?;
        Ok(DomainHookResult::Applied { receipt, prepared })
    }

    /// Current authorized identity only. Services compares BOTH kind and ID
    /// before admission and again before Resume, including no-load Waiting.
    /// This read grants no prepared playback and never consumes the reference.
    pub(crate) async fn connected_return_target_in_transaction(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        device: Uuid,
        reference: ContinuationRef,
    ) -> DomainResult<StartChannelTarget> {
        if device.is_nil() || reference.token_id.is_nil() {
            return Err(DomainHookError::InvalidRequest);
        }
        // Look up owner-scoped evidence before lock_mode can initialize a row.
        self.saved_token_on(tx, corpus.account_id(), reference, false)
            .await?;
        self.lock_connected_sources_in_transaction(
            tx,
            corpus,
            &[],
            &[reference],
        )
        .await?;
        let (payload, consumed) = self
            .saved_token_on(tx, corpus.account_id(), reference, true)
            .await?;
        if consumed {
            return Err(DomainHookError::Consumed);
        }
        self.validate_token_on(tx, corpus, &payload, device).await?;
        // Collection access can be revoked independently of media-library
        // access. Check only the already retained source identities; do not
        // resolve or choose future programming for this factual read.
        let collections = match &payload.channel {
            Some(ChannelFence::Finite {
                source_identity, ..
            }) => source_identity
                .get("collection")
                .map(|value| {
                    serde_json::from_value::<CollectionId>(value.clone())
                })
                .transpose()?
                .into_iter()
                .map(|id| id.0)
                .collect::<Vec<_>>(),
            Some(ChannelFence::Personal { sources, .. }) => sources
                .iter()
                .filter_map(|(_, source)| match source {
                    PersonalChannelSource::Collection { collection_id } => {
                        Some(collection_id.0)
                    }
                    _ => None,
                })
                .collect(),
            None => return Err(DomainHookError::Unsupported),
        };
        let libraries = corpus
            .library_ids()
            .iter()
            .map(|id| id.0)
            .collect::<Vec<_>>();
        let readable: bool = sqlx::query_scalar!(r#"SELECT count(*)=(SELECT count(DISTINCT id) FROM unnest($1::uuid[]) id) AS "readable!" FROM collection_definitions WHERE id=ANY($1) AND owner_type='user' AND collection_visible_to(collection_definitions,$2) AND kind<>'system' AND archived_at IS NULL AND deleted_at IS NULL AND (library_id IS NULL OR library_id=ANY($3))"#,
            &collections, corpus.account_id(), &libraries).fetch_one(&mut **tx).await?;
        if !readable {
            return Err(DomainHookError::Superseded);
        }
        // Even an AfterEof token with no open remainder must not disclose a
        // channel through a now-inaccessible original item.
        let original = payload
            .viewings
            .iter()
            .find(|(id, _)| *id == payload.original_viewing)
            .ok_or(DomainHookError::Superseded)?;
        let media = serde_json::from_value(original.1["media_id"].clone())?;
        let (_, key) = ledger::resolve_on(tx, corpus, media).await?;
        if original.1["canonical_media_key"] != json!(key.storage_key()) {
            return Err(DomainHookError::Superseded);
        }
        match payload.channel {
            Some(ChannelFence::Finite { channel_id, .. }) => {
                Ok(StartChannelTarget::Finite { channel_id })
            }
            Some(ChannelFence::Personal { channel_id, .. }) => {
                Ok(StartChannelTarget::Personal { channel_id })
            }
            None => Err(DomainHookError::Unsupported),
        }
    }

    /// Services admits the exact destination BeforeEffect proof. Transfer has
    /// its own receipt ancestry; no raw Start/Resume acknowledgement is invented.
    pub(crate) async fn retain_no_dispatch_transfer_in_transaction(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        request: &RetainNoDispatchTransferRequest,
        negotiation: ChannelNegotiation,
    ) -> DomainResult<DomainHookResult> {
        if request.command_id.is_nil()
            || request.origin.command_id.is_nil()
            || request.command_id == request.origin.command_id
            || request.command_id
                == request.origin.quiescent_heartbeat.command_id()
            || request.device_id.is_nil()
            || request.device_id != request.origin.destination_device_id
            || request.origin.source_device_id == request.device_id
        {
            return Err(DomainHookError::InvalidRequest);
        }
        match &request.dispatch_evidence {
            ChannelIssueDispatchEvidence::NoDispatchProven { proof }
                if !proof.operation_id.is_nil()
                    && !proof.execution_id.is_nil()
                    && !proof.receiver_incarnation.is_nil() => {}
            ChannelIssueDispatchEvidence::EffectUnknown => {
                return Err(DomainHookError::Unsupported);
            }
            _ => return Err(DomainHookError::InvalidRequest),
        }
        let owner = corpus.account_id();
        let ids = [
            channel_id(&request.origin.expected),
            channel_id(&request.expected),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        let tokens = request
            .origin
            .retained_continuation
            .into_iter()
            .collect::<Vec<_>>();
        let mode = self
            .lock_connected_sources_in_transaction(tx, corpus, &ids, &tokens)
            .await?;
        let input = json!({"playback_domain":{"retain_no_dispatch_transfer":request,"negotiation":negotiation}});
        if let Some(receipt) =
            ledger::receipt_on(tx, owner, request.command_id, &input).await?
        {
            return Ok(DomainHookResult::Replayed { receipt });
        }
        let original: DomainReceipt = ledger::receipt_on(
            tx, owner, request.origin.command_id,
            &json!({"playback_domain":{"transfer":request.origin,"negotiation":negotiation}}),
        ).await?.ok_or(DomainHookError::Superseded)?;
        if original.command_id != request.origin.command_id
            || original.outcome != DomainOutcome::Transferred
            || original.observation_command_id
                != Some(request.origin.quiescent_heartbeat.command_id())
        {
            return Err(DomainHookError::Superseded);
        }
        let same_item = match (&request.origin.expected, &request.expected) {
            (
                DomainContext::Ordinary { binding: a, .. },
                DomainContext::Ordinary { binding: b, .. },
            ) => {
                a.viewing_id == b.viewing_id
                    && a.media_id == b.media_id
                    && a.canonical_media_key == b.canonical_media_key
                    && a.progress_policy == b.progress_policy
            }
            (
                DomainContext::Finite { ticket: a, .. },
                DomainContext::Finite { ticket: b, .. },
            ) => {
                a.channel_id == b.channel_id
                    && a.session_id == b.session_id
                    && a.occurrence_id == b.occurrence_id
                    && a.media_id == b.media_id
            }
            (
                DomainContext::Personal { ticket: a, .. },
                DomainContext::Personal { ticket: b, .. },
            ) => {
                a.ticket.channel_id == b.ticket.channel_id
                    && a.ticket.session_id == b.ticket.session_id
                    && a.ticket.occurrence_id == b.ticket.occurrence_id
                    && a.ticket.media_id == b.ticket.media_id
                    && a.viewing_binding == b.viewing_binding
            }
            _ => false,
        };
        if !same_item {
            return Err(DomainHookError::Superseded);
        }
        let row = self
            .validate_domain_on(
                tx,
                corpus,
                request.device_id,
                &request.expected,
                &mode,
                false,
            )
            .await?;
        if original.issued.as_ref() != Some(&fact(&row)?)
            || row.delivery_revision
                != ledger::signed(context_revision(&request.expected))?
            || row.local_engine_generation.is_some()
            || row.event_sequence.is_some()
        {
            return Err(DomainHookError::Superseded);
        }
        ledger::suspend_viewing_on(tx, owner, row.viewing_id).await?;
        if let Some(channel) = channel_id(&request.expected) {
            self.park_channel_on(tx, owner, channel, ParkReason::NoDispatch)
                .await?;
        }
        let payload = self
            .capture_token_on(
                tx,
                owner,
                TokenKind::OpenItem,
                request.device_id,
                row.viewing_id,
                channel_id(&request.expected),
            )
            .await?;
        let continuation = self
            .create_token_on(tx, owner, request.command_id, &payload)
            .await?;
        let receipt = DomainReceipt {
            command_id: request.command_id,
            outcome: DomainOutcome::Retained,
            observation_command_id: None,
            continuation: Some(continuation),
            issued: None,
        };
        ledger::store_receipt_on(
            tx,
            corpus,
            request.command_id,
            input,
            &receipt,
        )
        .await?;
        Ok(DomainHookResult::Applied {
            receipt,
            prepared: None,
        })
    }

    /// Original receiver proof is admitted by Services. This hook retires only
    /// its exact unused channel delivery and retains the actual current item.
    pub(crate) async fn retain_no_dispatch_channel_in_transaction(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        request: &RetainNoDispatchChannelRequest,
        negotiation: ChannelNegotiation,
    ) -> DomainResult<DomainHookResult> {
        let channel = channel_id(&request.expected)
            .ok_or(DomainHookError::Unsupported)?;
        if request.command_id.is_nil()
            || request.origin.command_id().is_nil()
            || request.command_id == request.origin.command_id()
            || request.device_id.is_nil()
            || request.origin.device_id() != request.device_id
            || request
                .origin
                .continuation()
                .is_some_and(|c| c.token_id.is_nil())
        {
            return Err(DomainHookError::InvalidRequest);
        }
        match &request.dispatch_evidence {
            ChannelIssueDispatchEvidence::NoDispatchProven { proof }
                if !proof.operation_id.is_nil()
                    && !proof.execution_id.is_nil()
                    && !proof.receiver_incarnation.is_nil() => {}
            ChannelIssueDispatchEvidence::EffectUnknown => {
                return Err(DomainHookError::Unsupported);
            }
            _ => return Err(DomainHookError::InvalidRequest),
        }
        let owner = corpus.account_id();
        let tokens = request
            .origin
            .continuation()
            .into_iter()
            .collect::<Vec<_>>();
        let mode = self
            .lock_connected_sources_in_transaction(
                tx,
                corpus,
                &[channel],
                &tokens,
            )
            .await?;
        let input = json!({"playback_domain":{"retain_no_dispatch_channel":request,"negotiation":negotiation}});
        if let Some(receipt) =
            ledger::receipt_on(tx, owner, request.command_id, &input).await?
        {
            return Ok(DomainHookResult::Replayed { receipt });
        }
        let original: DomainReceipt = ledger::receipt_on(
            tx,
            owner,
            request.origin.command_id(),
            &request.origin.input(negotiation),
        )
        .await?
        .ok_or(DomainHookError::Superseded)?;
        if original.command_id != request.origin.command_id()
            || original.outcome != DomainOutcome::Prepared
            || original.observation_command_id.is_some()
            || original.continuation.is_some()
        {
            return Err(DomainHookError::Superseded);
        }
        self.validate_channel_issue_receipt_on(tx, owner, request)
            .await?;
        let row = self
            .validate_domain_on(
                tx,
                corpus,
                request.device_id,
                &request.expected,
                &mode,
                false,
            )
            .await?;
        if original.issued.as_ref() != Some(&fact(&row)?)
            || row.delivery_revision
                != ledger::signed(context_revision(&request.expected))?
            || row.local_engine_generation.is_some()
            || row.event_sequence.is_some()
        {
            return Err(DomainHookError::Superseded);
        }
        // Keep lifetime history even when this issuance redelivered a previously
        // observed viewing. Only the now-proven unused delivery is revoked.
        ledger::suspend_viewing_on(tx, owner, row.viewing_id).await?;
        self.park_channel_on(tx, owner, channel, ParkReason::NoDispatch)
            .await?;
        let payload = self
            .capture_token_on(
                tx,
                owner,
                TokenKind::OpenItem,
                request.device_id,
                row.viewing_id,
                Some(channel),
            )
            .await?;
        let continuation = self
            .create_token_on(tx, owner, request.command_id, &payload)
            .await?;
        let receipt = DomainReceipt {
            command_id: request.command_id,
            outcome: DomainOutcome::Retained,
            observation_command_id: None,
            continuation: Some(continuation),
            issued: None,
        };
        ledger::store_receipt_on(
            tx,
            corpus,
            request.command_id,
            input,
            &receipt,
        )
        .await?;
        Ok(DomainHookResult::Applied {
            receipt,
            prepared: None,
        })
    }

    /// Join the original canonical raw acknowledgement, without replaying its
    /// reducer or disclosing its historical playback payload to a client.
    async fn validate_channel_issue_receipt_on(
        &self,
        tx: &mut Tx<'_>,
        owner: Uuid,
        request: &RetainNoDispatchChannelRequest,
    ) -> DomainResult<()> {
        let saved: Option<(Value, Value)> = sqlx::query!(
            "SELECT request,response FROM channel_receipts WHERE owner_id=$1 AND command_id=$2",
            owner,
            request.origin.command_id(),
        )
        .fetch_optional(&mut **tx)
        .await?
        .map(|r| (r.request, r.response));
        let (saved_input, response) =
            saved.ok_or(DomainHookError::Superseded)?;
        let (
            raw,
            envelope,
            ticket,
            mode_revision,
            session_revision,
            session_id,
            channel,
        ) = match &request.expected {
            DomainContext::Finite {
                ticket,
                mode_revision,
                session_revision,
                ..
            } => {
                let raw = saved_input
                    .get("command")
                    .ok_or(DomainHookError::Superseded)?;
                (
                    raw,
                    json!({"command":raw}),
                    serde_json::to_value(ticket)?,
                    *mode_revision,
                    *session_revision,
                    ticket.session_id,
                    ticket.channel_id,
                )
            }
            DomainContext::Personal {
                ticket,
                mode_revision,
                session_revision,
                ..
            } => {
                let raw = saved_input
                    .get("personal_command")
                    .ok_or(DomainHookError::Superseded)?;
                if response["receipt"]["command_id"]
                    != json!(request.origin.command_id())
                    || response["receipt"]["mode_revision"]
                        != json!(mode_revision)
                    || response["receipt"]["session_revision"]
                        != json!(session_revision)
                    || response["receipt"]["replayed"] != false
                    || response["receipt"]["directive_current"] != true
                {
                    return Err(DomainHookError::Superseded);
                }
                (
                    raw,
                    json!({"personal_command":raw}),
                    serde_json::to_value(ticket)?,
                    *mode_revision,
                    *session_revision,
                    ticket.ticket.session_id,
                    ticket.ticket.channel_id,
                )
            }
            DomainContext::Ordinary { .. } => {
                return Err(DomainHookError::Unsupported);
            }
        };
        let expected_command = match &request.origin {
            ChannelIssuanceOrigin::Start { request: original } => {
                let target = match original.target {
                    StartChannelTarget::Finite { channel_id }
                        if matches!(
                            request.expected,
                            DomainContext::Finite { .. }
                        ) =>
                    {
                        channel_id
                    }
                    StartChannelTarget::Personal { channel_id }
                        if matches!(
                            request.expected,
                            DomainContext::Personal { .. }
                        ) =>
                    {
                        channel_id
                    }
                    _ => return Err(DomainHookError::Superseded),
                };
                if target != channel
                    || raw["expected_mode_revision"]
                        != json!(original.expected_mode_revision)
                    || raw["expected_session_revision"]
                        != json!(original.expected_session_revision)
                    || raw["expected_definition_revision"]
                        != json!(original.expected_definition_revision)
                {
                    return Err(DomainHookError::Superseded);
                }
                json!({"kind":"start","channel_id":channel})
            }
            ChannelIssuanceOrigin::Resume { .. } => {
                json!({"kind":"resume","channel_id":channel})
            }
        };
        if saved_input != envelope
            || raw["command_id"] != json!(request.origin.command_id())
            || raw["device_id"] != json!(request.device_id)
            || raw["command"] != expected_command
            || response["directive"] != ticket
            || response["mode"]["revision"] != json!(mode_revision)
            || response["mode"]["active_channel_id"] != json!(channel)
            || response["mode"]["device_id"] != json!(request.device_id)
            || response["session"]["id"] != json!(session_id)
            || response["session"]["revision"] != json!(session_revision)
        {
            return Err(DomainHookError::Superseded);
        }
        Ok(())
    }

    /// Services invokes this before real Close/Start can change retained fences.
    /// The only domain effect is exact token consumption plus a factual receipt.
    pub(crate) async fn supersede_channel_return_in_transaction(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        request: &SupersedeChannelReturnRequest,
        negotiation: ChannelNegotiation,
    ) -> DomainResult<DomainHookResult> {
        if request.command_id.is_nil()
            || request.device_id.is_nil()
            || request.continuation.token_id.is_nil()
            || request.expected_mode_revision > i64::MAX as u64
        {
            return Err(DomainHookError::InvalidRequest);
        }
        let owner = corpus.account_id();
        let mode = self
            .lock_connected_sources_in_transaction(
                tx,
                corpus,
                &[],
                &[request.continuation],
            )
            .await?;
        let input = json!({"playback_domain":{"supersede_channel_return":request,"negotiation":negotiation}});
        if let Some(receipt) =
            ledger::receipt_on(tx, owner, request.command_id, &input).await?
        {
            return Ok(DomainHookResult::Replayed { receipt });
        }
        let (payload, consumed) = self
            .saved_token_on(tx, owner, request.continuation, true)
            .await?;
        if consumed {
            return Err(DomainHookError::Consumed);
        }
        if payload.channel.is_none() {
            return Err(DomainHookError::Unsupported);
        }
        if mode.revision != request.expected_mode_revision {
            return Err(DomainHookError::Superseded);
        }
        self.validate_token_on(tx, corpus, &payload, request.device_id)
            .await?;
        self.consume_token_on(
            tx,
            owner,
            request.continuation,
            request.command_id,
        )
        .await?;
        let receipt = DomainReceipt {
            command_id: request.command_id,
            outcome: DomainOutcome::ReturnSuperseded,
            observation_command_id: None,
            continuation: None,
            issued: None,
        };
        ledger::store_receipt_on(
            tx,
            corpus,
            request.command_id,
            input,
            &receipt,
        )
        .await?;
        Ok(DomainHookResult::Applied {
            receipt,
            prepared: None,
        })
    }
}

impl PostgresChannelRepository {
    /// Join immutable issuance ancestry, never replay a reducer or require the
    /// legitimately advanced source to remain current. Caller holds all sources.
    async fn validate_playback_issue_receipt_on(
        &self,
        tx: &mut Tx<'_>,
        owner: Uuid,
        request: &RetainNoDispatchPlaybackRequest,
        row: &ViewingRow,
    ) -> DomainResult<()> {
        let (
            raw_input,
            ticket,
            mode_revision,
            session_revision,
            session_id,
            channel,
            personal,
        ) = match (&request.origin, &request.expected) {
            (
                PlaybackIssuanceOrigin::OrdinaryResume { request: origin },
                DomainContext::Ordinary { .. },
            ) => {
                let (payload, consumed) = self
                    .saved_token_on(tx, owner, origin.continuation, true)
                    .await?;
                let consumed_by: Option<Uuid> = sqlx::query_scalar!("SELECT consumed_command_id FROM playback_continuations WHERE owner_id=$1 AND token_id=$2",
                        owner, origin.continuation.token_id).fetch_one(&mut **tx).await?;
                let original = payload
                    .viewings
                    .iter()
                    .find(|(id, _)| *id == payload.original_viewing);
                if !consumed
                    || consumed_by != Some(origin.command_id)
                    || payload.kind != TokenKind::OpenItem
                    || payload.channel.is_some()
                    || payload.eligible_device != request.device_id
                    || payload.original_viewing != row.viewing_id
                    || original.is_none_or(|(_, value)| {
                        value["media_id"] != row.media_id
                            || value["canonical_media_key"]
                                != json!(row.canonical_media_key)
                            || value["progress_policy"] != "ordinary"
                            || value["playback_closed"] != false
                    })
                {
                    return Err(DomainHookError::Superseded);
                }
                return Ok(());
            }
            (
                PlaybackIssuanceOrigin::FiniteNext {
                    expected: DomainContext::Finite { ticket: old, .. },
                    request: origin,
                },
                DomainContext::Finite {
                    ticket,
                    mode_revision,
                    session_revision,
                    ..
                },
            ) => {
                if !matches!(&origin.command, ChannelCommand::Advance { ticket, reason: ChannelAdvanceReason::UserSkip, .. } if ticket == old)
                    || old.channel_id != ticket.channel_id
                    || old.session_id != ticket.session_id
                {
                    return Err(DomainHookError::Superseded);
                }
                (
                    json!({"command":origin}),
                    serde_json::to_value(ticket)?,
                    *mode_revision,
                    *session_revision,
                    ticket.session_id,
                    ticket.channel_id,
                    false,
                )
            }
            (
                PlaybackIssuanceOrigin::PersonalSkip {
                    expected: DomainContext::Personal { ticket: old, .. },
                    request: origin,
                },
                DomainContext::Personal {
                    ticket,
                    mode_revision,
                    session_revision,
                    ..
                },
            ) => {
                if !matches!(&origin.command, PersonalChannelCommand::SkipTurn { ticket, .. } if ticket == old)
                    || old.ticket.channel_id != ticket.ticket.channel_id
                    || old.ticket.session_id != ticket.ticket.session_id
                {
                    return Err(DomainHookError::Superseded);
                }
                (
                    json!({"personal_command":origin}),
                    serde_json::to_value(ticket)?,
                    *mode_revision,
                    *session_revision,
                    ticket.ticket.session_id,
                    ticket.ticket.channel_id,
                    true,
                )
            }
            _ => return Err(DomainHookError::Unsupported),
        };
        let saved: Option<(Value, Value)> = sqlx::query!("SELECT request,response FROM channel_receipts WHERE owner_id=$1 AND command_id=$2",
            owner, request.origin.command_id()).fetch_optional(&mut **tx).await?
            .map(|r| (r.request, r.response));
        let (saved_input, response) =
            saved.ok_or(DomainHookError::Superseded)?;
        if saved_input != raw_input
            || response["directive"] != ticket
            || response["mode"]["revision"] != json!(mode_revision)
            || response["mode"]["active_channel_id"] != json!(channel)
            || response["mode"]["device_id"] != json!(request.device_id)
            || response["session"]["id"] != json!(session_id)
            || response["session"]["revision"] != json!(session_revision)
            || (personal
                && (response["receipt"]["command_id"]
                    != json!(request.origin.command_id())
                    || response["receipt"]["mode_revision"]
                        != json!(mode_revision)
                    || response["receipt"]["session_revision"]
                        != json!(session_revision)
                    || response["receipt"]["replayed"] != false
                    || response["receipt"]["directive_current"] != true))
        {
            return Err(DomainHookError::Superseded);
        }
        Ok(())
    }

    /// Services seals the original Full receiver's positive BeforeEffect proof.
    /// Retire only the exact newly issued delivery, preserving lifetime history,
    /// committed advancement and consumed input holds. No Start/Transfer recast.
    pub(crate) async fn retain_no_dispatch_playback_in_transaction(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        request: &RetainNoDispatchPlaybackRequest,
        negotiation: ChannelNegotiation,
    ) -> DomainResult<DomainHookResult> {
        if request.command_id.is_nil()
            || request.origin.command_id().is_nil()
            || request.command_id == request.origin.command_id()
            || request.device_id.is_nil()
            || request.device_id != request.origin.device_id()
            || request
                .origin
                .continuation()
                .is_some_and(|r| r.token_id.is_nil())
        {
            return Err(DomainHookError::InvalidRequest);
        }
        match &request.dispatch_evidence {
            ChannelIssueDispatchEvidence::NoDispatchProven { proof }
                if !proof.operation_id.is_nil()
                    && !proof.execution_id.is_nil()
                    && !proof.receiver_incarnation.is_nil() => {}
            ChannelIssueDispatchEvidence::EffectUnknown => {
                return Err(DomainHookError::Unsupported);
            }
            _ => return Err(DomainHookError::InvalidRequest),
        }
        let owner = corpus.account_id();
        let mut ids = channel_id(&request.expected)
            .into_iter()
            .collect::<Vec<_>>();
        ids.extend(request.origin.source_context().and_then(channel_id));
        let tokens = request
            .origin
            .continuation()
            .into_iter()
            .collect::<Vec<_>>();
        let mode = self
            .lock_connected_sources_in_transaction(tx, corpus, &ids, &tokens)
            .await?;
        let input = json!({"playback_domain":{"retain_no_dispatch_playback":request,"negotiation":negotiation}});
        if let Some(receipt) =
            ledger::receipt_on(tx, owner, request.command_id, &input).await?
        {
            return Ok(DomainHookResult::Replayed { receipt });
        }
        let original: DomainReceipt = ledger::receipt_on(
            tx,
            owner,
            request.origin.command_id(),
            &request.origin.input(negotiation),
        )
        .await?
        .ok_or(DomainHookError::Superseded)?;
        if original.command_id != request.origin.command_id()
            || original.outcome != DomainOutcome::Prepared
            || original.observation_command_id
                != request.origin.observation_command_id()
            || original.continuation.is_some()
        {
            return Err(DomainHookError::Superseded);
        }
        let row = self
            .validate_domain_on(
                tx,
                corpus,
                request.device_id,
                &request.expected,
                &mode,
                false,
            )
            .await?;
        self.validate_playback_issue_receipt_on(tx, owner, request, &row)
            .await?;
        if original.issued.as_ref() != Some(&fact(&row)?)
            || row.delivery_revision
                != ledger::signed(context_revision(&request.expected))?
            || row.local_engine_generation.is_some()
            || row.event_sequence.is_some()
        {
            return Err(DomainHookError::Superseded);
        }
        ledger::suspend_viewing_on(tx, owner, row.viewing_id).await?;
        if let Some(channel) = channel_id(&request.expected) {
            self.park_channel_on(tx, owner, channel, ParkReason::NoDispatch)
                .await?;
        }
        let payload = self
            .capture_token_on(
                tx,
                owner,
                TokenKind::OpenItem,
                request.device_id,
                row.viewing_id,
                channel_id(&request.expected),
            )
            .await?;
        let continuation = self
            .create_token_on(tx, owner, request.command_id, &payload)
            .await?;
        let receipt = DomainReceipt {
            command_id: request.command_id,
            outcome: DomainOutcome::Retained,
            observation_command_id: None,
            continuation: Some(continuation),
            issued: None,
        };
        ledger::store_receipt_on(
            tx,
            corpus,
            request.command_id,
            input,
            &receipt,
        )
        .await?;
        Ok(DomainHookResult::Applied {
            receipt,
            prepared: None,
        })
    }
}
