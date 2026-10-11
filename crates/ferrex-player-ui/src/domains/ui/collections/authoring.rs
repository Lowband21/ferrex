//! Consumed durable-before-send collection authoring, independent of modal state.
use super::recovery::{Journal, Phase, Record, Scope};
use ferrex_player_api::{
    collection_authoring::{
        CollectionAuthoringReceipt, CollectionAuthoringSession,
        PreparedBrowseWrite, StoredAuthoringWrite,
    },
    history::Delivery,
};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum WriteResult {
    Saved(CollectionAuthoringReceipt),
    Rejected(String),
    /// Includes durable dispatch-start with no known receipt, and receipt
    /// persistence failure. Checking is explicit; there is no automatic replay.
    Unknown(String),
}
#[derive(Debug, Clone)]
pub struct WriteOutcome {
    pub scope: Scope,
    pub operation: Uuid,
    pub result: WriteResult,
}
#[derive(Debug, Clone)]
pub enum SubmitFailure {
    /// No dispatch-start was attempted and no HTTP write could have occurred.
    NotDispatched(String),
    /// Dispatch-start persistence was attempted, or an explicit readback failed.
    Uncertain(String),
}
async fn disk<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(f).await.map_err(|_| "Collection recovery storage did not finish. Check the result before trying another Save.".to_owned())?
}
/// Called only after explicit Submit. No network is reached before both durable
/// writes succeed; dropping the modal or changing accounts cannot erase them.
pub async fn submit(
    prepared: PreparedBrowseWrite,
) -> Result<WriteOutcome, SubmitFailure> {
    let intent = prepared.stored_intent().map_err(|_| {
        SubmitFailure::NotDispatched(
            "Could not prepare this collection Save.".into(),
        )
    })?;
    let scope = Scope::of(&intent);
    let journal = disk(move || Journal::open(scope))
        .await
        .map_err(SubmitFailure::NotDispatched)?;
    submit_to(journal, prepared, intent).await
}
async fn submit_to(
    journal: Journal,
    prepared: PreparedBrowseWrite,
    intent: StoredAuthoringWrite,
) -> Result<WriteOutcome, SubmitFailure> {
    let scope = Scope::of(&intent);
    let operation = intent.operation_id();
    let writer = journal.clone();
    let ticket = disk(move || writer.prepare(intent))
        .await
        .map_err(SubmitFailure::NotDispatched)?;
    let writer = journal.clone();
    let ticket = disk(move || writer.advance(&ticket, Phase::Dispatching))
        .await
        .map_err(SubmitFailure::Uncertain)?;
    let result = match prepared.send().await {
        Ok(receipt) => {
            let saved = receipt.clone();
            let writer = journal.clone();
            match disk(move || writer.advance(&ticket, Phase::Acknowledged { receipt: saved })).await {
                Ok(_) => WriteResult::Saved(receipt),
                Err(_) => WriteResult::Unknown("The server responded, but the result could not be saved on this device. Check result before saving again.".into()),
            }
        }
        Err(error)
            if matches!(
                error.delivery,
                Delivery::NotDispatched | Delivery::Rejected
            ) =>
        {
            let reason =
                super::commands::authoring_error_message(error).to_owned();
            let saved = reason.clone();
            let writer = journal.clone();
            match disk(move || writer.advance(&ticket, Phase::Rejected { reason: saved })).await {
                Ok(_) => WriteResult::Rejected(reason),
                Err(_) => WriteResult::Unknown("The failed Save could not be recorded on this device. Check result before saving again.".into()),
            }
        }
        Err(_) => WriteResult::Unknown(
            "The Save result is unknown. Check result before saving again."
                .into(),
        ),
    };
    Ok(WriteOutcome {
        scope,
        operation,
        result,
    })
}
/// Local read only, invoked when the matching account's recovery UI is opened.
pub async fn pending(scope: Scope) -> Result<Vec<Record>, String> {
    disk(move || Journal::open(scope)?.records()).await
}
/// Explicit result check. Missing/denied/deleted results never create a new
/// operation or resend the original bytes. A deleted acknowledged result stays
/// acknowledged with available=false and cannot be resurrected here.
pub async fn check_result(
    session: CollectionAuthoringSession,
    intent: StoredAuthoringWrite,
) -> Result<WriteOutcome, String> {
    let scope = Scope::of(&intent);
    let operation = intent.operation_id();
    let storage_scope = scope.clone();
    let journal = disk(move || Journal::open(storage_scope)).await?;
    let writer = journal.clone();
    let ticket = disk(move || writer.ticket(operation)).await?;
    let result = match session.receipt_for(&intent).await {
        Ok(receipt) => {
            let saved = receipt.clone();
            match disk(move || journal.advance(&ticket, Phase::Acknowledged { receipt: saved })).await {
                Ok(_) => WriteResult::Saved(receipt),
                Err(_) => WriteResult::Unknown("The result could not be saved on this device. Your original operation remains in recovery.".into()),
            }
        }
        Err(_) => WriteResult::Unknown("No confirmed result is available. The original operation is retained; nothing was sent again.".into()),
    };
    Ok(WriteOutcome {
        scope,
        operation,
        result,
    })
}
#[cfg(test)]
mod tests;

