//! Only an explicit collection draft can start a run. The host negotiates support,
//! supplies a fresh request ID and owns cancellation, pacing and timeout.
use crate::{
    ResponseError,
    collections::progress::{BuilderObservation, BuilderProgress},
    feature::{
        FeatureGrant, FeatureMethod, FeatureRequest, FeatureRequestError, id,
        present,
    },
    references::ContentKind,
    response,
    search::{SearchCard, checked_card},
};
use ferrex_api_types::api::{
    routes::v1::discovery as routes,
    types::{
        intelligence::{
            IntelligenceRunCancelRequest, IntelligenceRunCancelResponse,
        },
        lab::{HardFilters, ProposalStatus},
        semantic_discovery::{
            DISCOVERY_SELECTION_CONTRACT_VERSION, DiscoveryOperation,
            DiscoveryPipelineCapabilities, DiscoveryPipelineOptions,
            DiscoveryPipelineProfile, DiscoveryRefinementRequest,
            DiscoveryRequest, DiscoveryRunRecord, DiscoveryStartResponse,
            DiscoverySteering,
        },
    },
};
use std::collections::HashSet;

const SMALL: usize = 64 * 1024;
const MAX_BYTES: usize = 32 * 1024 * 1024;
const COUNT: usize = 8;
const MAX_EVALUATED: usize = 4096;

/// This probe does not submit a query or reserve work.
pub fn discovery_capabilities() -> FeatureRequest {
    FeatureRequest::new(
        FeatureMethod::Get,
        routes::PIPELINE_CAPABILITIES,
        SMALL,
    )
}

/// Offer only the existing Android interactive profile, with no silent
/// fallback to another provider or evaluation budget.
pub fn decode_discovery_support(
    status: u16,
    retry_after: Option<&str>,
    body: &[u8],
) -> Result<bool, ResponseError> {
    let profile: DiscoveryPipelineCapabilities =
        response::decode(status, retry_after, body, SMALL)?;
    Ok(profile.version == 3
        && profile.enabled
        && profile.classifier_available
        && profile.profiles.contains(&DiscoveryPipelineProfile::Hosted)
        && profile.max_requested_count >= COUNT
        && profile.max_evaluated_candidates >= MAX_EVALUATED)
}

/// A single explicit interactive request. It contains no watch history.
pub struct Discover {
    grant: FeatureGrant,
    wire: DiscoveryRequest,
    steering: Vec<DiscoverySteering>,
    refinement: Option<DiscoveryRefinementRequest>,
}

impl std::fmt::Debug for Discover {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Discover").finish_non_exhaustive()
    }
}

/// The ID pair returned for one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoverTicket {
    /// ID addressing read and cancel.
    pub proposal_id: String,
    /// Run ID for correlation.
    pub run_id: String,
}

/// The card and its clearly separated catalog and model contributions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoverChoice {
    /// Authorized movie or series.
    pub card: SearchCard,
    /// Catalog evidence for the suggestion.
    pub facts: Vec<String>,
    /// Model explanation, only for a supported selection contract.
    pub interpretation: Option<String>,
}

/// Navigation-ready contents of a successful proposal. No executable state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoverPage {
    /// The original caller's text.
    pub query: String,
    /// Current interpretation for review, when supplied.
    pub interpretation: Option<String>,
    /// Available while this exact result can accept another adjustment.
    pub can_refine: bool,
    /// Eight by default, or the verified plan count within the processing bound.
    pub choices: Vec<DiscoverChoice>,
    /// Scanned, eligible and candidate counts.
    pub coverage: String,
    /// Eligibility requirements when the server recognized any.
    pub requirements: Option<String>,
    /// User-facing notices.
    pub notices: Vec<String>,
}

/// A read cannot restart a failed or expired run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscoverPoll {
    /// Queued or running.
    Pending,
    /// A terminal failure, without provider or diagnostic text.
    Failed,
    /// Cancelled by the user or server.
    Cancelled,
    /// A complete, verified answer.
    Ready {
        /// Checked suggestions, in ranking order.
        page: DiscoverPage,
    },
}

/// One authority-checked operation. Progress cannot override the result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoverUpdate {
    /// The verified result or its current disposition.
    pub result: DiscoverPoll,
    /// Optional status for this exact request and run.
    pub progress: Option<BuilderProgress>,
}

