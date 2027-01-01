//! Ordered entries live in the same account-scoped CollectionWorkspace as
//! the title editor. A view filter never participates in a saved order.
use super::{
    CollectionOperation, CollectionsMessage, collections_tab,
    collections_tab_mut, commands::authoring_error_message,
    guarded_collection_task,
};
use crate::{
    common::messages::{
        ContentTaskAuthority, DomainMessage, DomainUpdateResult,
    },
    domains::ui::{
        messages::UiMessage,
        shell_ui::{self, Destination, UiShellMessage},
    },
    state::State,
};
use ferrex_core::api::types::collections::*;
use ferrex_player_api::{
    collection_authoring::CollectionAuthoringSession, history::Delivery,
};
use iced::Task;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum Action {
    Listening(CollectionId, listening::Step),
    Playlists,
    All,
    Choose {
        targets: Vec<CollectionTarget>,
        append: bool,
        tracks: Vec<CollectionTarget>,
    },
    ChooseSeason {
        targets: Vec<CollectionTarget>,
        append: bool,
        tracks: Vec<CollectionTarget>,
    },
    SaveTo {
        collection_id: CollectionId,
        targets: Vec<CollectionTarget>,
        append: bool,
    },
    Play {
        collection_id: CollectionId,
        revision: u64,
    },
    Open(CollectionId),
    Inspected(
        CollectionId,
        Box<Option<(CollectionAuthoringSession, OrderedCollectionPage)>>,
    ),
    Directory(Result<Vec<OrderedCollectionSummary>, String>),
    Query(String),
    Tracks(bool),
    Name(String),
    New,
    Created(Result<CollectionId, String>),
    Destination(CollectionId),
    Loaded(
        CollectionId,
        Box<
            Result<(CollectionAuthoringSession, OrderedCollectionPage), String>,
        >,
    ),
    Change(CollectionId, Change),
    Written(
        CollectionId,
        Box<
            Result<
                (OrderedCollectionReceipt, OrderedCollectionPage),
                (String, bool),
            >,
        >,
    ),
}

#[derive(Debug, Clone)]
pub enum Change {
    Close,
    Reload,
    Edit,
    Undo,
    Save,
    Retry,
    UndoAdded,
    Cancel,
    Move(Uuid, bool),
    Remove(Uuid),
    Again(Uuid),
    Copy,
    Page(usize),
    Filter(String),
}

#[derive(Debug, Default, Clone)]
pub(super) struct Picker {
    pub authority: Option<ContentTaskAuthority>,
    pub targets: Vec<CollectionTarget>,
    pub tracks: Vec<CollectionTarget>,
    pub use_tracks: bool,
    pub season: bool,
    pub append: bool,
    pub lists: Vec<OrderedCollectionSummary>,
    pub query: String,
    pub name: String,
    pub loading: bool,
    pub error: Option<String>,
    pub creating: Option<CreateManualCollectionOnceRequest>,
    pub copy: Option<OrderedCollectionEdit>,
}
impl Picker {
    fn selection(
        targets: Vec<CollectionTarget>,
        append: bool,
        tracks: Vec<CollectionTarget>,
        season: bool,
    ) -> Self {
        Self {
            targets,
            append,
            use_tracks: append && !tracks.is_empty(),
            tracks,
            season,
            ..Default::default()
        }
    }

    fn expansion_label(&self) -> String {
        let noun = if self.season { "episode" } else { "track" };
        let n = self.tracks.len();
        let suffix = if n == 1 { "" } else { "s" };
        format!("{n} {noun}{suffix}")
    }

    pub fn selected(&self) -> &[CollectionTarget] {
        if self.use_tracks {
            &self.tracks
        } else {
            &self.targets
        }
    }
    pub fn eligible(&self, summary: &OrderedCollectionSummary) -> bool {
        if self.targets.is_empty() {
            summary.playlist
        } else {
            // Library playlists can hold the songs, but never an album
            // or season as a single occurrence.
            (summary.library_playlist.is_none()
                || self.use_tracks
                || self.tracks.is_empty())
                && self.selected().iter().all(|t| summary.accepts(*t))
        }
    }
}

