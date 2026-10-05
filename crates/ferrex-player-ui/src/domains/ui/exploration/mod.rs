//! Native reviewed exploration. Journal durability precedes every submission;
//! restart recovery performs readback only, and all responses carry authority.
mod journal;
mod network;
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
use journal::{Command, Journal, Pending, RefinementDraft, SaveDraft, Store};
use network::Outcome;
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Debug)]
pub struct ExplorationState {
    pub epoch: Uuid,
    pub journal: Option<Journal>,
    store: Option<Store>,
    pub current: Option<DiscoveryOperation>,
    pub preview: Option<DiscoveryOperation>,
    pub receipt: Option<CreatedLiveCollectionReceipt>,
    pub profiles: Vec<DiscoveryProviderProfile>,
    pub loading: bool,
    pub busy: bool,
    pub blocked: bool,
    pub error: Option<String>,
    started: Option<Instant>,
    view_generation: Option<u64>,
    cancel_sent: bool,
    start_after_load: Option<u64>,
}
impl Default for ExplorationState {
    fn default() -> Self {
        Self {
            epoch: Uuid::new_v4(),
            journal: None,
            store: None,
            current: None,
            preview: None,
            receipt: None,
            profiles: vec![],
            loading: false,
            busy: false,
            blocked: false,
            error: None,
            started: None,
            view_generation: None,
            cancel_sent: false,
            start_after_load: None,
        }
    }
}
impl ExplorationState {
    pub fn pending(&self) -> Option<&Pending> {
        self.journal.as_ref()?.pending.as_ref()
    }
    pub fn can_edit(&self) -> bool {
        !self.loading
            && !self.blocked
            && self.pending().is_none()
            && self.preview.is_none()
            && self.current.is_some()
    }
    pub fn displayed(&self) -> Option<&DiscoveryOperation> {
        self.preview.as_ref().or(self.current.as_ref())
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
}

#[derive(Clone, Debug)]
pub struct Restored {
    journal: Journal,
    current: Option<DiscoveryOperation>,
    preview: Option<DiscoveryOperation>,
    receipt: Option<CreatedLiveCollectionReceipt>,
    profiles: Vec<DiscoveryProviderProfile>,
}

#[derive(Clone)]
pub enum Message {
    Loaded {
        epoch: Uuid,
        result: Result<Restored, String>,
    },
    Persisted {
        epoch: Uuid,
        result: Result<bool, String>,
    },
    Outcome {
        epoch: Uuid,
        id: Uuid,
        result: Result<Outcome, String>,
    },
    Skipped {
        epoch: Uuid,
        id: Uuid,
    },
    Start,
    Resume,
    DiscardSaved,
    RetryRestore,
    Keep(MediaID),
    Exclude(MediaID),
    Refine(Option<MediaID>),
    CloseRefine,
    Select(MediaID),
    SelectionScope(bool),
    Target(DiscoveryRefinementTarget),
    Instruction(String),
    SubmitRefinement,
    CompareLocal,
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
    Interval(u32),
    Create,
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
        || exploration.blocked
        || exploration.journal.as_ref().is_some_and(|j| {
            j.authority == grant && j.server_url == state.server_url
        })
    {
        return Task::none();
    }
    clear(state);
    let store = match Store::for_account(&state.server_url, &grant) {
        Ok(store) => store,
        Err(error) => {
            state.domains.ui.state.exploration.error = Some(error);
            state.domains.ui.state.exploration.blocked = true;
            return Task::none();
        }
    };
    restore_from_store(state, scope, grant, store)
}

fn restore_from_store(
    state: &mut State,
    scope: ContentTaskAuthority,
    grant: DiscoveryAuthority,
    store: Store,
) -> Task<DomainMessage> {
    let epoch = state.domains.ui.state.exploration.epoch;
    let server_url = state.server_url.clone();
    let api = state.api_service.clone();
    state.domains.ui.state.exploration.store = Some(store.clone());
    state.domains.ui.state.exploration.loading = true;
    state.domains.ui.state.exploration.journal =
        Some(Journal::new(server_url.clone(), grant.clone()));
    Task::perform(
        async move {
            network::verify(&api, &grant).await?;
            let journal = store.read().await?.unwrap_or_else(|| {
                Journal::new(server_url.clone(), grant.clone())
            });
            journal.validate(&server_url, &grant)?;
            let mut current = None;
            let mut preview = None;
            for (id, target) in [
                (journal.current_request, &mut current),
                (journal.preview_request, &mut preview),
            ] {
                if let Some(id) = id {
                    let op = api.read_discovery_operation(id).await.map_err(|_| "Could not restore the saved results. Check the connection and try again.".to_owned())?;
                    network::validate_operation(&op, &grant)?;
                    if op.request_id != id
                        || op.record.status != ProposalStatus::Succeeded
                        || op.proposal_revision.is_none()
                        || op.record.proposal.is_none()
                    {
                        return Err(
                            "The saved results are no longer available.".into(),
                        );
                    }
                    *target = Some(op);
                }
            }
            let receipt = if let Some(id) = journal.created_request {
                let receipt = api.read_live_collection_creation(id).await.map_err(|_| "Could not verify the saved collection. Check the connection and try again.".to_owned())?;
                if receipt.request_id != id || receipt.authority != grant {
                    return Err(
                        "Access to the saved collection changed.".into()
                    );
                }
                Some(receipt)
            } else {
                None
            };
            let profiles = api.discovery_profiles().await.unwrap_or_default();
            network::verify(&api, &grant).await?;
            Ok(Restored {
                journal,
                current,
                preview,
                receipt,
                profiles,
            })
        },
        move |result| scoped(scope.clone(), Message::Loaded { epoch, result }),
    )
}

fn persist(state: &State) -> Task<DomainMessage> {
    let Some((scope, _)) = authority(state) else {
        return Task::none();
    };
    let e = &state.domains.ui.state.exploration;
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
    state.domains.ui.state.exploration.view_generation = None;
    state.domains.search.state.is_discovering = false;
    state.domains.search.state.discovery_id = None;
}

fn show_results(state: &mut State, restore: bool) {
    let e = &state.domains.ui.state.exploration;
    let Some(proposal) =
        e.displayed().and_then(|op| op.record.proposal.clone())
    else {
        return;
    };
    let Some(journal) = &e.journal else {
        return;
    };
    let excluded = &journal.excluded;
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
    search.generation = search.generation.wrapping_add(1);
    search.query = proposal.request.prompt.clone();
    state.domains.ui.state.search_query = search.query.clone();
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
    if restore {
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
}

fn run_pending(
    state: &mut State,
    submit: bool,
    delayed: bool,
) -> Task<DomainMessage> {
    let Some((scope, grant)) = authority(state) else {
        return Task::none();
    };
    let e = &mut state.domains.ui.state.exploration;
    let (Some(store), Some(journal)) = (e.store.clone(), e.journal.clone())
    else {
        return Task::none();
    };
    let Some(pending) = journal.pending.as_ref() else {
        return Task::none();
    };
    let command = pending.command.clone();
    let id = command.id();
    let epoch = e.epoch;
    let cancel = pending.cancel_requested;
    let ticket = store.ticket();
    let api = state.api_service.clone();
    e.busy = true;
    e.error = None;
    if e.started.is_none() || submit {
        e.started = Some(Instant::now());
    }
    Task::perform(
        async move {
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
                            result: Err(error),
                        };
                    }
                }
                if !store.is_current(ticket) {
                    return Message::Skipped { epoch, id };
                }
                // Capability is checked on the connected server, before dispatch.
                if api.discovery_profiles().await.is_err() {
                    return Message::Outcome { epoch, id, result: Err("Reviewed discovery is not available on this server yet.".into()) };
                }
            }
            if let Err(error) = network::verify(&api, &grant).await {
                return Message::Outcome {
                    epoch,
                    id,
                    result: Err(error),
                };
            }
            if submit && !store.is_current(ticket) {
                return Message::Skipped { epoch, id };
            }
            let result = if submit && !cancel {
                network::submit(&api, command).await
            } else {
                network::read(&api, &command).await
            };
            let result = match network::verify(&api, &grant).await {
                Ok(()) => result,
                Err(error) => Err(error),
            };
            let result = result.and_then(|outcome| {
                match &outcome {
                    Outcome::Operation(op) => {
                        network::validate_operation(op, &grant)?
                    }
                    Outcome::Created(receipt) if receipt.authority != grant => {
                        return Err("Access to this collection changed.".into());
                    }
                    _ => {}
                }
                Ok(outcome)
            });
            Message::Outcome { epoch, id, result }
        },
        move |msg| scoped(scope.clone(), msg),
    )
}

