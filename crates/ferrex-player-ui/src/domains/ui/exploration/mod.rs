//! Native reviewed exploration. Journal durability precedes every submission;
//! restart recovery performs readback only, and all responses carry authority.
#[cfg(feature = "discovery-diagnostics")]
pub mod diagnostics;
pub(crate) mod history_bridge;
pub(super) mod journal;
mod network;
pub mod presentation;
#[cfg(test)]
mod tests;
pub mod view;

use crate::{
    common::messages::{
        ContentTaskAuthority, DomainMessage, DomainUpdateResult,
    },
    domains::{search::SearchService, ui::messages::UiMessage},
    state::State,
};
use ferrex_core::api::types::{
    lab::ProposalStatus, live_collections::*, semantic_discovery::*,
};
use ferrex_model::MediaID;
use iced::Task;
use journal::{
    Command, FailedAttempt, HistoricalJournal, Journal, Pending,
    RefinementDraft, RejectedCommand, RejectionWitness, SaveDraft, Store,
    StoredJournal,
};
use network::{Failure, Outcome};
use std::time::Duration;
use uuid::Uuid;

fn reviewable_operation(operation: &DiscoveryOperation) -> bool {
    let Some(proposal) = operation.record.proposal.as_ref() else {
        return false;
    };
    if operation.proposal_revision.is_none() {
        return false;
    }
    match operation.record.status {
        ProposalStatus::Succeeded => true,
        ProposalStatus::Failed | ProposalStatus::Cancelled => proposal
            .query_plan
            .as_ref()
            .zip(proposal.evaluation.as_ref())
            .is_some_and(|(plan, snapshot)| {
                matches!(
                    (plan.version, snapshot.version),
                    (1 | 2, 1) | (3 | 4, 2)
                ) && !snapshot.complete
            }),
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsideredBinding {
    pub proposal_id: Uuid,
    pub proposal_revision: String,
    pub evidence_revision: String,
}
impl ConsideredBinding {
    fn for_operation(operation: &DiscoveryOperation) -> Option<Self> {
        let snapshot =
            operation.record.proposal.as_ref()?.evaluation.as_ref()?;
        let proposal_revision = operation.proposal_revision.clone()?;
        (reviewable_operation(operation) && matches!(snapshot.version, 1 | 2))
            .then(|| Self {
                proposal_id: operation.record.proposal_id,
                proposal_revision,
                evidence_revision: snapshot.revision.clone(),
            })
    }
    fn matches_page(&self, page: &DiscoveryConsideredPage) -> bool {
        page.version == 1
            && page.proposal_id == self.proposal_id
            && page.proposal_revision == self.proposal_revision
            && page.evidence_revision == self.evidence_revision
    }
}

/// Where a page of considered titles stands: its cursor, and the cursors of
/// the pages that lead back from it.
type Place = (Option<String>, Vec<Option<String>>);

#[derive(Debug)]
struct PreviewConsidered {
    binding: ConsideredBinding,
    page: Option<DiscoveryConsideredPage>,
    results: Vec<(MediaID, ferrex_player_search::types::SearchResponse)>,
    cards: std::collections::HashMap<MediaID, DiscoveryConsideredCandidate>,
    request: Option<Uuid>,
    loading: bool,
    cursor: Option<String>,
    sort: DiscoveryConsideredSort,
    history: Vec<Option<String>>,
    /// The place of the page that is shown while another one is asked for.
    from: Option<Place>,
    skipped: std::collections::HashSet<Option<String>>,
}
impl PreviewConsidered {
    fn new(binding: ConsideredBinding) -> Self {
        Self {
            binding,
            page: None,
            results: vec![],
            cards: Default::default(),
            request: None,
            loading: false,
            cursor: None,
            sort: DiscoveryConsideredSort::Relevance,
            history: vec![],
            from: None,
            skipped: Default::default(),
        }
    }
    /// The page that was asked for did not come. The one that is shown stays,
    /// and so does its place.
    fn stay(&mut self) {
        if let Some((cursor, history)) = self.from.take() {
            self.cursor = cursor;
            self.history = history;
        }
    }
}

#[derive(Debug)]
pub struct ExplorationState {
    #[cfg(feature = "discovery-diagnostics")]
    pub diagnostics: diagnostics::Session,
    pub epoch: Uuid,
    pub presentation: presentation::PresentationState,
    pub journal: Option<Journal>,
    store: Option<Store>,
    pub quarantined: Option<HistoricalJournal>,
    pub current: Option<DiscoveryOperation>,
    pub preview: Option<DiscoveryOperation>,
    pub receipt: Option<CreatedLiveCollectionReceipt>,
    pub failed_operation: Option<DiscoveryOperation>,
    pub failure_details_open: bool,
    pub build_options_open: bool,
    pub profiles: Vec<DiscoveryProviderProfile>,
    pub pipeline_capabilities: Option<DiscoveryPipelineCapabilities>,
    pub capabilities_loading: bool,
    pub capabilities_error: Option<String>,
    pub loading: bool,
    pub busy: bool,
    pub blocked: bool,
    pub error: Option<String>,
    pub considered: Option<DiscoveryConsideredPage>,
    pub considered_results:
        Vec<(MediaID, ferrex_player_search::types::SearchResponse)>,
    pub considered_loading: bool,
    /// Automatic reads of alternatives must leave the draft usable. A
    /// failed navigation or sort is an answer to a specific action.
    considered_action: bool,
    considered_error: Option<String>,
    considered_request: Option<Uuid>,
    considered_skipped: std::collections::HashSet<Option<String>>,
    pub considered_history: Vec<Option<String>>,
    /// The place of the page that is shown while another one is asked for.
    considered_from: Option<Place>,
    pub considered_cards:
        std::collections::HashMap<MediaID, DiscoveryConsideredCandidate>,
    pub considered_detail: Option<MediaID>,
    preview_considered: Option<PreviewConsidered>,
    view_generation: Option<u64>,
    cancel_sent: bool,
    start_after_load: Option<u64>,
    pub(super) restoring_history: bool,
}
impl Default for ExplorationState {
    fn default() -> Self {
        Self {
            #[cfg(feature = "discovery-diagnostics")]
            diagnostics: Default::default(),
            epoch: Uuid::new_v4(),
            presentation: Default::default(),
            journal: None,
            store: None,
            quarantined: None,
            current: None,
            preview: None,
            receipt: None,
            failed_operation: None,
            failure_details_open: false,
            build_options_open: false,
            profiles: vec![],
            pipeline_capabilities: None,
            capabilities_loading: false,
            capabilities_error: None,
            loading: false,
            busy: false,
            blocked: false,
            error: None,
            considered: None,
            considered_results: vec![],
            considered_loading: false,
            considered_action: false,
            considered_error: None,
            considered_request: None,
            considered_skipped: Default::default(),
            considered_history: vec![],
            considered_from: None,
            considered_cards: Default::default(),
            considered_detail: None,
            preview_considered: None,
            view_generation: None,
            cancel_sent: false,
            start_after_load: None,
            restoring_history: false,
        }
    }
}
impl ExplorationState {
    pub(super) fn invalidate_store(&self) {
        if let Some(store) = &self.store {
            store.invalidate();
        }
    }
    fn failed_attempt(&self) -> Option<&FailedAttempt> {
        self.journal.as_ref()?.failed_attempt.as_ref()
    }
    fn failed_binding(&self) -> Result<String, String> {
        let journal =
            self.journal.as_ref().ok_or("Reconnect before retrying.")?;
        ferrex_core::application::lab_selection::canonical_hash(&serde_json::json!({
            "current_request": journal.current_request,
            "current_revision": self.current.as_ref().and_then(|op| op.proposal_revision.as_ref()),
            "keeps": journal.keeps,
            "excluded": journal.excluded,
            "additions": journal.additions,
            "draft": journal.draft,
            "save": journal.save,
        })).map_err(|_| "The saved decisions could not be verified.".into())
    }
    fn failed_actions_ready(&self) -> bool {
        !self.loading
            && !self.blocked
            && !self.busy
            && self.pending().is_none()
            && self.preview.is_none()
    }
    /// Whether nothing was decided since the request that failed, and the
    /// server would take it once more.
    fn failed_is_repeatable(&self) -> bool {
        let (Some(failed), Some(operation)) =
            (self.failed_attempt(), self.failed_operation.as_ref())
        else {
            return false;
        };
        self.failed_binding().as_ref().ok() == Some(&failed.decision_revision)
            && operation
                .record
                .failure
                .as_ref()
                .is_none_or(|failure| failure.retryable)
    }
    /// Whether that is worth offering, also while its status is being read.
    fn failed_offers_retry(&self) -> bool {
        self.failed_is_repeatable()
            && self.failed_attempt().is_some_and(|failed| {
                self.failed_command_available(&failed.command)
            })
    }
    fn failed_offers_primary_retry(&self) -> bool {
        self.failed_is_repeatable() && self.failed_primary_profile().is_some()
    }
    /// Whether the words of that request can be changed.
    fn failed_can_change(&self) -> bool {
        self.failed_attempt().is_some_and(|failed| {
            matches!(failed.command, Command::Discover(_) | Command::Refine(_))
        })
    }
    /// Whether the notice about it has the action that leads. Nothing else on
    /// the page does then. A form that is open has one of its own.
    pub(crate) fn failed_leads(&self) -> bool {
        let forms = self.journal.as_ref().is_some_and(|journal| {
            journal.draft.is_some() || journal.save.is_some()
        });
        self.failed_offers_retry()
            || self.failed_offers_primary_retry()
            || (self.failed_can_change() && !forms)
    }
    fn failed_retry_available(&self) -> bool {
        self.failed_actions_ready() && self.failed_offers_retry()
    }
    fn failed_command_available(&self, command: &Command) -> bool {
        match command {
            Command::Compare(request) => {
                self.comparison_possible(request.profile)
            }
            Command::Discover(request) => {
                self.pipeline_capabilities.as_ref().is_some_and(|caps| {
                    pipeline_supported(&request.pipeline, caps)
                        && request.target_count <= caps.max_requested_count
                })
            }
            Command::Refine(_) => self.current.as_ref().is_some_and(|parent| {
                self.pipeline_available(&parent.rule.pipeline)
            }),
            Command::Create(_) => false,
        }
    }
    fn failed_primary_profile(&self) -> Option<DiscoveryPipelineProfile> {
        let profile = self.primary_profile()?;
        let Command::Discover(request) = &self.failed_attempt()?.command else {
            return None;
        };
        if request.pipeline.planner_profile == profile
            && request.pipeline.selector_profile == profile
        {
            return None;
        }
        let candidate = command_with_profile(
            &self.failed_attempt()?.command,
            Some(profile),
        )?;
        self.failed_command_available(&candidate).then_some(profile)
    }
    fn failed_primary_retry_available(&self) -> bool {
        self.failed_actions_ready() && self.failed_offers_primary_retry()
    }
    fn pipeline_available(&self, options: &DiscoveryPipelineOptions) -> bool {
        self.pipeline_capabilities
            .as_ref()
            .is_some_and(|caps| pipeline_supported(options, caps))
    }
    pub fn pending(&self) -> Option<&Pending> {
        self.journal.as_ref()?.pending.as_ref()
    }
    pub fn can_edit(&self) -> bool {
        !self.loading
            && !self.blocked
            && self.pending().is_none()
            && self.preview.is_none()
            && self.current.is_some()
            && self.journal.is_some()
    }
    pub fn can_continue(&self) -> bool {
        self.can_edit() && self.has_more_to_review()
    }
    /// Whether the server left titles that it could still look at.
    fn has_more_to_review(&self) -> bool {
        self.current.as_ref().is_some_and(|operation| {
            self.pipeline_available(&operation.rule.pipeline)
                && operation
                    .record
                    .proposal
                    .as_ref()
                    .is_some_and(DiscoveryProposal::can_continue_evaluation)
        })
    }
    /// A cold editor may queue a start while its journal loads. Once we know
    /// the server's capabilities, avoid offering a command it cannot run.
    pub(crate) fn can_start(&self) -> bool {
        !self.blocked
            && self.quarantined.is_none()
            && self.pending().is_none()
            && self.preview.is_none()
            && (self.journal.is_none()
                || (!self.loading && self.primary_profile().is_some()))
    }
    pub(crate) fn unavailable(&self) -> bool {
        self.journal.is_some()
            && !self.loading
            && !self.blocked
            && self.pending().is_none()
            && self.quarantined.is_none()
            && self.primary_profile().is_none()
    }
    fn primary_profile(&self) -> Option<DiscoveryPipelineProfile> {
        let caps = self.pipeline_capabilities.as_ref()?;
        if !matches!(caps.version, 1 | 2 | 3) || !caps.enabled {
            return None;
        }
        if let Some(profile) = self
            .profiles
            .iter()
            .filter(|profile| profile.is_default)
            .find_map(|profile| {
                let selected = match profile.id.as_str() {
                    "luna" if hosted_model_available(&profile.model) => {
                        DiscoveryPipelineProfile::Hosted
                    }
                    "super" if profile.model == NEMOTRON_MODEL => {
                        DiscoveryPipelineProfile::Super
                    }
                    _ => return None,
                };
                caps.profiles.contains(&selected).then_some(selected)
            })
        {
            return Some(profile);
        }
        [
            DiscoveryPipelineProfile::Hosted,
            DiscoveryPipelineProfile::Super,
        ]
        .into_iter()
        .find(|profile| caps.profiles.contains(profile))
    }
    fn hosted_comparison_relevant(&self) -> bool {
        self.current.as_ref().is_some_and(|operation| {
            operation.record.proposal.as_ref().is_some_and(|proposal| {
                self.profiles
                    .iter()
                    .find(|profile| profile.id == "luna")
                    .is_some_and(|profile| {
                        proposal.model != profile.model
                            && !proposal
                                .model
                                .strip_prefix(&profile.model)
                                .is_some_and(|suffix| suffix.starts_with('-'))
                    })
            })
        })
    }
    fn comparison_available(
        &self,
        profile: DiscoveryComparisonProfile,
    ) -> bool {
        let id = match profile {
            DiscoveryComparisonProfile::Local => "local",
            DiscoveryComparisonProfile::Hosted => "luna",
        };
        self.profiles.iter().any(|configured| {
            configured.id == id
                && (profile != DiscoveryComparisonProfile::Hosted
                    || hosted_model_available(&configured.model))
        })
    }
    fn comparison_ready(&self, profile: DiscoveryComparisonProfile) -> bool {
        self.can_edit() && self.comparison_possible(profile)
    }
    /// Whether the draft could be compared as it is, also while it waits for
    /// something else.
    fn comparison_possible(&self, profile: DiscoveryComparisonProfile) -> bool {
        if self.current.is_none() || !self.comparison_available(profile) {
            return false;
        }
        if profile == DiscoveryComparisonProfile::Hosted
            && !self.hosted_comparison_relevant()
        {
            return false;
        }
        let Some(journal) = self.journal.as_ref() else {
            return false;
        };
        if !journal.additions.is_empty()
            || journal.draft.is_some()
            || journal.save.is_some()
        {
            return false;
        }
        if profile == DiscoveryComparisonProfile::Hosted {
            let proposal = self
                .current
                .as_ref()
                .and_then(|operation| operation.record.proposal.as_ref());
            if proposal.is_none_or(|proposal| {
                journal
                    .keeps
                    .iter()
                    .any(|id| !proposal.request.pinned_media_ids.contains(id))
                    || journal.excluded.iter().any(|id| {
                        !proposal
                            .eligibility
                            .as_ref()
                            .map(|eligibility| &eligibility.filters)
                            .unwrap_or(&proposal.request.filters)
                            .exclude_media_ids
                            .contains(id)
                    })
            }) {
                return false;
            }
        }
        true
    }
    pub fn displayed(&self) -> Option<&DiscoveryOperation> {
        self.preview.as_ref().or(self.current.as_ref())
    }
    fn preview_binding(&self) -> Option<ConsideredBinding> {
        ConsideredBinding::for_operation(self.preview.as_ref()?)
    }
    fn preview_pool(&self) -> Option<&PreviewConsidered> {
        let binding = self.preview_binding()?;
        self.preview_considered
            .as_ref()
            .filter(|pool| pool.binding == binding)
    }
    fn pause_current_considered(&mut self) {
        if self.considered_loading {
            // Resume the same accepted cursor after Cancel; an in-flight parent
            // callback must never change the displayed child or its cursor.
            self.considered_request = None;
            self.considered_loading = false;
            self.considered = None;
            self.considered_results.clear();
        }
    }
    pub fn can_browse_considered(&self) -> bool {
        if self.preview.is_none() {
            return self.can_edit();
        }
        !self.loading
            && !self.blocked
            && self.pending().is_none()
            && self.preview_binding().is_some()
    }
    pub fn displayed_considered_page(
        &self,
    ) -> Option<&DiscoveryConsideredPage> {
        if self.preview.is_some() {
            self.preview_pool()?.page.as_ref()
        } else {
            self.considered.as_ref()
        }
    }
    pub fn displayed_considered_results(
        &self,
    ) -> &[(MediaID, ferrex_player_search::types::SearchResponse)] {
        if self.preview.is_some() {
            self.preview_pool()
                .map(|pool| pool.results.as_slice())
                .unwrap_or_default()
        } else {
            &self.considered_results
        }
    }
    pub(crate) fn alternative_count(
        &self,
        tab: ferrex_player_search::types::SearchMediaTab,
    ) -> usize {
        self.displayed_considered_results()
            .iter()
            .filter(|(id, _)| {
                !self.displayed_considered_excludes(*id)
                    && ferrex_player_search::types::SearchMediaTab::for_id(*id)
                        == tab
            })
            .count()
    }

    pub fn displayed_considered_card(
        &self,
        id: MediaID,
    ) -> Option<&DiscoveryConsideredCandidate> {
        if self.preview.is_some() {
            self.preview_pool()?.cards.get(&id)
        } else {
            self.considered_cards.get(&id)
        }
    }
    pub fn displayed_considered_loading(&self) -> bool {
        if self.preview.is_some() {
            self.preview_pool().is_some_and(|pool| pool.loading)
        } else {
            self.considered_loading
        }
    }
    fn fail_considered(&mut self, why: impl Into<String>) {
        let why = why.into();
        self.considered_error = Some(why.clone());
        self.error = Some(why);
    }
    pub fn displayed_considered_cursor(&self) -> Option<String> {
        if self.preview.is_some() {
            self.preview_pool().and_then(|pool| pool.cursor.clone())
        } else {
            self.journal
                .as_ref()
                .and_then(|journal| journal.considered_cursor.clone())
        }
    }
    pub fn displayed_considered_sort(&self) -> DiscoveryConsideredSort {
        if self.preview.is_some() {
            self.preview_pool()
                .map(|pool| pool.sort)
                .unwrap_or(DiscoveryConsideredSort::Relevance)
        } else {
            self.journal
                .as_ref()
                .map(|journal| journal.considered_sort)
                .unwrap_or(DiscoveryConsideredSort::Relevance)
        }
    }
    pub fn displayed_considered_history(&self) -> &[Option<String>] {
        if self.preview.is_some() {
            self.preview_pool()
                .map(|pool| pool.history.as_slice())
                .unwrap_or_default()
        } else {
            &self.considered_history
        }
    }
    fn displayed_considered_place(&self) -> Place {
        (
            self.displayed_considered_cursor(),
            self.displayed_considered_history().to_vec(),
        )
    }
    /// The page that was asked for did not come. The one that is shown stays,
    /// and so does its place.
    fn stay_on_considered(&mut self) {
        let Some((cursor, history)) = self.considered_from.take() else {
            return;
        };
        self.considered_history = history;
        if let Some(journal) = self.journal.as_mut() {
            journal.considered_cursor = cursor;
        }
    }
    /// Pages without anything to show are passed once. Whoever turns a page
    /// may come by them again.
    fn begin_considered_action(&mut self) {
        self.considered_action = true;
        if self.preview.is_none() {
            self.considered_skipped.clear();
        } else if let Some(pool) = self.preview_considered.as_mut() {
            pool.skipped.clear();
        }
    }
    pub fn displayed_considered_excludes(&self, id: MediaID) -> bool {
        self.preview.is_none() && self.is_excluded(id)
    }
    pub fn is_kept(&self, id: MediaID) -> bool {
        self.journal.as_ref().is_some_and(|j| j.keeps.contains(&id))
    }
    pub fn is_excluded(&self, id: MediaID) -> bool {
        self.journal
            .as_ref()
            .is_some_and(|j| j.excluded.contains(&id))
    }
    pub fn is_selected(&self, id: MediaID) -> bool {
        self.journal.as_ref().and_then(|j| j.draft.as_ref()).is_some_and(|draft| matches!(&draft.scope, DiscoveryRefinementScope::Selection { media_ids } if media_ids.contains(&id)))
    }
    pub fn is_secondary_candidate(
        &self,
        item: &DiscoveryConsideredCandidate,
    ) -> bool {
        (item.classified || item.deterministic_match)
            && !item.selected
            && self
                .displayed()
                .and_then(|op| op.record.proposal.as_ref())
                .is_some_and(|proposal| {
                    !proposal
                        .choices
                        .iter()
                        .any(|choice| choice.media_id == item.media_id)
                })
    }
    pub fn project_considered(&mut self) {
        self.considered_results = self
            .considered
            .as_ref()
            .map(|page| {
                page.items
                    .iter()
                    .filter(|item| {
                        (item.classified || item.deterministic_match)
                            && !item.selected
                            && self
                                .current
                                .as_ref()
                                .and_then(|op| op.record.proposal.as_ref())
                                .is_some_and(|proposal| {
                                    !proposal.choices.iter().any(|choice| {
                                        choice.media_id == item.media_id
                                    })
                                })
                    })
                    .map(|item| {
                        (item.media_id, SearchService::considered_result(item))
                    })
                    .collect()
            })
            .unwrap_or_default();
    }
}

#[derive(Clone, Debug)]
pub struct Restored {
    journal: Journal,
    quarantined: Option<HistoricalJournal>,
    reset: bool,
    notice: Option<String>,
    current: Option<DiscoveryOperation>,
    preview: Option<DiscoveryOperation>,
    receipt: Option<CreatedLiveCollectionReceipt>,
    failed_operation: Option<DiscoveryOperation>,
    profiles: Vec<DiscoveryProviderProfile>,
    pipeline_capabilities: Option<DiscoveryPipelineCapabilities>,
    capabilities_error: Option<String>,
    considered_cards:
        std::collections::HashMap<MediaID, DiscoveryConsideredCandidate>,
}

struct CompatibleJournal {
    journal: Journal,
    quarantined: Option<HistoricalJournal>,
    reset: bool,
    notice: Option<String>,
    current: Option<DiscoveryOperation>,
    preview: Option<DiscoveryOperation>,
    receipt: Option<CreatedLiveCollectionReceipt>,
}

async fn resolve_history(
    api: &std::sync::Arc<dyn crate::infra::services::api::ApiService>,
    store: &Store,
    server_url: &str,
    grant: &DiscoveryAuthority,
    source: HistoricalJournal,
) -> Result<CompatibleJournal, String> {
    source.validate(server_url, grant)?;
    let mut restored = CompatibleJournal {
        journal: Journal::new(server_url.into(), grant.clone()),
        quarantined: None,
        reset: true,
        notice: Some("Your earlier choices are in the private archive. You can start a new draft.".into()),
        current: None,
        preview: None,
        receipt: None,
    };
    if let Some(id) = source.pending_id {
        network::verify(api, grant).await?;
        let result = if source.pending_creation {
            network::read_creation(api, id).await
        } else {
            network::read_operation(api, id).await
        };
        network::verify(api, grant).await?;
        match result {
            Ok(Outcome::Retired) => {
                if source.pending_creation {
                    restored.notice = Some("Saved collection history was archived. The existing collection is unchanged. Start a new draft when ready.".into());
                }
            }
            Ok(Outcome::Operation(operation))
                if operation.request_id == id
                    && reviewable_operation(&operation) =>
            {
                network::validate_operation(&operation, grant)?;
                restored.journal.pipeline = operation.rule.pipeline.clone();
                restored.journal.current_request = Some(id);
                restored.current = Some(operation);
                restored.notice = Some("The saved request completed. Its verified results are available; earlier local decisions remain in the private archive.".into());
            }
            Ok(Outcome::Created(receipt))
                if receipt.request_id == id && receipt.authority == *grant =>
            {
                restored.journal.created_request = Some(id);
                restored.receipt = Some(receipt);
                restored.notice = Some("The saved collection was verified. Earlier local decisions remain in the private archive.".into());
            }
            Err(error)
                if error.status == Some(404)
                    && !source.pending_creation
                    && source.rejection_status.is_some() => {}
            _ => {
                restored.quarantined = Some(source);
                restored.reset = false;
                restored.notice = Some("Saved history contains a request whose outcome is unresolved. It is preserved read-only. Check status to recover it; this request will never be replayed.".into());
                return Ok(restored);
            }
        }
    }
    network::verify(api, grant).await?;
    if !store
        .archive_and_write(store.ticket(), source, restored.journal.clone())
        .await?
    {
        return Err("History recovery was superseded. Restore it again.".into());
    }
    Ok(restored)
}

async fn restore_compatible(
    api: &std::sync::Arc<dyn crate::infra::services::api::ApiService>,
    store: &Store,
    server_url: &str,
    grant: &DiscoveryAuthority,
    restoring_history: bool,
) -> Result<CompatibleJournal, String> {
    let Some(stored) = store.load().await? else {
        return Ok(CompatibleJournal {
            journal: Journal::new(server_url.into(), grant.clone()),
            quarantined: None,
            reset: false,
            notice: None,
            current: None,
            preview: None,
            receipt: None,
        });
    };
    let (journal, source, upgrade) = match stored {
        StoredJournal::Historical(_) if restoring_history => {
            return Err("This draft uses a format this Ferrex version cannot restore. The original history entry was preserved.".into());
        }
        StoredJournal::Historical(source) => {
            return resolve_history(api, store, server_url, grant, source)
                .await;
        }
        StoredJournal::Typed {
            journal,
            source,
            upgrade,
        } => (journal, source, upgrade),
    };
    source.validate(server_url, grant)?;
    journal.validate(server_url, grant)?;
    if let Some(pending) = &journal.pending {
        network::verify(api, grant).await?;
        if matches!(
            network::read(api, &pending.command).await,
            Ok(Outcome::Retired)
        ) {
            return resolve_history(api, store, server_url, grant, source)
                .await;
        }
    }
    let mut current = None;
    let mut preview = None;
    for (id, target) in [
        (journal.current_request, &mut current),
        (journal.preview_request, &mut preview),
    ] {
        if let Some(id) = id {
            match network::read_operation(api, id).await {
                Ok(Outcome::Retired) if restoring_history => return Err("This draft uses a result format this Ferrex version cannot restore. The original history entry was preserved.".into()),
                Ok(Outcome::Retired) => return resolve_history(api, store, server_url, grant, source).await,
                Ok(Outcome::Operation(operation)) => {
                    network::validate_operation(&operation, grant)?;
                    if operation.request_id != id || !reviewable_operation(&operation) {
                        return Err("The saved results are no longer available.".into());
                    }
                    *target = Some(operation);
                }
                _ => return Err("Could not restore the saved results. Check the connection and try again.".into()),
            }
        }
    }
    let receipt = if let Some(id) = journal.created_request {
        network::verify(api, grant).await?;
        let result = network::read_creation(api, id).await;
        network::verify(api, grant).await?;
        match result {
            Ok(Outcome::Retired) => {
                let mut restored = resolve_history(api, store, server_url, grant, source).await?;
                if restored.quarantined.is_none() && restored.receipt.is_none() {
                    restored.notice = Some("Saved collection history was archived. The existing collection is unchanged. Start a new draft when ready.".into());
                }
                return Ok(restored);
            }
            Ok(Outcome::Created(receipt)) if receipt.request_id == id && receipt.authority == *grant => Some(receipt),
            _ => return Err("Could not verify the saved collection. Check the connection and try again.".into()),
        }
    } else {
        None
    };
    if upgrade {
        network::verify(api, grant).await?;
        if !store
            .archive_and_write(store.ticket(), source, journal.clone())
            .await?
        {
            return Err(
                "History migration was superseded. Restore it again.".into()
            );
        }
    }
    Ok(CompatibleJournal {
        journal,
        quarantined: None,
        reset: false,
        notice: None,
        current,
        preview,
        receipt,
    })
}

#[derive(Clone)]
pub enum Message {
    BuildOptions,
    Presentation(presentation::Message),
    HistoryRecorded {
        authority: ContentTaskAuthority,
        fact: super::search_sessions::history_sync::controller::RecordedFact,
    },
    #[cfg(feature = "discovery-diagnostics")]
    Diagnostic(diagnostics::Envelope),
    Loaded {
        epoch: Uuid,
        result: Result<Box<Restored>, String>,
    },
    HistoryPrepared {
        epoch: Uuid,
        result: Result<(), String>,
    },
    Persisted {
        epoch: Uuid,
        result: Result<bool, String>,
    },
    Outcome {
        epoch: Uuid,
        id: Uuid,
        result: Result<Outcome, Failure>,
    },
    RejectionArchived {
        epoch: Uuid,
        id: Uuid,
        journal: Journal,
        reason: String,
        result: Result<bool, String>,
    },
    FailureArchived {
        epoch: Uuid,
        id: Uuid,
        journal: Box<Journal>,
        operation: Box<DiscoveryOperation>,
        result: Result<bool, String>,
    },
    FailedChecked {
        epoch: Uuid,
        id: Uuid,
        retry: bool,
        edited: bool,
        profile_override: Option<DiscoveryPipelineProfile>,
        result: Result<Box<DiscoveryOperation>, String>,
    },
    CheckFailed,
    RetryFailed,
    RetryFailedWithPrimary,
    EditFailed,
    FailedPrompt(String),
    SubmitEditedFailed,
    CancelFailedEdit,
    FailureDetails,
    RefreshModels,
    ModelsLoaded {
        epoch: Uuid,
        profiles: Vec<DiscoveryProviderProfile>,
        capabilities: Option<DiscoveryPipelineCapabilities>,
        error: Option<String>,
    },
    Skipped {
        epoch: Uuid,
        id: Uuid,
    },
    Start,
    DiscoverPrimary,
    Classifier(bool),
    RequestedCount(String),
    BrowseConsidered(Option<String>),
    CloseConsidered,
    PreviousConsidered,
    ConsideredSort(DiscoveryConsideredSort),
    ConsideredLoaded {
        epoch: Uuid,
        request_id: Uuid,
        result: Result<DiscoveryConsideredPage, String>,
    },
    PreviewConsideredLoaded {
        epoch: Uuid,
        binding: ConsideredBinding,
        request_id: Uuid,
        result: Result<DiscoveryConsideredPage, String>,
    },
    AddConsidered(MediaID),
    AddConsideredPage,
    InspectConsidered(MediaID),
    EditInterpretation,
    Resume,
    RetryRestore,
    Keep(MediaID),
    Exclude(MediaID),
    Refine(Option<MediaID>),
    Continue,
    CloseRefine,
    Select(MediaID),
    SelectionScope(bool),
    Target(DiscoveryRefinementTarget),
    FollowUp {
        request_id: Uuid,
        instruction: String,
    },
    Instruction(String),
    SubmitRefinement,
    CompareLocal,
    CompareHosted,
    Apply,
    Cancel,
    CheckStatus,
    Retry,
    ReviewSave,
    CloseSave,
    SaveTitle(String),
    SaveMember(MediaID),
    SavePin(MediaID),
    Automatic(bool),
    Create,
    /// Somebody moved the seam beside the form.
    Pane(ferrex_player_kit::Change),
}
impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Exploration")
            .field(&std::mem::discriminant(self))
            .finish()
    }
}
pub fn message(message: Message) -> DomainMessage {
    DomainMessage::Ui(UiMessage::Exploration(message))
}
fn scoped(authority: ContentTaskAuthority, message: Message) -> DomainMessage {
    DomainMessage::ContentScoped {
        authority,
        message: Box::new(self::message(message)),
    }
}
fn authority(
    state: &State,
) -> Option<(ContentTaskAuthority, DiscoveryAuthority)> {
    let scope = ContentTaskAuthority::capture(state)?;
    let snapshot = scope.snapshot.as_ref()?;
    if !scope.is_current(state) || snapshot.account_id != scope.account_id {
        return None;
    }
    let authority = DiscoveryAuthority {
        owner_id: snapshot.account_id,
        server_id: snapshot.server_id,
        policy_revision: snapshot.policy_revision,
        corpus_revision: snapshot.corpus_revision,
    };
    Some((scope, authority))
}