#[derive(Debug, Default, Clone)]
pub(crate) struct Editor {
    options: Option<listening::Options>,
    pub active: bool,
    pub busy: bool,
    pub editing: bool,
    pub base: Option<OrderedCollectionPage>,
    pub session: Option<CollectionAuthoringSession>,
    pub edits: Vec<OrderedCollectionEdit>,
    pub rows: Vec<OrderedCollectionEntry>,
    pub query: String,
    pub page: usize,
    pub note: Option<String>,
    pub retry: Option<EditOrderedCollection>,
    pub undo_added: Option<Uuid>,
    pub existing: Option<Uuid>,
    pub authority: Option<ContentTaskAuthority>,
}

impl Editor {
    fn install(&mut self, base: OrderedCollectionPage) {
        self.options = None;
        self.rows = base.entries.clone();
        self.base = Some(base);
        self.busy = false;
        self.retry = None;
        self.editing = false;
        self.edits.clear();
        self.undo_added = None;
        self.existing = None;
        self.note = None;
    }

    fn replay(&mut self) {
        let Some(base) = &self.base else { return };
        self.rows = base.entries.clone();
        self.note = None;
        let mut count = 0;
        for edit in &self.edits {
            match edit {
                OrderedCollectionEdit::Move { entry, before } => {
                    if let Some(i) =
                        self.rows.iter().position(|r| r.id == *entry)
                    {
                        let row = self.rows.remove(i);
                        let at = before
                            .and_then(|b| {
                                self.rows.iter().position(|r| r.id == b)
                            })
                            .unwrap_or(self.rows.len());
                        self.rows.insert(at, row);
                    }
                }
                OrderedCollectionEdit::Remove { entry } => {
                    self.rows.retain(|r| r.id != *entry)
                }
                OrderedCollectionEdit::Save { target } => {
                    count += usize::from(
                        !self.rows.iter().any(|e| e.target == Some(*target)),
                    )
                }
                OrderedCollectionEdit::Append { targets } => {
                    count += targets.len()
                }
                OrderedCollectionEdit::Copy { count: total, .. } => {
                    count += *total
                }
                OrderedCollectionEdit::UndoAdditions { .. }
                | OrderedCollectionEdit::Replace { .. } => {}
            }
        }
        if count > 0 {
            let repeats = self.edits.iter().any(|e| {
                matches!(
                    e,
                    OrderedCollectionEdit::Append { .. }
                        | OrderedCollectionEdit::Copy { .. }
                )
            });
            self.note = Some(
                if repeats
                    && base.duplicate_policy
                        != CollectionDuplicatePolicy::KeepAll
                {
                    format!(
                        "Adding {count}. Saving will allow repeats in this collection."
                    )
                } else {
                    format!("Adding {count} at the end")
                },
            );
        }
    }

    fn stage(&mut self, targets: Vec<CollectionTarget>, append: bool) {
        let Some(base) = &self.base else { return };
        if targets.is_empty() {
            return;
        }
        if !base.editable {
            self.note =
                Some("This list is read-only. Make a copy to edit it.".into());
            return;
        }
        let maximum = if append {
            ORDERED_COLLECTION_LIMIT.saturating_sub(self.rows.len())
        } else {
            ORDERED_BATCH
        };
        if targets.len() > maximum {
            self.note = Some(if append {
                format!(
                    "This collection has room for {maximum} more entries. Choose a smaller selection or a new collection."
                )
            } else {
                format!("Choose at most {maximum} additions together.")
            });
            return;
        }
        if append {
            self.edits.push(OrderedCollectionEdit::Append { targets });
        } else {
            self.existing = if let [target] = targets.as_slice() {
                self.rows
                    .iter()
                    .find(|e| e.target == Some(*target))
                    .map(|e| e.id)
            } else {
                None
            };
            let mut known: std::collections::HashSet<_> =
                self.rows.iter().filter_map(|v| v.target).collect();
            self.edits.extend(
                targets
                    .into_iter()
                    .filter(|t| known.insert(*t))
                    .map(|target| OrderedCollectionEdit::Save { target }),
            );
        }
        self.editing = !self.edits.is_empty();
        self.replay();
        if !self.editing {
            self.note = Some("Already saved".into());
        }
    }