fn begin(state: &mut State, command: Command) -> Task<DomainMessage> {
    let e = &mut state.domains.ui.state.exploration;
    if e.loading || e.blocked || e.pending().is_some() || e.preview.is_some() {
        e.error = Some(
            "Finish or recover the current request before starting another."
                .into(),
        );
        return Task::none();
    }
    let Some(journal) = e.journal.as_mut() else {
        e.error = Some("Reconnect to verify access before discovering.".into());
        return Task::none();
    };
    journal.pending = Some(Pending {
        command,
        cancel_requested: false,
    });
    e.cancel_sent = false;
    state.domains.search.state.generation =
        state.domains.search.state.generation.wrapping_add(1);
    e.view_generation = Some(state.domains.search.state.generation);
    state.domains.search.state.is_discovering = true;
    state.domains.search.state.is_searching = false;
    state.domains.search.state.error = None;
    run_pending(state, true, false)
}

fn current_ids(e: &ExplorationState) -> Vec<MediaID> {
    e.current
        .as_ref()
        .and_then(|op| op.record.proposal.as_ref())
        .map(|p| p.choices.iter().map(|c| c.media_id).collect())
        .unwrap_or_default()
}
fn toggle(ids: &mut Vec<MediaID>, id: MediaID) {
    if let Some(index) = ids.iter().position(|item| *item == id) {
        ids.remove(index);
    } else {
        ids.push(id);
    }
}

