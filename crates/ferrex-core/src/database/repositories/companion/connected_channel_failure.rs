//! Retire only a positively unused original channel issuance. An occupied
//! suspend slot preserves a private pending hold for explicit fresh recovery.
use super::*;
use crate::{
    database::repositories::channels::{
        PostgresChannelRepository,
        continuation::{
            ChannelIssuanceOrigin, ChannelIssueDispatchEvidence,
            ChannelNoDispatchProof, ContinuationRef, DomainContext,
            DomainOutcome, ResumeRequest, RetainNoDispatchChannelRequest,
            StartChannelRequest,
        },
    },
    domain::{
        companion::connected::ChannelNoDispatchHold,
        content_access::AuthorizedCorpus,
    },
};
use phases::{PhaseOutcome, domain::NegotiatedPhase, domain_failure};

pub(super) struct ChannelIssueFailure<'a> {
    pub operation: Uuid,
    pub incarnation: Uuid,
    pub device: Uuid,
    pub positive: &'a ReplacementTargetBeforeEffect,
    pub prepared: &'a PreparedPlayback,
    pub source: Option<&'a PlaybackContext>,
    pub saved: Option<&'a ChannelNoDispatchHold>,
}
fn channel(context: Option<&PlaybackContext>) -> Vec<Uuid> {
    match context {
        Some(PlaybackContext::FiniteChannel { ticket, .. }) => {
            vec![ticket.channel_id]
        }
        Some(PlaybackContext::PersonalChannel { ticket, .. }) => {
            vec![ticket.ticket.channel_id]
        }
        _ => vec![],
    }
}
fn expected(prepared: &PreparedPlayback) -> Result<DomainContext> {
    match prepared {
        PreparedPlayback::FiniteChannel {
            ticket,
            mode_revision,
            session_revision,
            initial_viewing_revision,
            ..
        } => Ok(DomainContext::Finite {
            ticket: ticket.clone(),
            mode_revision: *mode_revision,
            session_revision: *session_revision,
            viewing_revision: *initial_viewing_revision,
        }),
        PreparedPlayback::PersonalChannel {
            ticket,
            mode_revision,
            session_revision,
            initial_viewing_revision,
            ..
        } => Ok(DomainContext::Personal {
            ticket: ticket.clone(),
            mode_revision: *mode_revision,
            session_revision: *session_revision,
            viewing_revision: *initial_viewing_revision,
        }),
        _ => Err(CompanionError::Conflict("unsupported_context")),
    }
}
impl PostgresCompanionRepository {
    pub(super) async fn retain_connected_channel_issue(
        &self,
        tx: &mut Tx<'_>,
        corpus: &AuthorizedCorpus,
        issue: ChannelIssueFailure<'_>,
    ) -> Result<ChannelNoDispatchHold> {
        let owner = corpus.account_id();
        let phases: Vec<String> = sqlx::query_scalar("SELECT phase FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND phase IN ('start','resume') AND first_fact IS NOT NULL ORDER BY phase")
            .bind(owner).bind(issue.operation).fetch_all(&mut **tx).await?;
        let (origin, negotiation, fact) = match phases.as_slice() {
            [phase] if phase == "start" => {
                let (saved, fact) =
                    Self::load_connected_phase::<
                        NegotiatedPhase<StartChannelRequest>,
                    >(tx, owner, issue.operation)
                    .await?;
                (
                    ChannelIssuanceOrigin::Start {
                        request: saved.request,
                    },
                    saved.negotiation,
                    fact,
                )
            }
            [phase] if phase == "resume" => {
                let (saved, fact) = Self::load_connected_phase::<
                    NegotiatedPhase<ResumeRequest>,
                >(
                    tx, owner, issue.operation
                )
                .await?;
                (
                    ChannelIssuanceOrigin::Resume {
                        request: saved.request,
                    },
                    saved.negotiation,
                    fact,
                )
            }
            _ => {
                return Err(CompanionError::Conflict(
                    "domain_phase_evidence_unavailable",
                ));
            }
        };
        if !fact.is_some_and(|f| {
            f.outcome == DomainOutcome::Prepared
                && f.issued.is_some()
                && f.observation_command_id.is_none()
                && f.continuation.is_none()
        }) {
            return Err(CompanionError::Conflict("domain_phase_fact_changed"));
        }
        let request = RetainNoDispatchChannelRequest {
            command_id: issue
                .saved
                .map(|s| s.request.command_id)
                .unwrap_or_else(Uuid::now_v7),
            device_id: issue.device,
            origin,
            expected: expected(issue.prepared)?,
            dispatch_evidence: ChannelIssueDispatchEvidence::NoDispatchProven {
                proof: ChannelNoDispatchProof {
                    operation_id: issue.operation,
                    execution_id: issue.positive.execution_id,
                    receiver_incarnation: issue.incarnation,
                    control_epoch: issue.positive.expected.control_epoch,
                    local_generation: issue.positive.expected.local_generation,
                },
            },
        };
        if issue.positive.expected.incarnation != issue.incarnation
            || issue.saved.is_some_and(|s| {
                s.request != request || s.negotiation != negotiation
            })
        {
            return Err(CompanionError::Conflict("domain_phase_changed"));
        }
        if let Some(saved) = issue.saved.filter(|s| s.retained.is_some()) {
            return Ok(saved.clone());
        }
        let queue = Self::queue_preflight(tx, owner, issue.incarnation).await?;
        let mut refs: Vec<_> = queue
            .retained_token_id()
            .map(|token_id| ContinuationRef { token_id })
            .into_iter()
            .collect();
        if let ChannelIssuanceOrigin::Resume { request } = &request.origin {
            refs.push(request.continuation);
        }
        let mut channels = channel(issue.source);
        channels.extend(channel(Some(&issue.prepared.context())));
        PostgresChannelRepository::new(self.pool.clone())
            .lock_connected_sources_in_transaction(tx, corpus, &channels, &refs)
            .await
            .map_err(domain_failure)?;
        let occupied: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND phase='suspend')")
            .bind(owner).bind(issue.operation).fetch_one(&mut **tx).await?;
        let mut hold = ChannelNoDispatchHold {
            request,
            negotiation,
            retained: None,
        };
        if occupied {
            return Ok(hold);
        }
        let result = self
            .apply_connected_domain_phase(
                tx,
                corpus,
                issue.operation,
                &hold.request,
                None,
                negotiation,
            )
            .await?;
        let receipt = match result {
            PhaseOutcome::Applied {
                receipt,
                prepared: None,
            }
            | PhaseOutcome::Replayed { receipt } => receipt,
            _ => {
                return Err(CompanionError::Conflict(
                    "domain_phase_fact_changed",
                ));
            }
        };
        if receipt.outcome != DomainOutcome::Retained
            || receipt.continuation.is_none()
            || receipt.issued.is_some()
            || receipt.observation_command_id.is_some()
        {
            return Err(CompanionError::Conflict("domain_phase_fact_changed"));
        }
        hold.retained = Some(receipt);
        Ok(hold)
    }
}