    fn local(&mut self, change: Change) {
        if self.busy || self.retry.is_some() {
            return;
        }
        match change {
            Change::Edit => {
                self.editing = self.base.as_ref().is_some_and(|b| b.editable)
            }
            Change::Page(page) => self.page = page,
            Change::Filter(query) => {
                self.query = query;
                self.page = 0;
            }
            Change::Cancel => {
                self.edits.clear();
                self.editing = false;
                self.replay()
            }
            Change::Close if self.edits.is_empty() => self.active = false,
            Change::Again(id) if !self.editing && self.existing == Some(id) => {
                self.editing = true;
                self.existing = None;
                self.local(Change::Again(id))
            }
            _ if !self.editing => (),
            Change::Undo => {
                self.edits.pop();
                self.replay()
            }
            Change::Again(id) => {
                if let Some(target) = self
                    .rows
                    .iter()
                    .find(|e| e.id == id && e.available)
                    .and_then(|e| e.target)
                {
                    self.stage(vec![target], true);
                }
            }
            Change::Remove(entry) => {
                self.edits.push(OrderedCollectionEdit::Remove { entry });
                self.replay()
            }
            Change::Move(entry, earlier) if self.query.trim().is_empty() => {
                let Some(i) = self.rows.iter().position(|v| v.id == entry)
                else {
                    return;
                };
                let before = if earlier {
                    let Some(previous) = i.checked_sub(1) else {
                        return;
                    };
                    Some(self.rows[previous].id)
                } else {
                    if i + 1 >= self.rows.len() {
                        return;
                    }
                    self.rows.get(i + 2).map(|v| v.id)
                };
                self.edits
                    .push(OrderedCollectionEdit::Move { entry, before });
                self.replay()
            }
            _ => (),
        }
    }

    fn request(&self) -> Option<EditOrderedCollection> {
        let base = self.base.as_ref()?;
        if !base.editable || self.edits.is_empty() {
            return None;
        }
        Some(EditOrderedCollection {
            operation_id: Uuid::now_v7(),
            expected_revision: base.revision,
            observation: base.observation.clone(),
            keep_all: self.edits.iter().any(|v| {
                matches!(
                    v,
                    OrderedCollectionEdit::Append { .. }
                        | OrderedCollectionEdit::Copy { .. }
                )
            }),
            edits: self.edits.clone(),
        })
    }
}

pub(super) fn message(action: Action) -> UiMessage {
    CollectionsMessage::Ordered(action).into()
}
fn done(action: Action) -> DomainMessage {
    DomainMessage::Ui(message(action))
}

fn editor(state: &mut State, id: CollectionId) -> &mut Editor {
    &mut collections_tab_mut(state)
        .workspaces
        .entry(id)
        .or_default()
        .ordered
}