pub fn update(state: &mut State, msg: Message) -> DomainUpdateResult {
    DomainUpdateResult::task(update_task(state, msg))
}
fn update_task(state: &mut State, msg: Message) -> Task<DomainMessage> {
    if authority(state).is_none() {
        clear(state);
        return Task::none();
    }
    match msg {
        Message::Loaded { epoch, result } => {
            let e = &mut state.domains.ui.state.exploration;
            if e.epoch != epoch {
                return Task::none();
            }
            e.loading = false;
            match result {
                Err(error) => {
                    e.blocked = true;
                    e.error = Some(error);
                    return Task::none();
                }
                Ok(restored) => {
                    e.journal = Some(restored.journal);
                    e.current = restored.current;
                    e.preview = restored.preview;
                    e.receipt = restored.receipt;
                    e.profiles = restored.profiles;
                }
            }
            let start =
                state.domains.ui.state.exploration.start_after_load.take();
            if start == Some(state.domains.search.state.generation) {
                return update_task(state, Message::Start);
            }
            if state.domains.search.state.query.trim().is_empty() {
                show_results(state, true);
            }
            run_pending(state, false, false)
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
        Message::RetryRestore => {
            clear(state);
            initialize(state)
        }
        Message::DiscardSaved => {
            let e = &mut state.domains.ui.state.exploration;
            if !e.blocked || e.pending().is_some() {
                return Task::none();
            }
            e.blocked = false;
            e.error = None;
            persist(state)
        }
        Message::Start => {
            if state.domains.ui.state.exploration.journal.is_none()
                || state.domains.ui.state.exploration.loading
            {
                let task = initialize(state);
                state.domains.ui.state.exploration.start_after_load =
                    Some(state.domains.search.state.generation);
                return task;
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
                target_count: 8,
                use_watch_history: false,
                language: None,
            };
            begin(state, Command::Discover(request))
        }
        Message::Resume => {
            show_results(state, true);
            Task::none()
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
            } else if !journal.keeps.contains(&id) {
                toggle(&mut journal.excluded, id);
            }
            show_results(state, true);
            persist(state)
        }
        Message::Refine(target) => {
            let e = &mut state.domains.ui.state.exploration;
            if !e.can_edit() {
                return Task::none();
            }
            if target.is_some_and(|id| !current_ids(e).contains(&id)) {
                return Task::none();
            }
            let journal = e.journal.as_mut().unwrap();
            journal.save = None;
            journal.draft = Some(RefinementDraft {
                target: target
                    .map_or(DiscoveryRefinementTarget::Results, |media_id| {
                        DiscoveryRefinementTarget::Title { media_id }
                    }),
                scope: DiscoveryRefinementScope::Remaining,
                instruction: String::new(),
            });
            Task::batch([
                persist(state),
                iced::widget::operation::focus(view::REFINEMENT_INPUT),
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
            if !e.can_edit() || !current_ids(e).contains(&id) {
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
                draft.scope = if selection {
                    DiscoveryRefinementScope::Selection { media_ids: vec![] }
                } else {
                    DiscoveryRefinementScope::Remaining
                };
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
            if id.is_some_and(|id| !current_ids(e).contains(&id))
                || matches!(&target, DiscoveryRefinementTarget::Quality { quality, .. } if quality.len() > 160)
            {
                return Task::none();
            }
            if let Some(draft) =
                e.journal.as_mut().and_then(|j| j.draft.as_mut())
            {
                draft.target = target;
            }
            persist(state)
        }
        Message::Instruction(instruction) => {
            let e = &mut state.domains.ui.state.exploration;
            if !e.can_edit() || instruction.len() > 512 {
                return Task::none();
            }
            if let Some(draft) =
                e.journal.as_mut().and_then(|j| j.draft.as_mut())
            {
                draft.instruction = instruction;
            }
            persist(state)
        }
        Message::SubmitRefinement => {
            let e = &state.domains.ui.state.exploration;
            if !e.can_edit() {
                return Task::none();
            }
            let journal = e.journal.as_ref().unwrap();
            let Some(draft) = journal.draft.as_ref() else {
                return Task::none();
            };
            if draft.instruction.trim().is_empty()
                || matches!(&draft.target, DiscoveryRefinementTarget::Quality { quality, .. } if quality.trim().is_empty() || quality.len() > 160)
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
                base_proposal_id: op.record.proposal_id,
                base_revision,
                scope: draft.scope.clone(),
                steering: DiscoverySteering {
                    target: draft.target.clone(),
                    instruction: draft.instruction.trim().into(),
                },
                keep_media_ids: journal.keeps.clone(),
                exclude_media_ids: exclusions,
            };
            begin(state, Command::Refine(request))
        }
        Message::CompareLocal => {
            let e = &state.domains.ui.state.exploration;
            if !e.can_edit() || !e.profiles.iter().any(|p| p.id == "local") {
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
                    profile: DiscoveryComparisonProfile::Local,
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
            e.current = Some(preview);
            show_results(state, false);
            persist(state)
        }
        Message::Cancel => cancel(state),
        Message::CheckStatus => run_pending(state, false, false),
        Message::Retry => run_pending(state, true, false),
        Message::ReviewSave => {
            let e = &mut state.domains.ui.state.exploration;
            if !e.can_edit() {
                return Task::none();
            }
            let ids = current_ids(e);
            let journal = e.journal.as_mut().unwrap();
            journal.draft = None;
            journal.save = Some(SaveDraft {
                title: e
                    .current
                    .as_ref()
                    .unwrap()
                    .rule
                    .prompt
                    .chars()
                    .take(100)
                    .collect(),
                reviewed: ids
                    .into_iter()
                    .filter(|id| !journal.excluded.contains(id))
                    .collect(),
                pinned: vec![],
                automatic: false,
                interval_minutes: 1440,
            });
            Task::batch([
                persist(state),
                iced::widget::operation::focus(view::SAVE_TITLE_INPUT),
            ])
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
                && title.len() <= 512
                && let Some(save) =
                    e.journal.as_mut().and_then(|j| j.save.as_mut())
            {
                save.title = title;
            }
            persist(state)
        }
        Message::SaveMember(id) => {
            let e = &mut state.domains.ui.state.exploration;
            if e.can_edit()
                && current_ids(e).contains(&id)
                && !e.is_excluded(id)
                && let Some(save) =
                    e.journal.as_mut().and_then(|j| j.save.as_mut())
            {
                toggle(&mut save.reviewed, id);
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
            if e.can_edit()
                && let Some(save) =
                    e.journal.as_mut().and_then(|j| j.save.as_mut())
            {
                save.automatic = automatic;
            }
            persist(state)
        }
        Message::Interval(interval) => {
            let e = &mut state.domains.ui.state.exploration;
            if e.can_edit()
                && (15..=43200).contains(&interval)
                && let Some(save) =
                    e.journal.as_mut().and_then(|j| j.save.as_mut())
            {
                save.interval_minutes = interval;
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
            let reviewed = current_ids(e)
                .into_iter()
                .filter(|id| {
                    save.reviewed.contains(id) && !journal.excluded.contains(id)
                })
                .collect::<Vec<_>>();
            if reviewed.is_empty() {
                return Task::none();
            }
            let request = CreateLiveCollectionFromProposalRequest {
                request_id: Uuid::now_v7(),
                authority: op.authority.clone(),
                proposal_id: op.record.proposal_id,
                proposal_revision: revision,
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
        e.journal.as_mut().unwrap().preview_request = None;
        show_results(state, true);
        return persist(state);
    }
    Task::none()
}

fn finish(
    state: &mut State,
    epoch: Uuid,
    id: Uuid,
    result: Result<Outcome, String>,
) -> Task<DomainMessage> {
    let Some((scope, grant)) = authority(state) else {
        return Task::none();
    };
    let e = &mut state.domains.ui.state.exploration;
    if e.epoch != epoch || e.pending().is_none_or(|p| p.command.id() != id) {
        return Task::none();
    }
    e.busy = false;
    let outcome = match result {
        Ok(outcome) => outcome,
        Err(error) => {
            e.error = Some(format!("Could not confirm the request. {error}"));
            state.domains.search.state.is_discovering = false;
            return Task::none();
        }
    };
    let pending = e.pending().unwrap().clone();
    let display =
        e.view_generation == Some(state.domains.search.state.generation);
    match &outcome {
        Outcome::Operation(op) => {
            if op.request_id != id
                || network::validate_operation(op, &grant).is_err()
            {
                e.error = Some(
                    "The response no longer belongs to this exploration."
                        .into(),
                );
                return Task::none();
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
                            Err(error) => Err(error.to_string()),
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
                if e.started.is_some_and(|start| {
                    start.elapsed() > Duration::from_secs(240)
                }) {
                    e.error = Some("The server is still working. Check status to continue waiting.".into());
                    state.domains.search.state.is_discovering = false;
                    return Task::none();
                }
                return run_pending(state, false, true);
            }
            state.domains.search.state.is_discovering = false;
            if pending.cancel_requested
                || op.record.status != ProposalStatus::Succeeded
            {
                e.journal.as_mut().unwrap().pending = None;
                e.error = if pending.cancel_requested {
                    None
                } else {
                    Some(op.record.error.clone().unwrap_or_else(|| {
                        "Discovery did not complete.".into()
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
                e.current = Some(op.clone());
                e.preview = None;
                e.receipt = None;
            } else {
                journal.preview_request = Some(id);
                e.preview = Some(op.clone());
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
            state.domains.search.state.is_discovering = false;
        }
    }
    e.error = None;
    if display {
        show_results(state, matches!(outcome, Outcome::Created(_)));
    }
    persist(state)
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
    let retained = parent.choices.iter().filter(|choice| request.keep_media_ids.contains(&choice.media_id)
        || matches!(&request.scope, DiscoveryRefinementScope::Selection { media_ids } if !media_ids.contains(&choice.media_id))).map(|choice| choice.media_id).collect::<Vec<_>>();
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