pub fn clear(state: &mut State) {
    if let Some(store) = &state.domains.ui.state.exploration.store {
        store.invalidate();
    }
    state.domains.ui.state.exploration = Default::default();
}

pub fn initialize(state: &mut State) -> Task<DomainMessage> {
    let Some((scope, grant)) = authority(state) else {
        return Task::none();
    };
    let exploration = &state.domains.ui.state.exploration;
    if exploration.loading
        || (exploration.current.is_some() && exploration.journal.is_none())
        || exploration.blocked
        || exploration.journal.as_ref().is_some_and(|j| {
            j.authority == grant && j.server_url == state.server_url
        })
    {
        return Task::none();
    }
    clear(state);
    let sessions = &state.domains.ui.state.search_sessions;
    let store = match if sessions.legacy {
        Store::for_account(&state.server_url, &grant)
    } else {
        Store::for_session(&state.server_url, &grant, sessions.active)
    } {
        Ok(store) => store,
        Err(error) => {
            state.domains.ui.state.exploration.error = Some(error);
            state.domains.ui.state.exploration.blocked = true;
            return Task::none();
        }
    };
    restore_from_store(state, scope, grant, store)
}

pub(super) fn restore_history(
    state: &mut State,
    journal: Journal,
) -> Task<DomainMessage> {
    let Some((scope, grant)) = authority(state) else {
        return Task::none();
    };
    clear(state);
    let sessions = &state.domains.ui.state.search_sessions;
    // A selected legacy checkpoint is a history session, not the account's
    // startup recovery record. Never substitute or overwrite account recovery.
    let store = Store::for_session(&state.server_url, &grant, sessions.active);
    let store = match store {
        Ok(s) => s,
        Err(error) => {
            state.domains.ui.state.exploration.error = Some(error);
            return Task::none();
        }
    };
    prepare_history(state, scope, journal, store)
}