fn open(
    state: &mut State,
    id: CollectionId,
    addition: Option<(Vec<CollectionTarget>, bool)>,
    copy: Option<OrderedCollectionEdit>,
) -> DomainUpdateResult {
    let Some(access) = state
        .content_access
        .as_ref()
        .filter(|v| v.is_current(crate::host_now()))
    else {
        return DomainUpdateResult::task(Task::none());
    };
    let capture = state
        .api_service
        .collection_authoring_session(access.account_id, access.server_id);
    let authority = ContentTaskAuthority::capture(state);
    let tab = collections_tab_mut(state);
    let workspace = tab.workspaces.entry(id).or_default();
    if workspace.is_editing()
        || workspace.edit_loading
        || workspace.ordered.busy
        || workspace.ordered.retry.is_some()
        || !workspace.ordered.edits.is_empty()
    {
        workspace.ordered.note =
            Some("Finish the current changes before adding more.".into());
        return shell_ui::update_shell_ui(
            state,
            UiShellMessage::ViewCollection(id),
        );
    }
    workspace.toolbar_panel = None;
    workspace.ordered = Editor {
        active: true,
        busy: true,
        authority,
        ..Default::default()
    };
    if let Some((targets, append)) = addition {
        workspace.ordered.edits = if append {
            vec![OrderedCollectionEdit::Append { targets }]
        } else {
            targets
                .into_iter()
                .map(|target| OrderedCollectionEdit::Save { target })
                .collect()
        };
    }
    if let Some(copy) = copy {
        workspace.ordered.edits = vec![copy];
    }
    tab.async_state.picker = None;
    let mut opened =
        shell_ui::update_shell_ui(state, UiShellMessage::ViewCollection(id));
    let task = Task::perform(
        async move {
            let session = capture.await.map_err(authoring_error_message)?;
            let page =
                session.ordered(id).await.map_err(authoring_error_message)?;
            Ok((session, page))
        },
        move |result| done(Action::Loaded(id, Box::new(result))),
    );
    opened.task = Task::batch([
        opened.task,
        guarded_collection_task(state, CollectionOperation::Ordered(id), task),
    ]);
    opened
}

fn choose(
    state: &mut State,
    targets: Vec<CollectionTarget>,
    append: bool,
    tracks: Vec<CollectionTarget>,
    season: bool,
) -> DomainUpdateResult {
    let Some(access) = state
        .content_access
        .as_ref()
        .filter(|v| v.is_current(crate::host_now()))
    else {
        return DomainUpdateResult::task(Task::none());
    };
    let capture = state
        .api_service
        .collection_authoring_session(access.account_id, access.server_id);
    let mut result = shell_ui::update_shell_ui(
        state,
        UiShellMessage::SelectDestination(Destination::Collections),
    );
    let authority = ContentTaskAuthority::capture(state);
    collections_tab_mut(state).async_state.picker = Some(Picker {
        authority,
        loading: true,
        ..Picker::selection(targets, append, tracks, season)
    });
    let task = Task::perform(
        async move {
            let session = capture.await.map_err(authoring_error_message)?;
            session
                .ordered_directory()
                .await
                .map_err(authoring_error_message)
        },
        |result| done(Action::Directory(result)),
    );
    result.task = Task::batch([
        result.task,
        guarded_collection_task(
            state,
            CollectionOperation::OrderedDirectory,
            task,
        ),
    ]);
    result
}

fn create(state: &mut State) -> DomainUpdateResult {
    let Some(access) = state
        .content_access
        .as_ref()
        .filter(|v| v.is_current(crate::host_now()))
    else {
        return DomainUpdateResult::task(Task::none());
    };
    let account = access.account_id;
    let capture = state
        .api_service
        .collection_authoring_session(account, access.server_id);
    let Some(picker) = collections_tab_mut(state).async_state.picker.as_mut()
    else {
        return DomainUpdateResult::task(Task::none());
    };
    if picker.name.trim().is_empty() || picker.loading {
        return DomainUpdateResult::task(Task::none());
    }
    let request = picker.creating.clone().unwrap_or_else(|| {
        let mut collection = super::default_manual_collection_request();
        collection.title = picker.name.trim().into();
        collection.owner.owner_type = CollectionOwnerType::User;
        collection.owner.user_id = Some(account);
        collection.presentation = CollectionPresentationMode::Playlist;
        collection.duplicate_policy = CollectionDuplicatePolicy::KeepAll;
        CreateManualCollectionOnceRequest {
            request_id: Uuid::now_v7(),
            collection,
        }
    });
    picker.loading = true;
    picker.creating = Some(request.clone());
    let task = Task::perform(
        async move {
            let session = capture.await.map_err(authoring_error_message)?;
            session
                .create_ordered(&request)
                .await
                .map_err(authoring_error_message)
        },
        |result| done(Action::Created(result)),
    );
    DomainUpdateResult::task(guarded_collection_task(
        state,
        CollectionOperation::OrderedDirectory,
        task,
    ))
}

