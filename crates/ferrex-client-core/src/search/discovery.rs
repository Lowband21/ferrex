//! Only a user-invoked Discover may start a run. The host negotiates support,
//! supplies a fresh request ID and owns cancellation, pacing and timeout.
use crate::{
    ResponseError,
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
            DISCOVERY_SELECTION_CONTRACT_VERSION,
            DiscoveryPipelineCapabilities, DiscoveryPipelineOptions,
            DiscoveryPipelineProfile, DiscoveryRequest, DiscoveryRunRecord,
            DiscoveryStartResponse,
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
    /// Up to eight choices.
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
        Ok(Self { grant, wire })
    }

    /// One start request.
    pub fn start(&self) -> Result<FeatureRequest, FeatureRequestError> {
        FeatureRequest::new(FeatureMethod::Post, routes::RUNS, SMALL)
            .with_body(&self.wire)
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
            || proposal.request.prompt != self.wire.prompt
            || proposal.request.use_watch_history
            || proposal.choices.len() > COUNT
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
            let subtitle = [
                card.subtitle,
                card.year.map(|v| v.to_string()),
                Some("Discovery suggestion".into()),
            ]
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