fn prepare_history(
    state: &mut State,
    scope: ContentTaskAuthority,
    journal: Journal,
    store: Store,
) -> Task<DomainMessage> {
    let id = state.domains.ui.state.search_sessions.active;
    let e = &mut state.domains.ui.state.exploration;
    e.store = Some(store.clone());
    e.loading = true;
    e.restoring_history = true;
    e.journal = Some(journal.clone());
    let epoch = e.epoch;
    Task::perform(
        async move {
            // A newer recovery record may belong to this same history session,
            // but it must never silently substitute a different selected request.
            match store.load().await? {
                Some(StoredJournal::Typed {
                    journal: recovery, ..
                }) => {
                    if recovery.current_request != journal.current_request
                        || recovery.preview_request != journal.preview_request
                        || recovery.created_request != journal.created_request
                        || recovery.pending.as_ref().map(|p| p.command.id())
                            != journal.pending.as_ref().map(|p| p.command.id())
                    {
                        return Err("This history entry differs from its recovery record and cannot be reopened. Both were preserved.".into());
                    }
                }
                Some(StoredJournal::Historical(_)) => {
                    return Err("This session has an incompatible recovery record. It and the selected history entry were preserved.".into());
                }
                None => {
                    let ticket = store.ticket();
                    if !store.write(ticket, journal).await? {
                        return Err(
                            "History restoration was superseded.".into()
                        );
                    }
                }
            }
            Ok(())
        },
        move |result| {
            super::search_sessions::bind(
                id,
                scoped(
                    scope.clone(),
                    Message::HistoryPrepared { epoch, result },
                ),
            )
        },
    )
}
fn retry_restore_from_store(
    state: &mut State,
    scope: ContentTaskAuthority,
    grant: DiscoveryAuthority,
    store: Store,
) -> Task<DomainMessage> {
    let e = &state.domains.ui.state.exploration;
    if e.restoring_history
        && let Some(selected) = e.journal.clone()
    {
        // Recheck the selected/recovery binding on every retry as well.
        prepare_history(state, scope, selected, store)
    } else {
        restore_from_store(state, scope, grant, store)
    }
}

fn restore_from_store(
    state: &mut State,
    scope: ContentTaskAuthority,
    grant: DiscoveryAuthority,
    store: Store,
) -> Task<DomainMessage> {
    let epoch = state.domains.ui.state.exploration.epoch;
    let restoring_history =
        state.domains.ui.state.exploration.restoring_history;
    let server_url = state.server_url.clone();
    let api = state.api_service.clone();
    state.domains.ui.state.exploration.store = Some(store.clone());
    state.domains.ui.state.exploration.loading = true;
    if !restoring_history {
        state.domains.ui.state.exploration.journal =
            Some(Journal::new(server_url.clone(), grant.clone()));
    }
    Task::perform(
        async move {
            network::verify(&api, &grant).await?;
            let compatible = restore_compatible(
                &api,
                &store,
                &server_url,
                &grant,
                restoring_history,
            )
            .await?;
            let journal = compatible.journal;
            let current = compatible.current;
            let preview = compatible.preview;
            let receipt = compatible.receipt;
            let (failed_operation, failed_notice) =
                if let Some(failed) = journal.failed_attempt.as_ref() {
                    match read_failed_operation(&api, failed, &grant).await {
                        Ok(operation) => (Some(operation), None),
                        Err(error) => (None, Some(error)),
                    }
                } else {
                    (None, None)
                };
            let (profiles, pipeline_capabilities, capabilities_error) =
                model_availability(&api).await;
            let mut considered_cards = std::collections::HashMap::new();
            if !journal.additions.is_empty() {
                let op = current
                    .as_ref()
                    .ok_or("The reviewed results are unavailable.")?;
                let snapshot = op
                    .record
                    .proposal
                    .as_ref()
                    .and_then(|p| p.evaluation.as_ref())
                    .ok_or("The considered titles are unavailable.")?;
                for ids in journal.additions.chunks(40) {
                    network::verify(&api, &grant).await?;
                    let page = api.discovery_considered_identities(op.record.proposal_id, ids.to_vec()).await.map_err(|_| "Could not restore the added titles. Reconnect and try again.".to_owned())?;
                    if page.version != 1
                        || page.proposal_id != op.record.proposal_id
                        || op.proposal_revision.as_ref()
                            != Some(&page.proposal_revision)
                        || page.evidence_revision != snapshot.revision
                        || ids.iter().any(|id| {
                            !page.items.iter().any(|item| item.media_id == *id)
                        })
                    {
                        return Err(
                            "The added titles no longer match these results."
                                .into(),
                        );
                    }
                    for item in page.items {
                        considered_cards.insert(item.media_id, item);
                    }
                }
            }
            network::verify(&api, &grant).await?;
            Ok(Box::new(Restored {
                journal,
                quarantined: compatible.quarantined,
                reset: compatible.reset,
                notice: failed_notice.or(compatible.notice),
                current,
                preview,
                receipt,
                failed_operation,
                profiles,
                pipeline_capabilities,
                capabilities_error,
                considered_cards,
            }))
        },
        move |result| scoped(scope.clone(), Message::Loaded { epoch, result }),
    )
}

fn persist(state: &State) -> Task<DomainMessage> {
    let Some((scope, _)) = authority(state) else {
        return Task::none();
    };
    let e = &state.domains.ui.state.exploration;
    if e.blocked || e.quarantined.is_some() {
        return Task::none();
    }
    let (Some(store), Some(journal)) = (e.store.clone(), e.journal.clone())
    else {
        return Task::none();
    };
    let ticket = store.ticket();
    let epoch = e.epoch;
    Task::perform(
        async move { store.write(ticket, journal).await },
        move |result| {
            scoped(scope.clone(), Message::Persisted { epoch, result })
        },
    )
}

/// Keep the journal's caller cursor without storing a hydrated media card.
pub fn remember_view(state: &mut State) -> Task<DomainMessage> {
    let e = &state.domains.ui.state.exploration;
    let search = &state.domains.search.state;
    if e.displayed().is_none()
        || search.discovery.as_ref().map(|p| p.id)
            != e.displayed().map(|op| op.record.proposal_id)
        || e.pending().is_some()
    {
        return Task::none();
    }
    let selected = search.get_selected().and_then(|r| row_id(state, r));
    let Some(journal) = state.domains.ui.state.exploration.journal.as_mut()
    else {
        return Task::none();
    };
    journal.scroll_y = search.window_scroll_offset;
    journal.selected = selected;
    journal.series_tab = search.media_tab
        == crate::domains::search::types::SearchMediaTab::Series;
    journal.tab_offsets = search.tab_scroll_offsets;
    journal.card_offsets = search.card_scroll_offsets.clone();
    persist(state)
}
pub fn row_id(
    state: &State,
    row: &crate::domains::search::SearchResponse,
) -> Option<MediaID> {
    row.media_ref
        .as_ref()
        .and_then(super::collection_save::search_media_id)
        .or_else(|| {
            state
                .domains
                .search
                .state
                .discovery
                .as_ref()?
                .choices
                .iter()
                .find(|c| c.media_id.as_uuid().to_string() == row.group_id)
                .map(|c| c.media_id)
        })
}
pub fn leave_results(state: &mut State) {
    state.domains.ui.state.exploration.presentation.why.clear();
    state.domains.ui.state.exploration.view_generation = None;
    state.domains.search.state.is_discovering = false;
    state.domains.search.state.discovery_id = None;
}

fn show_results(state: &mut State, restore: bool) {
    let e = &state.domains.ui.state.exploration;
    let Some((prompt, proposal)) = e.displayed().and_then(|op| {
        op.record
            .proposal
            .clone()
            .map(|proposal| (op.rule.prompt.clone(), proposal))
    }) else {
        return;
    };
    let journal = e.journal.as_ref();
    let excluded = journal.map(|j| j.excluded.as_slice()).unwrap_or(&[]);
    let mut results = SearchService::discovery_results(&proposal);
    results.retain(|row| {
        !excluded
            .iter()
            .any(|id| id.as_uuid().to_string() == row.group_id)
            && !row
                .media_ref
                .as_ref()
                .and_then(super::collection_save::search_media_id)
                .is_some_and(|id| excluded.contains(&id))
    });
    let search = &mut state.domains.search.state;
    if search.discovery.as_ref().is_none_or(|shown| {
        shown.id != proposal.id
            || shown
                .evaluation
                .as_ref()
                .map(|evaluation| &evaluation.revision)
                != proposal
                    .evaluation
                    .as_ref()
                    .map(|evaluation| &evaluation.revision)
    }) {
        search.explanation_id = None;
    }
    search.generation = search.generation.wrapping_add(1);
    // The request may encode typed steering. Keep that executable payload on
    // the proposal; the editable query presents the reviewed rule's intent.
    search.query = prompt;
    search.discovery_id = Some(proposal.id);
    search.discovery = Some(proposal);
    search.results = results;
    search.next_cursor = None;
    search.is_searching = false;
    search.is_discovering = false;
    search.total_results = search.results.len();
    search.displayed_results = search.results.len();
    search.loaded_groups = search.results.len();
    search.error = None;
    if restore && let Some(journal) = journal {
        search.selected_index = journal.selected.and_then(|id| {
            search.results.iter().position(|r| {
                r.media_ref
                    .as_ref()
                    .and_then(super::collection_save::search_media_id)
                    == Some(id)
                    || r.group_id == id.as_uuid().to_string()
            })
        });
        search.window_scroll_offset = journal.scroll_y.max(0.0);
        search.media_tab = if journal.series_tab {
            crate::domains::search::types::SearchMediaTab::Series
        } else {
            crate::domains::search::types::SearchMediaTab::Movies
        };
        search.tab_scroll_offsets = journal.tab_offsets;
        search.card_scroll_offsets = journal.card_offsets.clone();
        search.tab_selections = [None; 2];
        search.tab_selections[search.media_tab.index()] = search.selected_index;
    } else {
        search.selected_index = None;
        search.window_scroll_offset = 0.0;
        search.tab_scroll_offsets = [0.0; 2];
        search.tab_selections = [None; 2];
        search.card_scroll_offsets.clear();
    }
    state.domains.ui.state.exploration.view_generation =
        Some(search.generation);
    presentation::reconcile_why(state);
}

async fn model_availability(
    api: &std::sync::Arc<dyn crate::infra::services::api::ApiService>,
) -> (
    Vec<DiscoveryProviderProfile>,
    Option<DiscoveryPipelineCapabilities>,
    Option<String>,
) {
    let profiles = api.discovery_profiles().await;
    let capabilities = api.discovery_pipeline_capabilities().await;
    let mut errors = Vec::new();
    if profiles.is_err() {
        errors.push("Could not load comparison models.");
    }
    if capabilities.is_err() {
        errors.push("Could not check model availability.");
    }
    (
        profiles.unwrap_or_default(),
        capabilities.ok(),
        (!errors.is_empty())
            .then(|| format!("{} Refresh models to retry.", errors.join(" "))),
    )
}

fn invalid_continuation(
    current: Option<&DiscoveryOperation>,
    command: &Command,
) -> Option<RejectionWitness> {
    let Command::Refine(request) = command else {
        return None;
    };
    let parent = current?;
    (request.continue_evaluation
        // Historical servers rejected blank instructions unconditionally, but
        // could accept a nonblank continuation. New eligibility rules cannot
        // establish that an older server rejected such a submission.
        && request.steering.instruction.trim().is_empty()
        && request.base_proposal_id == parent.record.proposal_id
        && parent.proposal_revision.as_ref() == Some(&request.base_revision)
        && parent.record.proposal.as_ref()
                .is_none_or(|proposal| !proposal.can_continue_evaluation()))
    .then(|| RejectionWitness {
        status: None,
        reason: "No saved evaluation for these results.".into(),
    })
}

