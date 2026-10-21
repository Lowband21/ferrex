//! Continuation phase bridge against frozen domain aa1191db/053. All requests
//! and results below remain domain-owned server-only types.
use super::*;
use crate::api::types::channels::{
    ChannelCommandRequest, ChannelNegotiation, PersonalChannelCommandRequest,
};
use crate::database::repositories::channels::{
    PostgresChannelRepository,
    continuation::{
        ChannelIssuanceOrigin, DomainContext, DomainHookError,
        DomainHookResult, DomainReceipt, FinishRequest, PlaybackIssuanceOrigin,
        PreparedDomainPlayback, ResumeRequest, RetainNoDispatchChannelRequest,
        RetainNoDispatchPlaybackRequest, RetainNoDispatchTransferRequest,
        ReturnTransferRequest, StartChannelRequest,
        SupersedeChannelReturnRequest, SuspendRequest, TransferRequest,
    },
};
use crate::domain::content_access::AuthorizedCorpus;
use serde::Deserialize;

impl sealed::Fact for DomainReceipt {}
impl PhaseFact for DomainReceipt {
    fn command_id(&self) -> Option<Uuid> {
        Some(self.command_id)
    }
    fn output_token_id(&self) -> Option<Uuid> {
        self.continuation.map(|c| c.token_id)
    }
}

#[async_trait::async_trait]
pub(crate) trait ContinuationPhase:
    Serialize + DeserializeOwned + Clone + Send + Sync
{
    const PHASE: Phase;
    fn command_id(&self) -> Uuid;
    fn input_token_id(&self) -> Option<Uuid>;
    async fn invoke(
        &self,
        repository: &PostgresChannelRepository,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        negotiation: ChannelNegotiation,
    ) -> std::result::Result<DomainHookResult, DomainHookError>;
}

/// Negotiation is part of the exact server-owned phase, including pending
/// capture and completed replay. It is never supplied as opaque client JSON.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NegotiatedPhase<R> {
    pub request: R,
    pub negotiation: ChannelNegotiation,
}

/// Exact canonical request and post-checkpoint source context in the free
/// Finish slot. The raw channel and domain namespaces share this command ID.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum ChannelNextPhase {
    Finite {
        expected: DomainContext,
        request: ChannelCommandRequest,
    },
    Personal {
        expected: DomainContext,
        request: PersonalChannelCommandRequest,
    },
}
#[async_trait::async_trait]
impl ContinuationPhase for ChannelNextPhase {
    const PHASE: Phase = Phase::Finish;
    fn command_id(&self) -> Uuid {
        match self {
            Self::Finite { request, .. } => request.command_id,
            Self::Personal { request, .. } => request.command_id,
        }
    }
    fn input_token_id(&self) -> Option<Uuid> {
        None
    }
    async fn invoke(
        &self,
        repository: &PostgresChannelRepository,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        negotiation: ChannelNegotiation,
    ) -> std::result::Result<DomainHookResult, DomainHookError> {
        match self {
            Self::Finite { expected, request } => {
                repository
                    .next_finite_item_in_transaction(
                        tx,
                        corpus,
                        expected,
                        request,
                        negotiation,
                    )
                    .await
            }
            Self::Personal { expected, request } => {
                repository
                    .skip_personal_turn_in_transaction(
                        tx,
                        corpus,
                        expected,
                        request,
                        negotiation,
                    )
                    .await
            }
        }
    }
}

impl<R: ContinuationPhase> sealed::Request for NegotiatedPhase<R> {}
impl<R: ContinuationPhase> PhaseRequest for NegotiatedPhase<R> {
    type Fact = DomainReceipt;
    const PHASE: Phase = R::PHASE;
    fn command_id(&self) -> Uuid {
        self.request.command_id()
    }
    fn input_token_id(&self) -> Option<Uuid> {
        self.request.input_token_id()
    }
}
macro_rules! continuation_phase {
    ($request:ty, $phase:ident, $method:ident, $token:expr) => {
        #[async_trait::async_trait]
        impl ContinuationPhase for $request {
            const PHASE: Phase = Phase::$phase;
            fn command_id(&self) -> Uuid {
                self.command_id
            }
            fn input_token_id(&self) -> Option<Uuid> {
                ($token)(self)
            }
            async fn invoke(
                &self,
                repository: &PostgresChannelRepository,
                tx: &mut Tx<'_>,
                corpus: &AuthorizedCorpus,
                negotiation: ChannelNegotiation,
            ) -> std::result::Result<DomainHookResult, DomainHookError> {
                repository.$method(tx, corpus, self, negotiation).await
            }
        }
    };
}
continuation_phase!(
    SupersedeChannelReturnRequest,
    Suspend,
    supersede_channel_return_in_transaction,
    |r: &SupersedeChannelReturnRequest| Some(r.continuation.token_id)
);
continuation_phase!(
    RetainNoDispatchChannelRequest,
    Suspend,
    retain_no_dispatch_channel_in_transaction,
    |r: &RetainNoDispatchChannelRequest| match &r.origin {
        ChannelIssuanceOrigin::Start { .. } => None,
        ChannelIssuanceOrigin::Resume { request } =>
            Some(request.continuation.token_id),
    }
);
continuation_phase!(
    RetainNoDispatchPlaybackRequest,
    Suspend,
    retain_no_dispatch_playback_in_transaction,
    |r: &RetainNoDispatchPlaybackRequest| match &r.origin {
        PlaybackIssuanceOrigin::OrdinaryResume { request } =>
            Some(request.continuation.token_id),
        _ => None,
    }
);
continuation_phase!(
    RetainNoDispatchTransferRequest,
    Suspend,
    retain_no_dispatch_transfer_in_transaction,
    |r: &RetainNoDispatchTransferRequest| r
        .origin
        .retained_continuation
        .map(|c| c.token_id)
);
continuation_phase!(
    StartChannelRequest,
    Start,
    start_channel_in_transaction,
    |_: &StartChannelRequest| None
);
continuation_phase!(
    FinishRequest,
    Finish,
    finish_and_retain_in_transaction,
    |_: &FinishRequest| None
);
continuation_phase!(
    SuspendRequest,
    Suspend,
    suspend_open_in_transaction,
    |_: &SuspendRequest| None
);
continuation_phase!(
    ResumeRequest,
    Resume,
    resume_continuation_in_transaction,
    |r: &ResumeRequest| Some(r.continuation.token_id)
);
continuation_phase!(
    TransferRequest,
    Transfer,
    transfer_open_in_transaction,
    |r: &TransferRequest| r.retained_continuation.map(|c| c.token_id)
);