impl Discover {
    /// Build only in response to an explicit action. No implicit history,
    /// stored search input, seeds or prior review state.
    pub fn new(
        grant: FeatureGrant,
        request_id: &str,
        text: &str,
    ) -> Result<Self, FeatureRequestError> {
        grant.validate()?;
        let prompt = text.trim();
        if !present(prompt, 2048) {
            return Err(FeatureRequestError::Invalid);
        }
        let wire = DiscoveryRequest {
            request_id: id(request_id)?,
            prompt: prompt.into(),
            pipeline: DiscoveryPipelineOptions {
                planner_profile: DiscoveryPipelineProfile::Hosted,
                selector_profile: DiscoveryPipelineProfile::Hosted,
                classifier_enabled: true,
                max_evaluated_candidates: MAX_EVALUATED,
            },
            filters: HardFilters {
                available_only: true,
                ..Default::default()
            },
            language: None,
            library_ids: Vec::new(),
            pinned_media_ids: Vec::new(),
            reference_media_ids: Vec::new(),
            target_count: COUNT,
            use_watch_history: false,
        };
        Ok(Self {
            grant,
            wire,
            steering: Vec::new(),
            refinement: None,
        })
    }

    /// One start request.
    pub fn start(&self) -> Result<FeatureRequest, FeatureRequestError> {
        if let Some(request) = &self.refinement {
            FeatureRequest::new(FeatureMethod::Post, routes::REFINEMENTS, SMALL)
                .with_body(request)
        } else {
            FeatureRequest::new(FeatureMethod::Post, routes::RUNS, SMALL)
                .with_body(&self.wire)
        }
    }

    /// Read a draft operation for progress, review, refinement or saving.
    pub fn review(&self) -> FeatureRequest {
        FeatureRequest::new(
            FeatureMethod::Get,
            routes::REQUEST
                .replace("{request_id}", &self.wire.request_id.to_string()),
            MAX_BYTES,
        )
    }

    fn matches_prompt(&self, prompt: &str) -> bool {
        if self.steering.is_empty() {
            return prompt == self.wire.prompt;
        }
        serde_json::from_str::<serde_json::Value>(prompt).is_ok_and(|intent|
            intent==serde_json::json!({"original_intent":self.wire.prompt,"semantic_steering":self.steering}))
    }