#[derive(Debug, Clone)]
pub struct BrowseReady {
    session: CollectionAuthoringSession,
    preview: Option<
        ferrex_player_api::collection_authoring::BrowseCollectionPreview,
    >,
    pending: Option<StoredAuthoringWrite>,
}
/// Presence retains recovery state; only this predicate controls modality.
pub fn browse_save_visible(state: &crate::state::State) -> bool {
    super::collections_tab(state)
        .and_then(|t| t.browse_save.as_ref())
        .is_some_and(|draft| draft.visible && draft.authority.is_current(state))
}
pub fn update_browse(
    state: &mut crate::state::State,
    message: super::CollectionsMessage,
) -> crate::common::messages::DomainUpdateResult {
    use super::{
        CollectionsMessage as M,
        state::{BrowseSaveDraft, BrowseSavePhase as P},
    };
    use crate::common::messages::{
        ContentTaskAuthority, DomainMessage, DomainUpdateResult,
    };
    use ferrex_player_api::collection_authoring::*;
    use iced::Task;
    let task = match message {
        M::BeginBrowseSave(input) => {
            if super::collections_tab(state)
                .and_then(|t| t.browse_save.as_ref())
                .is_some_and(|d| {
                    d.authority.is_current(state)
                        && matches!(
                            d.phase,
                            P::Submitting { .. } | P::Unknown { .. }
                        )
                })
            {
                super::collections_tab_mut(state)
                    .browse_save
                    .as_mut()
                    .unwrap()
                    .visible = true;
                return DomainUpdateResult::task(Task::none());
            }
            let Some(authority) = ContentTaskAuthority::capture(state)
                .filter(|a| a.is_current(state))
            else {
                return DomainUpdateResult::task(Task::none());
            };
            let Some(origin) =
                crate::domains::ui::collection_save::capture_origin(
                    state, None,
                )
            else {
                return DomainUpdateResult::task(Task::none());
            };
            let Some(snapshot) = authority.snapshot.as_ref() else {
                return DomainUpdateResult::task(Task::none());
            };
            let capture = state.api_service.collection_authoring_session(
                authority.account_id,
                snapshot.server_id,
            );
            let generation = Uuid::new_v4();
            // Combined Browse saves the installed query observation. A fresh
            // preview may detect changed membership, but cannot silently replace
            // the set the user chose to save.
            let expected_index_observation = if state.domains.ui.state.scope
                == crate::domains::ui::shell_ui::Scope::BrowseAll
            {
                crate::domains::ui::library_ui::all_libraries::applied(state)
                    .filter(|applied| {
                        match (&input, &applied.normalized_query) {
                            (
                                BrowseCollectionInput::Expression { query },
                                Some(normalized),
                            ) => {
                                serde_json::to_value(query).ok()
                                    == serde_json::to_value(normalized).ok()
                            }
                            _ => false,
                        }
                    })
                    .and_then(|applied| applied.observation.clone())
            } else {
                None
            };
            if state.domains.ui.state.scope
                == crate::domains::ui::shell_ui::Scope::BrowseAll
                && expected_index_observation.is_none()
            {
                state.domains.ui.state.error_message = Some(
                    "Reload All libraries before saving this query.".into(),
                );
                return DomainUpdateResult::task(Task::none());
            }
            let query = input.clone();
            super::collections_tab_mut(state).browse_save =
                Some(BrowseSaveDraft {
                    visible: true,
                    authority,
                    origin,
                    generation,
                    input,
                    title: String::new(),
                    error: None,
                    phase: P::Loading,
                    result_checked: false,
                    checking_result: false,
                });
            Task::perform(
                async move {
                    let session = capture
                        .await
                        .map_err(super::commands::authoring_error_message)?;
                    let scope = Scope {
                        origin: session.storage_origin().map_err(
                            super::commands::authoring_error_message,
                        )?,
                        server: session.authority().server_id,
                        account: session.account_id(),
                    };
                    let pending = pending(scope)
                        .await?
                        .into_iter()
                        .find(|r| {
                            matches!(r.phase, Phase::Dispatching)
                                && r.intent.collection_id().is_none()
                        })
                        .map(|r| r.intent);
                    let preview = if pending.is_none() {
                        Some(
                            session
                                .preview(PreviewBrowseCollectionRequest {
                                    schema_version:
                                        COLLECTION_AUTHORING_VERSION,
                                    input: query,
                                })
                                .await
                                .map_err(
                                    super::commands::authoring_error_message,
                                )?,
                        )
                    } else {
                        None
                    };
                    if let (Some(expected), Some(actual)) =
                        (&expected_index_observation, &preview)
                    {
                        if *expected != actual.observation {
                            return Err("All libraries changed since this view was loaded. Refresh Browse before saving.".into());
                        }
                    }
                    Ok(BrowseReady {
                        session,
                        preview,
                        pending,
                    })
                },
                move |result| {
                    DomainMessage::Ui(
                        M::BrowseSaveLoaded { generation, result }.into(),
                    )
                },
            )
        }
        M::BrowseSaveLoaded { generation, result } => {
            if !current_browse(state, generation) {
                return DomainUpdateResult::task(Task::none());
            }
            let draft = super::collections_tab_mut(state)
                .browse_save
                .as_mut()
                .unwrap();
            draft.phase = match result {
                Ok(BrowseReady {
                    session,
                    pending: Some(intent),
                    ..
                }) => {
                    // Display the retained operation's own name and scope after restart.
                    if let Ok(request) = serde_json::from_slice::<ferrex_player_api::collection_authoring::CreateBrowseCollectionRequest>(intent.request_bytes()) {
                        draft.title = request.title;
                        draft.input = request.input;
                    }
                    P::Unknown {
                        session,
                        operation_id: intent.operation_id(),
                        intent,
                    }
                }
                Ok(BrowseReady {
                    session,
                    preview: Some(preview),
                    ..
                }) if preview.complete => P::Ready { session, preview },
                Ok(_) => P::Failed(
                    "The full collection could not be checked. Try again."
                        .into(),
                ),
                Err(error) => P::Failed(error),
            };
            if draft.visible && matches!(draft.phase, P::Ready { .. }) {
                iced::widget::operation::focus(iced::widget::Id::new(
                    "collection-browse-name",
                ))
            } else {
                Task::none()
            }
        }
        M::CancelBrowseSave => {
            if let Some(d) =
                super::collections_tab_mut(state).browse_save.as_mut()
            {
                d.visible = false;
            }
            Task::none()
        }
        M::BrowseSaveTitleChanged(title) => {
            if browse_save_visible(state) {
                let d = super::collections_tab_mut(state)
                    .browse_save
                    .as_mut()
                    .unwrap();
                if matches!(d.phase, P::Ready { .. }) {
                    d.title = title.chars().take(200).collect();
                }
            }
            Task::none()
        }
        M::SubmitBrowseSave => {
            if !browse_save_visible(state) {
                return DomainUpdateResult::task(Task::none());
            }
            let d = super::collections_tab_mut(state)
                .browse_save
                .as_mut()
                .unwrap();
            let P::Ready { session, preview } = &d.phase else {
                return DomainUpdateResult::task(Task::none());
            };
            if d.title.trim().is_empty() {
                return DomainUpdateResult::task(Task::none());
            }
            let operation = Uuid::new_v4();
            let generation = d.generation;
            let preview = preview.clone();
            let session = session.clone();
            let prepared =
                match session.prepare_create(CreateBrowseCollectionRequest {
                    schema_version: COLLECTION_AUTHORING_VERSION,
                    operation_id: operation,
                    title: d.title.trim().into(),
                    input: d.input.clone(),
                    expected_observation: preview.observation.clone(),
                }) {
                    Ok(p) => p,
                    Err(e) => {
                        d.phase = P::Failed(
                            super::commands::authoring_error_message(e),
                        );
                        return DomainUpdateResult::task(Task::none());
                    }
                };
            let intent = match prepared.stored_intent() {
                Ok(i) => i,
                Err(e) => {
                    d.phase =
                        P::Failed(super::commands::authoring_error_message(e));
                    return DomainUpdateResult::task(Task::none());
                }
            };
            d.phase = P::Submitting {
                session,
                operation_id: operation,
                intent,
                preview: Some(preview),
            };
            Task::perform(submit(prepared), move |result| {
                DomainMessage::Ui(
                    M::BrowseSaveCompleted {
                        generation,
                        operation,
                        result,
                    }
                    .into(),
                )
            })
        }
        message @ (M::CheckBrowseSaveResult | M::RetryBrowseSaveOriginal) => {
            let retry = matches!(message, M::RetryBrowseSaveOriginal);
            if !browse_save_visible(state) {
                return DomainUpdateResult::task(Task::none());
            }
            let Some(authority) = state.content_access.as_ref() else {
                return DomainUpdateResult::task(Task::none());
            };
            let capture = state.api_service.collection_authoring_session(
                authority.account_id,
                authority.server_id,
            );
            let d = super::collections_tab_mut(state)
                .browse_save
                .as_mut()
                .unwrap();
            let P::Unknown {
                session,
                operation_id,
                intent,
            } = &d.phase
            else {
                return DomainUpdateResult::task(Task::none());
            };
            if retry && !d.result_checked {
                return DomainUpdateResult::task(Task::none());
            }
            d.checking_result = !retry;
            let generation = d.generation;
            let operation = *operation_id;
            let session = session.clone();
            let intent = intent.clone();
            d.phase = P::Submitting {
                session: session.clone(),
                operation_id: operation,
                intent: intent.clone(),
                preview: None,
            };
            Task::perform(
                async move {
                    let fresh = capture.await.map_err(|e| {
                        SubmitFailure::Uncertain(
                            super::commands::authoring_error_message(e),
                        )
                    })?;
                    if retry {
                        retry_original(fresh, intent).await
                    } else {
                        check_result(fresh, intent)
                            .await
                            .map_err(SubmitFailure::Uncertain)
                    }
                },
                move |result| {
                    DomainMessage::Ui(
                        M::BrowseSaveCompleted {
                            generation,
                            operation,
                            result,
                        }
                        .into(),
                    )
                },
            )
        }
        M::BrowseSaveCompleted {
            generation,
            operation,
            result,
        } => {
            if !current_browse(state, generation) {
                return DomainUpdateResult::task(Task::none());
            }
            let d = super::collections_tab_mut(state)
                .browse_save
                .as_mut()
                .unwrap();
            if d.checking_result
                && matches!(&result, Ok(outcome) if matches!(outcome.result,WriteResult::Unknown(_)))
            {
                d.result_checked = true;
            }
            d.checking_result = false;
            if let Some((phase, error)) =
                completed_browse_phase(&d.phase, operation, result)
            {
                d.phase = phase;
                d.error = error;
            }
            Task::none()
        }
        M::OpenBrowseSaved => {
            if !browse_save_visible(state) {
                return DomainUpdateResult::task(Task::none());
            }
            let d = super::collections_tab_mut(state)
                .browse_save
                .as_mut()
                .unwrap();
            let P::Saved(receipt) = &d.phase else {
                return DomainUpdateResult::task(Task::none());
            };
            if !receipt.available {
                return DomainUpdateResult::task(Task::none());
            }
            let id = receipt.collection_id;
            let origin = d.origin.clone();
            d.visible = false;
            return crate::domains::ui::shell_ui::return_point::open_collection_from_origin(
                state, id, origin,
            );
        }
        M::BrowseSaveFocusNext(backwards) => {
            if browse_save_visible(state) {
                if backwards {
                    iced::advanced::widget::operate(iced::advanced::widget::operation::scope(iced::widget::Id::new("collection-browse-modal-content"),iced::advanced::widget::operation::focusable::focus_previous()))
                } else {
                    iced::advanced::widget::operate(iced::advanced::widget::operation::scope(iced::widget::Id::new("collection-browse-modal-content"),iced::advanced::widget::operation::focusable::focus_next()))
                }
            } else {
                Task::none()
            }
        }
        _ => Task::none(),
    };
    DomainUpdateResult::task(task)
}
fn completed_browse_phase(
    phase: &super::state::BrowseSavePhase,
    operation: Uuid,
    result: Result<WriteOutcome, SubmitFailure>,
) -> Option<(super::state::BrowseSavePhase, Option<String>)> {
    use super::state::BrowseSavePhase as P;
    let P::Submitting {
        session,
        operation_id,
        intent,
        preview,
    } = phase
    else {
        return None;
    };
    if *operation_id != operation {
        return None;
    }
    let unknown = || P::Unknown {
        session: session.clone(),
        operation_id: operation,
        intent: intent.clone(),
    };
    Some(match result {
        Err(SubmitFailure::NotDispatched(reason)) if preview.is_some() => (
            P::Ready {
                session: session.clone(),
                preview: preview.clone().unwrap(),
            },
            Some(reason),
        ),
        Ok(outcome)
            if outcome.operation == operation
                && outcome.scope == Scope::of(intent) =>
        {
            match outcome.result {
                WriteResult::Saved(receipt) => (P::Saved(receipt), None),
                WriteResult::Rejected(reason) => (P::Failed(reason), None),
                WriteResult::Unknown(reason) => (unknown(), Some(reason)),
            }
        }
        Err(SubmitFailure::Uncertain(reason)) => (unknown(), Some(reason)),
        _ => (unknown(), None),
    })
}