continuation_phase!(
    ReturnTransferRequest,
    Transfer,
    return_transfer_in_transaction,
    |r: &ReturnTransferRequest| r.retained_continuation.map(|c| c.token_id)
);

/// Only this first Applied branch may be joined to a newly persisted one-shot
/// execution permit. Replayed has no prepared field to accidentally dispatch.
#[derive(Debug)]
pub(crate) enum PhaseOutcome {
    Applied {
        receipt: DomainReceipt,
        prepared: Option<PreparedPlayback>,
    },
    Replayed {
        receipt: DomainReceipt,
    },
}
pub(crate) fn domain_failure(error: DomainHookError) -> CompanionError {
    match error {
        DomainHookError::Superseded => {
            CompanionError::Conflict("domain_phase_superseded")
        }
        DomainHookError::Consumed => {
            CompanionError::Conflict("continuation_consumed")
        }
        DomainHookError::Unsupported => {
            CompanionError::Conflict("unsupported_context")
        }
        DomainHookError::InvalidRequest => {
            CompanionError::Invalid("invalid_domain_request")
        }
        DomainHookError::Domain(error) => {
            super::super::commands::domain_error(error)
        }
    }
}
fn prepared(value: PreparedDomainPlayback) -> PreparedPlayback {
    match value {
        PreparedDomainPlayback::Ordinary {
            binding,
            resume_position_ms,
            initial_viewing_revision,
        } => PreparedPlayback::Ordinary {
            binding,
            resume_position_ms,
            initial_viewing_revision,
        },
        PreparedDomainPlayback::Finite {
            ticket,
            mode_revision,
            session_revision,
            resume_position_ms,
            initial_viewing_revision,
        } => PreparedPlayback::FiniteChannel {
            ticket,
            mode_revision,
            session_revision,
            resume_position_ms,
            initial_viewing_revision,
        },
        PreparedDomainPlayback::Personal {
            ticket,
            mode_revision,
            session_revision,
            resume_position_ms,
            initial_viewing_revision,
        } => PreparedPlayback::PersonalChannel {
            ticket,
            mode_revision,
            session_revision,
            resume_position_ms,
            initial_viewing_revision,
        },
    }
}
impl PostgresCompanionRepository {
    /// The caller establishes current authority/pair/quiescence and supplies its
    /// same transaction. Neither capture nor hook nor first-fact storage commits.
    pub(crate) async fn apply_connected_domain_phase<R: ContinuationPhase>(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        operation: Uuid,
        request: &R,
        origin: Option<Uuid>,
        negotiation: ChannelNegotiation,
    ) -> Result<PhaseOutcome> {
        let owner = corpus.account_id();
        let captured = NegotiatedPhase {
            request: request.clone(),
            negotiation,
        };
        if let Some(receipt) = Self::capture_connected_phase_with_origin(
            tx, owner, operation, &captured, origin,
        )
        .await?
        {
            return Ok(PhaseOutcome::Replayed { receipt });
        }
        let repository = PostgresChannelRepository::new(self.pool.clone());
        match captured
            .request
            .invoke(&repository, tx, corpus, captured.negotiation)
            .await
            .map_err(domain_failure)?
        {
            DomainHookResult::Applied {
                receipt,
                prepared: output,
            } => {
                Self::complete_connected_phase(
                    tx, owner, operation, &captured, &receipt,
                )
                .await?;
                Ok(PhaseOutcome::Applied {
                    receipt,
                    prepared: output.map(prepared),
                })
            }
            DomainHookResult::Replayed { receipt } => {
                Self::complete_connected_phase(
                    tx, owner, operation, &captured, &receipt,
                )
                .await?;
                Ok(PhaseOutcome::Replayed { receipt })
            }
        }
    }
}

#[cfg(test)]
#[path = "connected_phase_tests.rs"]
mod tests;