    pub(crate) fn reviewed_parent(
        &self,
        ticket: &DiscoverTicket,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<DiscoveryOperation, ResponseError> {
        let operation: DiscoveryOperation =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        let authority = &operation.authority;
        let parent = &operation.record;
        let proposal =
            parent.proposal.as_ref().ok_or(ResponseError::Malformed)?;
        let revision = operation
            .proposal_revision
            .as_deref()
            .ok_or(ResponseError::Malformed)?;
        if operation.request_id != self.wire.request_id
            || authority.owner_id.to_string() != self.grant.account_id
            || authority.server_id.to_string() != self.grant.server_id
            || authority.policy_revision != self.grant.policy_revision
            || authority.corpus_revision != self.grant.corpus_revision
            || parent.status != ProposalStatus::Succeeded
            || parent.proposal_id.to_string() != ticket.proposal_id
            || parent.run_id.to_string() != ticket.run_id
            || proposal.id != parent.proposal_id
            || proposal.run_id != parent.run_id
            || proposal.request.request_id != operation.request_id
            || !self.matches_prompt(&proposal.request.prompt)
            || proposal.owner_id != authority.owner_id
            || proposal.server_id != authority.server_id
            || proposal.policy_revision != authority.policy_revision
            || proposal.corpus_revision != authority.corpus_revision
            || proposal.request.use_watch_history
            || operation.rule.use_watch_history
            || operation.rule.prompt != self.wire.prompt
            || serde_json::json!(operation.rule.steering)
                != serde_json::json!(self.steering)
            || serde_json::json!(operation.refinement)
                != serde_json::json!(self.refinement)
            || !ferrex_api_types::canonical::canonical_hash(&(
                proposal,
                &operation.rule,
            ))
            .is_ok_and(|actual| actual == revision)
        {
            return Err(ResponseError::Malformed);
        }
        Ok(operation)
    }

    /// Only the signed-in viewer's exact, successful parent can issue a
    /// refinement. Neither the revision nor the prior intent comes from text.
    pub fn follow_up(
        &self,
        ticket: &DiscoverTicket,
        request_id: &str,
        instruction: &str,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Self, ResponseError> {
        let instruction = instruction.trim();
        let request_id =
            id(request_id).map_err(|_| ResponseError::Malformed)?;
        if request_id == self.wire.request_id
            || !present(instruction, 512)
            || self.steering.len() >= 8
        {
            return Err(ResponseError::Malformed);
        }
        let operation =
            self.reviewed_parent(ticket, status, retry_after, body)?;
        let proposal =
            operation.record.proposal.ok_or(ResponseError::Malformed)?;
        let revision = operation
            .proposal_revision
            .ok_or(ResponseError::Malformed)?;
        let refinement = DiscoveryRefinementRequest::follow_up(
            request_id,
            proposal.id,
            revision,
            instruction.to_owned(),
        );
        let mut steering = self.steering.clone();
        steering.push(refinement.steering.clone());
        Ok(Self {
            grant: self.grant.clone(),
            wire: DiscoveryRequest {
                request_id,
                ..self.wire.clone()
            },
            steering,
            refinement: Some(refinement),
        })
    }

    /// Both IDs must be present before a poll or a cancellation.
    pub fn started(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<DiscoverTicket, ResponseError> {
        let started: DiscoveryStartResponse =
            response::decode(status, retry_after, body, SMALL)?;
        if started.run_id.is_nil() || started.proposal_id.is_nil() {
            return Err(ResponseError::Malformed);
        }
        Ok(DiscoverTicket {
            proposal_id: started.proposal_id.to_string(),
            run_id: started.run_id.to_string(),
        })
    }

    /// Verify every authority, the original prompt, and the joined cards
    /// before releasing any proposal content. A stale answer is never partial.
    pub fn poll(
        &self,
        ticket: &DiscoverTicket,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<DiscoverPoll, ResponseError> {
        let answer: DiscoveryRunRecord =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        self.result(ticket, answer)
    }

    /// Decode the operation readback with the same validation as the older
    /// proposal-only endpoint. Only a verified record can return a page.
    pub fn update(
        &self,
        ticket: &DiscoverTicket,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<DiscoverUpdate, ResponseError> {
        let operation: DiscoveryOperation =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        let authority = &operation.authority;
        if operation.request_id != self.wire.request_id
            || authority.owner_id.to_string() != self.grant.account_id
            || authority.server_id.to_string() != self.grant.server_id
            || authority.policy_revision != self.grant.policy_revision
            || authority.corpus_revision != self.grant.corpus_revision
        {
            return Err(ResponseError::Malformed);
        }
        let progress = operation.progress.as_ref().and_then(|readback| {
            BuilderObservation::admit(
                operation.request_id,
                operation.record.run_id,
                readback,
                operation.record.status == ProposalStatus::Running,
            )
            .map(|observation| observation.at_receipt())
        });
        Ok(DiscoverUpdate {
            result: self.result(ticket, operation.record)?,
            progress,
        })
    }

    pub(crate) fn result(
        &self,
        ticket: &DiscoverTicket,
        answer: DiscoveryRunRecord,
    ) -> Result<DiscoverPoll, ResponseError> {
        if answer.run_id.to_string() != ticket.run_id
            || answer.proposal_id.to_string() != ticket.proposal_id
            || answer.run_id.is_nil()
            || answer.proposal_id.is_nil()
        {
            return Err(ResponseError::Malformed);
        }
        match answer.status {
            ProposalStatus::Queued | ProposalStatus::Running => {
                return Ok(DiscoverPoll::Pending);
            }
            ProposalStatus::Cancelled => return Ok(DiscoverPoll::Cancelled),
            ProposalStatus::Failed => return Ok(DiscoverPoll::Failed),
            ProposalStatus::Succeeded => {}
        }
        let proposal = answer.proposal.ok_or(ResponseError::Malformed)?;
        if proposal.run_id != answer.run_id
            || proposal.id != answer.proposal_id
            || proposal.owner_id.to_string() != self.grant.account_id
            || proposal.server_id.to_string() != self.grant.server_id
            || proposal.policy_revision != self.grant.policy_revision
            || proposal.corpus_revision != self.grant.corpus_revision
            || proposal.request.request_id != self.wire.request_id
            || !self.matches_prompt(&proposal.request.prompt)
            || proposal.request.use_watch_history
            || proposal.choices.len()
                > proposal
                    .query_plan
                    .as_ref()
                    .and_then(|p| p.logic.as_ref())
                    .and_then(|logic| logic.result_limit)
                    .unwrap_or(COUNT)
                    .min(MAX_EVALUATED)
            || proposal.notices.len() > crate::WINDOW_MAX
        {
            return Err(ResponseError::Malformed);
        }
        let mut seen = HashSet::new();
        let mut choices = Vec::with_capacity(proposal.choices.len());
        for choice in proposal.choices {
            let card = choice.card.ok_or(ResponseError::Malformed)?;
            let route = checked_card(&self.grant, &card)?;
            if !matches!(
                route.item.kind,
                ContentKind::Movie | ContentKind::Series
            ) || choice.media_id != card.media_id
                || !seen.insert(choice.media_id)
                || choice.facts.len() > crate::WINDOW_MAX
            {
                return Err(ResponseError::Malformed);
            }
            let subtitle = [card.subtitle, card.year.map(|v| v.to_string())]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" • ");
            choices.push(DiscoverChoice {
                card: SearchCard {
                    route,
                    title: card.title,
                    subtitle,
                    poster_id: card.poster_iid.map(|v| v.to_string()),
                    highlights: Vec::new(),
                },
                facts: choice.facts,
                interpretation: (proposal.selection_contract_version
                    == Some(DISCOVERY_SELECTION_CONTRACT_VERSION)
                    && !choice.interpretation.trim().is_empty())
                .then_some(choice.interpretation),
            });
        }
        let coverage = proposal.coverage;
        let summary = format!(
            "{} scanned · {} eligible · {} considered{}",
            coverage.scanned_works,
            coverage.eligible_works,
            coverage.candidate_works,
            if coverage.complete {
                ""
            } else {
                " · Partial scan"
            }
        );
        let requirements = proposal
            .eligibility
            .filter(|e| !e.recognized_clauses.is_empty())
            .map(|e| e.recognized_clauses.join(" · "));
        Ok(DiscoverPoll::Ready {
            page: DiscoverPage {
                query: self.wire.prompt.clone(),
                interpretation: proposal
                    .query_plan
                    .as_ref()
                    .and_then(|p| {
                        p.assumptions.iter().find(|a| a.id == "summary")
                    })
                    .map(|a| a.interpretation.clone()),
                can_refine: self.steering.len() < 8,
                choices,
                coverage: summary,
                requirements,
                notices: proposal.notices,
            },
        })
    }
}

impl DiscoverTicket {
    /// Read one proposal while the same verified session is active.
    pub fn read(&self) -> Result<FeatureRequest, FeatureRequestError> {
        id(&self.run_id)?;
        id(&self.proposal_id)?;
        Ok(FeatureRequest::new(
            FeatureMethod::Get,
            routes::PROPOSAL.replace("{proposal_id}", &self.proposal_id),
            MAX_BYTES,
        ))
    }

    /// An explicitly addressed cancellation. Never retries the start.
    pub fn cancel(&self) -> Result<FeatureRequest, FeatureRequestError> {
        id(&self.run_id)?;
        id(&self.proposal_id)?;
        FeatureRequest::new(
            FeatureMethod::Post,
            routes::CANCEL.replace("{proposal_id}", &self.proposal_id),
            SMALL,
        )
        .with_body(&IntelligenceRunCancelRequest::default())
    }

    /// Whether this exact run acknowledged the cancellation request.
    pub fn cancelled(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<bool, ResponseError> {
        let result: IntelligenceRunCancelResponse =
            response::decode(status, retry_after, body, SMALL)?;
        if result.run_id.is_nil() || result.run_id.to_string() != self.run_id {
            return Err(ResponseError::Malformed);
        }
        Ok(result.cancellation_requested)
    }
}