fn validate_failed_operation(
    operation: &DiscoveryOperation,
    failed: &FailedAttempt,
    grant: &DiscoveryAuthority,
) -> Result<(), String> {
    network::validate_operation(operation, grant)?;
    if operation.request_id != failed.command.id()
        || operation.record.proposal_id != failed.proposal_id
        || operation.record.run_id != failed.run_id
        || operation.record.status != ProposalStatus::Failed
        || operation.record.proposal.is_some()
        || reviewable_operation(operation)
    {
        return Err("The stopped request no longer matches this draft. Check its status before continuing.".into());
    }
    match &failed.command {
        Command::Discover(request) => {
            // Failed operations expose the original persisted rule. Unlike a
            // completed proposal, it has not acquired model-authored eligibility.
            let expected = DiscoveryRule::from_request(request);
            let actual =
                ferrex_core::application::lab_selection::canonical_hash(
                    &operation.rule,
                )
                .map_err(
                    |_| "The stopped request settings could not be verified.",
                )?;
            let expected =
                ferrex_core::application::lab_selection::canonical_hash(
                    &expected,
                )
                .map_err(
                    |_| "The original request settings could not be verified.",
                )?;
            if actual != expected {
                return Err(
                    "The stopped request has different draft settings.".into(),
                );
            }
            // Native generation submits no pins. The rule cannot prove a
            // nonempty original pin list without an authoritative request digest.
            if !request.pinned_media_ids.is_empty() {
                return Err("This request retains titles that cannot be verified for a new attempt. Continue from the reviewed results instead.".into());
            }
        }
        Command::Refine(request)
            if serde_json::to_value(operation.refinement.as_ref()).ok()
                != serde_json::to_value(Some(request)).ok() =>
        {
            return Err(
                "The stopped update no longer matches its original request."
                    .into(),
            );
        }
        Command::Create(_) => {
            return Err(
                "Check the saved collection status before continuing.".into()
            );
        }
        Command::Compare(request)
            if operation.comparison.as_ref().is_none_or(|comparison| {
                serde_json::to_value(&comparison.request).ok()
                    != serde_json::to_value(request).ok()
            }) =>
        {
            return Err("The stopped comparison no longer matches its original request.".into());
        }
        _ => {}
    }
    Ok(())
}

async fn read_failed_operation(
    api: &std::sync::Arc<dyn crate::infra::services::api::ApiService>,
    failed: &FailedAttempt,
    grant: &DiscoveryAuthority,
) -> Result<DiscoveryOperation, String> {
    network::verify(api, grant).await?;
    let result = network::read_operation(api, failed.command.id()).await;
    network::verify(api, grant).await?;
    let operation = match result {
        Ok(Outcome::Operation(operation)) => operation,
        _ => return Err("Could not verify the stopped request. Check its status when connected; no new request was sent.".into()),
    };
    validate_failed_operation(&operation, failed, grant)?;
    Ok(operation)
}

fn pipeline_supported(
    options: &DiscoveryPipelineOptions,
    caps: &DiscoveryPipelineCapabilities,
) -> bool {
    matches!(caps.version, 1 | 2 | 3)
        && caps.enabled
        && caps.profiles.contains(&options.planner_profile)
        && caps.profiles.contains(&options.selector_profile)
        && (!options.classifier_enabled || caps.classifier_available)
        && options.max_evaluated_candidates <= caps.max_evaluated_candidates
}

fn command_with_profile(
    command: &Command,
    profile: Option<DiscoveryPipelineProfile>,
) -> Option<Command> {
    let mut command = command.clone();
    if let Some(profile) = profile {
        let Command::Discover(request) = &mut command else {
            return None;
        };
        request.pipeline.planner_profile = profile;
        request.pipeline.selector_profile = profile;
    }
    Some(command)
}

fn hosted_model_available(model: &str) -> bool {
    !model.trim().is_empty()
        && !model.starts_with(ferrex_core::infra::intelligence::ASTRA_MODEL)
}

fn discovery_label(profile: Option<DiscoveryPipelineProfile>) -> &'static str {
    match profile {
        Some(DiscoveryPipelineProfile::Hosted) => "Hosted model",
        Some(DiscoveryPipelineProfile::Super) => "Super model",
        _ => "Default model",
    }
}

async fn verify_failed_model(
    api: &std::sync::Arc<dyn crate::infra::services::api::ApiService>,
    command: &Command,
    operation: &DiscoveryOperation,
) -> Result<(), String> {
    let available = match command {
        Command::Discover(request) => {
            let caps = api.discovery_pipeline_capabilities().await.map_err(|_| "Could not check collection builder availability. Refresh models before trying again.")?;
            pipeline_supported(&request.pipeline, &caps)
                && request.target_count <= caps.max_requested_count
        }
        Command::Refine(_) => {
            let caps = api.discovery_pipeline_capabilities().await.map_err(|_| "Could not check collection builder availability. Refresh models before trying again.")?;
            pipeline_supported(&operation.rule.pipeline, &caps)
                && operation.rule.target_count <= caps.max_requested_count
        }
        Command::Compare(request) => {
            let profiles = api.discovery_profiles().await.map_err(|_| "Could not check comparison availability. Refresh models before trying again.")?;
            profiles.iter().any(|profile| match request.profile {
                DiscoveryComparisonProfile::Local => profile.id == "local",
                DiscoveryComparisonProfile::Hosted => {
                    profile.id == "luna"
                        && hosted_model_available(&profile.model)
                }
            })
        }
        Command::Create(_) => false,
    };
    if available {
        Ok(())
    } else {
        Err("The requested model or draft settings are no longer available. Refresh models before trying again.".into())
    }
}

async fn verify_retry_parent(
    api: &std::sync::Arc<dyn crate::infra::services::api::ApiService>,
    command: &Command,
    parent: Option<&DiscoveryOperation>,
    grant: &DiscoveryAuthority,
) -> Result<(), String> {
    let (base_id, base_revision) = match command {
        Command::Refine(request) => {
            (request.base_proposal_id, &request.base_revision)
        }
        Command::Compare(request) => {
            (request.base_proposal_id, &request.base_revision)
        }
        _ => return Ok(()),
    };
    let parent = parent.ok_or("The reviewed results are unavailable. Restore them before trying again.")?;
    network::verify(api, grant).await?;
    let result = network::read_operation(api, parent.request_id).await;
    network::verify(api, grant).await?;
    let fresh = match result {
        Ok(Outcome::Operation(operation)) => operation,
        _ => return Err("Could not verify the reviewed results. Check status before trying again.".into()),
    };
    network::validate_operation(&fresh, grant)?;
    if fresh.request_id != parent.request_id
        || fresh.record.proposal_id != base_id
        || fresh.proposal_revision.as_ref() != Some(base_revision)
        || !reviewable_operation(&fresh)
        || matches!(command, Command::Refine(request) if request.continue_evaluation
            && fresh.record.proposal.as_ref().is_none_or(|proposal| !proposal.can_continue_evaluation()))
    {
        return Err(
            "The reviewed results changed. Review them before trying again."
                .into(),
        );
    }
    Ok(())
}

fn check_failed(
    state: &mut State,
    retry: bool,
    edited: bool,
    profile_override: Option<DiscoveryPipelineProfile>,
) -> Task<DomainMessage> {
    let Some((scope, grant)) = authority(state) else {
        return Task::none();
    };
    let e = &mut state.domains.ui.state.exploration;
    let Some(failed) = e.failed_attempt().cloned() else {
        return Task::none();
    };
    if !e.failed_actions_ready() {
        return Task::none();
    }
    if retry
        && e.failed_binding().as_ref().ok() != Some(&failed.decision_revision)
    {
        e.error = Some("Your results or decisions changed. Review the current request before trying again.".into());
        return Task::none();
    }
    let Some(candidate) =
        command_with_profile(&failed.command, profile_override)
    else {
        return Task::none();
    };
    if retry && !e.failed_command_available(&candidate) {
        e.error = Some("The requested model is unavailable. Refresh models before trying again.".into());
        return Task::none();
    }
    if retry
        && !edited
        && !(if profile_override.is_some() {
            e.failed_primary_retry_available()
        } else {
            e.failed_retry_available()
        })
    {
        return Task::none();
    }
    if retry
        && profile_override.is_some()
        && profile_override != e.failed_primary_profile()
    {
        return Task::none();
    }
    if retry
        && edited
        && !matches!(&failed.command, Command::Discover(request)
        if failed.edited_prompt.as_ref().is_some_and(|prompt|
            !prompt.trim().is_empty() && prompt.trim() != request.prompt.trim()))
    {
        return Task::none();
    }
    e.loading = true;
    e.error = None;
    let epoch = e.epoch;
    let id = failed.command.id();
    let parent = e.current.clone();
    let api = state.api_service.clone();
    Task::perform(
        async move {
            let result = async {
                let operation =
                    read_failed_operation(&api, &failed, &grant).await?;
                if retry {
                    verify_retry_parent(
                        &api,
                        &failed.command,
                        parent.as_ref(),
                        &grant,
                    )
                    .await?;
                    verify_failed_model(&api, &candidate, &operation).await?;
                    network::verify(&api, &grant).await?;
                }
                Ok(Box::new(operation))
            }
            .await;
            Message::FailedChecked {
                epoch,
                id,
                retry,
                edited,
                profile_override,
                result,
            }
        },
        move |message| scoped(scope.clone(), message),
    )
}

fn run_pending(
    state: &mut State,
    submit: bool,
    delayed: bool,
) -> Task<DomainMessage> {
    let Some((scope, grant)) = authority(state) else {
        return Task::none();
    };
    let presentation_session = presentation::SessionBinding::capture(state);
    #[cfg(feature = "discovery-diagnostics")]
    let diagnostic_session = diagnostics::active(state);
    let recorded = state
        .domains
        .ui
        .state
        .exploration
        .pending()
        .and_then(|p| history_bridge::recorded(state, p.command.id()));
    let e = &mut state.domains.ui.state.exploration;
    let (Some(store), Some(journal)) = (e.store.clone(), e.journal.clone())
    else {
        return Task::none();
    };
    let Some(pending) = journal.pending.as_ref() else {
        return Task::none();
    };
    let pending = pending.clone();
    let command = pending.command.clone();
    #[cfg(feature = "discovery-diagnostics")]
    if submit
        && diagnostic_session
        && e.diagnostics.admitted.take() != Some(command.id())
    {
        e.error = Some("Explicit diagnostic admission is required.".into());
        return Task::none();
    }
    #[cfg(feature = "discovery-diagnostics")]
    let diagnostic_admission = if submit && diagnostic_session {
        e.diagnostics.admitted_capabilities.take()
    } else {
        None
    };
    let local_rejection = invalid_continuation(e.current.as_ref(), &command);
    let id = command.id();
    let epoch = e.epoch;
    let activity_read = e
        .presentation
        .activity
        .binding
        .as_ref()
        .filter(|binding| {
            presentation_session.as_ref() == Some(&binding.session)
                && binding.request_id == id
                && !matches!(command, Command::Create(_))
        })
        .map(|binding| {
            (binding.clone(), e.presentation.activity.last_sequence)
        });
    let cancel = pending.cancel_requested;
    let ticket = if submit { store.ticket() } else { 0 };
    let api = state.api_service.clone();
    e.busy = true;
    e.error = None;
    Task::run(
        iced::stream::channel(2, async move |mut output| {
            use futures::SinkExt;
            let outcome = async {
            if delayed {
                tokio::time::sleep(Duration::from_millis(1000)).await;
            }
            if submit {
                match store.write(ticket, journal).await {
                    Ok(true) => {}
                    Ok(false) => return Message::Skipped { epoch, id },
                    Err(error) => {
                        return Message::Outcome {
                            epoch,
                            id,
                            result: Err(error.into()),
                        };
                    }
                }
                if !store.is_current(ticket) {
                    return Message::Skipped { epoch, id };
                }
                if let Some((authority, fact)) = recorded {
                    let _ = output.send(Message::HistoryRecorded { authority, fact }).await;
                }
                // Capability is checked on the connected server, before dispatch.
                if api.discovery_profiles().await.is_err() {
                    return Message::Outcome { epoch, id, result: Err("This server doesn’t support collection drafts.".to_owned().into()) };
                }
            }
            if let Err(error) = network::verify(&api, &grant).await {
                return Message::Outcome {
                    epoch,
                    id,
                    result: Err(error.into()),
                };
            }
            if submit && !store.is_current(ticket) {
                return Message::Skipped { epoch, id };
            }
            #[cfg(feature = "discovery-diagnostics")]
            if let Some((hash, expires)) = diagnostic_admission {
                let caps = api.discovery_pipeline_capabilities().await;
                if expires <= chrono::Utc::now()
                    || caps.as_ref().ok().is_none_or(|caps| {
                        diagnostics::digest(&Some(caps)) != hash
                    })
                {
                    return Message::Outcome { epoch, id, result:Err("Diagnostic capabilities changed or admission expired before dispatch; read status only.".to_owned().into()) };
                }
            }
            let mut activity = None;
            let result = if submit
                && !cancel
                && pending.rejection.is_none()
                && local_rejection.is_none()
            {
                match network::submit(&api, command).await {
                    Err(error) if error.rejection.is_some() => {
                        let mut rejected = pending.clone();
                        rejected.rejection = error.rejection;
                        network::read_pending(&api, &rejected, &grant, None)
                            .await
                    }
                    result => result,
                }
            } else if !submit && !cancel && let Some((binding, after)) = activity_read {
                let (outcome, events) = network::read_with_activity(
                    &api, &pending, local_rejection, binding.run_id, after,
                ).await;
                activity = events.map(|result| {
                    Message::Presentation(presentation::Message::ActivityLoaded {
                        binding, after, result,
                    })
                });
                outcome
            } else {
                network::read_after_verification(&api, &pending, local_rejection).await
            };
            let result = match network::verify(&api, &grant).await {
                Ok(()) => {
                    if let Some(activity) = activity {
                        let _ = output.send(activity).await;
                    }
                    result
                },
                Err(error) => Err(error.into()),
            };
            let result = result.and_then(|outcome| {
                match &outcome {
                    Outcome::Operation(op) => {
                        network::validate_operation(op, &grant)?
                    }
                    Outcome::Created(receipt) if receipt.authority != grant => {
                        return Err("Access to this collection changed."
                            .to_owned()
                            .into());
                    }
                    _ => {}
                }
                Ok(outcome)
            });
            Message::Outcome { epoch, id, result }
            }.await;
            let _ = output.send(outcome).await;
        }),
        move |msg| scoped(scope.clone(), msg),
    )
}

fn begin(state: &mut State, command: Command) -> Task<DomainMessage> {
    #[cfg(feature = "discovery-diagnostics")]
    if diagnostics::hold(state, &command) {
        return Task::none();
    }
    let e = &mut state.domains.ui.state.exploration;
    if e.loading || e.blocked || e.pending().is_some() || e.preview.is_some() {
        e.error = Some(
            "Finish or recover the current request before starting another."
                .into(),
        );
        return Task::none();
    }
    let Some(journal) = e.journal.as_mut() else {
        e.error = Some("Reconnect to build a collection.".into());
        return Task::none();
    };
    journal.pending = Some(Pending {
        command,
        cancel_requested: false,
        rejection: None,
    });
    journal.failed_attempt = None;
    e.presentation.activity = Default::default();
    e.failed_operation = None;
    e.failure_details_open = false;
    e.cancel_sent = false;
    state.domains.search.state.generation =
        state.domains.search.state.generation.wrapping_add(1);
    e.view_generation = Some(state.domains.search.state.generation);
    state.domains.search.state.is_discovering = true;
    state.domains.search.state.is_searching = false;
    state.domains.search.state.error = None;
    history_bridge::capture(state);
    run_pending(state, true, false)
}

