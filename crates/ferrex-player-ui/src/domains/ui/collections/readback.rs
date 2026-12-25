//! An acknowledgement is not a membership readback or permission to replay Save.
use super::{
    CollectionsMessage as M, collections_tab, collections_tab_mut,
    model::PublishedCollection, state::CollectionWorkspace,
};
use crate::{
    common::messages::{DomainMessage, DomainUpdateResult},
    state::State,
};
use ferrex_core::api::types::collections::{
    CollectionDetail, CollectionId, GetCollectionDetailRequest,
};
use ferrex_player_api::collection_authoring::{
    CollectionAuthoringReceipt, CollectionAuthoringSession,
    QualifiedCollectionEditSnapshot,
};
use iced::Task;
use uuid::Uuid;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReadbackStatus {
    Updating,
    Matched,
    Later,
    Unavailable,
}
#[derive(Debug, Clone)]
pub(crate) struct SavedContext {
    pub receipt: CollectionAuthoringReceipt,
    pub status: ReadbackStatus,
    pub generation: Uuid,
    pub edit_epoch: Option<Uuid>,
}
#[derive(Debug, Clone)]
pub struct Readback {
    pub session: CollectionAuthoringSession,
    pub snapshot: QualifiedCollectionEditSnapshot,
    pub detail: CollectionDetail,
}
impl CollectionWorkspace {
    /// Whether the last save went through, but its titles are not here.
    pub(crate) fn lacks_saved_titles(&self) -> bool {
        self.draft.is_none()
            && self.saved_context.as_ref().is_some_and(|saved| {
                saved.status == ReadbackStatus::Updating
                    && saved.edit_epoch == self.edit_generation
            })
    }
}

/// Reads the titles of the last save once more, after that did not work.
pub(super) fn again(state: &mut State, id: CollectionId) -> DomainUpdateResult {
    let generation = collections_tab_mut(state)
        .workspaces
        .get_mut(&id)
        .filter(|w| w.lacks_saved_titles() && w.error.is_some())
        .and_then(|w| {
            w.error = None;
            w.saved_context.as_ref().map(|saved| saved.generation)
        });
    DomainUpdateResult::task(match generation {
        Some(generation) => load(state, id, generation),
        None => Task::none(),
    })
}

pub(crate) fn load(
    state: &State,
    id: CollectionId,
    generation: Uuid,
) -> Task<DomainMessage> {
    let Some(w) = collections_tab(state)
        .and_then(|t| t.workspaces.get(&id))
        .and_then(|w| w.write.as_ref())
    else {
        return Task::none();
    };
    let Some(authority) = w.authority.snapshot.as_ref() else {
        return Task::none();
    };
    let capture = state.api_service.collection_authoring_session(
        w.authority.account_id,
        authority.server_id,
    );
    let api = state.api_service.clone();
    let operation = w.intent.operation_id();
    Task::perform(
        async move {
            let session = capture
                .await
                .map_err(super::commands::authoring_error_message)?;
            let snapshot = session
                .qualified_snapshot(id)
                .await
                .map_err(super::commands::authoring_error_message)?;
            let detail = api
                .get_collection_detail(
                    id,
                    GetCollectionDetailRequest {
                        include_rule: true,
                        include_items_preview: true,
                        include_shelf_placements: true,
                    },
                )
                .await
                .map_err(|_| "Saved. Titles could not be updated.".to_owned())?
                .collection;
            Ok(Readback {
                session,
                snapshot,
                detail,
            })
        },
        move |result| {
            DomainMessage::Ui(
                M::EditsReadbackLoaded {
                    collection_id: id,
                    generation,
                    operation,
                    result,
                }
                .into(),
            )
        },
    )
}
pub(crate) fn classify(
    receipt: &CollectionAuthoringReceipt,
    snapshot:&ferrex_player_api::collection_authoring::CollectionEditableSnapshot,
) -> Result<ReadbackStatus, &'static str> {
    let o = &snapshot.observation;
    if snapshot.state.collection_id != receipt.collection_id
        || !snapshot.complete
        || o.member_count != snapshot.items.len()
    {
        return Err("Saved. Titles could not be verified.");
    }
    if o.definition_revision == receipt.result_revision
        && o.live_version == receipt.live_version
        && o.ordered_membership_hash == receipt.membership_hash
        && o.member_count == receipt.member_count
    {
        return Ok(ReadbackStatus::Matched);
    }
    let later_version = match (o.live_version, receipt.live_version) {
        (Some(a), Some(b)) => {
            a.policy >= b.policy
                && a.membership >= b.membership
                && a.overlay >= b.overlay
                && a != b
        }
        _ => false,
    };
    if o.definition_revision > receipt.result_revision
        || (o.definition_revision == receipt.result_revision && later_version)
    {
        Ok(ReadbackStatus::Later)
    } else {
        Err("Saved. Waiting for matching titles.")
    }
}
pub(crate) fn loaded(
    state: &mut State,
    id: CollectionId,
    generation: Uuid,
    operation: Uuid,
    result: Result<Readback, String>,
) -> DomainUpdateResult {
    let current = collections_tab(state)
        .and_then(|t| t.workspaces.get(&id))
        .is_some_and(|w| {
            w.draft.is_none()
                && w.saved_context.as_ref().is_some_and(|s| {
                    s.generation == generation
                        && s.edit_epoch == w.edit_generation
                })
                && w.write.as_ref().is_some_and(|write| {
                    write.generation == generation
                        && write.intent.operation_id() == operation
                        && write.authority.is_current(state)
                })
        });
    if !current {
        return DomainUpdateResult::task(Task::none());
    }
    let w = collections_tab_mut(state).workspaces.get_mut(&id).unwrap();
    let result = result.and_then(|read| {
        let source = read.snapshot.snapshot();
        if read.detail.summary.identity.id != id
            || read.detail.summary.version.revision
                != source.state.definition_revision
            || read.detail.summary.title != source.state.title
        {
            return Err("Saved. Waiting for consistent titles.".into());
        }
        let status =
            classify(&w.saved_context.as_ref().unwrap().receipt, source)
                .map_err(str::to_owned)?;
        Ok((read, status))
    });
    match result {
        Ok((read, status)) => {
            let detail = read.detail.clone();
            let mut updated = w.clone();
            updated
                .observe(PublishedCollection {
                    detail: read.detail,
                    members: vec![],
                    complete: true,
                })
                .unwrap();
            let source = read.snapshot.snapshot().clone();
            if let Err(error) =
                updated.install_edit_snapshot(source, read.session)
            {
                w.error = Some(error.into());
                return DomainUpdateResult::task(Task::none());
            }
            updated.qualified_source = Some(read.snapshot);
            updated.saved_context.as_mut().unwrap().status = status;
            updated.error = None;
            *w = updated;
            collections_tab_mut(state).mark_detail_loaded(detail);
        }
        Err(error) => w.error = Some(error),
    }
    DomainUpdateResult::task(Task::none())
}