fn submit(
    state: &mut State,
    id: CollectionId,
    change: Change,
) -> DomainUpdateResult {
    let e = editor(state, id);
    if e.busy {
        return DomainUpdateResult::task(Task::none());
    }
    let Some(session) = e.session.clone() else {
        return DomainUpdateResult::task(Task::none());
    };
    let request = match change {
        Change::Retry => e.retry.clone(),
        Change::UndoAdded
            if !e.editing && e.undo_added.is_some() && e.retry.is_none() =>
        {
            e.edits = e
                .undo_added
                .into_iter()
                .map(|operation_id| OrderedCollectionEdit::UndoAdditions {
                    operation_id,
                })
                .collect();
            e.request()
        }
        Change::Save if e.editing && e.retry.is_none() => e.request(),
        _ => None,
    };
    let Some(request) = request else {
        return DomainUpdateResult::task(Task::none());
    };
    e.busy = true;
    e.retry = Some(request.clone());
    e.note = None;
    let task = Task::perform(
        async move {
            let receipt =
                session.edit_ordered(id, &request).await.map_err(|error| {
                    let unknown = error.delivery == Delivery::Uncertain;
                    (authoring_error_message(error), unknown)
                })?;
            let page = session.ordered(id).await.map_err(|_| {
                ("Saved. Retry to verify the order.".into(), true)
            })?;
            if page.revision < receipt.revision {
                return Err((
                    "Saved. The latest order is not available yet.".into(),
                    true,
                ));
            }
            Ok((receipt, page))
        },
        move |result| done(Action::Written(id, Box::new(result))),
    );
    DomainUpdateResult::task(guarded_collection_task(
        state,
        CollectionOperation::Ordered(id),
        task,
    ))
}

/// The video grid cannot represent a music occurrence. Inspect just the first
/// page on ordinary detail reads. Never replace an open draft or a newer visit.
pub(super) fn inspect(
    state: &mut State,
    id: CollectionId,
) -> Task<DomainMessage> {
    let Some(access) = state
        .content_access
        .as_ref()
        .filter(|v| v.is_current(crate::host_now()))
    else {
        return Task::none();
    };
    let Some(tab) = collections_tab(state) else {
        return Task::none();
    };
    let Some(super::CollectionDetailLoadState::Loaded(detail)) =
        tab.detail_states.get(&id)
    else {
        return Task::none();
    };
    let summary = &detail.summary;
    if !super::is_manual_collection(summary) {
        return Task::none();
    }
    let mut prefer =
        summary.presentation == CollectionPresentationMode::Playlist;
    if let Some(w) = tab.workspaces.get(&id) {
        let e = &w.ordered;
        if w.is_editing()
            || w.edit_loading
            || e.busy
            || e.editing
            || e.retry.is_some()
            || !e.edits.is_empty()
        {
            return Task::none();
        }
        if e.active {
            if e.base
                .as_ref()
                .is_none_or(|page| page.revision >= summary.version.revision)
            {
                return Task::none();
            }
            prefer = true;
        }
    }
    let capture = state
        .api_service
        .collection_authoring_session(access.account_id, access.server_id);
    let task = Task::perform(
        async move {
            let session = capture.await.ok()?;
            let page = session.ordered_if_needed(id, prefer).await.ok()??;
            Some((session, page))
        },
        move |result| done(Action::Inspected(id, Box::new(result))),
    );
    guarded_collection_task(state, CollectionOperation::Ordered(id), task)
}