fn current_ids(e: &ExplorationState) -> Vec<MediaID> {
    let mut ids: Vec<_> = e
        .current
        .as_ref()
        .and_then(|op| op.record.proposal.as_ref())
        .map(|p| p.choices.iter().map(|c| c.media_id).collect())
        .unwrap_or_default();
    if let Some(journal) =
        e.journal.as_ref().filter(|j| !j.additions.is_empty())
    {
        let mut seen: std::collections::HashSet<_> =
            ids.iter().copied().collect();
        ids.extend(
            journal
                .additions
                .iter()
                .copied()
                .filter(|id| seen.insert(*id)),
        );
    }
    ids
}

// Counts and review use the same ranked membership, including manual additions.
fn included_ids(e: &ExplorationState) -> impl Iterator<Item = MediaID> + '_ {
    current_ids(e).into_iter().filter(|id| !e.is_excluded(*id))
}

/// Asks for the page of considered titles at this place. What is shown keeps
/// its own place until that page is there.
fn browse_considered(
    state: &mut State,
    (cursor, history): Place,
) -> Task<DomainMessage> {
    if state.domains.ui.state.exploration.preview.is_some() {
        return browse_preview_considered(state, (cursor, history));
    }
    let Some((scope, grant)) = authority(state) else {
        return Task::none();
    };
    let e = &mut state.domains.ui.state.exploration;
    if !e.can_edit() || e.considered_loading {
        return Task::none();
    }
    let Some(op) = e.current.as_ref() else {
        return Task::none();
    };
    if op
        .record
        .proposal
        .as_ref()
        .and_then(|p| p.evaluation.as_ref())
        .is_none_or(|snapshot| snapshot.evaluated_count == 0)
    {
        return Task::none();
    }
    let proposal_id = op.record.proposal_id;
    let api = state.api_service.clone();
    let epoch = e.epoch;
    let request_id = Uuid::new_v4();
    let left = e.displayed_considered_place();
    e.considered_from = e.considered.is_some().then_some(left);
    e.considered_history = history;
    e.considered_error = None;
    e.considered_loading = true;
    e.considered_request = Some(request_id);
    e.error = None;
    let journal = e.journal.as_mut().unwrap();
    journal.considered_open = true;
    journal.considered_cursor = cursor.clone();
    let sort = journal.considered_sort;
    Task::batch([
        persist(state),
        Task::perform(
            async move {
                let result = async {
                    network::verify(&api, &grant).await?;
                    let page = api
                        .discovery_considered_page(
                            proposal_id,
                            40,
                            cursor,
                            sort,
                        )
                        .await
                        .map_err(|err| err.to_string())?;
                    network::verify(&api, &grant).await?;
                    Ok(page)
                }
                .await;
                Message::ConsideredLoaded {
                    epoch,
                    request_id,
                    result,
                }
            },
            move |msg| scoped(scope.clone(), msg),
        ),
    ])
}
fn browse_preview_considered(
    state: &mut State,
    (cursor, history): Place,
) -> Task<DomainMessage> {
    let Some((scope, grant)) = authority(state) else {
        return Task::none();
    };
    let e = &mut state.domains.ui.state.exploration;
    if !e.can_browse_considered() {
        return Task::none();
    }
    let Some(binding) = e.preview_binding() else {
        return Task::none();
    };
    if e.preview
        .as_ref()
        .and_then(|op| op.record.proposal.as_ref())
        .and_then(|proposal| proposal.evaluation.as_ref())
        .is_none_or(|snapshot| snapshot.evaluated_count == 0)
    {
        return Task::none();
    }
    if e.preview_pool().is_none() {
        e.preview_considered = Some(PreviewConsidered::new(binding.clone()));
    }
    let pool = e.preview_considered.as_mut().unwrap();
    if pool.loading {
        return Task::none();
    }
    let request_id = Uuid::new_v4();
    let left = (pool.cursor.take(), std::mem::take(&mut pool.history));
    pool.from = pool.page.is_some().then_some(left);
    pool.cursor = cursor.clone();
    pool.history = history;
    e.considered_error = None;
    pool.loading = true;
    pool.request = Some(request_id);
    let sort = pool.sort;
    let epoch = e.epoch;
    e.error = None;
    let api = state.api_service.clone();
    Task::perform(
        async move {
            let result = async {
                network::verify(&api, &grant).await?;
                let page = api
                    .discovery_considered_page(
                        binding.proposal_id,
                        40,
                        cursor,
                        sort,
                    )
                    .await
                    .map_err(|error| error.to_string())?;
                network::verify(&api, &grant).await?;
                Ok(page)
            }
            .await;
            Message::PreviewConsideredLoaded {
                epoch,
                binding,
                request_id,
                result,
            }
        },
        move |message| scoped(scope.clone(), message),
    )
}
fn ensure_considered(state: &mut State) -> Task<DomainMessage> {
    let e = &state.domains.ui.state.exploration;
    if e.preview.is_some() {
        if !view::is_showing(state)
            || e.preview_pool()
                .is_some_and(|pool| pool.page.is_some() || pool.loading)
        {
            return Task::none();
        }
        let e = &mut state.domains.ui.state.exploration;
        e.pause_current_considered();
        e.considered_action = false;
        return browse_preview_considered(state, Place::default());
    }
    if e.considered.is_some() || !e.can_edit() || !view::is_showing(state) {
        return Task::none();
    }
    let place = e.displayed_considered_place();
    state.domains.ui.state.exploration.considered_action = false;
    browse_considered(state, place)
}
fn toggle(ids: &mut Vec<MediaID>, id: MediaID) {
    if let Some(index) = ids.iter().position(|item| *item == id) {
        ids.remove(index);
    } else {
        ids.push(id);
    }
}