fn current_browse(state: &crate::state::State, generation: Uuid) -> bool {
    super::collections_tab(state)
        .and_then(|t| t.browse_save.as_ref())
        .is_some_and(|d| {
            d.generation == generation && d.authority.is_current(state)
        })
}

#[derive(Debug, Clone)]
pub struct CollectionWrite {
    pub generation: Uuid,
    pub(crate) draft_generation: Option<Uuid>,
    pub(crate) original_title: Option<String>,
    pub(crate) original_actions: Vec<String>,
    pub(crate) authority: crate::common::messages::ContentTaskAuthority,
    pub intent: StoredAuthoringWrite,
    pub phase: CollectionWritePhase,
}
#[derive(Debug, Clone)]
pub enum CollectionWritePhase {
    Submitting,
    Unknown,
    Saved(CollectionAuthoringReceipt),
    Rejected(String),
}
pub fn update_edits(
    state: &mut crate::state::State,
    message: super::CollectionsMessage,
) -> crate::common::messages::DomainUpdateResult {
    use super::CollectionsMessage as M;
    use crate::common::messages::{
        ContentTaskAuthority, DomainMessage, DomainUpdateResult,
    };
    use iced::Task;
    let task = match message {
        M::SubmitEdits(id) => {
            let Some(authority) = ContentTaskAuthority::capture(state)
                .filter(|a| a.is_current(state))
            else {
                return DomainUpdateResult::task(Task::none());
            };
            let Some(workspace) =
                super::collections_tab_mut(state).workspaces.get_mut(&id)
            else {
                return DomainUpdateResult::task(Task::none());
            };
            if workspace.write.as_ref().is_some_and(|w| {
                matches!(
                    w.phase,
                    CollectionWritePhase::Submitting
                        | CollectionWritePhase::Unknown
                )
            }) {
                return DomainUpdateResult::task(Task::none());
            }
            let operation = Uuid::new_v4();
            let generation = Uuid::new_v4();
            let request = match workspace.edit_request(operation) {
                Ok(r) => r,
                Err(e) => {
                    workspace.error = Some(e.into());
                    return DomainUpdateResult::task(Task::none());
                }
            };
            let Some(session) = workspace.authoring_session.clone() else {
                return DomainUpdateResult::task(Task::none());
            };
            let prepared_result =
                if let Some(qualified) = workspace.qualified_source.as_ref() {
                    session.prepare_edits_with_snapshot(qualified, request)
                } else {
                    session.prepare_edits(id, request)
                };
            let prepared = match prepared_result {
                Ok(p) => p,
                Err(e) => {
                    workspace.error =
                        Some(super::commands::authoring_error_message(e));
                    return DomainUpdateResult::task(Task::none());
                }
            };
            let intent = match prepared.stored_intent() {
                Ok(i) => i,
                Err(e) => {
                    workspace.error =
                        Some(super::commands::authoring_error_message(e));
                    return DomainUpdateResult::task(Task::none());
                }
            };
            workspace.error = None;
            workspace.write = Some(CollectionWrite {
                generation,
                draft_generation: workspace
                    .draft
                    .as_ref()
                    .map(|d| d.generation),
                original_title: workspace
                    .draft
                    .as_ref()
                    .map(|d| d.definition.summary.title.clone()),
                original_actions: workspace
                    .draft
                    .as_ref()
                    .map_or_else(Vec::new, |d| {
                        d.actions.iter().map(|a| d.action_label(a)).collect()
                    }),
                authority,
                intent,
                phase: CollectionWritePhase::Submitting,
            });
            Task::perform(submit(prepared), move |result| {
                DomainMessage::Ui(
                    M::EditsCompleted {
                        collection_id: id,
                        generation,
                        operation,
                        result,
                    }
                    .into(),
                )
            })
        }
        M::CheckEditsResult(id) | M::RetryEditsOriginal(id) => {
            let retry = matches!(message, M::RetryEditsOriginal(_));
            let Some(write) = super::collections_tab(state)
                .and_then(|t| t.workspaces.get(&id))
                .and_then(|w| w.write.as_ref())
                .filter(|w| {
                    w.authority.is_current(state)
                        && matches!(w.phase, CollectionWritePhase::Unknown)
                })
                .cloned()
            else {
                return DomainUpdateResult::task(Task::none());
            };
            let Some(snapshot) = write.authority.snapshot.as_ref() else {
                return DomainUpdateResult::task(Task::none());
            };
            let capture = state.api_service.collection_authoring_session(
                write.authority.account_id,
                snapshot.server_id,
            );
            let operation = write.intent.operation_id();
            let generation = write.generation;
            super::collections_tab_mut(state)
                .workspaces
                .get_mut(&id)
                .unwrap()
                .write
                .as_mut()
                .unwrap()
                .phase = CollectionWritePhase::Submitting;
            Task::perform(
                async move {
                    let fresh = capture.await.map_err(|e| {
                        SubmitFailure::Uncertain(
                            super::commands::authoring_error_message(e),
                        )
                    })?;
                    if retry {
                        retry_original(fresh, write.intent).await
                    } else {
                        check_result(fresh, write.intent)
                            .await
                            .map_err(SubmitFailure::Uncertain)
                    }
                },
                move |result| {
                    DomainMessage::Ui(
                        M::EditsCompleted {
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
        M::EditsCompleted {
            collection_id: id,
            generation,
            operation,
            result,
        } => {
            let current = super::collections_tab(state)
                .and_then(|t| t.workspaces.get(&id))
                .and_then(|w| w.write.as_ref())
                .is_some_and(|w| {
                    w.generation == generation
                        && matches!(
                            w.phase,
                            CollectionWritePhase::Submitting
                                | CollectionWritePhase::Unknown
                        )
                        && w.intent.operation_id() == operation
                        && w.authority.is_current(state)
                });
            if !current {
                return DomainUpdateResult::task(Task::none());
            }
            let workspace = super::collections_tab_mut(state)
                .workspaces
                .get_mut(&id)
                .unwrap();
            let write = workspace.write.as_mut().unwrap();
            let phase = match result {
                Ok(outcome)
                    if outcome.operation == operation
                        && outcome.scope == Scope::of(&write.intent) =>
                {
                    match outcome.result {
                        WriteResult::Saved(receipt) => {
                            if write
                                .intent
                                .validate_receipt(&receipt, Delivery::ReadOnly)
                                .is_ok()
                            {
                                CollectionWritePhase::Saved(receipt)
                            } else {
                                CollectionWritePhase::Unknown
                            }
                        }
                        WriteResult::Rejected(reason) => {
                            CollectionWritePhase::Rejected(reason)
                        }
                        WriteResult::Unknown(_) => {
                            CollectionWritePhase::Unknown
                        }
                    }
                }
                Err(SubmitFailure::NotDispatched(reason)) => {
                    CollectionWritePhase::Rejected(reason)
                }
                _ => CollectionWritePhase::Unknown,
            };
            let receipt = match &phase {
                CollectionWritePhase::Saved(receipt) => Some(receipt.clone()),
                _ => None,
            };
            let same_draft = workspace.draft.as_ref().is_none_or(|d| {
                write.draft_generation.is_none_or(|g| d.generation == g)
            });
            if let CollectionWritePhase::Rejected(reason) = &phase {
                workspace.error = Some(reason.clone());
            }
            write.phase = phase;
            if let Some(receipt) = receipt.filter(|_| same_draft) {
                workspace.draft = None;
                workspace.candidates = None;
                workspace.selected.clear();
                workspace.toolbar_panel = None;
                workspace.saved_context = Some(super::readback::SavedContext {
                    status: if receipt.available {
                        super::readback::ReadbackStatus::Updating
                    } else {
                        super::readback::ReadbackStatus::Unavailable
                    },
                    receipt: receipt.clone(),
                    generation,
                    edit_epoch: workspace.edit_generation,
                });
                workspace.error = None;
                workspace.source_changed();
                let tab = super::collections_tab_mut(state);
                tab.async_state
                    .requests
                    .remove(&super::CollectionOperation::Detail(id));
                tab.async_state
                    .requests
                    .remove(&super::CollectionOperation::Items(id));
                if receipt.available {
                    super::readback::load(state, id, generation)
                } else {
                    Task::none()
                }
            } else {
                Task::none()
            }
        }
        _ => Task::none(),
    };
    DomainUpdateResult::task(task)
}

/// Explicit user retry only. The original record remains locked through readback,
/// durable attempt increment and dispatch; no modal callback can replace it.
pub async fn retry_original(
    session: CollectionAuthoringSession,
    intent: StoredAuthoringWrite,
) -> Result<WriteOutcome, SubmitFailure> {
    let scope = Scope::of(&intent);
    let storage_scope = scope.clone();
    let journal = disk(move || Journal::open(storage_scope))
        .await
        .map_err(SubmitFailure::Uncertain)?;
    retry_original_in(journal, session, intent).await
}
async fn retry_original_in(
    journal: Journal,
    session: CollectionAuthoringSession,
    intent: StoredAuthoringWrite,
) -> Result<WriteOutcome, SubmitFailure> {
    use ferrex_player_api::history::HistoryFailure;
    let scope = Scope::of(&intent);
    let operation = intent.operation_id();
    let reader = journal.clone();
    let original = intent.clone();
    let (record,ticket)=disk(move ||{
        let record=reader.records()?.into_iter().find(|r|r.intent.operation_id()==operation).ok_or("The original Save record is missing. Nothing was sent.".to_owned())?;
        if record.intent!=original {return Err("The saved request does not match this operation. Nothing was sent.".into());}
        Ok((record,reader.ticket(operation)?))
    }).await.map_err(SubmitFailure::Uncertain)?;
    match session.receipt_for(&intent).await {
        Ok(receipt)=>{
            let saved=receipt.clone();
            disk(move ||journal.advance(&ticket,Phase::Acknowledged {receipt:saved})).await.map_err(SubmitFailure::Uncertain)?;
            return Ok(WriteOutcome {scope,operation,result:WriteResult::Saved(receipt)});
        }
        Err(error) if error.failure==HistoryFailure::Missing && error.status==Some(404) && matches!(record.phase,Phase::Prepared|Phase::Dispatching)=>{},
        Err(_)=>return Ok(WriteOutcome {scope,operation,result:WriteResult::Unknown("The original result could not be checked. Nothing was sent again.".into())}),
    }
    let prepared =
        session.prepare_original_retry(&intent).map_err(|error| {
            SubmitFailure::Uncertain(super::commands::authoring_error_message(
                error,
            ))
        })?;
    let writer = journal.clone();
    let ticket = disk(move || writer.advance(&ticket, Phase::Dispatching))
        .await
        .map_err(SubmitFailure::Uncertain)?;
    let result = match prepared.send().await {
        Ok(receipt) => {
            let saved = receipt.clone();
            match disk(move ||journal.advance(&ticket,Phase::Acknowledged {receipt:saved})).await {
                Ok(_)=>WriteResult::Saved(receipt),Err(_)=>WriteResult::Unknown("The retry result could not be saved on this device. Check result before continuing.".into()),
            }
        }
        // A rejected new attempt is not proof of what happened to the original.
        Err(error) => WriteResult::Unknown(
            super::commands::authoring_error_message(error),
        ),
    };
    Ok(WriteOutcome {
        scope,
        operation,
        result,
    })
}