pub(super) fn update(state: &mut State, action: Action) -> DomainUpdateResult {
    match action {
        Action::Listening(id, step) => {
            return listening::change(state, id, step);
        }
        Action::Choose {
            targets,
            append,
            tracks,
        } => return choose(state, targets, append, tracks, false),
        Action::ChooseSeason {
            targets,
            append,
            tracks,
        } => return choose(state, targets, append, tracks, true),
        Action::Playlists => {
            return choose(state, vec![], false, vec![], false);
        }
        Action::All => {
            collections_tab_mut(state).async_state.picker = None;
        }
        Action::Open(id) => return open(state, id, None, None),
        Action::SaveTo {
            collection_id,
            targets,
            append,
        } => return open(state, collection_id, Some((targets, append)), None),
        Action::New => return create(state),
        Action::Inspected(id, result) => {
            let authority = ContentTaskAuthority::capture(state);
            let tab = collections_tab_mut(state);
            if let Some((session, page)) = *result
                && let Some(super::CollectionDetailLoadState::Loaded(detail)) =
                    tab.detail_states.get(&id)
                && page.revision == detail.summary.version.revision
                && let Some(w) = tab.workspaces.get_mut(&id)
                && !w.ordered.busy
                && !w.ordered.editing
                && w.ordered.edits.is_empty()
                && w.ordered.retry.is_none()
                && !w.is_editing()
                && !w.edit_loading
            {
                w.ordered = Editor {
                    active: true,
                    authority,
                    session: Some(session),
                    ..Default::default()
                };
                w.ordered.install(page);
            }
        }
        Action::Loaded(id, result) => {
            let e = editor(state, id);
            e.busy = false;
            match *result {
                Ok((session, page)) => {
                    let edits = std::mem::take(&mut e.edits);
                    e.install(page);
                    e.session = Some(session);
                    if matches!(
                        edits.first(),
                        Some(OrderedCollectionEdit::Copy { .. })
                    ) {
                        if e.base.as_ref().is_some_and(|b| b.editable) {
                            e.edits = edits;
                            e.editing = true;
                            e.replay()
                        }
                        return DomainUpdateResult::task(Task::none());
                    }
                    let append = matches!(
                        edits.first(),
                        Some(OrderedCollectionEdit::Append { .. })
                    );
                    let targets = edits
                        .into_iter()
                        .flat_map(|edit| match edit {
                            OrderedCollectionEdit::Append { targets } => {
                                targets
                            }
                            OrderedCollectionEdit::Save { target } => {
                                vec![target]
                            }
                            _ => vec![],
                        })
                        .collect::<Vec<_>>();
                    if !targets.is_empty() {
                        e.stage(targets, append);
                    }
                }
                Err(why) => {
                    e.note = Some(why);
                    e.edits.clear();
                }
            }
        }
        Action::Change(id, change) => match change {
            Change::Save | Change::Retry | Change::UndoAdded => {
                return submit(state, id, change);
            }
            Change::Reload => {
                let e = editor(state, id);
                if e.busy || e.retry.is_some() {
                    return DomainUpdateResult::task(Task::none());
                }
                e.edits.clear();
                return open(state, id, None, None);
            }
            Change::Copy => {
                let e = editor(state, id);
                if let Some(targets) =
                    e.rows.iter().map(|v| v.target).collect::<Option<Vec<_>>>()
                    && !targets.is_empty()
                {
                    let Some(page) = &e.base else {
                        return DomainUpdateResult::task(Task::none());
                    };
                    let copy = OrderedCollectionEdit::Copy {
                        source: id,
                        observation: page.observation.clone(),
                        count: targets.len(),
                    };
                    let result = choose(state, targets, true, vec![], false);
                    if let Some(picker) =
                        &mut collections_tab_mut(state).async_state.picker
                    {
                        picker.copy = Some(copy);
                    }
                    return result;
                }
            }
            _ => editor(state, id).local(change),
        },
        Action::Written(id, result) => {
            let e = editor(state, id);
            e.busy = false;
            match *result {
                Ok((receipt, page)) => {
                    if receipt.revision == page.revision {
                        e.install(page);
                        e.undo_added = (!receipt.added.is_empty())
                            .then_some(receipt.operation_id);
                        e.note = Some("Saved".into());
                    } else {
                        e.install(page);
                        e.note =
                            Some("Saved. Showing newer changes too.".into());
                    }
                    return DomainUpdateResult::task(Task::batch([
                        super::start_collections_refresh(state),
                        super::start_collection_detail_load(state, id),
                        super::start_collection_items_load(
                            state, id, None, false,
                        ),
                    ]));
                }
                Err((why, unknown)) => {
                    if !unknown {
                        e.retry = None;
                        if !e.editing {
                            e.edits.clear();
                        }
                    }
                    e.note = Some(why);
                }
            }
        }
        Action::Play { .. } => (),
        other => {
            let Some(picker) =
                collections_tab_mut(state).async_state.picker.as_mut()
            else {
                return DomainUpdateResult::task(Task::none());
            };
            match other {
                Action::Directory(result) => {
                    picker.loading = false;
                    match result {
                        Ok(lists) => picker.lists = lists,
                        Err(why) => picker.error = Some(why),
                    }
                }
                Action::Query(value) => picker.query = value,
                Action::Name(value) if picker.creating.is_none() => {
                    picker.name = value
                }
                Action::Tracks(tracks) if !picker.tracks.is_empty() => {
                    picker.use_tracks = tracks
                }
                Action::Created(Err(why)) => {
                    picker.loading = false;
                    picker.error = Some(why);
                }
                Action::Destination(id) | Action::Created(Ok(id)) => {
                    let created = picker.creating.is_some();
                    let targets = picker.selected().to_vec();
                    let append = picker.append || picker.use_tracks;
                    let copy = picker.copy.clone();
                    let mut result = open(
                        state,
                        id,
                        (!targets.is_empty()).then_some((targets, append)),
                        copy,
                    );
                    if created {
                        result.task = Task::batch([
                            result.task,
                            super::start_collections_refresh(state),
                        ]);
                    }
                    return result;
                }
                _ => (),
            }
        }
    }
    DomainUpdateResult::task(Task::none())
}

