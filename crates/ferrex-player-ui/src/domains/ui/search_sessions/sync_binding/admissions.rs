//! Submission provenance, separate from drafts, cursor checkpoints and B1 state.
use super::super::{SearchCheckpoint, legacy_export};
use super::*;
use std::collections::HashMap;
use sync::{
    Admission, DiscoveryReference, Provenance, Qualification, RecordedIdentity,
    Source,
};
#[derive(Debug, Default)]
pub(crate) struct Submissions {
    pub(super) search: HashMap<Uuid, (ContentTaskAuthority, RecordedFact)>,
    pub reopen: bool,
    pub(crate) discovery: HashMap<Uuid, (ContentTaskAuthority, RecordedFact)>,
}
pub(crate) fn capture(
    state: &State,
    submission: Uuid,
) -> Option<(ContentTaskAuthority, RecordedFact)> {
    let (a, grant) = super::super::authority(state)?;
    let sessions = &state.domains.ui.state.search_sessions;
    if sessions.active.is_nil() {
        return None;
    }
    let search = legacy_export::search(&SearchCheckpoint::capture(
        &state.domains.search.state,
    ));
    Some((
        a,
        RecordedFact {
            identity: RecordedIdentity {
                session_id: sessions.active,
                submission_id: submission,
                generation: state.domains.search.state.generation,
            },
            admission: Admission {
                id: submission,
                recorded_at: chrono::Utc::now(),
                search,
                discovery: None,
                provenance: Provenance {
                    policy_revision: grant.policy_revision,
                    corpus_revision: grant.corpus_revision,
                    observed_epoch: sessions.sync.epoch(),
                    source: Source::Submitted,
                },
                qualification: Qualification::AwaitingCapability,
                local_sequence: 0,
            },
        },
    ))
}
pub(crate) fn before_search(
    state: &mut State,
) -> Option<(ContentTaskAuthority, RecordedFact)> {
    if std::mem::take(
        &mut state
            .domains
            .ui
            .state
            .search_sessions
            .sync
            .submissions
            .reopen,
    ) || state.domains.search.state.query.trim().is_empty()
    {
        return None;
    }
    if state.domains.ui.state.search_sessions.active.is_nil() {
        state.domains.ui.state.search_sessions.active = Uuid::new_v4();
    }
    capture(state, Uuid::new_v4())
}
pub(crate) fn dispatched(
    state: &mut State,
    record: Option<(ContentTaskAuthority, RecordedFact)>,
) {
    if let Some((a, mut f)) = record {
        if !state.domains.search.state.is_searching {
            return;
        }
        f.identity.generation = state.domains.search.state.generation;
        state
            .domains
            .ui
            .state
            .search_sessions
            .sync
            .submissions
            .search
            .insert(f.identity.session_id, (a, f));
    }
}
pub(crate) fn accepted(
    state: &mut State,
    generation: u64,
) -> Task<DomainMessage> {
    let id = state.domains.ui.state.search_sessions.active;
    let submissions =
        &mut state.domains.ui.state.search_sessions.sync.submissions;
    if submissions
        .search
        .get(&id)
        .is_none_or(|(_, f)| f.identity.generation != generation)
    {
        return Task::none();
    }
    let (authority, fact) = submissions.search.remove(&id).unwrap();
    update(state, Message::Recorded { authority, fact })
}
pub(crate) fn reopen(state: &mut State) -> Task<DomainMessage> {
    state
        .domains
        .ui
        .state
        .search_sessions
        .sync
        .submissions
        .reopen = true;
    crate::domains::search::update::update(
        state,
        crate::domains::search::SearchMessage::ExecuteSearch,
    )
    .task
}
pub(crate) fn discovery(
    state: &State,
    request: Uuid,
) -> Option<(ContentTaskAuthority, RecordedFact)> {
    let (a, mut f) = capture(state, request)?;
    f.admission.discovery = Some(DiscoveryReference::Awaiting {
        request_id: request,
    });
    Some((a, f))
}