pub fn update(state: &mut State, msg: Message) -> DomainUpdateResult {
    use super::search_sessions;
    if matches!(&msg, Message::Presentation(_) | Message::BuildOptions) {
        // Hover/focus/replay must not persist history or move the result route.
        return DomainUpdateResult::task(update_task(state, msg));
    }
    if let Message::HistoryRecorded { authority, fact } = msg {
        return DomainUpdateResult::task(history_bridge::admit(
            state, authority, fact,
        ));
    }
    if let Message::Pane(change) = msg {
        state.domains.settings.resize(change);
        return DomainUpdateResult::task(Task::none());
    }
    let save = !matches!(&msg, Message::Persisted { .. });
    let created_before = state.domains.ui.state.exploration.receipt.is_some();
    let id = state.domains.ui.state.search_sessions.active;
    let task =
        update_task(state, msg).map(move |m| search_sessions::bind(id, m));
    let focus = search_sessions::result_route(state, false)
        .map(move |m| search_sessions::bind(id, m));
    // The verified save remains in its own session. Return outside the
    // session-bound task mapper so navigation keeps its original authority.
    let returned = if !created_before
        && state.domains.ui.state.exploration.receipt.is_some()
    {
        super::channels::personal_root::collection_saved(state, id)
    } else {
        Task::none()
    };
    DomainUpdateResult::task(Task::batch([
        task,
        focus,
        returned,
        if save {
            search_sessions::persist(state)
        } else {
            Task::none()
        },
    ]))
}
fn update_task(state: &mut State, msg: Message) -> Task<DomainMessage> {
    #[cfg(feature = "discovery-diagnostics")]
    if let Message::Diagnostic(envelope) = msg {
        return diagnostics::handle(state, envelope);
    }
    if authority(state).is_none() {
        clear(state);
        return Task::none();
    }
    if state.domains.ui.state.exploration.quarantined.is_some()
        && matches!(
            msg,
            Message::CheckStatus
                | Message::RetryRestore
                | Message::Cancel
                | Message::Retry
        )
    {
        let (scope, grant) = authority(state).unwrap();
        let Some(store) = state.domains.ui.state.exploration.store.clone()
        else {
            return Task::none();
        };
        return retry_restore_from_store(state, scope, grant, store);
    }
    match msg {
        Message::BuildOptions => {
            let options =
                &mut state.domains.ui.state.exploration.build_options_open;
            *options = !*options;
            Task::none()
        }
        Message::Presentation(message) => presentation::update(state, message),
        Message::HistoryRecorded { .. } | Message::Pane(_) => Task::none(),
        #[cfg(feature = "discovery-diagnostics")]
        Message::Diagnostic(_) => {
            unreachable!("handled before authority fence")
        }
        Message::RefreshModels => {
            let Some((scope, grant)) = authority(state) else {
                return Task::none();
            };
            let e = &mut state.domains.ui.state.exploration;
            if e.capabilities_loading {
                return Task::none();
            }
            e.capabilities_loading = true;
            let epoch = e.epoch;
            let api = state.api_service.clone();
            return Task::perform(
                async move {
                    if network::verify(&api, &grant).await.is_err() {
                        return Message::ModelsLoaded {
                            epoch,
                            profiles: vec![],
                            capabilities: None,
                            error: Some(
                                "Reconnect to verify model availability."
                                    .into(),
                            ),
                        };
                    }
                    let (profiles, capabilities, error) =
                        model_availability(&api).await;
                    if network::verify(&api, &grant).await.is_err() {
                        return Message::ModelsLoaded { epoch, profiles: vec![], capabilities: None,
                        error: Some("Access changed while checking models. Reconnect to retry.".into()) };
                    }
                    Message::ModelsLoaded {
                        epoch,
                        profiles,
                        capabilities,
                        error,
                    }
                },
                move |msg| scoped(scope.clone(), msg),
            );
        }
        Message::ModelsLoaded {
            epoch,
            profiles,
            capabilities,
            error,
        } => {
            let e = &mut state.domains.ui.state.exploration;
            if e.epoch != epoch {
                return Task::none();
            }
            e.capabilities_loading = false;
            e.profiles = profiles;
            e.pipeline_capabilities = capabilities;
            e.capabilities_error = error;
            Task::none()
        }
        Message::DiscoverPrimary => {
            let e = &mut state.domains.ui.state.exploration;
            if e.loading
                || e.blocked
                || e.pending().is_some()
                || e.preview.is_some()
            {
                return Task::none();
            }
            let Some(profile) = e.primary_profile() else {
                return Task::none();
            };
            if let Some(journal) = e.journal.as_mut() {
                journal.pipeline.planner_profile = profile;
                journal.pipeline.selector_profile = profile;
            }
            persist(state)
        }
        Message::Classifier(enabled) => {
            let e = &mut state.domains.ui.state.exploration;
            if e.pending().is_none()
                && e.preview.is_none()
                && let Some(options) =
                    e.journal.as_mut().map(|j| &mut j.pipeline)
            {
                options.classifier_enabled = enabled;
            }
            persist(state)
        }
        Message::RequestedCount(value) => {
            let e = &mut state.domains.ui.state.exploration;
            if e.pending().is_none()
                && let Some(journal) = e.journal.as_mut()
            {
                journal.requested_count = value;
            }
            persist(state)
        }
        Message::BrowseConsidered(cursor) => {
            let e = &mut state.domains.ui.state.exploration;
            if !e.can_browse_considered() || e.displayed_considered_loading() {
                return Task::none();
            }
            let (here, mut history) = e.displayed_considered_place();
            let follows = cursor.is_some()
                && e.displayed_considered_page()
                    .is_some_and(|page| page.next_cursor == cursor);
            if follows {
                history.push(here);
            }
            e.begin_considered_action();
            browse_considered(state, (cursor, history))
        }
        Message::PreviousConsidered => {
            let e = &mut state.domains.ui.state.exploration;
            if !e.can_browse_considered() || e.displayed_considered_loading() {
                return Task::none();
            }
            let (_, mut history) = e.displayed_considered_place();
            let Some(cursor) = history.pop() else {
                return Task::none();
            };
            e.begin_considered_action();
            browse_considered(state, (cursor, history))
        }
        Message::ConsideredSort(sort) => {
            let e = &mut state.domains.ui.state.exploration;
            if !e.can_browse_considered() || e.displayed_considered_loading() {
                return Task::none();
            }
            if e.preview.is_none() {
                e.journal.as_mut().unwrap().considered_sort = sort;
                e.considered = None;
                e.considered_results.clear();
            } else if let Some(pool) = e.preview_considered.as_mut() {
                pool.sort = sort;
                pool.page = None;
                pool.results.clear();
            } else {
                return Task::none();
            }
            e.begin_considered_action();
            browse_considered(state, Place::default())
        }
        Message::CloseConsidered => {
            if let Some(journal) =
                state.domains.ui.state.exploration.journal.as_mut()
            {
                journal.considered_open = false;
            }
            persist(state)
        }
        Message::ConsideredLoaded {
            epoch,
            request_id,
            result,
        } => {
            let e = &mut state.domains.ui.state.exploration;
            if e.preview.is_some()
                || e.epoch != epoch
                || e.considered_request != Some(request_id)
            {
                return Task::none();
            }
            e.considered_loading = false;
            e.considered_request = None;
            match result {
                Ok(page) => {
                    let Some(op) = e.current.as_ref() else {
                        return Task::none();
                    };
                    if op.record.proposal_id != page.proposal_id
                        || op.proposal_revision.as_ref()
                            != Some(&page.proposal_revision)
                        || page.version != 1
                        || op
                            .record
                            .proposal
                            .as_ref()
                            .and_then(|p| p.evaluation.as_ref())
                            .is_none_or(|snapshot| {
                                snapshot.revision != page.evidence_revision
                            })
                    {
                        e.fail_considered("These considered titles belong to different results. Reopen the current results.");
                        e.stay_on_considered();
                        return persist(state);
                    }
                    let additions = &e.journal.as_ref().unwrap().additions;
                    e.considered_cards.retain(|id, _| additions.contains(id));
                    for item in &page.items {
                        e.considered_cards.insert(item.media_id, item.clone());
                    }
                    e.considered_detail = None;
                    e.considered = Some(page);
                    e.project_considered();
                    // Selected and unclassified rows are never displayed as
                    // alternatives. Advance empty pages without requiring an
                    // opening gesture, retaining the server's stored cursor.
                    if e.preview.is_none()
                        && e.considered_results.is_empty()
                        && let Some(page) = &e.considered
                        && let Some(next) = page.next_cursor.clone()
                    {
                        let cursor = e
                            .journal
                            .as_ref()
                            .unwrap()
                            .considered_cursor
                            .clone();
                        if page.items.is_empty()
                            || cursor.as_ref() == Some(&next)
                            || e.considered_skipped
                                .contains(&Some(next.clone()))
                            || e.considered_skipped.len() >= page.total
                        {
                            e.fail_considered("The stored candidates could not advance. Reload these results.");
                            return Task::none();
                        }
                        e.considered_skipped.insert(cursor);
                        let history = e.considered_history.clone();
                        return browse_considered(state, (Some(next), history));
                    }
                }
                Err(error) => {
                    e.fail_considered(error);
                    e.stay_on_considered();
                    return persist(state);
                }
            }
            Task::none()
        }
        Message::PreviewConsideredLoaded {
            epoch,
            binding,
            request_id,
            result,
        } => {
            let e = &mut state.domains.ui.state.exploration;
            if e.epoch != epoch
                || e.preview_binding().as_ref() != Some(&binding)
                || e.preview_pool()
                    .is_none_or(|pool| pool.request != Some(request_id))
            {
                return Task::none();
            }
            let primary: Vec<_> = e
                .preview
                .as_ref()
                .and_then(|op| op.record.proposal.as_ref())
                .map(|proposal| {
                    proposal
                        .choices
                        .iter()
                        .map(|choice| choice.media_id)
                        .collect()
                })
                .unwrap_or_default();
            let pool = e.preview_considered.as_mut().unwrap();
            pool.loading = false;
            pool.request = None;
            let page = match result {
                Ok(page) if binding.matches_page(&page) => page,
                Ok(_) => {
                    pool.stay();
                    e.fail_considered("These considered titles belong to different preview results. Reload the preview.");
                    return Task::none();
                }
                Err(error) => {
                    pool.stay();
                    e.fail_considered(error);
                    return Task::none();
                }
            };
            pool.cards = page
                .items
                .iter()
                .map(|item| (item.media_id, item.clone()))
                .collect();
            pool.results = page
                .items
                .iter()
                .filter(|item| {
                    (item.classified || item.deterministic_match)
                        && !item.selected
                        && !primary.contains(&item.media_id)
                })
                .map(|item| {
                    (item.media_id, SearchService::considered_result(item))
                })
                .collect();
            pool.page = Some(page);
            if pool.results.is_empty()
                && let Some(page) = &pool.page
                && let Some(next) = page.next_cursor.clone()
            {
                if page.items.is_empty()
                    || pool.cursor.as_ref() == Some(&next)
                    || pool.skipped.contains(&Some(next.clone()))
                    || pool.skipped.len() >= page.total
                {
                    e.fail_considered("The stored preview candidates could not advance. Reload the preview.");
                    return Task::none();
                }
                pool.skipped.insert(pool.cursor.clone());
                let place = (Some(next), pool.history.clone());
                return browse_preview_considered(state, place);
            }
            Task::none()
        }
        Message::AddConsidered(id) => {
            let e = &mut state.domains.ui.state.exploration;
            if !e.can_edit()
                || !e.considered_cards.contains_key(&id)
                || e.is_excluded(id)
            {
                return Task::none();
            }
            let choices: Vec<_> = e
                .current
                .as_ref()
                .and_then(|op| op.record.proposal.as_ref())
                .map(|p| p.choices.iter().map(|c| c.media_id).collect())
                .unwrap_or_default();
            let journal = e.journal.as_mut().unwrap();
            if let Some(save) = journal.save.as_mut() {
                toggle(&mut save.reviewed, id);
                save.pinned.retain(|id| save.reviewed.contains(id));
                if !choices.contains(&id)
                    && save.reviewed.contains(&id)
                    && !journal.additions.contains(&id)
                {
                    journal.additions.push(id);
                }
                let order: Vec<_> =
                    choices.iter().chain(&journal.additions).copied().collect();
                save.reviewed.sort_by_key(|id| {
                    order
                        .iter()
                        .position(|item| item == id)
                        .unwrap_or(order.len())
                });
            } else if !choices.contains(&id) {
                toggle(&mut journal.additions, id);
                if !journal.additions.contains(&id) {
                    journal.keeps.retain(|kept| *kept != id);
                    journal.excluded.retain(|excluded| *excluded != id);
                    if let Some(draft) = journal.draft.as_mut() {
                        if matches!(&draft.target,
                            DiscoveryRefinementTarget::Title { media_id }
                            | DiscoveryRefinementTarget::Quality { media_id, .. }
                            if *media_id == id)
                        {
                            draft.target = DiscoveryRefinementTarget::Results;
                        }
                        if let DiscoveryRefinementScope::Selection {
                            media_ids,
                        } = &mut draft.scope
                        {
                            media_ids.retain(|selected| *selected != id);
                        }
                    }
                }
            }
            persist(state)
        }
        Message::AddConsideredPage => {
            let e = &mut state.domains.ui.state.exploration;
            if !e.can_edit() {
                return Task::none();
            }
            let Some(page) = &e.considered else {
                return Task::none();
            };
            let ids: Vec<_> = page
                .items
                .iter()
                .filter(|item| e.is_secondary_candidate(item))
                .filter(|item| {
                    crate::domains::search::types::SearchMediaTab::for_id(
                        item.media_id,
                    ) == state.domains.search.state.media_tab
                })
                .map(|item| item.media_id)
                .collect();
            let choices: Vec<_> = e
                .current
                .as_ref()
                .and_then(|op| op.record.proposal.as_ref())
                .map(|p| p.choices.iter().map(|c| c.media_id).collect())
                .unwrap_or_default();
            let journal = e.journal.as_mut().unwrap();
            for id in ids {
                if journal.excluded.contains(&id) {
                    continue;
                }
                if !choices.contains(&id) && !journal.additions.contains(&id) {
                    journal.additions.push(id);
                }
                if let Some(save) = journal.save.as_mut()
                    && !save.reviewed.contains(&id)
                {
                    save.reviewed.push(id);
                }
            }
            if let Some(save) = journal.save.as_mut() {
                let order: Vec<_> =
                    choices.iter().chain(&journal.additions).copied().collect();
                save.reviewed.sort_by_key(|id| {
                    order
                        .iter()
                        .position(|item| item == id)
                        .unwrap_or(order.len())
                });
            }
            persist(state)
        }
        Message::InspectConsidered(id) => {
            let e = &mut state.domains.ui.state.exploration;
            if e.considered_cards.contains_key(&id) {
                e.considered_detail =
                    (e.considered_detail != Some(id)).then_some(id);
            }
            Task::none()
        }
        Message::EditInterpretation => {
            update_task(state, Message::Refine(None))
        }
        Message::Loaded { epoch, result } => {
            let e = &mut state.domains.ui.state.exploration;
            if e.epoch != epoch {
                return Task::none();
            }
            e.loading = false;
            let restoring_history = e.restoring_history;
            match result {
                Err(error) => {
                    e.blocked = true;
                    e.error = Some(error);
                    return Task::none();
                }
                Ok(restored) => {
                    e.restoring_history = false;
                    let restored = *restored;
                    e.blocked = restored.quarantined.is_some();
                    e.quarantined = restored.quarantined;
                    e.error = restored.notice;
                    if restored.reset || e.blocked {
                        e.start_after_load = None;
                        state.domains.search.state.discovery = None;
                        state.domains.search.state.results.clear();
                        state.domains.search.state.is_discovering = false;
                    }
                    e.journal = Some(restored.journal);
                    e.presentation.clear();
                    e.current = restored.current;
                    e.preview = restored.preview;
                    if e.preview.is_some() {
                        e.pause_current_considered();
                    }
                    e.preview_considered = None;
                    e.receipt = restored.receipt;
                    e.failed_operation = restored.failed_operation;
                    e.failure_details_open = false;
                    e.profiles = restored.profiles;
                    e.pipeline_capabilities = restored.pipeline_capabilities;
                    e.capabilities_error = restored.capabilities_error;
                    e.considered_cards = restored.considered_cards;
                }
            }
            if state.domains.ui.state.exploration.blocked {
                return Task::none();
            }
            if restoring_history {
                let e = &mut state.domains.ui.state.exploration;
                if e.displayed().is_none()
                    && e.pending().is_none()
                    && e.failed_attempt().is_none()
                    && e.receipt.is_none()
                    && e.error.is_none()
                {
                    e.error = Some("This draft has no readable result reference. The original history entry was preserved.".into());
                }
            }
            let start =
                state.domains.ui.state.exploration.start_after_load.take();
            if start == Some(state.domains.search.state.generation) {
                let ui = &mut state.domains.ui.state;
                if let Some(count) = ui
                    .channels
                    .personal
                    .builder
                    .collection_count(ui.search_sessions.active)
                    && let Some(journal) = &mut ui.exploration.journal
                {
                    journal.requested_count = count.to_string();
                }
                return update_task(state, Message::Start);
            }
            if restoring_history
                || state.domains.search.state.query.trim().is_empty()
            {
                if let Some(prompt) = state
                    .domains
                    .ui
                    .state
                    .exploration
                    .failed_attempt()
                    .and_then(|failed| match &failed.command {
                        Command::Discover(request) => {
                            Some(request.prompt.clone())
                        }
                        _ => None,
                    })
                {
                    state.domains.search.state.query = prompt.clone();
                } else {
                    show_results(state, true);
                }
            }
            Task::batch([
                persist(state),
                run_pending(state, false, false),
                ensure_considered(state),
            ])
        }
        Message::HistoryPrepared { epoch, result } => {
            if epoch != state.domains.ui.state.exploration.epoch {
                return Task::none();
            }
            if let Err(error) = result {
                let e = &mut state.domains.ui.state.exploration;
                e.loading = false;
                e.blocked = true;
                e.error = Some(error);
                return Task::none();
            }
            let Some((scope, grant)) = authority(state) else {
                return Task::none();
            };
            let Some(store) = state.domains.ui.state.exploration.store.clone()
            else {
                return Task::none();
            };
            restore_from_store(state, scope, grant, store)
        }
        Message::Persisted { epoch, result } => {
            let e = &mut state.domains.ui.state.exploration;
            if e.epoch == epoch
                && let Err(error) = result
            {
                e.error = Some(error);
            }
            Task::none()
        }
        Message::Skipped { epoch, id } => {
            let e = &mut state.domains.ui.state.exploration;
            if e.epoch != epoch
                || e.pending().is_none_or(|p| p.command.id() != id)
            {
                return Task::none();
            }
            // A newer durable decision superseded dispatch before any request.
            if e.pending().is_some_and(|p| p.cancel_requested) {
                e.journal.as_mut().unwrap().pending = None;
                e.busy = false;
                state.domains.search.state.is_discovering = false;
                return persist(state);
            }
            e.busy = false;
            Task::none()
        }
        Message::Outcome { epoch, id, result } => {
            finish(state, epoch, id, result)
        }
        Message::RejectionArchived {
            epoch,
            id,
            journal,
            reason,
            result,
        } => {
            let e = &mut state.domains.ui.state.exploration;
            if e.epoch != epoch
                || e.pending().is_none_or(|pending| pending.command.id() != id)
            {
                return Task::none();
            }
            e.busy = false;
            match result {
                Ok(true) => {
                    e.journal = Some(journal);
                    e.error = Some(reason);
                    state.domains.search.state.is_discovering = false;
                }
                Ok(false) => {
                    e.error = Some(
                        "Recovery was superseded. Check status again.".into(),
                    )
                }
                Err(error) => {
                    e.error = Some(format!(
                        "Could not save request recovery. {error}"
                    ))
                }
            }
            Task::none()
        }
        Message::FailureArchived {
            epoch,
            id,
            journal,
            operation,
            result,
        } => {
            let e = &mut state.domains.ui.state.exploration;
            if e.epoch != epoch
                || e.pending().is_none_or(|pending| pending.command.id() != id)
            {
                return Task::none();
            }
            e.busy = false;
            match result {
                Ok(true) => {
                    e.journal = Some(*journal);
                    e.failed_operation = Some(*operation);
                    e.failure_details_open = false;
                    e.error = None;
                }
                Ok(false) => e.error = Some("Saving the stopped request was superseded. Check status again.".into()),
                Err(error) => e.error = Some(format!("Could not save the stopped request. Check status to recover it. {error}")),
            }
            Task::none()
        }
        Message::CheckFailed => check_failed(state, false, false, None),
        Message::RetryFailed => check_failed(state, true, false, None),
        Message::RetryFailedWithPrimary => {
            let profile =
                state.domains.ui.state.exploration.failed_primary_profile();
            if profile.is_none() {
                return Task::none();
            }
            check_failed(state, true, false, profile)
        }
        Message::SubmitEditedFailed => {
            let e = &state.domains.ui.state.exploration;
            let profile = e
                .failed_attempt()
                .filter(|failed| !e.failed_command_available(&failed.command))
                .and_then(|_| e.failed_primary_profile());
            check_failed(state, true, true, profile)
        }
        Message::FailedChecked {
            epoch,
            id,
            retry,
            edited,
            profile_override,
            result,
        } => {
            let e = &mut state.domains.ui.state.exploration;
            if e.epoch != epoch
                || e.failed_attempt()
                    .is_none_or(|failed| failed.command.id() != id)
            {
                return Task::none();
            }
            e.loading = false;
            let operation = match result {
                Ok(operation) => operation,
                Err(error) => {
                    e.error = Some(error);
                    return Task::none();
                }
            };
            e.failed_operation = Some(*operation);
            if !retry {
                return Task::none();
            }
            let failed = e.failed_attempt().unwrap().clone();
            let Some(candidate) =
                command_with_profile(&failed.command, profile_override)
            else {
                return Task::none();
            };
            if e.failed_binding().as_ref().ok()
                != Some(&failed.decision_revision)
                || !e.failed_command_available(&candidate)
                || (profile_override.is_some()
                    && profile_override != e.failed_primary_profile())
                || (!edited
                    && !(if profile_override.is_some() {
                        e.failed_primary_retry_available()
                    } else {
                        e.failed_retry_available()
                    }))
            {
                e.error = Some("Your results, decisions or available models changed. Review the request before trying again.".into());
                return Task::none();
            }
            let mut command = candidate;
            let fresh_id = Uuid::now_v7();
            match &mut command {
                Command::Discover(request) => {
                    request.request_id = fresh_id;
                    if edited {
                        let Some(prompt) = failed.edited_prompt else {
                            return Task::none();
                        };
                        if prompt.len() > 2048 {
                            e.error = Some(
                                "Keep the request within 2048 bytes.".into(),
                            );
                            return Task::none();
                        }
                        if prompt.trim().is_empty()
                            || prompt.trim() == request.prompt.trim()
                        {
                            return Task::none();
                        }
                        request.prompt = prompt.trim().into();
                    }
                    state.domains.search.state.query = request.prompt.clone();
                }
                Command::Refine(request) => request.request_id = fresh_id,
                Command::Compare(request) => request.request_id = fresh_id,
                Command::Create(_) => return Task::none(),
            }
            begin(state, command)
        }
        Message::EditFailed => {
            let e = &mut state.domains.ui.state.exploration;
            if !e.failed_actions_ready() {
                return Task::none();
            }
            let Some(failed) = e
                .journal
                .as_mut()
                .and_then(|journal| journal.failed_attempt.as_mut())
            else {
                return Task::none();
            };
            if let Command::Discover(request) = &failed.command {
                failed.edited_prompt = Some(request.prompt.clone());
                return Task::batch([
                    persist(state),
                    crate::common::input_focus::search(
                        state,
                        view::FAILED_INPUT,
                    ),
                ]);
            }
            // A refinement retains its existing contextual editor and decisions.
            if matches!(failed.command, Command::Refine(_)) {
                if e.journal
                    .as_ref()
                    .is_some_and(|journal| journal.draft.is_some())
                {
                    return crate::common::input_focus::search(
                        state,
                        view::REFINEMENT_INPUT,
                    );
                }
                return update_task(state, Message::Refine(None));
            }
            Task::none()
        }
        Message::FailedPrompt(prompt) => {
            let e = &mut state.domains.ui.state.exploration;
            if e.failed_actions_ready()
                && let Some(failed) = e
                    .journal
                    .as_mut()
                    .and_then(|journal| journal.failed_attempt.as_mut())
                && failed.edited_prompt.is_some()
            {
                failed.edited_prompt = Some(prompt);
            }
            persist(state)
        }
        Message::CancelFailedEdit => {
            let e = &mut state.domains.ui.state.exploration;
            if e.failed_actions_ready()
                && let Some(failed) = e
                    .journal
                    .as_mut()
                    .and_then(|journal| journal.failed_attempt.as_mut())
            {
                failed.edited_prompt = None;
            }
            persist(state)
        }
        Message::FailureDetails => {
            let e = &mut state.domains.ui.state.exploration;
            e.failure_details_open = !e.failure_details_open;
            Task::none()
        }
        Message::RetryRestore => {
            let (scope, grant) = authority(state).unwrap();
            if let Some(store) =
                state.domains.ui.state.exploration.store.clone()
            {
                retry_restore_from_store(state, scope, grant, store)
            } else {
                clear(state);
                initialize(state)
            }
        }
        Message::Start => {
            if state.domains.ui.state.exploration.current.is_some()
                && state.domains.ui.state.exploration.journal.is_none()
            {
                clear(state);
            }
            if state.domains.ui.state.exploration.journal.is_none()
                || state.domains.ui.state.exploration.loading
            {
                let task = initialize(state);
                state.domains.ui.state.exploration.start_after_load =
                    Some(state.domains.search.state.generation);
                return task;
            }
            let e = &state.domains.ui.state.exploration;
            if e.blocked || e.quarantined.is_some() {
                return Task::none();
            }
            let Some(profile) = e.primary_profile() else {
                state.domains.ui.state.exploration.error = Some(
                    "The builder is unavailable. Refresh models to try again."
                        .into(),
                );
                return Task::none();
            };
            // Historical commands/proposals retain their original profile. New
            // generation uses the preferred profile advertised by this server.
            if let Some(options) = state
                .domains
                .ui
                .state
                .exploration
                .journal
                .as_mut()
                .map(|journal| &mut journal.pipeline)
            {
                options.planner_profile = profile;
                options.selector_profile = profile;
            }
            let search = &state.domains.search.state;
            if search.query.trim().is_empty() {
                return Task::none();
            }
            let mut filters = search.filters.clone();
            if let Some(library) = search.library_id {
                if !filters.library_ids.is_empty()
                    && !filters.library_ids.contains(&library.0)
                {
                    state.domains.ui.state.exploration.error =
                        Some("Choose a matching library filter first.".into());
                    return Task::none();
                }
                filters.library_ids = vec![library.0];
            }
            let hard = match ferrex_player_search::service::discovery_filters(
                &filters,
            ) {
                Ok(filters) => filters,
                Err(error) => {
                    state.domains.ui.state.exploration.error =
                        Some(error.to_string());
                    return Task::none();
                }
            };
            let request = DiscoveryRequest {
                request_id: Uuid::now_v7(),
                prompt: search.query.trim().into(),
                library_ids: filters
                    .library_ids
                    .iter()
                    .copied()
                    .map(ferrex_model::LibraryId)
                    .collect(),
                filters: hard,
                reference_media_ids: vec![],
                pinned_media_ids: vec![],
                target_count: match state
                    .domains
                    .ui
                    .state
                    .exploration
                    .journal
                    .as_ref()
                    .unwrap()
                    .requested_count
                    .parse::<usize>()
                {
                    Ok(count) if (1..=10000).contains(&count) => count,
                    _ => {
                        state.domains.ui.state.exploration.error = Some(
                            "Choose a number of titles from 1 to 10000.".into(),
                        );
                        return Task::none();
                    }
                },
                pipeline: state
                    .domains
                    .ui
                    .state
                    .exploration
                    .journal
                    .as_ref()
                    .unwrap()
                    .pipeline
                    .clone(),
                use_watch_history: false,
                language: None,
            };
            begin(state, Command::Discover(request))
        }
        Message::Resume => {
            show_results(state, true);
            ensure_considered(state)
        }
        Message::Keep(id) | Message::Exclude(id) => {
            let keep = matches!(msg, Message::Keep(_));
            let e = &mut state.domains.ui.state.exploration;
            if !e.can_edit() || !current_ids(e).contains(&id) {
                return Task::none();
            }
            let journal = e.journal.as_mut().unwrap();
            if keep {
                journal.excluded.retain(|item| *item != id);
                toggle(&mut journal.keeps, id);
                if journal.keeps.contains(&id)
                    && let Some(draft) = journal.draft.as_mut()
                    && let DiscoveryRefinementScope::Selection { media_ids } =
                        &mut draft.scope
                {
                    media_ids.retain(|selected| *selected != id);
                }
            } else if !journal.keeps.contains(&id) {
                toggle(&mut journal.excluded, id);
                if journal.excluded.contains(&id)
                    && let Some(save) = journal.save.as_mut()
                {
                    save.reviewed.retain(|reviewed| *reviewed != id);
                    save.pinned.retain(|pinned| *pinned != id);
                }
            }
            show_results(state, true);
            persist(state)
        }
        Message::Refine(target) => {
            let e = &mut state.domains.ui.state.exploration;
            if !e.can_edit()
                || e.journal.as_ref().is_some_and(|j| j.save.is_some())
            {
                return Task::none();
            }
            if target.is_some_and(|id| !current_ids(e).contains(&id)) {
                return Task::none();
            }
            let journal = e.journal.as_mut().unwrap();
            journal.save = None;
            let existing = journal
                .draft
                .take()
                .filter(|d| target.is_none() && d.is_follow_up());
            journal.draft = existing.or_else(|| {
                Some(RefinementDraft {
                    target: target.map_or(
                        DiscoveryRefinementTarget::Results,
                        |media_id| DiscoveryRefinementTarget::Title {
                            media_id,
                        },
                    ),
                    scope: DiscoveryRefinementScope::Remaining,
                    instruction: String::new(),
                })
            });
            Task::batch([
                persist(state),
                crate::common::input_focus::search(
                    state,
                    view::REFINEMENT_INPUT,
                ),
            ])
        }
        Message::CloseRefine => {
            if state.domains.ui.state.exploration.can_edit() {
                state
                    .domains
                    .ui
                    .state
                    .exploration
                    .journal
                    .as_mut()
                    .unwrap()
                    .draft = None;
            }
            persist(state)
        }
        Message::Select(id) => {
            let e = &mut state.domains.ui.state.exploration;
            if !e.can_edit() || !current_ids(e).contains(&id) || e.is_kept(id) {
                return Task::none();
            }
            if let Some(draft) =
                e.journal.as_mut().and_then(|j| j.draft.as_mut())
            {
                if let DiscoveryRefinementScope::Selection { media_ids } =
                    &mut draft.scope
                {
                    toggle(media_ids, id);
                }
            }
            persist(state)
        }
        Message::SelectionScope(selection) => {
            let e = &mut state.domains.ui.state.exploration;
            if !e.can_edit() {
                return Task::none();
            }
            if let Some(draft) =
                e.journal.as_mut().and_then(|j| j.draft.as_mut())
            {
                let selects = matches!(
                    draft.scope,
                    DiscoveryRefinementScope::Selection { .. }
                );
                // Another press on the chosen one keeps what was selected.
                if selects != selection {
                    draft.scope = if selection {
                        DiscoveryRefinementScope::Selection {
                            media_ids: vec![],
                        }
                    } else {
                        DiscoveryRefinementScope::Remaining
                    };
                }
            }
            persist(state)
        }
        Message::Target(target) => {
            let e = &mut state.domains.ui.state.exploration;
            if !e.can_edit() {
                return Task::none();
            }
            let id = match &target {
                DiscoveryRefinementTarget::Results => None,
                DiscoveryRefinementTarget::Title { media_id }
                | DiscoveryRefinementTarget::Quality { media_id, .. } => {
                    Some(*media_id)
                }
            };
            if id.is_some_and(|id| !current_ids(e).contains(&id)) {
                return Task::none();
            }
            if let Some(draft) =
                e.journal.as_mut().and_then(|j| j.draft.as_mut())
            {
                draft.target = target;
            }
            persist(state)
        }
        Message::FollowUp {
            request_id,
            instruction,
        } => {
            let e = &mut state.domains.ui.state.exploration;
            if !e.can_edit()
                || e.current
                    .as_ref()
                    .is_none_or(|op| op.request_id != request_id)
            {
                return Task::none();
            }
            let journal = e.journal.as_mut().unwrap();
            if journal.save.is_some()
                || journal
                    .draft
                    .as_ref()
                    .is_some_and(|draft| !draft.is_follow_up())
            {
                return Task::none();
            }
            journal.draft =
                (!instruction.is_empty()).then_some(RefinementDraft {
                    target: DiscoveryRefinementTarget::Results,
                    scope: DiscoveryRefinementScope::Remaining,
                    instruction,
                });
            persist(state)
        }
        Message::Instruction(instruction) => {
            let e = &mut state.domains.ui.state.exploration;
            if !e.can_edit() {
                return Task::none();
            }
            if let Some(draft) =
                e.journal.as_mut().and_then(|j| j.draft.as_mut())
            {
                draft.instruction = instruction;
            }
            persist(state)
        }
        Message::Continue | Message::SubmitRefinement => {
            let continuing = matches!(msg, Message::Continue);
            let e = &state.domains.ui.state.exploration;
            if !e.can_edit() {
                return Task::none();
            }
            if !e.current.as_ref().is_some_and(|operation| {
                e.pipeline_available(&operation.rule.pipeline)
            }) {
                state.domains.ui.state.exploration.error = Some(
                    "The model used for these results is unavailable.".into(),
                );
                return Task::none();
            }
            if continuing && !e.can_continue() {
                state.domains.ui.state.exploration.error =
                    Some("No saved evaluation for these results.".into());
                return Task::none();
            }
            let journal = e.journal.as_ref().unwrap();
            let draft = if continuing {
                RefinementDraft {
                    target: DiscoveryRefinementTarget::Results,
                    scope: DiscoveryRefinementScope::Remaining,
                    instruction: String::new(),
                }
            } else {
                let Some(draft) = journal.draft.clone() else {
                    return Task::none();
                };
                draft
            };
            if !continuing
                && e.current
                    .as_ref()
                    .is_some_and(|op| op.rule.steering.len() >= 8)
            {
                state.domains.ui.state.exploration.error =
                    Some("Start a new draft to make more changes.".into());
                return Task::none();
            }
            if draft.instruction.len() > 512 {
                state.domains.ui.state.exploration.error =
                    Some("Keep the direction within 512 bytes.".into());
                return Task::none();
            }
            if matches!(&draft.target, DiscoveryRefinementTarget::Quality { quality, .. } if quality.len() > 160)
            {
                state.domains.ui.state.exploration.error =
                    Some("Keep the quality within 160 bytes.".into());
                return Task::none();
            }
            if (!continuing && draft.instruction.trim().is_empty())
                || matches!(&draft.target, DiscoveryRefinementTarget::Quality { quality, .. } if quality.trim().is_empty())
            {
                return Task::none();
            }
            let op = e.current.as_ref().unwrap();
            let Some(base_revision) = op.proposal_revision.clone() else {
                return Task::none();
            };
            let ids = current_ids(e);
            let exclusions: Vec<_> = journal
                .excluded
                .iter()
                .copied()
                .filter(|id| ids.contains(id))
                .collect();
            if let DiscoveryRefinementScope::Selection { media_ids } =
                &draft.scope
            {
                if media_ids.is_empty()
                    || exclusions.iter().any(|id| !media_ids.contains(id))
                {
                    state.domains.ui.state.exploration.error = Some("Include excluded titles in the selection, or refine the remaining suggestions.".into());
                    return Task::none();
                }
            }
            let request = DiscoveryRefinementRequest {
                request_id: Uuid::now_v7(),
                continue_evaluation: continuing,
                base_proposal_id: op.record.proposal_id,
                base_revision,
                scope: draft.scope.clone(),
                steering: DiscoverySteering {
                    target: draft.target.clone(),
                    instruction: draft.instruction.trim().into(),
                },
                keep_media_ids: {
                    let mut retained = journal.keeps.clone();
                    for id in &journal.additions {
                        let editable = matches!(&draft.scope, DiscoveryRefinementScope::Selection { media_ids } if media_ids.contains(id));
                        if !editable
                            && !journal.excluded.contains(id)
                            && !retained.contains(id)
                        {
                            retained.push(*id);
                        }
                    }
                    retained
                },
                exclude_media_ids: exclusions,
                reviewed_media_ids: (!journal.additions.is_empty())
                    .then(|| ids.clone()),
            };
            begin(state, Command::Refine(request))
        }
        Message::CompareLocal | Message::CompareHosted => {
            let profile = match msg {
                Message::CompareHosted => DiscoveryComparisonProfile::Hosted,
                _ => DiscoveryComparisonProfile::Local,
            };
            let e = &state.domains.ui.state.exploration;
            if !e.comparison_ready(profile) {
                return Task::none();
            }
            let op = e.current.as_ref().unwrap();
            let Some(base_revision) = op.proposal_revision.clone() else {
                return Task::none();
            };
            begin(
                state,
                Command::Compare(DiscoveryComparisonRequest {
                    request_id: Uuid::now_v7(),
                    base_proposal_id: op.record.proposal_id,
                    base_revision,
                    profile,
                }),
            )
        }
        Message::Apply => {
            let e = &mut state.domains.ui.state.exploration;
            if e.pending().is_some() {
                return Task::none();
            }
            let Some(preview) = e.preview.as_ref() else {
                return Task::none();
            };
            let choices = preview.record.proposal.as_ref().map(|p| &p.choices);
            let journal = e.journal.as_ref().unwrap();
            if journal.keeps.iter().any(|id| {
                choices.is_none_or(|items| {
                    !items.iter().any(|c| c.media_id == *id)
                })
            }) || journal.excluded.iter().any(|id| {
                choices.is_some_and(|items| {
                    items.iter().any(|c| c.media_id == *id)
                })
            }) {
                e.error = Some("These results changed a kept or excluded title. Cancel to retain your decisions.".into());
                return Task::none();
            }
            let preview = e.preview.take().unwrap();
            let journal = e.journal.as_mut().unwrap();
            journal.current_request = Some(preview.request_id);
            journal.preview_request = None;
            journal.excluded = preview.rule.filters.exclude_media_ids.clone();
            journal.draft = None;
            journal.save = None;
            journal.scroll_y = 0.0;
            journal.selected = None;
            journal.additions.clear();
            journal.considered_cursor = None;
            e.considered = None;
            e.considered_results.clear();
            e.considered_cards.clear();
            e.considered_history.clear();
            e.considered_skipped.clear();
            e.considered_request = None;
            e.considered_loading = false;
            e.preview_considered = None;
            e.current = Some(preview);
            show_results(state, false);
            Task::batch([persist(state), ensure_considered(state)])
        }
        Message::Cancel => cancel(state),
        Message::CheckStatus => run_pending(state, false, false),
        Message::Retry => run_pending(state, true, false),
        Message::ReviewSave => {
            let asks = crate::common::input_focus::search(
                state,
                view::SAVE_TITLE_INPUT,
            );
            if view::hides_save(state) {
                state.domains.settings.reopen(&view::SAVE_SEAM);
                return asks;
            }
            let ui = &state.domains.ui.state;
            let suggested_title = ui
                .channels
                .personal
                .builder
                .collection_context(ui.search_sessions.active)
                .map(|(_, title)| title.to_owned());
            let e = &mut state.domains.ui.state.exploration;
            if !e.can_edit()
                || e.journal.as_ref().is_some_and(|j| j.save.is_some())
            {
                return Task::none();
            }
            let reviewed: Vec<_> = included_ids(e).collect();
            if reviewed.is_empty() {
                return Task::none();
            }
            let journal = e.journal.as_mut().unwrap();
            journal.draft = None;
            journal.save = Some(SaveDraft {
                title: suggested_title.unwrap_or_else(|| {
                    e.current
                        .as_ref()
                        .unwrap()
                        .rule
                        .prompt
                        .chars()
                        .take(100)
                        .collect()
                }),
                reviewed,
                pinned: vec![],
                automatic: false,
                interval_minutes: 1440,
            });
            // Somebody may have pushed the form of another draft shut.
            state.domains.settings.reopen(&view::SAVE_SEAM);
            Task::batch([persist(state), asks])
        }
        Message::CloseSave => {
            if state.domains.ui.state.exploration.can_edit() {
                state
                    .domains
                    .ui
                    .state
                    .exploration
                    .journal
                    .as_mut()
                    .unwrap()
                    .save = None;
            }
            persist(state)
        }
        Message::SaveTitle(title) => {
            let e = &mut state.domains.ui.state.exploration;
            if e.can_edit()
                && let Some(save) =
                    e.journal.as_mut().and_then(|j| j.save.as_mut())
            {
                save.title = title;
            }
            persist(state)
        }
        Message::SaveMember(id) => {
            let e = &mut state.domains.ui.state.exploration;
            let order = current_ids(e);
            if e.can_edit()
                && current_ids(e).contains(&id)
                && !e.is_excluded(id)
                && let Some(save) =
                    e.journal.as_mut().and_then(|j| j.save.as_mut())
            {
                toggle(&mut save.reviewed, id);
                save.reviewed.sort_by_key(|id| {
                    order
                        .iter()
                        .position(|item| item == id)
                        .unwrap_or(order.len())
                });
                save.pinned.retain(|id| save.reviewed.contains(id));
            }
            persist(state)
        }
        Message::SavePin(id) => {
            let e = &mut state.domains.ui.state.exploration;
            if e.can_edit()
                && let Some(save) =
                    e.journal.as_mut().and_then(|j| j.save.as_mut())
                && save.reviewed.contains(&id)
            {
                toggle(&mut save.pinned, id);
            }
            persist(state)
        }
        Message::Automatic(automatic) => {
            let e = &mut state.domains.ui.state.exploration;
            let supports_automatic = false;
            if e.can_edit()
                && let Some(save) =
                    e.journal.as_mut().and_then(|j| j.save.as_mut())
            {
                save.automatic = automatic && supports_automatic;
            }
            persist(state)
        }
        Message::Create => {
            let e = &state.domains.ui.state.exploration;
            if !e.can_edit() {
                return Task::none();
            }
            let journal = e.journal.as_ref().unwrap();
            let Some(save) = journal.save.as_ref() else {
                return Task::none();
            };
            if save.automatic {
                state.domains.ui.state.exploration.error = Some(
                    "Switch to manual refresh before creating this collection."
                        .into(),
                );
                return Task::none();
            }
            if save.title.len() > 512 {
                state.domains.ui.state.exploration.error =
                    Some("Keep the collection name within 512 bytes.".into());
                return Task::none();
            }
            if save.title.trim().is_empty() || save.reviewed.is_empty() {
                return Task::none();
            }
            let op = e.current.as_ref().unwrap();
            if op.rule.use_watch_history {
                return Task::none();
            }
            let Some(revision) = op.proposal_revision.clone() else {
                return Task::none();
            };
            let eligible_ids = current_ids(e);
            if save.reviewed.iter().any(|id| {
                !eligible_ids.contains(id) || journal.excluded.contains(id)
            }) || save.pinned.iter().any(|id| !save.reviewed.contains(id))
            {
                state.domains.ui.state.exploration.error = Some(
                    "The picks changed. Review them again before saving."
                        .into(),
                );
                return Task::none();
            }
            let reviewed = save.reviewed.clone();
            let request = CreateLiveCollectionFromProposalRequest {
                request_id: Uuid::now_v7(),
                authority: op.authority.clone(),
                proposal_id: op.record.proposal_id,
                proposal_revision: revision,
                evidence_revision: op
                    .record
                    .proposal
                    .as_ref()
                    .and_then(|p| p.evaluation.as_ref())
                    .map(|s| s.revision.clone()),
                reviewed_media_ids: reviewed,
                rule: op.rule.clone(),
                title: save.title.trim().into(),
                refresh_interval_minutes: save.interval_minutes,
                automatic: save.automatic,
                pinned_media_ids: save.pinned.clone(),
                excluded_media_ids: journal.excluded.clone(),
            };
            begin(state, Command::Create(request))
        }
    }
}