/// Sharing must use the original library route for catalog stations. A
/// mixed manual order uses the collection route regardless of presentation.
pub(crate) fn legacy_sharing(
    state: &State,
    id: CollectionId,
) -> Option<ferrex_player_api::sharing::SharingTarget> {
    let e = &collections_tab(state)?.workspaces.get(&id)?.ordered;
    if !e.active
        || e.editing
        || e.busy
        || e.retry.is_some()
        || !e.authority.as_ref()?.is_current(state)
    {
        return None;
    }
    let page = e.base.as_ref()?;
    if !page.access?.is_owner {
        return None;
    }
    let library = page.library_playlist.map(|v| v.library).or_else(|| {
        page.entries
            .iter()
            .find_map(|row| row.target)
            .map(|t| t.library())
    })?;
    Some(ferrex_player_api::sharing::SharingTarget::Playlist(
        library.0,
        id.0,
        page.revision,
    ))
}

mod listening;
mod view;
pub(crate) const WINDOW: usize = 50;
pub(crate) use view::{detail_view, picker_view};

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_model::{
        LibraryId,
        catalog::{ItemId, ItemRef},
    };

    #[test]
    fn ordered_editor_expands_only_explicit_additions_by_default() {
        let library = LibraryId::new();
        let item = || CollectionTarget::Catalog {
            target: ItemRef {
                library,
                item: ItemId::generate(),
            },
        };
        let container = item();
        let a = item();
        let b = item();
        for season in [true, false] {
            let choices = |append| {
                Picker::selection(
                    vec![container],
                    append,
                    vec![a, b, a],
                    season,
                )
            };
            assert_eq!(choices(false).selected(), &[container]);
            let mut add = choices(true);
            assert_eq!(add.selected(), &[a, b, a]);
            assert_eq!(
                add.expansion_label(),
                if season { "3 episodes" } else { "3 tracks" }
            );
            add.use_tracks = false;
            assert_eq!(add.selected(), &[container]);
            let empty =
                Picker::selection(vec![container], true, vec![], season);
            assert_eq!(empty.selected(), &[container]);
        }
    }

    #[test]
    fn ordered_editor_roundtrip_keeps_repeat_identity() {
        let target = CollectionTarget::Catalog {
            target: ItemRef {
                library: LibraryId::new(),
                item: ItemId::generate(),
            },
        };
        let first = Uuid::now_v7();
        let second = Uuid::now_v7();
        let entry = |id| OrderedCollectionEntry {
            music: None,
            id,
            target: Some(target),
            catalog_kind: Some("music.recording".into()),
            title: "Song".into(),
            available: true,
        };
        let mut page = OrderedCollectionPage {
            shared_source: false,
            library_playlist: None,
            record_listens: true,
            access: None,
            collection_id: CollectionId::new(),
            title: "Mix".into(),
            revision: 1,
            duplicate_policy: CollectionDuplicatePolicy::DeduplicateMedia,
            editable: true,
            entries: vec![entry(first)],
            next: None,
            total: 1,
            observation: "one".into(),
            requires_ordered: false,
        };
        let mut e = Editor::default();
        e.install(page.clone());
        e.stage(vec![target], false);
        assert!(e.request().is_none());
        assert_eq!(e.note.as_deref(), Some("Already saved"));
        e.local(Change::Edit);
        e.local(Change::Again(first));
        let add = e.request().unwrap();
        assert!(add.keep_all);
        assert_eq!(
            add.edits,
            vec![OrderedCollectionEdit::Append {
                targets: vec![target]
            }]
        );
        e.local(Change::Undo);
        assert!(e.request().is_none());
        page.entries.push(entry(second));
        page.total = 2;
        page.revision = 2;
        page.observation = "two".into();
        e.install(page);
        e.local(Change::Edit);
        e.local(Change::Filter("Song".into()));
        e.local(Change::Move(second, true));
        assert!(e.request().is_none());
        e.local(Change::Filter(String::new()));
        e.local(Change::Move(second, true));
        assert_eq!(e.rows[0].id, second);
        let request = e.request().unwrap();
        assert_eq!(request.expected_revision, 2);
        assert_eq!(
            request.edits,
            vec![OrderedCollectionEdit::Move {
                entry: second,
                before: Some(first)
            }]
        );
        e.local(Change::Remove(first));
        assert_eq!(e.rows.len(), 1);
        assert_eq!(e.rows[0].id, second);
        e.local(Change::Undo);
        assert_eq!(e.rows[1].id, first);
        e.local(Change::Cancel);
        assert_eq!(e.rows[0].id, first);
    }
}
pub(crate) fn matches_filter(
    entry: &OrderedCollectionEntry,
    query: &str,
) -> bool {
    if query.is_empty() || entry.title.to_lowercase().contains(query) {
        return true;
    }
    entry
        .music
        .as_ref()
        .filter(|_| entry.available)
        .is_some_and(|m| {
            [&m.artist, &m.album]
                .into_iter()
                .flatten()
                .any(|s| s.to_lowercase().contains(query))
        })
}

