//! Ordinary start uses the existing watch writer and normal resume policy.
use super::*;
use crate::{
    database::repositories::watch_status::{
        PostgresWatchStatusRepository, ledger,
    },
    domain::{content_access::AuthorizedCorpus, watch::*},
};
use ferrex_model::MediaID;
use serde::Deserialize;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OrdinaryStartPhase {
    pub device_id: Uuid,
    pub request: BeginOrdinaryViewingRequest,
}
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OrdinaryStartFact {
    command_id: Uuid,
    binding: OrdinaryViewingBinding,
    initial_viewing_revision: u64,
}
impl sealed::Request for OrdinaryStartPhase {}
impl PhaseRequest for OrdinaryStartPhase {
    type Fact = OrdinaryStartFact;
    const PHASE: Phase = Phase::Start;
    fn command_id(&self) -> Uuid {
        self.request.command_id
    }
}
impl sealed::Fact for OrdinaryStartFact {}
impl PhaseFact for OrdinaryStartFact {
    fn command_id(&self) -> Option<Uuid> {
        Some(self.command_id)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OrdinaryClosePhase {
    pub device_id: Uuid,
    pub request: OrdinaryViewingObservationRequest,
}
impl sealed::Request for OrdinaryClosePhase {}
impl PhaseRequest for OrdinaryClosePhase {
    type Fact = OrdinaryViewingReceipt;
    const PHASE: Phase = Phase::Finish;
    fn command_id(&self) -> Uuid {
        self.request.command_id
    }
}

async fn resume_hint(
    tx: &mut Tx<'_>,
    corpus: &AuthorizedCorpus,
    request: &BeginOrdinaryViewingRequest,
) -> Result<u64> {
    if request.intent == OrdinaryViewingStartIntent::ReplayFromBeginning {
        return Ok(0);
    }
    let sample: Option<(f32, f32, bool, bool)> = match request.media_id {
        MediaID::Movie(id) => sqlx::query!(
            "SELECT w.ending_file_id IS NOT NULL AS \"mapped!\",w.position::real AS \"position!\",w.duration::real AS \"duration!\",false AS \"completed!\" FROM user_resume_movies w JOIN movie_references m ON m.id=$2 WHERE w.user_id=$1 AND w.media_type=$3 AND ferrex.watch_source_current(w.ending_file_id,w.ending_source_revision) AND (w.ending_file_id IS NULL OR w.ending_file_id=m.file_id) AND (w.media_uuid=m.id OR EXISTS(SELECT 1 FROM media_files f WHERE f.id=w.media_uuid AND f.media_id=m.id AND f.media_type='movie' AND f.library_id=m.library_id)) ORDER BY w.last_watched DESC LIMIT 1",
            corpus.account_id(), id.0, ferrex_model::VideoMediaType::Movie as i16,
        ).fetch_optional(&mut **tx).await?.map(|r| (r.position, r.duration, r.completed, r.mapped)),
        MediaID::Episode(id) => sqlx::query!(
            "SELECT w.ending_file_id IS NOT NULL AS \"mapped!\",w.position::real AS \"position!\",w.duration::real AS \"duration!\",w.is_completed AS \"completed!\" FROM ferrex.episode_resume_history w WHERE w.user_id=$1 AND w.episode_id=$2 AND ferrex.watch_source_current(w.ending_file_id,w.ending_source_revision) AND (w.ending_file_id IS NULL OR w.ending_file_id=w.file_id)",
            corpus.account_id(), id.0,
        ).fetch_optional(&mut **tx).await?.map(|r| (r.position, r.duration, r.completed, r.mapped)),
        _ => return Err(CompanionError::Conflict("unsupported_context")),
    };
    let Some((position, duration, completed, mapped)) = sample else {
        return Ok(0);
    };
    if completed
        || !position.is_finite()
        || !duration.is_finite()
        || !PostgresWatchStatusRepository::is_resume_eligible(
            &WatchResumePolicy::from_env(),
            position,
            duration,
            mapped,
        )
    {
        return Ok(0);
    }
    let millis = f64::from(position) * 1000.0;
    if !(0.0..=(i64::MAX as f64)).contains(&millis) {
        return Err(CompanionError::Conflict("resume_state_unavailable"));
    }
    Ok(millis.round() as u64)
}

impl PostgresCompanionRepository {
    /// Join a positive original execution witness to the actual sealed Begin
    /// fact. Boundary and ordinary callers never infer issuance from readback.
    pub(crate) async fn connected_ordinary_cancellation_request(
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        device: Uuid,
        id: Uuid,
        prepared: &PreparedPlayback,
        command_id: Uuid,
    ) -> Result<CancelUnobservedOrdinaryViewingRequest> {
        let (phase, fact) = Self::load_connected_phase::<OrdinaryStartPhase>(
            tx,
            corpus.account_id(),
            id,
        )
        .await?;
        let fact = fact.ok_or(CompanionError::Conflict(
            "domain_phase_evidence_unavailable",
        ))?;
        let PreparedPlayback::Ordinary {
            binding,
            initial_viewing_revision,
            ..
        } = prepared
        else {
            return Err(CompanionError::Conflict("unsupported_context"));
        };
        if phase.device_id != device
            || phase.request.command_id != fact.command_id
            || fact.binding != *binding
            || fact.initial_viewing_revision != *initial_viewing_revision
        {
            return Err(CompanionError::Conflict("domain_phase_fact_changed"));
        }
        Ok(CancelUnobservedOrdinaryViewingRequest {
            command_id,
            start_command_id: phase.request.command_id,
            device_id: device,
            binding: fact.binding,
            initial_viewing_revision: fact.initial_viewing_revision,
            dispatch_evidence: OrdinaryStartDispatchEvidence::NoDispatchProven,
        })
    }
    /// Called only after original-receiver/execution BeforeEffect admission.
    /// The private Start fact also covers a lost authorization response.
    pub(crate) async fn cancel_connected_ordinary_start(
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        device: Uuid,
        operation: &mut crate::domain::companion::connected::ConnectedOperation,
        report: &ReportFailure,
    ) -> Result<()> {
        if report.kind != FailureKind::BeforeEffect {
            return Err(CompanionError::Conflict(
                "watch_no_dispatch_proof_required",
            ));
        }
        let id = operation.receipt().operation_id;
        let (phase, fact) = Self::load_connected_phase::<OrdinaryStartPhase>(
            tx,
            corpus.account_id(),
            id,
        )
        .await?;
        let fact = fact.ok_or(CompanionError::Conflict(
            "domain_phase_evidence_unavailable",
        ))?;
        let Some(PreparedPlayback::Ordinary {
            binding,
            initial_viewing_revision,
            ..
        }) = operation.prepared_start()
        else {
            return Err(CompanionError::Conflict("unsupported_context"));
        };
        if phase.device_id != device
            || phase.request.command_id != fact.command_id
            || &fact.binding != binding
            || fact.initial_viewing_revision != *initial_viewing_revision
        {
            return Err(CompanionError::Conflict("domain_phase_fact_changed"));
        }
        let request = operation
            .start_cancellation()
            .map(|saved| saved.request.clone())
            .unwrap_or_else(|| CancelUnobservedOrdinaryViewingRequest {
                command_id: Uuid::now_v7(),
                start_command_id: phase.request.command_id,
                device_id: device,
                binding: fact.binding,
                initial_viewing_revision: fact.initial_viewing_revision,
                dispatch_evidence:
                    OrdinaryStartDispatchEvidence::NoDispatchProven,
            });
        operation
            .capture_start_cancellation(report.execution_id, request.clone())
            .map_err(admission)?;
        if operation
            .start_cancellation()
            .is_some_and(|saved| saved.receipt.is_some())
        {
            return Ok(());
        }
        // Capture the exact typed attempt on the supplied connection before the
        // domain call. The only event is published with the completed fact by
        // the outer caller; any later failure rolls this capture back too.
        sqlx::query!("UPDATE companion_connected_operations SET document=$3,execution=$4 WHERE owner_id=$1 AND id=$2",
            corpus.account_id(), id, serde_json::to_value(&operation)?, super::super::commands::execution_name(operation.receipt().execution))
            .execute(&mut **tx).await?;
        let receipt = ledger::cancel_unobserved_ordinary_in_transaction(
            tx, corpus, &request,
        )
        .await
        .map_err(super::super::commands::domain_error)?;
        operation
            .complete_start_cancellation(receipt)
            .map_err(admission)
    }

    pub(crate) async fn apply_connected_ordinary_close(
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        operation: Uuid,
        phase: &OrdinaryClosePhase,
    ) -> Result<()> {
        if phase.request.terminal != OrdinaryViewingTerminal::Stop {
            return Err(CompanionError::Conflict("observation_mismatch"));
        }
        if Self::capture_connected_phase(
            tx,
            corpus.account_id(),
            operation,
            phase,
        )
        .await?
        .is_some()
        {
            return Err(CompanionError::Conflict(
                "domain_phase_reconcile_required",
            ));
        }
        // Normal reporter first and this operation first use the exact same
        // request/receipt. No equal-sequence new-ID Stop is manufactured.
        let fact = ledger::observe_ordinary_viewing_in_transaction(
            tx,
            corpus,
            phase.device_id,
            phase.request.binding.viewing_id,
            &phase.request,
        )
        .await
        .map_err(super::super::commands::domain_error)?;
        Self::complete_connected_phase(
            tx,
            corpus.account_id(),
            operation,
            phase,
            &fact,
        )
        .await
    }

    /// Only a first committed issuance can produce PreparedPlayback. A captured
    /// first fact or an older watch receipt never becomes another load permit.
    pub(crate) async fn apply_connected_ordinary_start(
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        operation: Uuid,
        phase: &OrdinaryStartPhase,
    ) -> Result<Option<PreparedPlayback>> {
        Self::apply_connected_ordinary_start_with_origin(
            tx, corpus, operation, phase, None,
        )
        .await
    }
    pub(crate) async fn apply_connected_ordinary_start_with_origin(
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        operation: Uuid,
        phase: &OrdinaryStartPhase,
        origin: Option<Uuid>,
    ) -> Result<Option<PreparedPlayback>> {
        if Self::capture_connected_phase_with_origin(
            tx,
            corpus.account_id(),
            operation,
            phase,
            origin,
        )
        .await?
        .is_some()
        {
            return Ok(None);
        }
        let historical: bool = sqlx::query_scalar!("SELECT EXISTS(SELECT 1 FROM watch_command_receipts WHERE owner_id=$1 AND command_id=$2) AS \"exists!\"",
            corpus.account_id(), phase.request.command_id).fetch_one(&mut **tx).await?;
        if historical {
            return Err(CompanionError::Conflict(
                "domain_phase_reconcile_required",
            ));
        }
        let binding = ledger::begin_ordinary_viewing_in_transaction(
            tx,
            corpus,
            phase.device_id,
            &phase.request,
        )
        .await
        .map_err(super::super::commands::domain_error)?;
        let row =
            ledger::viewing_on(tx, corpus.account_id(), binding.viewing_id)
                .await
                .map_err(super::super::commands::domain_error)?;
        let initial_viewing_revision = u64::try_from(row.revision)
            .map_err(|_| CompanionError::Conflict("context_changed"))?;
        let resume_position_ms =
            resume_hint(tx, corpus, &phase.request).await?;
        let fact = OrdinaryStartFact {
            command_id: phase.request.command_id,
            binding: binding.clone(),
            initial_viewing_revision,
        };
        Self::complete_connected_phase(
            tx,
            corpus.account_id(),
            operation,
            phase,
            &fact,
        )
        .await?;
        Ok(Some(PreparedPlayback::Ordinary {
            binding,
            initial_viewing_revision,
            resume_position_ms,
        }))
    }
}