fn cancel(state: &mut State) -> Task<DomainMessage> {
    let e = &mut state.domains.ui.state.exploration;
    if let Some(pending) = e.journal.as_mut().and_then(|j| j.pending.as_mut()) {
        if matches!(pending.command, Command::Create(_)) {
            e.error = Some("Saving may already have completed. Check its status before continuing.".into());
            return run_pending(state, false, false);
        }
        pending.cancel_requested = true;
        // Persist cancellation before readback; a late reservation is then
        // cancelled using its known server proposal ID, never forgotten.
        return run_pending(state, true, false);
    }
    if e.preview.take().is_some() {
        e.preview_considered = None;
        e.journal.as_mut().unwrap().preview_request = None;
        show_results(state, true);
        return Task::batch([persist(state), ensure_considered(state)]);
    }
    Task::none()
}

fn finish(
    state: &mut State,
    epoch: Uuid,
    id: Uuid,
    result: Result<Outcome, Failure>,
) -> Task<DomainMessage> {
    let Some((scope, grant)) = authority(state) else {
        return Task::none();
    };
    let presentation_session = presentation::SessionBinding::capture(state);
    let e = &mut state.domains.ui.state.exploration;
    if e.epoch != epoch || e.pending().is_none_or(|p| p.command.id() != id) {
        return Task::none();
    }
    e.busy = false;
    let outcome = match result {
        Ok(outcome) => outcome,
        Err(error) => {
            e.presentation.activity.connection_uncertain();
            e.error = Some(format!("Could not confirm the request. {error}"));
            state.domains.search.state.is_discovering = false;
            if let Some(witness) = error.rejection {
                e.journal
                    .as_mut()
                    .unwrap()
                    .pending
                    .as_mut()
                    .unwrap()
                    .rejection = Some(witness);
                return persist(state);
            }
            return Task::none();
        }
    };
    let pending = e.pending().unwrap().clone();
    let display =
        e.view_generation == Some(state.domains.search.state.generation);
    match &outcome {
        Outcome::Retired => {
            let Some(store) = e.store.clone() else {
                return Task::none();
            };
            return restore_from_store(state, scope, grant, store);
        }
        Outcome::Rejected { reason, status } => {
            let Some(store) = e.store.clone() else {
                return Task::none();
            };
            let mut journal = e.journal.clone().unwrap();
            journal.rejected_commands.push(RejectedCommand {
                pending: journal.pending.take().unwrap(),
                reason: reason.chars().take(512).collect(),
                http_status: *status,
            });
            if journal.rejected_commands.len() > 8 {
                journal.rejected_commands.remove(0);
            }
            e.busy = true;
            let epoch = e.epoch;
            let id = pending.command.id();
            let reason = format!(
                "Request rejected. {reason} Your previous results and decisions are unchanged."
            );
            let ticket = store.ticket();
            return Task::perform(
                async move {
                    let result = store.write(ticket, journal.clone()).await;
                    Message::RejectionArchived {
                        epoch,
                        id,
                        journal,
                        reason,
                        result,
                    }
                },
                move |msg| scoped(scope.clone(), msg),
            );
        }
        Outcome::Operation(op) => {
            if op.request_id != id
                || network::validate_operation(op, &grant).is_err()
            {
                e.presentation.activity.connection_uncertain();
                e.error = Some(
                    "The response no longer belongs to this draft.".into(),
                );
                return Task::none();
            }
            if let Some(binding) = presentation_session
                .and_then(|session| presentation::RunBinding::new(session, op))
            {
                e.presentation.activity.observe_operation(
                    binding,
                    op.record.status,
                    op.progress.as_ref(),
                );
            }
            if pending.cancel_requested
                && matches!(
                    op.record.status,
                    ProposalStatus::Queued | ProposalStatus::Running
                )
                && !e.cancel_sent
            {
                e.cancel_sent = true;
                e.busy = true;
                let api = state.api_service.clone();
                let proposal = op.record.proposal_id;
                return Task::perform(
                    async move {
                        let result = match api.cancel_discovery(proposal).await
                        {
                            Ok(_) => {
                                network::read(&api, &pending.command).await
                            }
                            Err(error) => Err(error.to_string().into()),
                        };
                        Message::Outcome { epoch, id, result }
                    },
                    move |msg| scoped(scope.clone(), msg),
                );
            }
            if matches!(
                op.record.status,
                ProposalStatus::Queued | ProposalStatus::Running
            ) {
                // The server owns the run deadline. A healthy, authenticated
                // read of an active operation always schedules another GET.
                return run_pending(state, false, true);
            }
            state.domains.search.state.is_discovering = false;
            if (pending.cancel_requested
                && op.record.status == ProposalStatus::Succeeded)
                || !reviewable_operation(op)
            {
                if !pending.cancel_requested
                    && op.record.status == ProposalStatus::Failed
                {
                    let Some(store) = e.store.clone() else {
                        return Task::none();
                    };
                    let decision_revision = match e.failed_binding() {
                        Ok(revision) => revision,
                        Err(error) => {
                            e.error = Some(error);
                            return Task::none();
                        }
                    };
                    let mut journal = e.journal.clone().unwrap();
                    let failed = FailedAttempt {
                        command: journal.pending.take().unwrap().command,
                        proposal_id: op.record.proposal_id,
                        run_id: op.record.run_id,
                        decision_revision,
                        edited_prompt: None,
                    };
                    if let Err(error) =
                        validate_failed_operation(op, &failed, &grant)
                    {
                        e.error = Some(error);
                        return Task::none();
                    }
                    journal.failed_attempt = Some(failed);
                    e.busy = true;
                    let operation = op.clone();
                    let ticket = store.ticket();
                    return Task::perform(
                        async move {
                            let result =
                                store.write(ticket, journal.clone()).await;
                            Message::FailureArchived {
                                epoch,
                                id,
                                journal: Box::new(journal),
                                operation: Box::new(operation),
                                result,
                            }
                        },
                        move |message| scoped(scope.clone(), message),
                    );
                }
                e.journal.as_mut().unwrap().pending = None;
                e.error = if pending.cancel_requested {
                    None
                } else {
                    Some(op.record.error.clone().unwrap_or_else(|| {
                        "The draft could not be completed.".into()
                    }))
                };
                return persist(state);
            }
            if op.proposal_revision.is_none() || op.record.proposal.is_none() {
                e.error =
                    Some("The server returned incomplete results.".into());
                return Task::none();
            }
            if let Command::Refine(request) = &pending.command {
                if let Err(error) =
                    validate_retention(e.current.as_ref(), op, request)
                {
                    e.error = Some(error);
                    return Task::none();
                }
            }
            let journal = e.journal.as_mut().unwrap();
            journal.pending = None;
            if matches!(pending.command, Command::Discover(_)) {
                journal.current_request = Some(id);
                journal.preview_request = None;
                journal.created_request = None;
                journal.keeps.clear();
                journal.excluded = op.rule.filters.exclude_media_ids.clone();
                journal.draft = None;
                journal.save = None;
                journal.additions.clear();
                journal.considered_open = false;
                journal.considered_cursor = None;
                e.considered = None;
                e.considered_results.clear();
                e.considered_cards.clear();
                e.considered_history.clear();
                e.considered_skipped.clear();
                e.considered_request = None;
                e.considered_loading = false;
                e.current = Some(op.clone());
                e.preview = None;
                e.preview_considered = None;
                e.receipt = None;
            } else {
                journal.preview_request = Some(id);
                e.preview = Some(op.clone());
                e.pause_current_considered();
                e.preview_considered = None;
            }
        }
        Outcome::Created(receipt) => {
            let Command::Create(request) = &pending.command else {
                return Task::none();
            };
            if receipt.request_id != request.request_id
                || receipt.authority != grant
                || receipt.proposal_id != request.proposal_id
                || receipt.proposal_revision != request.proposal_revision
                || receipt.members != request.reviewed_media_ids
                || receipt.pinned != request.pinned_media_ids
                || receipt.excluded != request.excluded_media_ids
                || serde_json::to_value(&receipt.rule).ok()
                    != serde_json::to_value(&request.rule).ok()
            {
                e.error = Some("The saved collection does not match the reviewed request. Check status before continuing.".into());
                return Task::none();
            }
            let journal = e.journal.as_mut().unwrap();
            journal.created_request = Some(id);
            journal.pending = None;
            journal.save = None;
            e.receipt = Some(receipt.clone());
            use super::feedback_ui::ToastNotification;
            let news = if receipt.collection_available {
                ToastNotification::success(
                    "Live collection saved · Open collection",
                )
                .on_press(
                    super::shell_ui::UiShellMessage::ViewCollection(
                        receipt.collection_id,
                    )
                    .into(),
                )
            } else {
                ToastNotification::info(
                    "Collection was saved and is no longer available",
                )
            };
            state
                .domains
                .ui
                .state
                .toast_manager
                .push(news, std::time::Duration::from_secs(6));
            let session = state.domains.ui.state.search_sessions.active;
            let builder = &mut state.domains.ui.state.channels.personal.builder;
            if receipt.collection_available
                && receipt.collection_revision > 0
                && !receipt.collection_id.0.is_nil()
            {
                builder.saved(
                    session,
                    receipt.collection_id,
                    request.title.clone(),
                );
            } else {
                builder.unavailable(session);
            }
            state.domains.search.state.is_discovering = false;
        }
    }
    e.error = None;
    if display {
        show_results(state, matches!(outcome, Outcome::Created(_)));
    }
    Task::batch([persist(state), ensure_considered(state)])
}

