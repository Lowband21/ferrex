//! Server-only immutable phase requests and first factual results. No public
//! request accepts phase JSON, and a captured fact cannot produce a permit.
use super::*;
use crate::domain::watch::{
    BeginOrdinaryViewingRequest, OrdinaryViewingBinding,
    OrdinaryViewingObservationRequest, OrdinaryViewingReceipt,
};

#[path = "connected_domain.rs"]
mod domain;

mod sealed {
    pub trait Request {}
    pub trait Fact {}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    Observe,
    Finish,
    Suspend,
    Start,
    Resume,
    Transfer,
}
impl Phase {
    fn name(self) -> &'static str {
        match self {
            Self::Observe => "observe",
            Self::Finish => "finish",
            Self::Suspend => "suspend",
            Self::Start => "start",
            Self::Resume => "resume",
            Self::Transfer => "transfer",
        }
    }
}
pub(super) trait PhaseFact:
    sealed::Fact + Serialize + DeserializeOwned + PartialEq
{
    fn command_id(&self) -> Option<Uuid>;
    fn output_token_id(&self) -> Option<Uuid> {
        None
    }
}
pub(super) trait PhaseRequest:
    sealed::Request + Serialize + DeserializeOwned
{
    type Fact: PhaseFact;
    const PHASE: Phase;
    fn command_id(&self) -> Uuid;
    fn input_token_id(&self) -> Option<Uuid> {
        None
    }
}
impl sealed::Request for BeginOrdinaryViewingRequest {}
impl PhaseRequest for BeginOrdinaryViewingRequest {
    type Fact = OrdinaryViewingBinding;
    const PHASE: Phase = Phase::Start;
    fn command_id(&self) -> Uuid {
        self.command_id
    }
}
impl sealed::Fact for OrdinaryViewingBinding {}
impl PhaseFact for OrdinaryViewingBinding {
    fn command_id(&self) -> Option<Uuid> {
        None
    }
}
impl sealed::Request for OrdinaryViewingObservationRequest {}
impl PhaseRequest for OrdinaryViewingObservationRequest {
    type Fact = OrdinaryViewingReceipt;
    const PHASE: Phase = Phase::Observe;
    fn command_id(&self) -> Uuid {
        self.command_id
    }
}
impl sealed::Fact for OrdinaryViewingReceipt {}
impl PhaseFact for OrdinaryViewingReceipt {
    fn command_id(&self) -> Option<Uuid> {
        Some(self.command_id)
    }
}

fn envelope<R: PhaseRequest>(request: &R) -> Result<Value> {
    if request.command_id().is_nil()
        || request.input_token_id().is_some_and(|id| id.is_nil())
    {
        return Err(CompanionError::Invalid("invalid_domain_phase"));
    }
    Ok(
        serde_json::json!({"kind": R::PHASE.name(), "request": serde_json::to_value(request)?}),
    )
}
impl PostgresCompanionRepository {
    /// A first phase is explicitly captured; retry callers load the saved typed
    /// request rather than resolving a new viewing revision or reporter ID.
    pub(super) async fn capture_connected_phase<R: PhaseRequest>(
        tx: &mut Tx<'_>,
        owner: Uuid,
        operation: Uuid,
        request: &R,
    ) -> Result<Option<R::Fact>> {
        Self::capture_connected_phase_with_origin(
            tx, owner, operation, request, None,
        )
        .await
    }
    pub(super) async fn capture_connected_phase_with_origin<R: PhaseRequest>(
        tx: &mut Tx<'_>,
        owner: Uuid,
        operation: Uuid,
        request: &R,
        origin: Option<Uuid>,
    ) -> Result<Option<R::Fact>> {
        let exact = envelope(request)?;
        sqlx::query("INSERT INTO companion_connected_domain_attempts(owner_id,operation_id,phase,domain_command_id,request,input_token_id,origin_operation_id) VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT(owner_id,operation_id,phase) DO NOTHING")
            .bind(owner).bind(operation).bind(R::PHASE.name()).bind(request.command_id()).bind(&exact).bind(request.input_token_id()).bind(origin).execute(&mut **tx).await?;
        let row = sqlx::query("SELECT version,domain_command_id,request,input_token_id,origin_operation_id,first_fact FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND phase=$3 FOR UPDATE")
            .bind(owner).bind(operation).bind(R::PHASE.name()).fetch_one(&mut **tx).await?;
        if row.try_get::<i16, _>("version")? != 1
            || row.try_get::<Uuid, _>("domain_command_id")?
                != request.command_id()
            || row.try_get::<Value, _>("request")? != exact
            || row.try_get::<Option<Uuid>, _>("input_token_id")?
                != request.input_token_id()
            || row.try_get::<Option<Uuid>, _>("origin_operation_id")? != origin
        {
            return Err(CompanionError::Conflict("domain_phase_changed"));
        }
        row.try_get::<Option<Value>, _>("first_fact")?
            .map(serde_json::from_value)
            .transpose()
            .map_err(Into::into)
    }
    pub(super) async fn load_connected_phase<R: PhaseRequest>(
        tx: &mut Tx<'_>,
        owner: Uuid,
        operation: Uuid,
    ) -> Result<(R, Option<R::Fact>)> {
        let row = sqlx::query("SELECT version,domain_command_id,request,input_token_id,first_fact FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND phase=$3 FOR UPDATE")
            .bind(owner).bind(operation).bind(R::PHASE.name()).fetch_optional(&mut **tx).await?.ok_or(CompanionError::Conflict("domain_phase_evidence_unavailable"))?;
        let exact: Value = row.try_get("request")?;
        let request: R =
            serde_json::from_value(exact.get("request").cloned().ok_or(
                CompanionError::Conflict("domain_phase_evidence_unavailable"),
            )?)?;
        if row.try_get::<i16, _>("version")? != 1
            || row.try_get::<Uuid, _>("domain_command_id")?
                != request.command_id()
            || envelope(&request)? != exact
            || row.try_get::<Option<Uuid>, _>("input_token_id")?
                != request.input_token_id()
        {
            return Err(CompanionError::Conflict("domain_phase_changed"));
        }
        let fact = row
            .try_get::<Option<Value>, _>("first_fact")?
            .map(serde_json::from_value)
            .transpose()?;
        Ok((request, fact))
    }
    pub(super) async fn complete_connected_phase<R: PhaseRequest>(
        tx: &mut Tx<'_>,
        owner: Uuid,
        operation: Uuid,
        request: &R,
        fact: &R::Fact,
    ) -> Result<()> {
        if fact
            .command_id()
            .is_some_and(|id| id != request.command_id())
            || fact.output_token_id().is_some_and(|id| id.is_nil())
        {
            return Err(CompanionError::Conflict("domain_phase_fact_changed"));
        }
        let (captured, first) =
            Self::load_connected_phase::<R>(tx, owner, operation).await?;
        if envelope(&captured)? != envelope(request)? {
            return Err(CompanionError::Conflict("domain_phase_changed"));
        }
        if let Some(first) = first {
            return if first == *fact {
                Ok(())
            } else {
                Err(CompanionError::Conflict("domain_phase_fact_changed"))
            };
        }
        sqlx::query("UPDATE companion_connected_domain_attempts SET first_fact=$4,receipt_command_id=$5,output_token_id=$6 WHERE owner_id=$1 AND operation_id=$2 AND phase=$3 AND first_fact IS NULL")
            .bind(owner).bind(operation).bind(R::PHASE.name()).bind(serde_json::to_value(fact)?).bind(request.command_id()).bind(fact.output_token_id()).execute(&mut **tx).await?;
        Ok(())
    }
}