fn track_length(ms: u64) -> String {
    let seconds = ms / 1000;
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

fn music_detail(entry: &OrderedCollectionEntry) -> Option<String> {
    let music = entry.music.as_ref().filter(|_| entry.available)?;
    let mut fields = Vec::new();
    for field in [music.artist.as_deref(), music.album.as_deref()]
        .into_iter()
        .flatten()
    {
        if field != entry.title && !fields.iter().any(|v| v == field) {
            fields.push(field.to_string());
        }
    }
    if let Some(ms) = music.duration_ms {
        fields.push(track_length(ms));
    }
    (!fields.is_empty()).then(|| fields.join("  ·  "))
}

#[cfg(test)]
mod playlist_rows {
    use super::*;
    #[test]
    fn listening_metadata_follows_occurrences_and_access() {
        let mut entry = OrderedCollectionEntry {
            id: Uuid::new_v4(),
            title: "Orbit".into(),
            available: true,
            target: None,
            catalog_kind: Some("music.recording".into()),
            music: Some(CollectionMusic {
                revision: 2,
                cover_revision: None,
                artist: Some("Artist".into()),
                album: Some("New Record".into()),
                duration_ms: Some(188001),
            }),
        };
        assert_eq!(
            music_detail(&entry).as_deref(),
            Some("Artist  ·  New Record  ·  3:08")
        );
        assert_eq!(track_length(3722000), "1:02:02");
        assert!(
            matches_filter(&entry, "artist")
                && matches_filter(&entry, "record")
        );
        entry.available = false;
        assert!(
            music_detail(&entry).is_none() && !matches_filter(&entry, "artist")
        );
    }
}