fn validate_retention(
    parent: Option<&DiscoveryOperation>,
    result: &DiscoveryOperation,
    request: &DiscoveryRefinementRequest,
) -> Result<(), String> {
    let parent = parent
        .and_then(|op| op.record.proposal.as_ref())
        .ok_or("The refinement parent is unavailable.")?;
    let result = result
        .record
        .proposal
        .as_ref()
        .ok_or("The refinement results are unavailable.")?;
    let parent_ids = request.reviewed_media_ids.clone().unwrap_or_else(|| {
        parent
            .choices
            .iter()
            .map(|choice| choice.media_id)
            .collect()
    });
    let retained = parent_ids.into_iter().filter(|id| request.keep_media_ids.contains(id)
        || matches!(&request.scope, DiscoveryRefinementScope::Selection { media_ids } if !media_ids.contains(id))).collect::<Vec<_>>();
    let actual: Vec<_> = result
        .choices
        .iter()
        .map(|choice| choice.media_id)
        .collect();
    let kept_order: Vec<_> = actual
        .iter()
        .copied()
        .filter(|id| retained.contains(id))
        .collect();
    if kept_order != retained
        || actual
            .iter()
            .any(|id| request.exclude_media_ids.contains(id))
    {
        return Err("These results changed a Keep or a title outside the refinement scope. Your previous results are preserved.".into());
    }
    Ok(())
}
