//! Desktop host for the shared collection-save controller
//! (`ferrex_presentation::collection_save`, D1).
//!
//! The controller owns every phase, gate, late-result fence and status copy.
//! This module binds it to the desktop session, runs its effects over
//! `ApiService` as `iced::Task`s, stores its pending bytes, and keeps the
//! desktop-only parts: focus (I6), the caller restored on close, and the
//! collection revisit. A failed write is reconciled, never retried.
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use ferrex_core::{
    api::types::collections::*,
    domain::users::rbac::{permissions, roles},
};
use ferrex_model::{LibraryId, MediaID, MovieID, SeriesID};
use ferrex_player_api::services::api::ApiService;
use ferrex_player_auth::AuthenticationFlow;
use ferrex_player_foundation::repository::RepositoryError;
use ferrex_presentation::{
    Controller,
    collection_save::{
        AddReceipt, AddStatus, AddedItem, CollectionKey, CollectionSave,
        CollectionSaveEffect, CollectionSaveEvent, CollectionSaveView,
        Destination, LibraryKey, MediaScope, PERSIST_SLOT, RemoveReceipt,
        RequestKey, SaveBinding, SaveFailure, SaveFocus, SaveLayer, SaveMedia,
        SaveMediaKind, SaveNotice, SaveResult,
    },
    connection_lifecycle::same_session,
    navigation::CallerToken,
    play_intent::MediaKey,
};
use iced::{
    Task,
    widget::{Id, operation::scroll_to, scrollable::AbsoluteOffset},
};
use uuid::Uuid;

use super::{
    collections,
    messages::UiMessage,
    playback_ui::intent,
    scroll_manager::ScrollState,
    tabs::{TabId, TabState},
    types::ViewState,
    views::{
        tenfoot::{detail::TenFootDetailState, home::TenFootHomeState},
        virtual_carousel::{CarouselFocus, CarouselKey},
    },
};
use crate::infra::shader_widgets::background::state::BackgroundShaderState;
use crate::infra::shader_widgets::poster::{PosterFace, PosterInstanceKey};
use crate::{
    common::messages::{DomainMessage, DomainUpdateResult},
    domains::search::types::Attempt,
    state::State,
};

/// The controller's types other desktop surfaces send, match or read.
pub use ferrex_presentation::collection_save::{
    LayerState, SaveActionKind, SaveOutcome, SavePhase, WriteKind,
};

/// Destinations per chooser page on the desktop.
pub const PAGE_SIZE: usize = 4;
const MAX_READ_PAGES: usize = 1024;
const MAX_STORED_BYTES: u64 = 64 * 1024;
const STALE_ORIGIN: &str =
    "Close and reopen Save from this title before viewing the collection.";
/// How long a save notice stays up; selecting it reopens the operation.
const NOTICE_DURATION: std::time::Duration = std::time::Duration::from_secs(6);

/// The host's navigation note when View can no longer return to its caller.
pub(crate) fn stale_origin_copy() -> &'static str {
    STALE_ORIGIN
}

/// Host focus over the controller's logical targets (I6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollectionSaveFocus {
    /// A destination row.
    Destination(CollectionId),
    /// The new collection's name field.
    NameField,
    /// One of the layer's actions.
    Action(SaveActionKind),
}

impl From<SaveFocus> for CollectionSaveFocus {
    fn from(focus: SaveFocus) -> Self {
        match focus {
            SaveFocus::Destination { key } => {
                Self::Destination(CollectionId(key.0))
            }
            SaveFocus::NameField => Self::NameField,
            SaveFocus::Action { kind } => Self::Action(kind),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Account {
    user: Uuid,
    server: String,
    epoch: u64,
    admin: bool,
    content_scope: Option<(Uuid, i64, i64)>,
}

/// Navigation identity of one collection revisit read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevisitRequest {
    request: Uuid,
    account: Account,
    collection: CollectionId,
}

/// Where pending saves are stored between runs (I5). Rust validates the bytes.
#[derive(Debug, Clone)]
pub(crate) struct SaveStore {
    path: PathBuf,
    latest: Arc<AtomicU64>,
    writer: Arc<Mutex<()>>,
}

impl SaveStore {
    pub(crate) fn at(path: PathBuf) -> Self {
        Self {
            path,
            latest: Arc::new(AtomicU64::new(0)),
            writer: Arc::new(Mutex::new(())),
        }
    }

    fn default_location() -> Option<Self> {
        Self::default_location_for("collection-save", "pending.bin")
    }

    /// A store in the player's state directory.
    pub(crate) fn default_location_for(dir: &str, file: &str) -> Option<Self> {
        let dirs =
            directories::ProjectDirs::from("", "ferrex", "ferrex-player")?;
        Some(Self::at(
            dirs.state_dir()
                .unwrap_or(dirs.data_local_dir())
                .join(dir)
                .join(file),
        ))
    }

    /// The stored bytes, read once per sign-in. The file holds at most a few
    /// dozen records.
    pub(crate) fn load(&self) -> Vec<u8> {
        let small = std::fs::metadata(&self.path)
            .is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_STORED_BYTES);
        if !small {
            return Vec::new();
        }
        std::fs::read(&self.path).unwrap_or_default()
    }

    fn write(&self, bytes: &[u8]) {
        if bytes.is_empty() {
            let _ = std::fs::remove_file(&self.path);
            return;
        }
        let Some(parent) = self.path.parent() else {
            return;
        };
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
        let temporary = self.path.with_extension("tmp");
        if std::fs::write(&temporary, bytes).is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(
                    &temporary,
                    std::fs::Permissions::from_mode(0o600),
                );
            }
            let _ = std::fs::rename(&temporary, &self.path);
        }
    }

    /// Replace the stored bytes off the UI thread; a newer write supersedes
    /// an older one that has not started.
    pub(crate) fn persist(&self, bytes: Vec<u8>) -> Task<DomainMessage> {
        let generation = self.latest.fetch_add(1, Ordering::SeqCst) + 1;
        let store = self.clone();
        Task::future(async move {
            let _writer = store.writer.lock();
            if store.latest.load(Ordering::SeqCst) == generation {
                store.write(&bytes);
            }
        })
        .discard()
    }
}

#[derive(Debug, Clone)]
pub struct CollectionSaveState {
    /// A Save layer is shown. Mirrors the controller view.
    pub visible: bool,
    /// The controller's latest view.
    pub view: CollectionSaveView,
    /// Host focus (I6).
    pub focus: Option<CollectionSaveFocus>,
    /// The caller moved on, so View cannot return to it.
    pub stale_origin: bool,
    controller: CollectionSave,
    bound: Option<SaveBinding>,
    /// The last bytes the controller persisted in this process. Once set they
    /// are authoritative: the file may still hold an older copy while a write
    /// is in flight, and restoring that would revive dropped operations.
    persisted: Option<Vec<u8>>,
    origin: Option<(SaveMedia, OriginContext)>,
    revisit_requests: HashMap<CollectionId, RevisitRequest>,
    store: Option<SaveStore>,
}

impl Default for CollectionSaveState {
    fn default() -> Self {
        Self {
            visible: false,
            view: CollectionSaveView::default(),
            focus: None,
            stale_origin: false,
            controller: CollectionSave::new(PAGE_SIZE as u32),
            bound: None,
            persisted: None,
            origin: None,
            revisit_requests: HashMap::new(),
            // Off until the application boot opts in, so tests and isolated
            // presets never touch the user's state directory.
            store: None,
        }
    }
}

impl CollectionSaveState {
    /// The visible layer.
    pub fn layer(&self) -> Option<&SaveLayer> {
        self.view.layer.as_ref()
    }

    /// Work is in flight in the visible layer.
    pub fn is_busy(&self) -> bool {
        self.layer().is_some_and(|layer| layer.busy)
    }

    pub fn is_focused(&self, target: &CollectionSaveFocus) -> bool {
        self.focus.as_ref() == Some(target)
    }

    /// The layer's traversal order: destination rows, the name field, then
    /// every enabled action.
    pub fn focus_targets(&self) -> Vec<CollectionSaveFocus> {
        let Some(layer) = self.layer() else {
            return vec![CollectionSaveFocus::Action(SaveActionKind::Dismiss)];
        };
        layer
            .destinations
            .iter()
            .map(|row| {
                CollectionSaveFocus::Destination(CollectionId(row.key.0))
            })
            .chain(layer.name.iter().map(|_| CollectionSaveFocus::NameField))
            .chain(
                layer
                    .actions
                    .iter()
                    .filter(|action| {
                        action.availability
                            == ferrex_presentation::Availability::Enabled
                    })
                    .map(|action| CollectionSaveFocus::Action(action.kind)),
            )
            .collect()
    }

    /// The visible operation's title, else the newest operation's.
    pub fn media_id(&self) -> Option<MediaID> {
        self.layer()
            .map(|layer| layer.media)
            .or_else(|| self.view.recent.first().map(|recent| recent.media))
            .map(media_id)
    }

    /// The visible operation's or chooser's title, else the newest operation's.
    pub fn title(&self) -> Option<&str> {
        self.layer()
            .map(|layer| layer.title.as_str())
            .or_else(|| self.view.recent.first().map(|r| r.title.as_str()))
    }

    /// The selected or written destination of the visible layer, else of the
    /// newest operation.
    pub fn selected(&self) -> Option<CollectionId> {
        match self.layer() {
            Some(layer) => layer.destination_key,
            None => self.view.recent.first().and_then(|r| r.destination_key),
        }
        .map(|key| CollectionId(key.0))
    }

    /// Which of the three outcomes (D24) the visible operation, else the
    /// newest one, shows; none for a chooser.
    pub fn outcome(&self) -> Option<SavePhase> {
        match self.layer() {
            Some(layer) => layer.phase,
            None => self.view.recent.first().map(|recent| recent.phase),
        }
    }

    /// Undo is available for the visible operation, else the newest one.
    pub fn can_undo(&self) -> bool {
        match self.layer() {
            Some(_) => self.offers(SaveActionKind::Undo),
            None => self.view.recent.first().is_some_and(|r| r.undoable),
        }
    }

    /// Where the visible layer is.
    pub fn state(&self) -> Option<LayerState> {
        self.layer().map(|layer| layer.state)
    }

    /// The new collection's name while naming.
    pub fn new_collection_name(&self) -> Option<&str> {
        self.layer()?.name.as_ref().map(|name| name.value.as_str())
    }

    /// The selected or written destination's title.
    pub fn destination_title(&self) -> Option<&str> {
        self.layer()?.destination.as_deref()
    }

    /// The visible layer offers `action` enabled.
    pub fn offers(&self, action: SaveActionKind) -> bool {
        self.layer().is_some_and(|layer| {
            layer.actions.iter().any(|a| {
                a.kind == action
                    && a.availability
                        == ferrex_presentation::Availability::Enabled
            })
        })
    }

    /// The visible layer's title, destination and what its outcome (D24)
    /// says about membership, for hosts that mirror it (design previews).
    pub fn projection(&self) -> Option<SaveProjection> {
        let layer = self.layer()?;
        let presence = layer.phase.map(|phase| match phase {
            // Done is saved, or removed after Undo.
            SavePhase::Done
                if layer.state
                    == (LayerState::Settled {
                        outcome: SaveOutcome::Removed,
                    }) =>
            {
                SavePresence::Absent
            }
            SavePhase::Done => SavePresence::Present,
            SavePhase::InProgress | SavePhase::Failed => {
                SavePresence::Unconfirmed
            }
        });
        Some(SaveProjection {
            media: media_id(layer.media),
            destination: layer.destination_key.map(|key| CollectionId(key.0)),
            destination_title: layer.destination.clone(),
            choosing: layer.state == LayerState::Choosing,
            rows: layer
                .destinations
                .iter()
                .map(|row| CollectionId(row.key.0))
                .collect(),
            presence,
        })
    }

    /// Store pending saves in the user's state directory (the runtime app).
    pub fn use_default_store(&mut self) {
        self.store = SaveStore::default_location();
    }

    /// The binding Save was last bound with.
    #[cfg(test)]
    pub(crate) fn bound(&self) -> Option<&SaveBinding> {
        self.bound.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn with_store(store: SaveStore) -> Self {
        Self {
            store: Some(store),
            ..Self::default()
        }
    }
}

/// What a Save operation's outcome says about the title's membership.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavePresence {
    Present,
    Absent,
    /// Still saving or checking, or it could not save (D24).
    Unconfirmed,
}

/// The visible Save layer, as other desktop surfaces mirror it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveProjection {
    pub media: MediaID,
    pub destination: Option<CollectionId>,
    pub destination_title: Option<String>,
    /// A chooser is listing destinations.
    pub choosing: bool,
    /// Destinations on the chooser's current page.
    pub rows: Vec<CollectionId>,
    pub presence: Option<SavePresence>,
}

#[derive(Debug, Clone)]
pub enum CollectionSaveMessage {
    Open(MediaID),
    OpenFromPoster(MediaID, PosterInstanceKey),
    OpenFromSearch(MediaID),
    OpenSelectedSearch,
    Dismiss,
    Choose(CollectionId),
    /// Take one of the visible layer's actions.
    Activate(SaveActionKind),
    NewCollectionNameChanged(String),
    /// The pointer pressed a control of the layer.
    Focus(CollectionSaveFocus),
    CreateAndSave,
    MoveFocus {
        backward: bool,
    },
    ActivateFocused,
    /// The connection is usable again or the window regained focus; the
    /// controller checks whatever is unresolved (D24).
    Resumed,
    /// Show an operation again: its notice was selected (D24).
    Reopen(ferrex_presentation::OpId),
    /// A controller effect finished.
    Effect {
        op: ferrex_presentation::OpId,
        result: SaveResult,
    },
    /// A listing finished: its destination windows, stepped in order (I3).
    Windows {
        op: ferrex_presentation::OpId,
        results: Vec<SaveResult>,
    },
    RevisitLoaded {
        request: RevisitRequest,
        result: Result<
            (CollectionDetail, collections::CollectionItemsPayload),
            String,
        >,
    },
}
impl From<CollectionSaveMessage> for UiMessage {
    fn from(value: CollectionSaveMessage) -> Self {
        Self::CollectionSave(value)
    }
}
fn task_message(message: CollectionSaveMessage) -> DomainMessage {
    DomainMessage::Ui(message.into())
}
fn none() -> DomainUpdateResult {
    DomainUpdateResult::task(Task::none())
}
/// Both results' tasks and events.
fn join(a: DomainUpdateResult, b: DomainUpdateResult) -> DomainUpdateResult {
    DomainUpdateResult::with_events(
        Task::batch([a.task, b.task]),
        a.events.into_iter().chain(b.events).collect(),
    )
}

/// Native arrows and normalized controller input share the same admitted
/// modal actions. The controller's action list orders the focus targets.
pub(crate) fn spatial_message(
    action: crate::common::focus::SpatialAction,
) -> Option<CollectionSaveMessage> {
    use crate::common::focus::{SpatialAction as A, SpatialDirection as D};
    match action {
        A::Move(D::Up | D::Left) => {
            Some(CollectionSaveMessage::MoveFocus { backward: true })
        }
        A::Move(D::Down | D::Right) => {
            Some(CollectionSaveMessage::MoveFocus { backward: false })
        }
        A::Activate => Some(CollectionSaveMessage::ActivateFocused),
        A::Back => Some(CollectionSaveMessage::Dismiss),
        _ => None,
    }
}

/// Navigation identity of the signed-in account (restore and revisit fences).
fn account(state: &State) -> Option<Account> {
    if !state.is_authenticated || !state.domains.auth.state.is_authenticated {
        return None;
    }
    let AuthenticationFlow::Authenticated { user, .. } =
        &state.domains.auth.state.auth_flow
    else {
        return None;
    };
    let p = state.domains.auth.state.user_permissions.as_ref()?;
    if p.user_id != user.id {
        return None;
    }
    Some(Account {
        user: user.id,
        server: state.server_url.clone(),
        epoch: super::shell_ui::navigation::epoch(state),
        content_scope: state.content_access.as_ref().map(|snapshot| {
            (
                snapshot.server_id,
                snapshot.policy_revision,
                snapshot.corpus_revision,
            )
        }),
        admin: p.has_role(roles::ADMIN)
            || p.has_all_permissions(&[
                permissions::USERS_READ,
                permissions::USERS_CREATE,
                permissions::USERS_UPDATE,
                permissions::USERS_DELETE,
                permissions::USERS_MANAGE_ROLES,
            ]),
    })
}

/// The controller binding: the play-intent host's authority (one epoch
/// source for every desktop controller) and the admin capability.
fn binding(state: &mut State) -> Option<SaveBinding> {
    let admin = account(state)?.admin;
    Some(SaveBinding {
        authority: super::shell_ui::navigation::authority(state)?,
        admin,
    })
}

/// Report the session to the controller before any update or delivered
/// result, so a result issued under an older one is dropped inside `step`
/// (I2, S9). On a new sign-in, restores the stored pending saves (S8).
pub fn sync_account(state: &mut State) -> DomainUpdateResult {
    let current = binding(state);
    // The same session keeps its binding, and the corpus revision it was
    // bound with, until the next epoch: a restore that verified a new
    // corpus is `Resumed`, never a `Bind`, which would drop the saves (D6).
    let same = match (&state.domains.ui.state.collection_save.bound, &current) {
        (Some(bound), Some(current)) => {
            same_session(&bound.authority, &current.authority)
                && bound.admin == current.admin
        }
        (bound, current) => bound == current,
    };
    if same {
        return none();
    }
    state.domains.ui.state.collection_save.bound = current.clone();
    let mut result =
        step(state, CollectionSaveEvent::Bind { binding: current });
    let save = &state.domains.ui.state.collection_save;
    if save.bound.is_some()
        && let Some(store) = save.store.clone()
    {
        // Only a process that has persisted nothing yet reads the file (S8).
        let bytes = save.persisted.clone().unwrap_or_else(|| store.load());
        if !bytes.is_empty() {
            let restored = step(
                state,
                CollectionSaveEvent::Restored {
                    slot: PERSIST_SLOT.to_owned(),
                    bytes,
                },
            );
            result = join(result, restored);
        }
    }
    result
}

/// Step the controller, settle host focus and run its effects.
fn step(state: &mut State, event: CollectionSaveEvent) -> DomainUpdateResult {
    let save = &mut state.domains.ui.state.collection_save;
    let shape = |layer: Option<&SaveLayer>| {
        layer.map(|layer| {
            (
                layer.id,
                std::mem::discriminant(&layer.state),
                layer.page.map(|page| page.index),
            )
        })
    };
    let before = shape(save.layer());
    let step = save.controller.step(event, intent::now());
    if let Some(view) = step.view {
        save.view = view;
    }
    save.visible = save.view.layer.is_some();
    if shape(save.layer()) != before {
        save.focus = save
            .layer()
            .and_then(|layer| layer.focus.clone())
            .map(Into::into);
    } else if !save
        .focus
        .as_ref()
        .is_some_and(|focus| save.focus_targets().contains(focus))
    {
        save.focus = Some(CollectionSaveFocus::Action(SaveActionKind::Dismiss));
    }
    let result = execute(state, step.effects);
    match state.domains.ui.state.collection_save.view.notice.clone() {
        Some(notice) => join(result, show_notice(state, notice)),
        None => result,
    }
}

/// An outcome reached out of sight (D24), shown once as a toast; selecting
/// it reopens the operation. NoticeShown marks it seen and clears it.
fn show_notice(state: &mut State, notice: SaveNotice) -> DomainUpdateResult {
    use super::feedback_ui::ToastNotification;
    let toast = if notice.failed {
        ToastNotification::error(notice.text.en)
    } else {
        ToastNotification::success(notice.text.en)
    };
    state.domains.ui.state.toast_manager.push(
        toast.on_press(CollectionSaveMessage::Reopen(notice.op).into()),
        NOTICE_DURATION,
    );
    step(state, CollectionSaveEvent::NoticeShown { op: notice.op })
}

fn layer_id(state: &State) -> Option<ferrex_presentation::OpId> {
    state
        .domains
        .ui
        .state
        .collection_save
        .layer()
        .map(|layer| layer.id)
}

pub fn update(
    state: &mut State,
    message: CollectionSaveMessage,
) -> DomainUpdateResult {
    let synced = sync_account(state);
    let result = dispatch(state, message);
    join(synced, result)
}

fn dispatch(
    state: &mut State,
    message: CollectionSaveMessage,
) -> DomainUpdateResult {
    use CollectionSaveMessage as M;
    match message {
        M::Open(media) => open(state, media, None),
        M::OpenSelectedSearch
            if super::catalog::search::selected(state).is_some() =>
        {
            none()
        }
        M::OpenSelectedSearch => {
            let media =
                state.domains.search.state.get_selected().and_then(|r| {
                    r.media_ref.as_ref().and_then(search_media_id)
                });
            media
                .map(|m| open_from_search(state, m))
                .unwrap_or_else(none)
        }
        M::OpenFromSearch(media) => open_from_search(state, media),
        M::OpenFromPoster(media, poster) => {
            // Keep canonical identity and the specific visual instance separate.
            if media_uuid(media) != poster.media_id {
                return none();
            }
            open(state, media, Some(poster))
        }
        M::Dismiss => dismiss(state),
        M::Choose(id) => {
            let Some(layer) = layer_id(state) else {
                return none();
            };
            let result = step(
                state,
                CollectionSaveEvent::Choose {
                    layer,
                    destination: CollectionKey(id.0),
                },
            );
            let save = &mut state.domains.ui.state.collection_save;
            if save.layer().is_some_and(|l| l.id == layer && !l.operation) {
                save.focus = Some(CollectionSaveFocus::Destination(id));
            }
            result
        }
        M::Activate(action) => activate(state, action),
        M::NewCollectionNameChanged(value) => {
            let Some(layer) = layer_id(state) else {
                return none();
            };
            let result = step(
                state,
                CollectionSaveEvent::NameChanged { layer, name: value },
            );
            let save = &mut state.domains.ui.state.collection_save;
            if save.layer().is_some_and(|l| l.name.is_some()) {
                save.focus = Some(CollectionSaveFocus::NameField);
            }
            result
        }
        M::Focus(target) => {
            let save = &mut state.domains.ui.state.collection_save;
            if save.visible && save.focus_targets().contains(&target) {
                save.focus = Some(target);
            }
            none()
        }
        M::CreateAndSave => {
            let Some(layer) = layer_id(state) else {
                return none();
            };
            step(
                state,
                CollectionSaveEvent::CreateAndSave {
                    layer,
                    // The create-once idempotency key; Continue resends it.
                    request: RequestKey(Uuid::new_v4()),
                },
            )
        }
        M::MoveFocus { backward } => {
            let save = &mut state.domains.ui.state.collection_save;
            if !save.visible {
                return none();
            }
            let targets = save.focus_targets();
            let len = targets.len();
            let index = save
                .focus
                .as_ref()
                .and_then(|f| targets.iter().position(|v| v == f))
                .map(|i| {
                    if backward {
                        (i + len - 1) % len
                    } else {
                        (i + 1) % len
                    }
                })
                .unwrap_or(if backward { len - 1 } else { 0 });
            save.focus = Some(targets[index].clone());
            none()
        }
        M::ActivateFocused => {
            let save = &state.domains.ui.state.collection_save;
            if !save.visible {
                return none();
            }
            let Some(focus) = save
                .focus
                .clone()
                .filter(|f| save.focus_targets().contains(f))
            else {
                return none();
            };
            let message = match focus {
                CollectionSaveFocus::Destination(id) => M::Choose(id),
                CollectionSaveFocus::NameField
                | CollectionSaveFocus::Action(SaveActionKind::CreateAndSave) => {
                    M::CreateAndSave
                }
                CollectionSaveFocus::Action(SaveActionKind::Dismiss) => {
                    M::Dismiss
                }
                CollectionSaveFocus::Action(kind) => M::Activate(kind),
            };
            dispatch(state, message)
        }
        M::Resumed => step(state, CollectionSaveEvent::Resumed),
        M::Reopen(op) => reopen(state, op),
        M::Effect { op, result } => {
            step(state, CollectionSaveEvent::Effect { op, result })
        }
        M::Windows { op, results } => {
            results.into_iter().fold(none(), |done, result| {
                join(
                    done,
                    step(state, CollectionSaveEvent::Effect { op, result }),
                )
            })
        }
        M::RevisitLoaded { request, result } => {
            revisit_loaded(state, request, result)
        }
    }
}

fn activate(state: &mut State, action: SaveActionKind) -> DomainUpdateResult {
    let Some(layer) = layer_id(state) else {
        return none();
    };
    match action {
        SaveActionKind::Dismiss => return dismiss(state),
        SaveActionKind::CreateAndSave => {
            return dispatch(state, CollectionSaveMessage::CreateAndSave);
        }
        _ => {}
    }
    let result = step(state, CollectionSaveEvent::Activate { layer, action });
    if action == SaveActionKind::CancelNewCollection {
        state.domains.ui.state.collection_save.focus =
            Some(CollectionSaveFocus::Action(SaveActionKind::NewCollection));
    }
    result
}

fn dismiss(state: &mut State) -> DomainUpdateResult {
    if !state.domains.ui.state.collection_save.visible {
        return none();
    }
    let result = match layer_id(state) {
        Some(layer) => step(state, CollectionSaveEvent::Dismiss { layer }),
        None => none(),
    };
    state.domains.ui.state.collection_save.visible = false;
    let origin = state
        .domains
        .ui
        .state
        .collection_save
        .origin
        .clone()
        .map(|(_, origin)| origin);
    // The caller's presentation applies only to the frame it was left on.
    if let Some(origin) = origin
        .filter(|o| o.caller == state.domains.ui.state.navigation.caller())
    {
        let tab = state.tab_manager.active_tab_id();
        let restore = restore_origin(state, &origin, tab, None);
        let restore =
            super::shell_ui::navigation::restore_media_focus(state, restore);
        return join(result, DomainUpdateResult::task(restore));
    }
    // A late dismissal must never navigate from a different caller.
    result
}

fn save_media(media: MediaID) -> Option<SaveMedia> {
    match media {
        MediaID::Movie(id) => Some(SaveMedia {
            kind: SaveMediaKind::Movie,
            id: MediaKey(id.0),
        }),
        MediaID::Series(id) => Some(SaveMedia {
            kind: SaveMediaKind::Series,
            id: MediaKey(id.0),
        }),
        _ => None,
    }
}

fn media_id(media: SaveMedia) -> MediaID {
    match media.kind {
        SaveMediaKind::Movie => MediaID::Movie(MovieID(media.id.0)),
        SaveMediaKind::Series => MediaID::Series(SeriesID(media.id.0)),
    }
}

// ------------------------------------------------------------ the executor

fn failure(error: RepositoryError) -> SaveFailure {
    match error {
        RepositoryError::HttpStatus { status, .. } => {
            SaveFailure::Http { status }
        }
        RepositoryError::DeserializationError(_) => SaveFailure::Invalid,
        // Anything else may have reached the server: its outcome is unknown.
        _ => SaveFailure::Network,
    }
}

fn failed(error: RepositoryError) -> SaveResult {
    SaveResult::Failed {
        failure: failure(error),
    }
}

const INVALID: SaveResult = SaveResult::Failed {
    failure: SaveFailure::Invalid,
};

/// The controller's view of a listed collection. An explicit-items scope
/// carries only `item_key`, the title's own key, when it admits it (I3).
pub(crate) fn destination(
    summary: &CollectionSummary,
    item_key: Option<&str>,
) -> Destination {
    let kinds = |media_types: &[CollectionMediaKind]| {
        (
            media_types.is_empty()
                || media_types.contains(&CollectionMediaKind::Movie),
            media_types.is_empty()
                || media_types.contains(&CollectionMediaKind::Series),
        )
    };
    Destination {
        key: CollectionKey(summary.identity.id.0),
        title: summary.title.clone(),
        kind_manual: summary.kind == CollectionKind::Manual,
        source_manual: summary.source == CollectionSource::Manual,
        archived: summary.timestamps.archived_at.is_some(),
        owner_user: (summary.owner.owner_type == CollectionOwnerType::User)
            .then(|| summary.owner.user_id.map(|id| id.to_string()))
            .flatten(),
        private: summary.visibility == CollectionVisibility::Private,
        user_scope: summary.scope == CollectionScope::User,
        media_scope: match &summary.media_scope {
            CollectionMediaScope::All => MediaScope::All,
            CollectionMediaScope::Types { media_types } => {
                let (movies, series) = kinds(media_types);
                // An empty kind list admits nothing.
                let admits = !media_types.is_empty();
                MediaScope::Kinds {
                    movies: movies && admits,
                    series: series && admits,
                }
            }
            CollectionMediaScope::Library {
                library_id,
                media_types,
            } => {
                let (movies, series) = kinds(media_types);
                MediaScope::Library {
                    library: LibraryKey(*library_id.as_uuid()),
                    movies,
                    series,
                }
            }
            CollectionMediaScope::ExplicitItems { item_keys } => {
                MediaScope::Items {
                    item_keys: item_key
                        .filter(|title| {
                            item_keys.iter().any(|key| key.as_str() == *title)
                        })
                        .map(str::to_owned)
                        .into_iter()
                        .collect(),
                }
            }
        },
        revision: summary.version.revision,
    }
}

/// Every manual collection, as windows of at most `MAX_WINDOW` (I3), or the
/// one failure that ended the listing.
async fn list_destinations(
    api: Arc<dyn ApiService>,
    item_key: String,
) -> Vec<SaveResult> {
    let windows = |destinations: Vec<Destination>| {
        let count =
            destinations.len().div_ceil(ferrex_presentation::MAX_WINDOW);
        let mut windows: Vec<SaveResult> = destinations
            .chunks(ferrex_presentation::MAX_WINDOW)
            .enumerate()
            .map(|(index, window)| SaveResult::Destinations {
                destinations: window.to_vec(),
                more: index + 1 < count,
            })
            .collect();
        if windows.is_empty() {
            windows.push(SaveResult::Destinations {
                destinations: Vec::new(),
                more: false,
            });
        }
        windows
    };
    let mut destinations = vec![];
    let mut cursor = None;
    let mut cursors = HashSet::new();
    for _ in 0..MAX_READ_PAGES {
        let page = match api
            .list_collections(ListCollectionsRequest {
                page: CollectionPagination {
                    cursor: cursor.clone(),
                    limit: DEFAULT_COLLECTION_PAGE_LIMIT,
                },
                include_archived: false,
                include_item_counts: true,
                ..Default::default()
            })
            .await
        {
            Ok(page) => page,
            Err(error) => return vec![failed(error)],
        };
        destinations.extend(
            page.collections
                .iter()
                .map(|summary| destination(summary, Some(&item_key))),
        );
        cursor = page.page.next_cursor;
        let Some(next) = &cursor else {
            return windows(destinations);
        };
        if !cursors.insert(next.clone()) {
            return vec![INVALID];
        }
    }
    vec![INVALID]
}

/// A complete edit-mode read: every page at one revision and total, unique
/// keys, no repeated cursor.
async fn read_membership(
    api: Arc<dyn ApiService>,
    collection: CollectionKey,
    media: SaveMedia,
) -> SaveResult {
    let id = CollectionId(collection.0);
    let key = CollectionMemberKey::for_media(&media_id(media));
    let mut keys = HashSet::new();
    let mut first: Option<(CollectionVersion, u64)> = None;
    let mut cursor = None;
    let mut cursors = HashSet::new();
    for _ in 0..MAX_READ_PAGES {
        let page = match api
            .list_collection_items_for_edit(
                id,
                ListCollectionItemsRequest {
                    page: CollectionPagination {
                        cursor: cursor.clone(),
                        limit: DEFAULT_COLLECTION_PAGE_LIMIT,
                    },
                    availability: None,
                },
            )
            .await
        {
            Ok(page) => page,
            Err(error) => return failed(error),
        };
        let shape = (page.version.clone(), page.page.total);
        if page.collection_id != id
            || page.version.contract_version != COLLECTION_CONTRACT_VERSION
            || first.as_ref().is_some_and(|first| *first != shape)
        {
            return INVALID;
        }
        first = Some(shape);
        for item in &page.items {
            if !keys.insert(item.item_key.clone()) {
                return INVALID;
            }
        }
        cursor = page.page.next_cursor;
        if let Some(next) = &cursor {
            if !cursors.insert(next.clone()) {
                return INVALID;
            }
            continue;
        }
        let (version, total) = first.unwrap_or_default();
        if keys.len() as u64 != total {
            return INVALID;
        }
        return SaveResult::Membership {
            collection,
            revision: version.revision,
            present: keys.contains(&key),
        };
    }
    INVALID
}

async fn add(
    api: Arc<dyn ApiService>,
    collection: CollectionKey,
    media: SaveMedia,
    expected_revision: u64,
) -> SaveResult {
    let body = ManualAddCollectionItemsRequest {
        // No title override: the server snapshots the canonical title, and a
        // live collection refuses an override.
        items: vec![CollectionManualAddItem {
            media_id: media_id(media),
            title_override: None,
            position: None,
        }],
        duplicate_policy: Some(CollectionDuplicatePolicy::DeduplicateMedia),
        expected_revision: Some(expected_revision),
    };
    match api
        .manual_add_collection_items(CollectionId(collection.0), body)
        .await
    {
        Ok(response)
            if response.version.contract_version
                == COLLECTION_CONTRACT_VERSION =>
        {
            SaveResult::Added {
                receipt: AddReceipt {
                    collection: CollectionKey(response.collection_id.0),
                    items: response
                        .results
                        .iter()
                        .map(|item| AddedItem {
                            item_key: item.item_key.as_str().to_owned(),
                            status: match item.status {
                                CollectionManualAddStatus::Added => {
                                    AddStatus::Added
                                }
                                CollectionManualAddStatus::AlreadyPresent => {
                                    AddStatus::AlreadyPresent
                                }
                                CollectionManualAddStatus::DuplicateSkipped => {
                                    AddStatus::DuplicateSkipped
                                }
                                CollectionManualAddStatus::Unavailable => {
                                    AddStatus::Unavailable
                                }
                            },
                        })
                        .collect(),
                    revision: response.version.revision,
                },
            }
        }
        Ok(_) => INVALID,
        Err(error) => failed(error),
    }
}

async fn remove(
    api: Arc<dyn ApiService>,
    collection: CollectionKey,
    media: SaveMedia,
    expected_revision: u64,
) -> SaveResult {
    let body = ManualRemoveCollectionItemsRequest {
        item_keys: vec![CollectionMemberKey::for_media(&media_id(media))],
        expected_revision: Some(expected_revision),
    };
    match api
        .manual_remove_collection_items(CollectionId(collection.0), body)
        .await
    {
        Ok(response)
            if response.version.contract_version
                == COLLECTION_CONTRACT_VERSION =>
        {
            SaveResult::Removed {
                receipt: RemoveReceipt {
                    collection: CollectionKey(response.collection_id.0),
                    removed: response
                        .removed_item_keys
                        .iter()
                        .map(|key| key.as_str().to_owned())
                        .collect(),
                    missing: response
                        .missing_item_keys
                        .iter()
                        .map(|key| key.as_str().to_owned())
                        .collect(),
                    revision: response.version.revision,
                },
            }
        }
        Ok(_) => INVALID,
        Err(error) => failed(error),
    }
}

async fn create(
    api: Arc<dyn ApiService>,
    user: Uuid,
    request: RequestKey,
    name: String,
) -> SaveResult {
    let body = CreateManualCollectionOnceRequest {
        request_id: request.0,
        collection: new_collection_request(name, user),
    };
    match api.create_manual_collection_once(body).await {
        Ok(response)
            if !response.collection.summary.identity.id.0.is_nil()
                && response.collection.summary.version.contract_version
                    == COLLECTION_CONTRACT_VERSION =>
        {
            SaveResult::Created {
                request: RequestKey(response.request_id),
                destination: destination(&response.collection.summary, None),
            }
        }
        Ok(_) => INVALID,
        Err(error) => failed(error),
    }
}

fn perform(
    op: ferrex_presentation::OpId,
    future: impl Future<Output = SaveResult> + Send + 'static,
) -> Task<DomainMessage> {
    Task::perform(future, move |result| {
        task_message(CollectionSaveMessage::Effect { op, result })
    })
}

/// Run controller effects. Results return as [`CollectionSaveMessage::Effect`]
/// and the controller decides whether they still count.
fn execute(
    state: &mut State,
    effects: Vec<CollectionSaveEffect>,
) -> DomainUpdateResult {
    let api = state.api_service.clone();
    let mut tasks = Vec::new();
    let mut events = Vec::new();
    for effect in effects {
        tasks.push(match effect {
            CollectionSaveEffect::ListDestinations { op, item_key, .. } => {
                Task::perform(
                    list_destinations(api.clone(), item_key),
                    move |results| {
                        task_message(CollectionSaveMessage::Windows {
                            op,
                            results,
                        })
                    },
                )
            }
            CollectionSaveEffect::ReadMembership {
                op,
                collection,
                media,
                ..
            } => perform(op, read_membership(api.clone(), collection, media)),
            CollectionSaveEffect::Add {
                op,
                collection,
                media,
                expected_revision,
                ..
            } => perform(
                op,
                add(api.clone(), collection, media, expected_revision),
            ),
            CollectionSaveEffect::Remove {
                op,
                collection,
                media,
                expected_revision,
                ..
            } => perform(
                op,
                remove(api.clone(), collection, media, expected_revision),
            ),
            CollectionSaveEffect::Create {
                op,
                authority,
                request,
                name,
            } => match Uuid::parse_str(&authority.account.0) {
                Ok(user) => {
                    perform(op, create(api.clone(), user, request, name))
                }
                Err(_) => perform(op, async { INVALID }),
            },
            CollectionSaveEffect::OpenCollection { collection, .. } => {
                let entry = view_collection(state, CollectionId(collection.0));
                events.extend(entry.events);
                entry.task
            }
            CollectionSaveEffect::Persist { bytes, .. } => {
                let save = &mut state.domains.ui.state.collection_save;
                save.persisted = Some(bytes.clone());
                match &save.store {
                    Some(store) => store.persist(bytes),
                    None => Task::none(),
                }
            }
        });
    }
    DomainUpdateResult::with_events(Task::batch(tasks), events)
}

// ------------------------------------------------------------ entry points

fn open(
    state: &mut State,
    media: MediaID,
    poster: Option<PosterInstanceKey>,
) -> DomainUpdateResult {
    let Some(save) = save_media(media) else {
        return none();
    };
    if account(state).is_none() {
        return none();
    }
    stop_browse_motion(state);
    let origin = capture_origin(state, poster.clone());
    clear_pointer_state(state, poster.as_ref());
    let (title, library) = match metadata(state, media) {
        Ok((title, library)) => {
            (Some(title), Some(LibraryKey(*library.as_uuid())))
        }
        Err(_) => (None, None),
    };
    let result = step(
        state,
        CollectionSaveEvent::Open {
            media: save,
            title,
            library,
        },
    );
    let s = &mut state.domains.ui.state.collection_save;
    s.stale_origin = false;
    // A dismissed write may still commit: reopening it keeps its caller.
    let keep = s.layer().is_some_and(|l| l.operation && l.busy)
        && s.origin.as_ref().is_some_and(|(m, _)| *m == save);
    if !keep {
        s.origin = origin.map(|origin| (save, origin));
    }
    result
}

/// Show an operation from its notice over the current frame, which Close
/// then restores.
fn reopen(
    state: &mut State,
    op: ferrex_presentation::OpId,
) -> DomainUpdateResult {
    if account(state).is_none() {
        return none();
    }
    stop_browse_motion(state);
    let origin = capture_origin(state, None);
    clear_pointer_state(state, None);
    let result = step(state, CollectionSaveEvent::Reopen { op });
    let s = &mut state.domains.ui.state.collection_save;
    if let Some(media) = s.layer().filter(|l| l.id == op).map(|l| l.media) {
        s.stale_origin = false;
        s.origin = origin.map(|origin| (media, origin));
    }
    result
}

/// Capture precedes the deliberate selected-reference read. Reopening an
/// unresolved Save keeps its existing operation and original caller.
pub(crate) fn open_prepared(
    state: &mut State,
    media: MediaID,
    poster: PosterInstanceKey,
    origin: Option<OriginContext>,
) -> DomainUpdateResult {
    let result = open(state, media, Some(poster));
    let s = &mut state.domains.ui.state.collection_save;
    if let (Some(save), Some(layer)) =
        (save_media(media), s.view.layer.as_ref())
        && !layer.operation
    {
        s.origin = origin.map(|origin| (save, origin));
    }
    result
}

fn view_collection(state: &mut State, id: CollectionId) -> DomainUpdateResult {
    let Some((_, origin)) =
        state.domains.ui.state.collection_save.origin.clone()
    else {
        state.domains.ui.state.collection_save.stale_origin = true;
        return none();
    };
    let Some(account) = account(state) else {
        return none();
    };
    // The navigation controller drops the open when the caller moved on.
    let Some(entry) =
        super::shell_ui::return_point::open_saved_collection(state, id, origin)
    else {
        state.domains.ui.state.collection_save.stale_origin = true;
        return none();
    };
    state.domains.ui.state.collection_save.visible = false;
    // Mark existing caches loading, but replace their unfenced effects for this entry path.
    drop(collections::start_collection_detail_load(state, id));
    drop(collections::start_collection_items_load(
        state, id, None, false,
    ));
    let request = RevisitRequest {
        request: Uuid::new_v4(),
        account,
        collection: id,
    };
    state
        .domains
        .ui
        .state
        .collection_save
        .revisit_requests
        .insert(id, request.clone());
    let api = state.api_service.clone();
    let read = Task::perform(
        async move {
            let detail =
                collections::load_collection_detail(api.clone(), id).await?;
            let items = api
                .list_collection_items(
                    id,
                    ListCollectionItemsRequest {
                        page: CollectionPagination::default(),
                        availability: None,
                    },
                )
                .await
                .map_err(|e| e.to_string())?;
            if detail.summary.identity.id != id
                || items.collection_id != id
                || detail.summary.version != items.version
            {
                return Err(
                    "Collection changed while opening. Refresh its contents."
                        .into(),
                );
            }
            Ok((
                detail,
                collections::CollectionItemsPayload {
                    version: items.version,
                    items: items.items,
                    page: items.page,
                    materialization: items.materialization,
                },
            ))
        },
        move |result| {
            task_message(CollectionSaveMessage::RevisitLoaded {
                request: request.clone(),
                result,
            })
        },
    );
    DomainUpdateResult::with_events(
        Task::batch([entry.task, read]),
        entry.events,
    )
}

fn revisit_loaded(
    state: &mut State,
    request: RevisitRequest,
    result: Result<
        (CollectionDetail, collections::CollectionItemsPayload),
        String,
    >,
) -> DomainUpdateResult {
    let id = request.collection;
    let s = &mut state.domains.ui.state.collection_save;
    if s.revisit_requests.get(&id) != Some(&request) {
        return none();
    }
    if account(state).as_ref() != Some(&request.account) {
        return none();
    }
    state
        .domains
        .ui
        .state
        .collection_save
        .revisit_requests
        .remove(&id);
    let (detail, items) = match result {
        Ok((detail, items)) => (Ok(detail), Ok(items)),
        Err(error) => (Err(error.clone()), Err(error)),
    };
    let detail = collections::update_collections_ui(
        state,
        collections::CollectionsMessage::DetailLoaded {
            collection_id: id,
            result: detail,
        },
    );
    let items = collections::update_collections_ui(
        state,
        collections::CollectionsMessage::ItemsLoaded {
            collection_id: id,
            append: false,
            result: items,
        },
    );
    // Both payloads have passed the original account/request fence.
    // The feature owner preserves draft state and never marks these
    // paginated observations as a complete authoring snapshot.
    if let TabState::Collections(tab) =
        state.tab_manager.get_or_create_tab(TabId::Collections)
    {
        collections::observe_collection_workspace(tab, id);
    }
    DomainUpdateResult::with_events(
        Task::batch([detail.task, items.task]),
        detail.events.into_iter().chain(items.events).collect(),
    )
}

fn metadata(
    state: &State,
    media: MediaID,
) -> Result<(String, LibraryId), String> {
    if let Some(title) = super::catalog::member::metadata(state, media) {
        return Ok(title);
    }
    if let ViewState::CollectionDetail { collection_id } =
        state.domains.ui.state.view
        && crate::domains::ui::collections::collections_tab(state)
            .and_then(|tab| tab.workspaces.get(&collection_id))
            .and_then(|workspace| workspace.library_input())
            .is_some_and(|input| {
                input.rows.iter().any(|member| {
                    member.media_id == media
                        && member.availability.status
                            == CollectionMemberAvailabilityStatus::Available
                })
            })
        && let Some(card) =
            crate::domains::ui::views::library_surface::card_summaries::lookup(
                state,
                media,
                crate::domains::ui::collections::member_media::expected_library(
                    state,
                    collection_id,
                ),
            )
        && let (Some(summary), Some(library)) = (card.summary, card.library_id)
    {
        return Ok((summary.title, library));
    }
    let accessor = &state.domains.ui.state.repo_accessor;
    match media {
        MediaID::Movie(_) => accessor.get_movie_yoke(&media).map(|m| (m.get().title.to_string(), LibraryId(m.get().library_id.as_uuid()))),
        MediaID::Series(_) => accessor.get_series_yoke(&media).map(|m| (m.get().title.to_string(), LibraryId(m.get().library_id.as_uuid()))),
        _ => return Err("Choose a movie or series to save.".into()),
    }.map_err(|_| "Title details are not ready. Return to browsing and retry loading this title.".into())
}

/// The whole presentation of the frame a child returns to exactly (I6),
/// with the token of that frame. The navigation controller drops an open
/// whose caller is no longer on top, so this is never a write authority.
#[derive(Debug, Clone)]
pub(crate) struct OriginContext {
    pub(crate) caller: CallerToken,
    poster: Option<PosterInstanceKey>,
    background: BackgroundShaderState,
    carousel_focus: CarouselFocus,
    home_active_carousel: Option<CarouselKey>,
    tenfoot_detail: TenFootDetailState,
    tenfoot_home: TenFootHomeState,
    scroll: Option<(Id, f32)>,
    library: super::shell_ui::return_point::LibraryPresentationReturn,
    search: Option<crate::domains::search::SearchState>,
}

fn media_uuid(media: MediaID) -> Uuid {
    match media {
        MediaID::Movie(id) => id.0,
        MediaID::Series(id) => id.0,
        MediaID::Season(id) => id.0,
        MediaID::Episode(id) => id.0,
    }
}

/// Stop movement whose release event will be owned by the modal instead.
fn stop_browse_motion(state: &mut State) {
    let ui = &mut state.domains.ui.state;
    ui.motion_controller.abort();
    ui.motion_controller.set_boost(false);
    for key in ui.carousel_registry.keys() {
        if let Some(scroller) = ui.carousel_registry.get_scroller_mut(&key) {
            scroller.abort();
            scroller.set_boost(false);
        }
        if let Some(animator) = ui.carousel_registry.get_animator_mut(&key) {
            animator.cancel();
        }
        let _ = ui.carousel_registry.end_hold_elapsed_ms(&key);
        let _ = ui.carousel_registry.end_hold_moved_units(&key, 0.0, 1.0);
        let _ = ui.carousel_registry.end_hold_moved_units_index(&key, 0.0);
        ui.carousel_registry.clear_motion_state(&key);
        ui.carousel_registry.clear_mouse_settle(&key);
    }
    if let Some(TabState::Home(home)) =
        state.tab_manager.get_tab_mut(TabId::Home)
    {
        home.focus.vertical_animator.cancel();
    }
}

fn clear_pointer_state(state: &mut State, poster: Option<&PosterInstanceKey>) {
    let ui = &mut state.domains.ui.state;
    ui.hovered_media_id = None;
    ui.carousel_focus.clear_hover();
    ui.carousel_focus.last_mouse_move_at = None;
    ui.tenfoot_home.clear_poster_menu_state();
    let open = ui.poster_menu_open.take();
    for key in open.iter().chain(poster) {
        if let Some(menu) = ui.poster_menu_states.get_mut(key) {
            menu.force_to(std::time::Instant::now(), PosterFace::Front);
            // No held pointer or old backface is restored across the modal.
            menu.angle = 0.0;
        }
    }
}

pub(crate) fn capture_origin(
    state: &State,
    poster: Option<PosterInstanceKey>,
) -> Option<OriginContext> {
    account(state)?;
    let ui = &state.domains.ui.state;
    Some(OriginContext {
        caller: ui.navigation.caller(),
        poster,
        background: ui.background_shader_state.clone(),
        carousel_focus: ui.carousel_focus.clone(),
        home_active_carousel: match state.tab_manager.get_tab(TabId::Home) {
            Some(TabState::Home(home)) => home.focus.active_carousel.clone(),
            _ => None,
        },
        tenfoot_detail: ui.tenfoot_detail.clone(),
        tenfoot_home: ui.tenfoot_home.clone(),
        scroll: super::shell_ui::navigation::primary_scroll(state),
        library:
            super::shell_ui::return_point::LibraryPresentationReturn::capture(
                state,
            ),
        search: state
            .domains
            .search
            .state
            .presentation
            .is_open()
            .then(|| state.domains.search.state.clone()),
    })
}

/// Map a kept presentation back onto the frame shown now, which the
/// navigation host has already put on screen; `y` is its anchor offset.
pub(crate) fn restore_origin(
    state: &mut State,
    origin: &OriginContext,
    tab: TabId,
    y: Option<f32>,
) -> Task<DomainMessage> {
    // Restore offsets/focus only. Keep current catalog, filters, layout and item counts.
    if !state.tab_manager.set_active_tab(tab) {
        return Task::none();
    }
    stop_browse_motion(state);
    let ui = &mut state.domains.ui.state;
    ui.background_shader_state = origin.background.clone();
    // Somebody may have chosen other colors since.
    ui.background_shader_state.take_palette();
    ui.carousel_focus = origin.carousel_focus.clone();
    let detail_height = ui.tenfoot_detail.viewport_height;
    let home_height = ui.tenfoot_home.viewport_height;
    ui.tenfoot_detail = origin.tenfoot_detail.clone();
    ui.tenfoot_detail.viewport_height = detail_height;
    ui.tenfoot_home = origin.tenfoot_home.clone();
    ui.tenfoot_home.viewport_height = home_height;
    let mut scroll = origin
        .scroll
        .clone()
        .map(|(id, kept)| (id, y.unwrap_or(kept)));
    if matches!(ui.view, ViewState::Library)
        && origin.library.viewport().is_none()
    {
        match state.tab_manager.get_tab_mut(tab) {
            Some(TabState::Library(library)) => {
                if let Some((_, y)) = &scroll {
                    library.grid_state.scroll_position = *y;
                    library.grid_state.calculate_visible_range();
                    let snapshot =
                        ScrollState::from_grid_state(&library.grid_state);
                    scroll = Some((
                        library.grid_state.scrollable_id.clone(),
                        snapshot.position,
                    ));
                    ui.scroll_manager.save_tab_scroll(&tab, snapshot);
                    ui.background_shader_state.set_vertical_scroll_px(
                        library.grid_state.scroll_position,
                    );
                }
            }
            Some(TabState::Home(home)) => {
                home.focus.active_carousel =
                    origin.home_active_carousel.clone();
                if let Some((_, y)) = &scroll {
                    home.focus.scroll_y = *y;
                }
            }
            _ => {}
        }
    }
    clear_pointer_state(state, origin.poster.as_ref());
    let library_restore = origin.library.restore(state);
    let browse_scroll = scroll
        .map(|(id, y)| scroll_to(id, AbsoluteOffset { x: 0.0, y }))
        .unwrap_or_else(Task::none);
    if let Some(search) = &origin.search {
        state.domains.search.state = search.clone();
        let focus = if search.escape_pending {
            crate::common::input_focus::blur_search(state)
        } else {
            super::windows::focus::focus_active_search_input(state)
        };
        Task::batch([
            super::search_surface::resume_current(state),
            browse_scroll,
            library_restore,
            // Separate catalog tabs share this scroll ID with the native
            // results but restore their own offset in the input scope.
            if super::catalog::search::selected(state).is_some() {
                Task::none()
            } else {
                scroll_to(
                    crate::domains::search::types::SEARCH_RESULTS_SCROLL_ID,
                    AbsoluteOffset {
                        x: 0.0,
                        y: search.window_scroll_offset,
                    },
                )
            },
            focus,
        ])
    } else {
        Task::batch([browse_scroll, library_restore])
    }
}

pub fn search_media_id(
    media: &crate::infra::api_types::Media,
) -> Option<MediaID> {
    match media {
        crate::infra::api_types::Media::Movie(m) => Some(MediaID::Movie(m.id)),
        crate::infra::api_types::Media::Series(s) => {
            Some(MediaID::Series(s.id))
        }
        _ => None,
    }
}
fn open_from_search(state: &mut State, media: MediaID) -> DomainUpdateResult {
    let search = &state.domains.search.state;
    if account(state).is_none()
        || !search.presentation.is_open()
        || search.is_searching
        || search.query.is_empty()
    {
        return none();
    }
    let found = super::search_surface::shown(state).find_map(|(place, one)| {
        let found = one.media_ref.as_ref()?;
        (search_media_id(found) == Some(media))
            .then(|| (place, one.library_id, found.clone()))
    });
    let Some((place, named, found)) = found else {
        return none();
    };
    let save = Attempt::Save;
    if !super::search_surface::prepare_result(state, found, named, save) {
        return none();
    }
    let search = &mut state.domains.search.state;
    search.escape_pending = true;
    if place.is_some() {
        search.selected_index = place;
        search.save_focused = true;
    }
    let mut result = open(state, media, None);
    if state.domains.ui.state.collection_save.visible {
        result.task =
            super::search_surface::suspend_for_child(state).chain(result.task);
    }
    result
}

fn new_collection_request(
    title: String,
    user: Uuid,
) -> CreateCollectionRequest {
    CreateCollectionRequest {
        title,
        description: None,
        kind: CollectionKind::Manual,
        source: CollectionSource::Manual,
        owner: CollectionOwner {
            owner_type: CollectionOwnerType::User,
            user_id: Some(user),
            device_id: None,
            display_name: None,
        },
        scope: CollectionScope::User,
        visibility: CollectionVisibility::Private,
        presentation: Default::default(),
        media_scope: CollectionMediaScope::Types {
            media_types: vec![
                CollectionMediaKind::Movie,
                CollectionMediaKind::Series,
            ],
        },
        duplicate_policy: CollectionDuplicatePolicy::DeduplicateMedia,
        artwork: Default::default(),
        theme: Default::default(),
        provenance: None,
        rule: None,
    }
}

#[cfg(test)]
mod view_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::ui::shell_ui::{
        Scope, UiShellMessage, update_shell_ui,
    };
    use chrono::Utc;
    use ferrex_core::domain::users::{rbac::UserPermissions, user::User};
    use ferrex_core::player_prelude::{Media, MovieBatchId};
    use ferrex_player_api::testing::TestApiService;
    use ferrex_player_auth::types::AuthenticationMode;
    use futures::StreamExt;

    type Tasks = Vec<Task<DomainMessage>>;

    /// Signed-in state whose API lists one writable collection, and a movie the
    /// repository can name.
    pub(super) async fn fixture()
    -> (State, Arc<TestApiService>, CollectionSummary, MediaID) {
        fixture_with(None).await
    }

    async fn fixture_with(
        store: Option<SaveStore>,
    ) -> (State, Arc<TestApiService>, CollectionSummary, MediaID) {
        let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
        let mut state = signed_in(api.clone(), store).await;
        let user = account(&state).unwrap().user;
        let mut summary = api
            .list_collections(ListCollectionsRequest::default())
            .await
            .unwrap()
            .collections
            .remove(0);
        summary.owner.owner_type = CollectionOwnerType::User;
        summary.owner.user_id = Some(user);
        summary.media_scope = CollectionMediaScope::All;
        let id = summary.identity.id;
        let mut detail = api
            .get_collection_detail(id, GetCollectionDetailRequest::default())
            .await
            .unwrap()
            .collection;
        detail.summary = summary.clone();
        let items = api
            .list_collection_items_for_edit(
                id,
                ListCollectionItemsRequest::default(),
            )
            .await
            .unwrap()
            .items;
        api.upsert_collection(detail, items);
        let media = seed_title(&mut state, &api).await;
        (state, api, summary, media)
    }

    async fn signed_in(
        api: Arc<TestApiService>,
        store: Option<SaveStore>,
    ) -> State {
        let mut state = State::new("http://127.0.0.1:9".into());
        state.api_service = api.clone();
        if let Some(store) = store {
            state.domains.ui.state.collection_save =
                CollectionSaveState::with_store(store);
        }
        let user = api.fetch_current_user().await.unwrap().id;
        state.is_authenticated = true;
        state.domains.auth.state.is_authenticated = true;
        state.domains.auth.state.auth_flow =
            AuthenticationFlow::Authenticated {
                user: User {
                    id: user,
                    username: "collection_save_test".into(),
                    display_name: "Test".into(),
                    avatar_url: None,
                    created_at: Utc::now(),
                    updated_at: Utc::now(),
                    last_login: None,
                    is_active: true,
                    email: None,
                    preferences: Default::default(),
                },
                mode: AuthenticationMode::Online,
            };
        crate::connection::testing::bind(&mut state);
        state.domains.auth.state.user_permissions = Some(UserPermissions {
            user_id: user,
            ..Default::default()
        });
        state
    }

    async fn seed_title(state: &mut State, api: &TestApiService) -> MediaID {
        let libraries = api.fetch_libraries().await.unwrap();
        let library = libraries[0].id;
        if state.media_repo.read().is_none() {
            *state.media_repo.write() = Some(
                ferrex_player_repository::media_repo::MediaRepo::new(
                    rkyv::to_bytes::<rkyv::rancor::Error>(&libraries).unwrap(),
                )
                .unwrap(),
            );
        }
        let movie = ferrex_player_api::testing::media_fixtures::movie_reference(
            library,
            MovieBatchId(1),
            5,
        );
        let media = MediaID::Movie(movie.id);
        let _ = state
            .domains
            .library
            .state
            .repo_accessor
            .upsert(Media::Movie(Box::new(movie)), &library);
        media
    }

    fn ui(
        state: &mut State,
        message: CollectionSaveMessage,
    ) -> DomainUpdateResult {
        super::super::update::update_ui(state, message.into())
    }

    /// Run `task` to completion, deliver its outputs and return the follow-on
    /// tasks without running them (a held response, like a gated request).
    async fn run_once(state: &mut State, task: Task<DomainMessage>) -> Tasks {
        let mut next = Vec::new();
        if let Some(mut actions) = iced_runtime::task::into_stream(task) {
            while let Some(action) = actions.next().await {
                if let iced_runtime::Action::Output(DomainMessage::Ui(
                    message,
                )) = action
                {
                    next.push(
                        super::super::update::update_ui(state, message).task,
                    );
                }
            }
        }
        next
    }

    async fn settle_all(state: &mut State, mut tasks: Tasks) {
        for _ in 0..256 {
            let Some(task) = tasks.pop() else {
                return;
            };
            tasks.extend(run_once(state, task).await);
        }
        panic!("collection save did not settle");
    }

    async fn settle(state: &mut State, task: Task<DomainMessage>) {
        settle_all(state, vec![task]).await
    }

    pub(super) async fn send(
        state: &mut State,
        message: CollectionSaveMessage,
    ) {
        let task = ui(state, message).task;
        settle(state, task).await
    }

    pub(super) fn layer(state: &State) -> &SaveLayer {
        state
            .domains
            .ui
            .state
            .collection_save
            .layer()
            .expect("a Save layer")
    }

    fn offers(state: &State, action: SaveActionKind) -> bool {
        state
            .domains
            .ui
            .state
            .collection_save
            .layer()
            .is_some_and(|layer| {
                layer.actions.iter().any(|a| {
                    a.kind == action
                        && a.availability
                            == ferrex_presentation::Availability::Enabled
                })
            })
    }

    /// Open Save on `media`, load destinations and choose `id`.
    async fn choose(state: &mut State, media: MediaID, id: CollectionId) {
        send(state, CollectionSaveMessage::Open(media)).await;
        assert_eq!(layer(state).state, LayerState::Choosing);
        send(state, CollectionSaveMessage::Choose(id)).await;
    }

    fn browse_origin(state: &mut State, library: LibraryId, y: f32) {
        state.tab_manager.register_library(
            library,
            ferrex_core::player_prelude::LibraryType::Movies,
        );
        state.tab_manager.set_active_tab(TabId::Library(library));
        let grid = state
            .tab_manager
            .get_tab_mut(TabId::Library(library))
            .unwrap()
            .grid_state_mut()
            .unwrap();
        grid.total_items = 100;
        grid.columns = 4;
        grid.row_height = 300.0;
        grid.viewport_height = 600.0;
        grid.scroll_position = y;
        grid.calculate_visible_range();
        state.domains.ui.state.view = ViewState::Library;
        state.domains.ui.state.scope = Scope::Library(library);
        state.domains.ui.state.current_library_id = Some(library);
        state
            .domains
            .ui
            .state
            .background_shader_state
            .set_vertical_scroll_px(y);
    }

    #[tokio::test]
    async fn collection_directory_child_captures_its_non_grid_scroll() {
        let (mut state, _, _, _) = fixture().await;
        state.domains.ui.state.view = ViewState::Library;
        state.domains.ui.state.scope = Scope::Collections;
        state.tab_manager.set_active_tab(TabId::Collections);
        state.domains.ui.state.scroll_manager.save_tab_scroll(
            &TabId::Collections,
            ScrollState::from_position(693.0),
        );
        let origin = capture_origin(&state, None).unwrap();
        let Some(TabState::Collections(tab)) =
            state.tab_manager.get_tab(TabId::Collections)
        else {
            panic!("collections directory must exist");
        };
        assert_eq!(origin.scroll, Some((tab.scrollable_id.clone(), 693.0)));
        assert!(state.tab_manager.active_tab().grid_state().is_none());
    }

    async fn tenfoot_search_fixture(
        presentation: crate::domains::search::types::SearchPresentation,
    ) -> (State, Arc<TestApiService>, MediaID) {
        use crate::domains::search::types::{SearchMode, SearchResponse};
        use ferrex_core::domain::content_access::ContentAccessSnapshot;
        let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
        let mut state = signed_in(api.clone(), None).await;
        state.interface_mode = crate::state::InterfaceMode::TenFoot;
        let libraries = api.fetch_libraries().await.unwrap();
        let library = libraries[0].id;
        *state.media_repo.write() = Some(
            ferrex_player_repository::media_repo::MediaRepo::new(
                rkyv::to_bytes::<rkyv::rancor::Error>(&libraries).unwrap(),
            )
            .unwrap(),
        );
        let now = Utc::now();
        state.content_access =
            Some(ferrex_player_api::testing::stubs::api::access_receipt(
                ContentAccessSnapshot {
                    account_id: account(&state).unwrap().user,
                    server_id: Uuid::new_v4(),
                    policy_revision: 1,
                    corpus_revision: 1,
                    permitted_library_ids: vec![library],
                    verified_at: now,
                    expires_at: now + chrono::Duration::hours(1),
                },
            ));
        api.set_content_access_snapshot(
            state.content_access.as_deref().cloned(),
        );
        let movie = ferrex_player_api::testing::media_fixtures::movie_reference(
            library,
            MovieBatchId(1),
            5,
        );
        let media = MediaID::Movie(movie.id);
        let session = Uuid::new_v4();
        state.domains.ui.state.search_sessions.active = session;
        state.domains.ui.state.scope = Scope::Home;
        state.tab_manager.get_or_create_tab(TabId::Home);
        state.tab_manager.set_active_tab(TabId::Home);
        state.domains.ui.state.view = if presentation
            == crate::domains::search::types::SearchPresentation::Page
        {
            ViewState::Search(super::super::search_sessions::Route::Results(
                session,
            ))
        } else {
            ViewState::Library
        };
        let current = state.domains.ui.state.view.clone();
        super::super::shell_ui::navigation::stack(
            &mut state,
            &[ViewState::Channels, current],
        );
        if presentation
            == crate::domains::search::types::SearchPresentation::DetachedWindow
        {
            let window = iced::window::Id::unique();
            state.search_window_id = Some(window);
            state
                .windows
                .set(super::super::windows::WindowKind::Search, window);
        }
        let search = &mut state.domains.search.state;
        search.generation = 73;
        search.query = "  Movie 005  ".into();
        search.presentation = presentation;
        search.mode = SearchMode::FullScreen;
        search.results = vec![SearchResponse {
            media_ref: Some(Media::Movie(Box::new(movie))),
            title: "Display label".into(),
            subtitle: None,
            year: None,
            poster_url: None,
            match_label: "Exact".into(),
            search_match: None,
            group_id: "selected-result".into(),
            is_episode_match: false,
            discovery_facts: vec![],
            discovery_interpretation: None,
            discovery_selection_rationale: None,
            match_field: ferrex_core::query::types::SearchField::Title,
            library_id: Some(library),
        }];
        search.selected_index = Some(0);
        search.window_scroll_offset = 317.0;
        search
            .card_scroll_offsets
            .insert("selected-result".into(), 87.0);
        (state, api, media)
    }

    #[tokio::test]
    async fn tenfoot_search_save_opens_shared_chooser_and_dismiss_restores_exact_caller()
     {
        use crate::domains::search::types::SearchPresentation;
        for presentation in [
            SearchPresentation::Page,
            SearchPresentation::Overlay,
            SearchPresentation::DetachedWindow,
        ] {
            let (mut state, api, media) =
                tenfoot_search_fixture(presentation).await;
            let view = state.domains.ui.state.view.clone();
            let frames =
                format!("{:?}", state.domains.ui.state.navigation.view());
            let active = state.domains.ui.state.search_sessions.active;
            let tab = state.tab_manager.active_tab_id();
            let grant = state.content_access.clone();
            assert!(state.domains.ui.state.repo_accessor.get(&media).is_err());
            let result =
                ui(&mut state, CollectionSaveMessage::OpenFromSearch(media));
            assert!(state.domains.ui.state.collection_save.visible);
            assert_eq!(
                layer(&state).media.id.0,
                *media.as_uuid(),
                "the chooser saves the selected search result"
            );
            assert_eq!(layer(&state).title, "Movie 005");
            assert_eq!(
                state.domains.search.state.presentation,
                SearchPresentation::Hidden
            );
            assert!(state.domains.ui.state.repo_accessor.get(&media).is_ok());
            settle(&mut state, result.task).await;
            assert_eq!(layer(&state).state, LayerState::Choosing);
            assert!(state.domains.ui.state.collection_save.focus.is_some());
            send(&mut state, CollectionSaveMessage::Dismiss).await;
            assert!(!state.domains.ui.state.collection_save.visible);
            assert_eq!(
                format!("{:?}", state.domains.ui.state.view),
                format!("{view:?}")
            );
            assert_eq!(
                format!("{:?}", state.domains.ui.state.navigation.view()),
                frames
            );
            assert_eq!(state.domains.ui.state.scope, Scope::Home);
            assert_eq!(state.tab_manager.active_tab_id(), tab);
            assert_eq!(state.domains.ui.state.search_sessions.active, active);
            assert_eq!(state.domains.search.state.presentation, presentation);
            assert_eq!(state.domains.search.state.generation, 73);
            assert_eq!(state.domains.search.state.query, "  Movie 005  ");
            assert_eq!(state.domains.search.state.selected_index, Some(0));
            assert!(state.domains.search.state.save_focused);
            assert!(state.domains.search.state.escape_pending);
            assert_eq!(state.domains.search.state.window_scroll_offset, 317.0);
            assert_eq!(
                state.domains.search.state.card_scroll_offsets["selected-result"],
                87.0
            );
            assert_eq!(state.content_access, grant);
            assert_eq!(
                state.interface_mode,
                crate::state::InterfaceMode::TenFoot
            );
            assert_eq!(api.collection_add_attempts(), 0);
        }
    }

    #[tokio::test]
    async fn tenfoot_search_save_refuses_stale_missing_or_unverified_result() {
        use crate::domains::search::types::SearchPresentation;
        for case in [
            "missing",
            "removed",
            "searching",
            "wrong-library",
            "denied",
            "expired",
            "wrong-account",
            "closed",
        ] {
            let (mut state, api, media) =
                tenfoot_search_fixture(SearchPresentation::Overlay).await;
            match case {
                "missing" => {
                    state.domains.search.state.results[0].media_ref = None
                }
                "removed" => state.domains.search.state.results.clear(),
                "searching" => state.domains.search.state.is_searching = true,
                "wrong-library" => {
                    state.domains.search.state.results[0].library_id =
                        Some(LibraryId(Uuid::new_v4()))
                }
                "denied" => {
                    ferrex_player_api::testing::stubs::api::edit_receipt(
                        state.content_access.as_mut().unwrap(),
                        |a| a.permitted_library_ids.clear(),
                    )
                }
                "expired" => {
                    ferrex_player_api::testing::stubs::api::edit_receipt(
                        state.content_access.as_mut().unwrap(),
                        |a| {
                            a.expires_at =
                                Utc::now() - chrono::Duration::seconds(1)
                        },
                    )
                }
                "wrong-account" => {
                    state
                        .domains
                        .auth
                        .state
                        .user_permissions
                        .as_mut()
                        .unwrap()
                        .user_id = Uuid::new_v4()
                }
                "closed" => {
                    state.domains.search.state.presentation =
                        SearchPresentation::Hidden
                }
                _ => unreachable!(),
            }
            crate::connection::testing::bind(&mut state);
            let session = state.domains.ui.state.search_sessions.active;
            let presentation = state.domains.search.state.presentation;
            drop(ui(&mut state, CollectionSaveMessage::OpenFromSearch(media)));
            let save = &state.domains.ui.state.collection_save;
            assert!(!save.visible, "{case}");
            assert!(
                save.origin.is_none() && save.view.layer.is_none(),
                "{case}"
            );
            assert!(
                state.domains.ui.state.repo_accessor.get(&media).is_err(),
                "{case}"
            );
            assert_eq!(
                state.domains.ui.state.search_sessions.active, session,
                "{case}"
            );
            assert_eq!(
                state.domains.search.state.presentation, presentation,
                "{case}"
            );
            assert_eq!(api.collection_add_attempts(), 0);
        }
    }

    #[tokio::test]
    async fn completion_save_native_repeat_burst_keeps_one_move_and_refuses_repeated_activation()
     {
        use iced::keyboard::{
            self, Key,
            key::{Code, Named, Physical},
        };
        let (mut state, api, first, media) = fixture().await;
        state.interface_mode = crate::state::InterfaceMode::TenFoot;
        send(&mut state, CollectionSaveMessage::Open(media)).await;
        state.domains.ui.state.collection_save.focus =
            Some(CollectionSaveFocus::Destination(first.identity.id));
        let mut sim = iced_test::Simulator::new(
            crate::domains::ui::views::collection_save::view_collection_save(
                &state,
            )
            .unwrap(),
        );
        let event = |named, repeat| {
            iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(named),
                modified_key: Key::Named(named),
                physical_key: Physical::Code(Code::ArrowDown),
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::default(),
                text: None,
                repeat,
            })
        };
        sim.simulate(
            std::iter::once(event(Named::ArrowDown, false))
                .chain((0..8).map(|_| event(Named::ArrowDown, true)))
                .chain(std::iter::once(event(Named::Enter, true))),
        );
        let messages = sim.into_messages().collect::<Vec<_>>();
        assert_eq!(
            messages.len(),
            1,
            "one held direction cannot traverse a burst of destinations"
        );
        assert!(matches!(
            messages[0],
            UiMessage::CollectionSave(CollectionSaveMessage::MoveFocus { .. })
        ));
        for message in messages {
            let task =
                super::super::update::update_ui(&mut state, message).task;
            settle(&mut state, task).await;
        }
        assert_eq!(
            api.collection_add_attempts(),
            0,
            "held activation cannot save"
        );
    }

    #[tokio::test]
    async fn tenfoot_save_modal_native_arrows_and_controller_share_admitted_actions()
     {
        use crate::common::focus::{SpatialAction, SpatialDirection};
        use crate::domains::ui::shell_ui::{UiShellMessage, tenfoot};
        use iced::keyboard::{
            self, Key,
            key::{Code, Named, Physical},
        };
        async fn key(state: &mut State, named: Named, repeat: bool) -> usize {
            let mut sim = iced_test::Simulator::new(
                crate::domains::ui::views::collection_save::view_collection_save(state).unwrap(),
            );
            if repeat {
                sim.simulate([iced::Event::Keyboard(
                    keyboard::Event::KeyPressed {
                        key: Key::Named(named),
                        modified_key: Key::Named(named),
                        physical_key: Physical::Code(Code::Enter),
                        location: keyboard::Location::Standard,
                        modifiers: keyboard::Modifiers::default(),
                        text: None,
                        repeat: true,
                    },
                )]);
            } else {
                sim.tap_key(named);
            }
            let messages = sim.into_messages().collect::<Vec<_>>();
            let count = messages.len();
            for message in messages {
                assert!(matches!(message, UiMessage::CollectionSave(_)));
                let task = super::super::update::update_ui(state, message).task;
                settle(state, task).await;
            }
            count
        }
        let (mut state, api, first, media) = fixture().await;
        state.interface_mode = crate::state::InterfaceMode::TenFoot;
        let mut second = first.clone();
        second.identity.id = CollectionId(Uuid::new_v4());
        second.title = "Second destination".into();
        let second_id = second.identity.id;
        api.upsert_collection(
            CollectionDetail {
                summary: second,
                rule: None,
                items_preview: vec![],
                shelf_placements: vec![],
            },
            vec![],
        );
        send(&mut state, CollectionSaveMessage::Open(media)).await;
        let rows: Vec<CollectionId> = layer(&state)
            .destinations
            .iter()
            .map(|row| CollectionId(row.key.0))
            .collect();
        assert_eq!(rows, vec![first.identity.id, second_id]);
        state.domains.ui.state.collection_save.focus =
            Some(CollectionSaveFocus::Destination(first.identity.id));
        assert_eq!(key(&mut state, Named::ArrowDown, false).await, 1);
        assert_eq!(
            state.domains.ui.state.collection_save.focus,
            Some(CollectionSaveFocus::Destination(second_id))
        );
        assert_eq!(key(&mut state, Named::Enter, false).await, 1);
        assert!(layer(&state).destinations[1].selected);
        assert_eq!(key(&mut state, Named::ArrowRight, false).await, 1);
        assert_eq!(
            state.domains.ui.state.collection_save.focus,
            Some(CollectionSaveFocus::Action(SaveActionKind::Submit))
        );
        assert_eq!(key(&mut state, Named::ArrowLeft, false).await, 1);
        assert_eq!(
            state.domains.ui.state.collection_save.focus,
            Some(CollectionSaveFocus::Destination(second_id))
        );
        assert_eq!(layer(&state).state, LayerState::Choosing);
        assert_eq!(key(&mut state, Named::Enter, true).await, 0);
        assert_eq!(api.collection_add_attempts(), 0);

        // A normalized controller event must stay inside the same modal owner
        // even when header focus is retained behind it.
        let main = iced::window::Id::unique();
        state
            .windows
            .set(super::super::windows::WindowKind::Main, main);
        state.domains.ui.state.tenfoot_shell.header_focus =
            Some(tenfoot::HeaderTarget::Channels);
        drop(super::super::shell_ui::update_shell_ui(
            &mut state,
            UiShellMessage::TenFoot(tenfoot::Message::WindowInput {
                window: main,
                action: SpatialAction::Move(SpatialDirection::Up),
                repeat: false,
            }),
        ));
        assert_eq!(
            state.domains.ui.state.collection_save.focus,
            Some(CollectionSaveFocus::Destination(first.identity.id))
        );
        assert_eq!(
            state.domains.ui.state.tenfoot_shell.header_focus,
            Some(tenfoot::HeaderTarget::Channels)
        );

        // While the save is in flight only Dismiss is admitted; a stale Submit
        // focus cannot be activated by native arrows or repeated OK.
        state.domains.ui.state.collection_save.focus =
            Some(CollectionSaveFocus::Action(SaveActionKind::Submit));
        let held = ui(
            &mut state,
            CollectionSaveMessage::Activate(SaveActionKind::Submit),
        )
        .task;
        assert!(state.domains.ui.state.collection_save.is_busy());
        state.domains.ui.state.collection_save.focus =
            Some(CollectionSaveFocus::Action(SaveActionKind::Submit));
        assert_eq!(key(&mut state, Named::ArrowDown, false).await, 1);
        assert_eq!(
            state.domains.ui.state.collection_save.focus,
            Some(CollectionSaveFocus::Action(SaveActionKind::Dismiss))
        );
        assert_eq!(key(&mut state, Named::Enter, true).await, 0);
        assert!(state.domains.ui.state.collection_save.visible);
        assert_eq!(api.collection_add_attempts(), 0);
        drop(super::super::shell_ui::update_shell_ui(
            &mut state,
            UiShellMessage::TenFoot(tenfoot::Message::WindowInput {
                window: main,
                action: SpatialAction::Back,
                repeat: false,
            }),
        ));
        assert!(!state.domains.ui.state.collection_save.visible);
        let op = state.domains.ui.state.collection_save.view.recent[0].op;
        drop(held);
        assert_eq!(
            state.domains.ui.state.collection_save.view.recent[0].op, op,
            "closing the modal does not cancel the operation"
        );
    }

    /// The same traversal as the simulator tests above, without a renderer:
    /// focus follows the controller's action order, and a busy layer admits
    /// only Dismiss.
    #[tokio::test]
    async fn focus_traversal_follows_controller_actions_and_busy_admits_only_dismiss()
     {
        use crate::common::focus::{SpatialAction, SpatialDirection};
        let (mut state, api, first, media) = fixture().await;
        let mut second = first.clone();
        second.identity.id = CollectionId(Uuid::new_v4());
        second.title = "Second destination".into();
        let second_id = second.identity.id;
        api.upsert_collection(
            CollectionDetail {
                summary: second,
                rule: None,
                items_preview: vec![],
                shelf_placements: vec![],
            },
            vec![],
        );
        send(&mut state, CollectionSaveMessage::Open(media)).await;
        assert_eq!(
            state.domains.ui.state.collection_save.focus,
            Some(CollectionSaveFocus::Destination(first.identity.id)),
            "focus starts on the first destination"
        );
        let down = spatial_message(SpatialAction::Move(SpatialDirection::Down))
            .unwrap();
        send(&mut state, down.clone()).await;
        assert_eq!(
            state.domains.ui.state.collection_save.focus,
            Some(CollectionSaveFocus::Destination(second_id))
        );
        send(
            &mut state,
            spatial_message(SpatialAction::Activate).unwrap(),
        )
        .await;
        assert!(layer(&state).destinations[1].selected);
        send(&mut state, down.clone()).await;
        assert_eq!(
            state.domains.ui.state.collection_save.focus,
            Some(CollectionSaveFocus::Action(SaveActionKind::Submit))
        );
        assert_eq!(
            state.domains.ui.state.collection_save.focus_targets(),
            vec![
                CollectionSaveFocus::Destination(first.identity.id),
                CollectionSaveFocus::Destination(second_id),
                CollectionSaveFocus::Action(SaveActionKind::Submit),
                CollectionSaveFocus::Action(SaveActionKind::NewCollection),
                CollectionSaveFocus::Action(SaveActionKind::Dismiss),
            ]
        );
        let held = ui(&mut state, CollectionSaveMessage::ActivateFocused).task;
        assert!(state.domains.ui.state.collection_save.is_busy());
        assert_eq!(
            state.domains.ui.state.collection_save.focus_targets(),
            vec![CollectionSaveFocus::Action(SaveActionKind::Dismiss)]
        );
        state.domains.ui.state.collection_save.focus =
            Some(CollectionSaveFocus::Action(SaveActionKind::Submit));
        send(&mut state, CollectionSaveMessage::ActivateFocused).await;
        assert_eq!(
            api.collection_add_attempts(),
            0,
            "a stale focus cannot save"
        );
        send(&mut state, down).await;
        assert_eq!(
            state.domains.ui.state.collection_save.focus,
            Some(CollectionSaveFocus::Action(SaveActionKind::Dismiss))
        );
        send(&mut state, spatial_message(SpatialAction::Back).unwrap()).await;
        assert!(!state.domains.ui.state.collection_save.visible);
        settle(&mut state, held).await;
        assert_eq!(api.collection_add_attempts(), 1);
        assert_eq!(
            state.domains.ui.state.collection_save.view.recent[0].state,
            LayerState::Settled {
                outcome: SaveOutcome::Added
            }
        );
    }

    #[tokio::test]
    async fn queued_collection_results_do_not_restore_revoked_or_other_account_metadata()
     {
        use crate::common::messages::ContentTaskAuthority;
        use chrono::Duration;
        use ferrex_core::domain::content_access::ContentAccessSnapshot;
        for variant in 0..5 {
            let (mut state, _, summary, _) = fixture().await;
            let now = Utc::now();
            state.content_access =
                Some(ferrex_player_api::testing::stubs::api::access_receipt(
                    ContentAccessSnapshot {
                        account_id: account(&state).unwrap().user,
                        server_id: Uuid::new_v4(),
                        policy_revision: 1,
                        corpus_revision: 1,
                        permitted_library_ids: Vec::new(),
                        verified_at: now,
                        expires_at: now + Duration::hours(24),
                    },
                ));
            let authority = ContentTaskAuthority::capture(&state).unwrap();
            match variant {
                // A verification names a newer access policy: a new epoch.
                1 => {
                    let mut changed =
                        state.connection.accepted.clone().unwrap();
                    changed.policy_revision += 1;
                    changed.verified_at = now;
                    changed.expires_at = now + Duration::hours(1);
                    drop(crate::connection::testing::reverify(
                        &mut state,
                        Ok(changed),
                    ));
                }
                // Another account or server is a new session of the
                // lifecycle (D6).
                2 => {
                    if let AuthenticationFlow::Authenticated { user, .. } =
                        &mut state.domains.auth.state.auth_flow
                    {
                        user.id = Uuid::new_v4();
                    }
                    crate::connection::testing::bind(&mut state);
                }
                3 => {
                    state.server_url = "https://replacement-server.test".into();
                    crate::connection::testing::bind(&mut state);
                }
                // The grant lapses: access is no longer verified.
                4 => drop(crate::connection::testing::lapse(&mut state, 1)),
                _ => {}
            }
            let id = summary.identity.id;
            let queued = DomainMessage::ContentScoped {
                authority,
                message: Box::new(DomainMessage::Ui(
                    collections::CollectionsMessage::Loaded(Ok(
                        collections::CollectionListPayload {
                            summaries: vec![summary],
                            page: Default::default(),
                        },
                    ))
                    .into(),
                )),
            };
            drop(crate::update::update(&mut state, queued));
            let restored =
                collections::collections_tab(&state).is_some_and(|tab| {
                    tab.summaries
                        .iter()
                        .any(|summary| summary.identity.id == id)
                });
            assert_eq!(
                restored,
                variant == 0,
                "queued authority variant {variant}"
            );
        }
    }

    #[tokio::test]
    async fn poster_open_stops_held_motion_and_dismiss_restores_scroll_without_hover()
     {
        use super::super::motion_controller::{
            MotionMessage, update as motion,
        };
        use super::super::views::virtual_carousel::CarouselConfig;
        let (mut state, _, _, media) = fixture().await;
        let library = LibraryId(Uuid::new_v4());
        browse_origin(&mut state, library, 317.0);
        let poster = PosterInstanceKey::standalone(media_uuid(media));
        let rail = CarouselKey::LibraryMovies(library.0);
        let ui_state = &mut state.domains.ui.state;
        ui_state.hovered_media_id = Some(poster.clone());
        ui_state.poster_menu_open = Some(poster.clone());
        let mut menu =
            super::super::menu::PosterMenuState::new(std::time::Instant::now());
        menu.angle = std::f32::consts::PI;
        menu.target_face = PosterFace::Back;
        ui_state.poster_menu_states.insert(poster.clone(), menu);
        ui_state.motion_controller.start(1);
        ui_state.carousel_registry.ensure_default(
            rail.clone(),
            100,
            800.0,
            CarouselConfig::poster_defaults(),
            1.0,
        );
        ui_state
            .carousel_registry
            .ensure_scroller_with_config(&rail, Default::default())
            .start(1);
        ui_state.carousel_registry.begin_hold_index_at(&rail, 2.0);
        ui_state.carousel_registry.ensure_animator(&rail).start_at(
            2.0,
            5.0,
            500,
            0,
            std::time::Instant::now(),
        );
        drop(update(
            &mut state,
            CollectionSaveMessage::OpenFromPoster(media, poster.clone()),
        ));
        let registry = &state.domains.ui.state.carousel_registry;
        assert!(!state.domains.ui.state.motion_controller.is_active());
        assert!(!registry.get_scroller(&rail).unwrap().is_active());
        assert!(!registry.get_animator(&rail).unwrap().is_active());
        let registry = &mut state.domains.ui.state.carousel_registry;
        assert!(registry.end_hold_elapsed_ms(&rail).is_none());
        assert!(registry.end_hold_moved_units_index(&rail, 2.0).is_none());
        drop(motion::update(
            &mut state,
            MotionMessage::Tick(
                std::time::Instant::now() + std::time::Duration::from_secs(1),
            ),
        ));
        assert_eq!(
            state
                .tab_manager
                .active_tab()
                .grid_state()
                .unwrap()
                .scroll_position,
            317.0
        );
        // Restore position without overwriting a newly updated catalog or inventing hover.
        let grid = state
            .tab_manager
            .get_tab_mut(TabId::Library(library))
            .unwrap()
            .grid_state_mut()
            .unwrap();
        grid.total_items = 120;
        grid.scroll_position = 800.0;
        drop(update(&mut state, CollectionSaveMessage::Dismiss));
        let ui_state = &state.domains.ui.state;
        assert!(!ui_state.collection_save.visible);
        assert_eq!(state.tab_manager.active_tab_id(), TabId::Library(library));
        let grid = state.tab_manager.active_tab().grid_state().unwrap();
        assert_eq!((grid.scroll_position, grid.total_items), (317.0, 120));
        assert_eq!(
            ui_state
                .scroll_manager
                .get_tab_scroll(&TabId::Library(library))
                .unwrap()
                .position,
            317.0
        );
        assert_eq!(ui_state.background_shader_state.scroll_offset, 317.0);
        assert!(ui_state.hovered_media_id.is_none());
        assert!(ui_state.carousel_focus.hovered_key.is_none());
        assert!(ui_state.poster_menu_open.is_none());
        assert_eq!(
            ui_state.poster_menu_states[&poster].face_from_angle(),
            PosterFace::Front
        );
    }

    #[tokio::test]
    async fn poster_revisit_child_back_and_receipt_reopen_keep_exact_browse_caller()
     {
        use super::super::shell_ui::{UiShellMessage, update::update_shell_ui};
        let (mut state, _, summary, media) = fixture().await;
        let library = LibraryId(Uuid::new_v4());
        browse_origin(&mut state, library, 317.0);
        let poster = PosterInstanceKey::standalone(media_uuid(media));
        send(
            &mut state,
            CollectionSaveMessage::OpenFromPoster(media, poster),
        )
        .await;
        send(
            &mut state,
            CollectionSaveMessage::Choose(summary.identity.id),
        )
        .await;
        send(
            &mut state,
            CollectionSaveMessage::Activate(SaveActionKind::Submit),
        )
        .await;
        assert_eq!(
            layer(&state).state,
            LayerState::Settled {
                outcome: SaveOutcome::Added
            }
        );
        send(
            &mut state,
            CollectionSaveMessage::Activate(SaveActionKind::ViewCollection),
        )
        .await;
        assert_eq!(state.domains.ui.state.scope, Scope::Collections);
        assert_eq!(state.tab_manager.active_tab_id(), TabId::Collections);
        assert!(state.domains.ui.state.current_library_id.is_none());
        assert!(
            matches!(state.domains.ui.state.view, ViewState::CollectionDetail { collection_id } if collection_id == summary.identity.id)
        );
        // A member's detail opens above the collection child.
        drop(super::super::shell_ui::navigation::open(
            &mut state,
            ViewState::MovieDetail {
                movie_id: MovieID(Uuid::new_v4()),
            },
            None,
        ));
        drop(update_shell_ui(&mut state, UiShellMessage::NavigateBack));
        assert!(matches!(
            state.domains.ui.state.view,
            ViewState::CollectionDetail { .. }
        ));
        drop(update_shell_ui(&mut state, UiShellMessage::NavigateBack));
        assert!(matches!(state.domains.ui.state.view, ViewState::Library));
        assert_eq!(state.tab_manager.active_tab_id(), TabId::Library(library));
        assert_eq!(state.domains.ui.state.current_library_id, Some(library));
        assert_eq!(
            state
                .tab_manager
                .active_tab()
                .grid_state()
                .unwrap()
                .scroll_position,
            317.0
        );
        assert_eq!(
            state.domains.ui.state.background_shader_state.scroll_offset,
            317.0
        );
        assert!(state.domains.ui.state.navigation.depth() == 1);
        // Reopen the retained receipt after moving to another library: the
        // receipt keeps Undo and the current caller wins.
        let other = LibraryId(Uuid::new_v4());
        browse_origin(&mut state, other, 521.0);
        send(&mut state, CollectionSaveMessage::Open(media)).await;
        assert!(offers(&state, SaveActionKind::Undo));
        send(
            &mut state,
            CollectionSaveMessage::Activate(SaveActionKind::ViewCollection),
        )
        .await;
        assert_eq!(state.domains.ui.state.scope, Scope::Collections);
        assert_eq!(state.tab_manager.active_tab_id(), TabId::Collections);
        assert!(state.domains.ui.state.current_library_id.is_none());
        drop(update_shell_ui(&mut state, UiShellMessage::NavigateBack));
        assert_eq!(state.tab_manager.active_tab_id(), TabId::Library(other));
        assert_eq!(state.domains.ui.state.current_library_id, Some(other));
        assert_eq!(
            state
                .tab_manager
                .active_tab()
                .grid_state()
                .unwrap()
                .scroll_position,
            521.0
        );
    }

    #[tokio::test]
    async fn busy_poster_reopen_and_late_dismiss_cannot_retarget_or_navigate() {
        let (mut state, api, summary, media) = fixture().await;
        let first = LibraryId(Uuid::new_v4());
        browse_origin(&mut state, first, 317.0);
        let caller = state.domains.ui.state.navigation.caller();
        let poster = PosterInstanceKey::standalone(media_uuid(media));
        send(
            &mut state,
            CollectionSaveMessage::OpenFromPoster(media, poster.clone()),
        )
        .await;
        send(
            &mut state,
            CollectionSaveMessage::Choose(summary.identity.id),
        )
        .await;
        let read = ui(
            &mut state,
            CollectionSaveMessage::Activate(SaveActionKind::Submit),
        )
        .task;
        let held = run_once(&mut state, read).await;
        assert_eq!(layer(&state).state, LayerState::Saving);
        drop(update(&mut state, CollectionSaveMessage::Dismiss));
        let other = LibraryId(Uuid::new_v4());
        state.tab_manager.register_library(
            other,
            ferrex_core::player_prelude::LibraryType::Series,
        );
        state.tab_manager.set_active_tab(TabId::Library(other));
        state.domains.ui.state.scope = Scope::Library(other);
        state.domains.ui.state.current_library_id = Some(other);
        // Reopening the busy title from another poster keeps its first caller.
        send(
            &mut state,
            CollectionSaveMessage::OpenFromPoster(media, poster),
        )
        .await;
        assert_eq!(layer(&state).state, LayerState::Saving);
        assert_eq!(
            state
                .domains
                .ui
                .state
                .collection_save
                .origin
                .as_ref()
                .unwrap()
                .1
                .caller,
            caller
        );
        settle_all(&mut state, held).await;
        assert_eq!(
            layer(&state).state,
            LayerState::Settled {
                outcome: SaveOutcome::Added
            }
        );
        // View needs the original caller frame. Switching libraries keeps
        // the Libraries root visit, so it opens; once the frame is left,
        // the controller drops it and nothing navigates.
        drop(super::super::shell_ui::navigation::open(
            &mut state,
            ViewState::UserSettings,
            None,
        ));
        send(
            &mut state,
            CollectionSaveMessage::Activate(SaveActionKind::ViewCollection),
        )
        .await;
        assert_eq!(state.domains.ui.state.scope, Scope::Library(other));
        assert!(matches!(
            state.domains.ui.state.view,
            ViewState::UserSettings
        ));
        assert!(state.domains.ui.state.collection_save.stale_origin);
        assert_eq!(state.domains.ui.state.navigation.depth(), 2);
        // A mismatched poster cannot open or retarget anything.
        drop(update(
            &mut state,
            CollectionSaveMessage::OpenFromPoster(
                media,
                PosterInstanceKey::standalone(Uuid::new_v4()),
            ),
        ));
        assert!(!state.domains.ui.state.collection_save.visible);
        // Another title gets its own chooser, never the first title's layer (D1).
        let different = MediaID::Series(SeriesID(Uuid::new_v4()));
        drop(update(&mut state, CollectionSaveMessage::Open(different)));
        assert_eq!(layer(&state).state, LayerState::TitleUnavailable);
        assert_eq!(api.collection_add_attempts(), 1);
    }

    #[tokio::test]
    async fn revisit_returns_exact_detail_and_late_reads_cannot_reopen_or_retarget()
     {
        let (mut state, _, summary, media) = fixture().await;
        let MediaID::Movie(movie_id) = media else {
            unreachable!()
        };
        super::super::shell_ui::navigation::stack(
            &mut state,
            &[ViewState::Library, ViewState::MovieDetail { movie_id }],
        );
        state.domains.ui.state.background_shader_state.scroll_offset = 317.0;
        choose(&mut state, media, summary.identity.id).await;
        send(
            &mut state,
            CollectionSaveMessage::Activate(SaveActionKind::Submit),
        )
        .await;
        send(&mut state, CollectionSaveMessage::Dismiss).await;
        send(&mut state, CollectionSaveMessage::Open(media)).await;
        assert!(
            offers(&state, SaveActionKind::Undo),
            "closing/reopening the same title must preserve its receipt"
        );
        drop(update(
            &mut state,
            CollectionSaveMessage::Activate(SaveActionKind::ViewCollection),
        ));
        assert_eq!(state.domains.ui.state.scope, Scope::Collections);
        assert_eq!(state.tab_manager.active_tab_id(), TabId::Collections);
        assert!(state.domains.ui.state.current_library_id.is_none());
        let request = state.domains.ui.state.collection_save.revisit_requests
            [&summary.identity.id]
            .clone();
        assert!(
            matches!(state.domains.ui.state.view, ViewState::CollectionDetail { collection_id } if collection_id == summary.identity.id)
        );
        let mut stale = request.clone();
        stale.request = Uuid::new_v4();
        drop(update(
            &mut state,
            CollectionSaveMessage::RevisitLoaded {
                request: stale,
                result: Err("stale response".into()),
            },
        ));
        assert!(
            state
                .domains
                .ui
                .state
                .collection_save
                .revisit_requests
                .contains_key(&summary.identity.id)
        );
        drop(update_shell_ui(&mut state, UiShellMessage::NavigateBack));
        assert!(
            matches!(state.domains.ui.state.view, ViewState::MovieDetail { movie_id: current, .. } if current == movie_id)
        );
        assert_eq!((state.domains.ui.state.navigation.depth() as usize - 1), 1);
        assert_eq!(
            state.domains.ui.state.background_shader_state.scroll_offset,
            317.0
        );
        drop(update(
            &mut state,
            CollectionSaveMessage::RevisitLoaded {
                request: request.clone(),
                result: Err("read completed after return".into()),
            },
        ));
        assert!(!state.domains.ui.state.collection_save.visible);
        assert!(matches!(
            state.domains.ui.state.view,
            ViewState::MovieDetail { .. }
        ));
        state.domains.auth.state.is_authenticated = false;
        drop(update(
            &mut state,
            CollectionSaveMessage::RevisitLoaded {
                request,
                result: Err("previous account".into()),
            },
        ));
        assert!(state.domains.ui.state.collection_save.bound.is_none());
        assert!(!state.domains.ui.state.collection_save.visible);
    }

    #[tokio::test]
    async fn membership_readback_scans_later_pages_without_mutating() {
        let (_, api, summary, media) = fixture().await;
        let id = summary.identity.id;
        let mut detail = api
            .get_collection_detail(id, GetCollectionDetailRequest::default())
            .await
            .unwrap()
            .collection;
        detail.summary = summary;
        let mut items = (0..DEFAULT_COLLECTION_PAGE_LIMIT + 1)
            .map(|i| {
                CollectionMember::new(
                    MediaID::Movie(MovieID(Uuid::new_v4())),
                    "Other title",
                    u32::from(i),
                )
            })
            .collect::<Vec<_>>();
        items.push(CollectionMember::new(
            media,
            "Last page title",
            items.len() as u32,
        ));
        items.last_mut().unwrap().availability.status =
            CollectionMemberAvailabilityStatus::Tombstoned;
        let available_count = items.len() - 1;
        api.upsert_collection(detail, items);
        let normal = api
            .list_collection_items(id, ListCollectionItemsRequest::default())
            .await
            .unwrap();
        assert_eq!(normal.page.total, available_count as u64);
        assert!(
            !normal.items.iter().any(|item| item.media_id == media),
            "normal display hides tombstoned membership"
        );
        let key = CollectionKey(id.0);
        let found =
            read_membership(api.clone(), key, save_media(media).unwrap()).await;
        assert!(matches!(
            found,
            SaveResult::Membership { present: true, .. }
        ));
        let absent = read_membership(
            api.clone(),
            key,
            save_media(MediaID::Movie(MovieID(Uuid::new_v4()))).unwrap(),
        )
        .await;
        assert!(matches!(
            absent,
            SaveResult::Membership { present: false, .. }
        ));
        assert_eq!(api.collection_add_attempts(), 0);
    }

    #[tokio::test]
    async fn destination_mapping_feeds_the_shared_filter() {
        use ferrex_presentation::collection_save::eligible;
        let (mut state, _, summary, media) = fixture().await;
        let binding = binding(&mut state).unwrap();
        let save = save_media(media).unwrap();
        let library = Some(LibraryKey(Uuid::new_v4()));
        let admits = |summary: &CollectionSummary, library| {
            eligible(
                &destination(summary, Some(&save.item_key())),
                &binding,
                &save,
                library,
            )
        };
        assert!(admits(&summary, library));
        let mut changed = summary.clone();
        changed.owner.user_id = Some(Uuid::new_v4());
        assert!(!admits(&changed, library));
        changed = summary.clone();
        changed.timestamps.archived_at = Some(Utc::now());
        assert!(!admits(&changed, library));
        changed = summary.clone();
        changed.kind = CollectionKind::DynamicRule;
        assert!(!admits(&changed, library));
        changed = summary.clone();
        changed.media_scope = CollectionMediaScope::Types {
            media_types: vec![CollectionMediaKind::Series],
        };
        assert!(!admits(&changed, library));
        changed = summary;
        changed.media_scope = CollectionMediaScope::Library {
            library_id: LibraryId(Uuid::new_v4()),
            media_types: vec![],
        };
        assert!(!admits(&changed, library));
        assert!(!admits(&changed, None));
    }

    // ---------------------------------------------- Phase 1 rows on the host

    #[tokio::test]
    async fn s1_delayed_save_survives_navigating_away_and_back() {
        let (mut state, api, summary, media) = fixture().await;
        choose(&mut state, media, summary.identity.id).await;
        let read = ui(
            &mut state,
            CollectionSaveMessage::Activate(SaveActionKind::Submit),
        )
        .task;
        // The add is issued but its response is held.
        let held = run_once(&mut state, read).await;
        assert_eq!(layer(&state).state, LayerState::Saving);
        let op = layer(&state).id;
        send(&mut state, CollectionSaveMessage::Dismiss).await;
        state.domains.ui.state.view = ViewState::Library;
        assert!(!state.domains.ui.state.collection_save.visible);
        send(&mut state, CollectionSaveMessage::Open(media)).await;
        assert_eq!(
            (layer(&state).id, layer(&state).state),
            (op, LayerState::Saving)
        );
        settle_all(&mut state, held).await;
        assert_eq!(
            layer(&state).state,
            LayerState::Settled {
                outcome: SaveOutcome::Added
            }
        );
        assert_eq!(api.collection_add_attempts(), 1);
    }

    #[tokio::test]
    async fn s2_lost_ack_reads_back_present_without_a_second_write() {
        let (mut state, api, summary, media) = fixture().await;
        api.lose_next_collection_add_response();
        choose(&mut state, media, summary.identity.id).await;
        send(
            &mut state,
            CollectionSaveMessage::Activate(SaveActionKind::Submit),
        )
        .await;
        assert_eq!(
            layer(&state).state,
            LayerState::Settled {
                outcome: SaveOutcome::PresentAfterRead {
                    kind: WriteKind::Save
                }
            }
        );
        assert!(!offers(&state, SaveActionKind::Undo));
        assert!(!offers(&state, SaveActionKind::SaveAgain));
        assert_eq!(api.collection_add_attempts(), 1);
    }

    #[tokio::test]
    async fn s3_failed_save_is_reconciled_never_retried() {
        let (mut state, api, summary, media) = fixture().await;
        api.fail_next_collection_write("connection reset");
        choose(&mut state, media, summary.identity.id).await;
        let read = ui(
            &mut state,
            CollectionSaveMessage::Activate(SaveActionKind::Submit),
        )
        .task;
        let add = run_once(&mut state, read).await;
        // The read-back after the failure fails too: still unconfirmed.
        api.fail_next_collection_query("timeout");
        settle_all(&mut state, add).await;
        assert_eq!(
            layer(&state).state,
            LayerState::Unconfirmed {
                kind: WriteKind::Save
            }
        );
        assert!(!offers(&state, SaveActionKind::SaveAgain));
        assert!(offers(&state, SaveActionKind::TryAgain));
        send(
            &mut state,
            CollectionSaveMessage::Activate(SaveActionKind::SaveAgain),
        )
        .await;
        assert_eq!(api.collection_add_attempts(), 1, "never retried");
        // D24: Try again reads first and adds only because the read finds
        // the title absent.
        send(
            &mut state,
            CollectionSaveMessage::Activate(SaveActionKind::TryAgain),
        )
        .await;
        assert_eq!(
            layer(&state).state,
            LayerState::Settled {
                outcome: SaveOutcome::Added
            }
        );
        assert_eq!(api.collection_add_attempts(), 2);
    }

    #[tokio::test]
    async fn s4_undo_with_a_lost_ack_resolves_by_read_back() {
        let (mut state, api, summary, media) = fixture().await;
        choose(&mut state, media, summary.identity.id).await;
        send(
            &mut state,
            CollectionSaveMessage::Activate(SaveActionKind::Submit),
        )
        .await;
        api.lose_next_collection_remove_response();
        send(
            &mut state,
            CollectionSaveMessage::Activate(SaveActionKind::Undo),
        )
        .await;
        assert_eq!(
            layer(&state).state,
            LayerState::Settled {
                outcome: SaveOutcome::Removed
            }
        );
        assert!(!offers(&state, SaveActionKind::Undo));
        let items = api
            .list_collection_items_for_edit(
                summary.identity.id,
                ListCollectionItemsRequest::default(),
            )
            .await
            .unwrap();
        assert!(!items.items.iter().any(
            |item| item.item_key == CollectionMemberKey::for_media(&media)
        ));
    }

    #[tokio::test]
    async fn s5_uncertain_creation_continues_the_same_request() {
        let (mut state, api, _, media) = fixture().await;
        send(&mut state, CollectionSaveMessage::Open(media)).await;
        send(
            &mut state,
            CollectionSaveMessage::Activate(SaveActionKind::NewCollection),
        )
        .await;
        assert_eq!(
            state.domains.ui.state.collection_save.focus,
            Some(CollectionSaveFocus::Action(SaveActionKind::CreateAndSave))
        );
        send(
            &mut state,
            CollectionSaveMessage::NewCollectionNameChanged("Weekend".into()),
        )
        .await;
        api.lose_next_collection_create_response();
        send(&mut state, CollectionSaveMessage::CreateAndSave).await;
        assert_eq!(layer(&state).state, LayerState::CreationUncertain);
        assert_eq!(
            state.domains.ui.state.collection_save.focus,
            Some(CollectionSaveFocus::Action(SaveActionKind::TryAgain))
        );
        send(&mut state, CollectionSaveMessage::ActivateFocused).await;
        assert_eq!(
            layer(&state).state,
            LayerState::Settled {
                outcome: SaveOutcome::Added
            }
        );
        assert_eq!(api.collection_create_attempts(), 2);
        let created: Vec<_> = api
            .list_collections(ListCollectionsRequest::default())
            .await
            .unwrap()
            .collections
            .into_iter()
            .filter(|summary| summary.title == "Weekend")
            .collect();
        assert_eq!(
            created.len(),
            1,
            "Continue never creates a second collection"
        );
        assert_eq!(layer(&state).destination.as_deref(), Some("Weekend"));
    }

    #[tokio::test]
    async fn s8_pending_save_restores_after_restart_and_resolves() {
        let dir = std::env::temp_dir()
            .join(format!("ferrex-collection-save-{}", Uuid::new_v4()));
        let path = dir.join("collection-save").join("pending.bin");
        let (mut state, api, summary, media) =
            fixture_with(Some(SaveStore::at(path.clone()))).await;
        api.lose_next_collection_add_response();
        choose(&mut state, media, summary.identity.id).await;
        let read = ui(
            &mut state,
            CollectionSaveMessage::Activate(SaveActionKind::Submit),
        )
        .task;
        let add = run_once(&mut state, read).await;
        // The add commits but its response is lost; the process dies before
        // the read-back runs.
        let read_back = {
            let mut next = Vec::new();
            for task in add {
                next.extend(run_once(&mut state, task).await);
            }
            next
        };
        assert_eq!(
            layer(&state).state,
            LayerState::Reading {
                kind: WriteKind::Save
            }
        );
        assert!(std::fs::metadata(&path).is_ok_and(|meta| meta.len() > 0));
        drop(read_back);
        drop(state);

        let mut restarted =
            signed_in(api.clone(), Some(SaveStore::at(path.clone()))).await;
        seed_title(&mut restarted, &api).await;
        let restored = sync_account(&mut restarted);
        let recent = &restarted.domains.ui.state.collection_save.view.recent;
        assert_eq!(recent.len(), 1);
        assert_eq!(
            recent[0].state,
            LayerState::Reading {
                kind: WriteKind::Save
            }
        );
        settle(&mut restarted, restored.task).await;
        let recent = &restarted.domains.ui.state.collection_save.view.recent;
        assert_eq!(
            recent[0].state,
            LayerState::Settled {
                outcome: SaveOutcome::PresentAfterRead {
                    kind: WriteKind::Save
                }
            }
        );
        assert_eq!(api.collection_add_attempts(), 1, "restore never re-adds");
        assert!(std::fs::metadata(&path).is_err(), "nothing is pending");
        // D24: the outcome shows once as a toast without reopening the
        // dialog, and NoticeShown clears the notice.
        let op = recent[0].op;
        let save = &restarted.domains.ui.state.collection_save;
        assert!(save.view.notice.is_none() && !save.visible);
        let toasts = &restarted.domains.ui.state.toast_manager.toasts;
        assert_eq!(toasts.len(), 1);
        assert!(toasts[0].message.starts_with("Saved "));
        let toast = toasts[0].id;
        let reopened = super::super::update::update_ui(
            &mut restarted,
            super::super::feedback_ui::FeedbackMessage::ActivateToast(toast)
                .into(),
        );
        settle(&mut restarted, reopened.task).await;
        assert!(restarted.domains.ui.state.toast_manager.toasts.is_empty());
        assert!(restarted.domains.ui.state.collection_save.visible);
        assert_eq!(layer(&restarted).id, op);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// D24: window focus (the lifecycle's `Foregrounded`, on a fresh grant)
    /// and a recovered connection reach the controller as Resumed, which
    /// checks an unresolved save again; a deleted collection reads 404 and
    /// settles without Try again.
    #[tokio::test]
    async fn d24_focus_and_reconnect_resume_unresolved_saves() {
        /// A save whose reply is lost and whose read-back fails offline.
        async fn unresolved(
            state: &mut State,
            api: &TestApiService,
            summary: &CollectionSummary,
            media: MediaID,
        ) {
            api.lose_next_collection_add_response();
            choose(state, media, summary.identity.id).await;
            let read = ui(
                state,
                CollectionSaveMessage::Activate(SaveActionKind::Submit),
            )
            .task;
            let add = run_once(state, read).await;
            api.fail_next_collection_query("offline");
            settle_all(state, add).await;
        }
        let (mut state, api, summary, media) = fixture().await;
        unresolved(&mut state, &api, &summary, media).await;
        let save = &state.domains.ui.state.collection_save;
        assert_eq!(save.outcome(), Some(SavePhase::Failed));
        assert_eq!(layer(&state).notes[0].en, "No connection.");
        let task = super::super::update::update_ui(
            &mut state,
            super::super::shell_ui::UiShellMessage::MainWindowFocused.into(),
        )
        .task;
        settle(&mut state, task).await;
        assert_eq!(
            layer(&state).state,
            LayerState::Settled {
                outcome: SaveOutcome::PresentAfterRead {
                    kind: WriteKind::Save
                }
            }
        );
        assert_eq!(api.collection_add_attempts(), 1);

        // A second save whose check fails, then the collection is deleted.
        let (mut state, api, summary, media) = fixture().await;
        unresolved(&mut state, &api, &summary, media).await;
        drop(
            api.delete_collection(summary.identity.id, Default::default())
                .await,
        );
        // The server stops answering, then answers again: the lifecycle
        // reports the same session restored (D6, D24).
        let snapshot = state.content_access.as_deref().cloned().unwrap();
        drop(crate::connection::testing::reverify(
            &mut state,
            Err(ferrex_presentation::connection_lifecycle::ConnectionFailure::Network),
        ));
        assert!(!state.connection.network_actions());
        let checked =
            crate::connection::testing::reverify(&mut state, Ok(snapshot));
        let mut resumed = None;
        if let Some(mut actions) = iced_runtime::task::into_stream(checked) {
            while let Some(action) = actions.next().await {
                if let iced_runtime::Action::Output(DomainMessage::Ui(
                    UiMessage::CollectionSave(CollectionSaveMessage::Resumed),
                )) = action
                {
                    resumed = Some(CollectionSaveMessage::Resumed);
                }
            }
        }
        send(&mut state, resumed.expect("reconnect sends Resumed")).await;
        assert_eq!(
            layer(&state).state,
            LayerState::Settled {
                outcome: SaveOutcome::Gone {
                    kind: WriteKind::Save
                }
            }
        );
        assert_eq!(
            layer(&state).notes[0].en,
            "The collection no longer exists."
        );
        assert!(!offers(&state, SaveActionKind::TryAgain));
    }

    #[tokio::test]
    async fn s9_a_new_epoch_bind_of_the_same_account_drops_pending_saves_without_restoring_them()
     {
        use ferrex_core::domain::content_access::ContentAccessSnapshot;
        let dir = std::env::temp_dir()
            .join(format!("ferrex-collection-save-{}", Uuid::new_v4()));
        let path = dir.join("pending.bin");
        let (mut state, api, summary, media) =
            fixture_with(Some(SaveStore::at(path.clone()))).await;
        let now = Utc::now();
        state.content_access =
            Some(ferrex_player_api::testing::stubs::api::access_receipt(
                ContentAccessSnapshot {
                    account_id: account(&state).unwrap().user,
                    server_id: Uuid::new_v4(),
                    policy_revision: 1,
                    corpus_revision: 1,
                    permitted_library_ids: Vec::new(),
                    verified_at: now,
                    expires_at: now + chrono::Duration::hours(1),
                },
            ));
        api.lose_next_collection_add_response();
        choose(&mut state, media, summary.identity.id).await;
        let read = ui(
            &mut state,
            CollectionSaveMessage::Activate(SaveActionKind::Submit),
        )
        .task;
        // The add commits with its reply lost and the pending bytes are
        // written; the read-back is held.
        let mut held = Vec::new();
        for task in run_once(&mut state, read).await {
            held.extend(run_once(&mut state, task).await);
        }
        assert_eq!(
            layer(&state).state,
            LayerState::Reading {
                kind: WriteKind::Save
            }
        );
        assert!(std::fs::metadata(&path).is_ok_and(|meta| meta.len() > 0));
        // Test support binds the same account again under a new epoch (a
        // new login of the real lifecycle, with no native consequences), so
        // Save is bound to another session of the same account.
        ferrex_player_api::testing::stubs::api::edit_receipt(
            state.content_access.as_mut().unwrap(),
            |a| a.policy_revision += 1,
        );
        crate::connection::testing::bind(&mut state);
        let rebound = sync_account(&mut state);
        assert!(
            state
                .domains
                .ui
                .state
                .collection_save
                .view
                .recent
                .is_empty(),
            "the dropped write must not be restored from the stored copy"
        );
        settle(&mut state, rebound.task).await;
        settle_all(&mut state, held).await;
        assert!(
            state
                .domains
                .ui
                .state
                .collection_save
                .view
                .recent
                .is_empty()
        );
        assert!(std::fs::metadata(&path).is_err());
        assert_eq!(api.collection_add_attempts(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// D6: a restore that verified a new corpus revision is the same
    /// session. Save is told `Resumed` and never bound again, so the save
    /// whose reply was lost keeps its operation and resolves by reading.
    #[tokio::test]
    async fn a_restore_with_a_new_corpus_keeps_the_unresolved_save() {
        let (mut state, api, summary, media) = fixture().await;
        api.lose_next_collection_add_response();
        choose(&mut state, media, summary.identity.id).await;
        let read = ui(
            &mut state,
            CollectionSaveMessage::Activate(SaveActionKind::Submit),
        )
        .task;
        let mut held = Vec::new();
        for task in run_once(&mut state, read).await {
            held.extend(run_once(&mut state, task).await);
        }
        let reading = LayerState::Reading {
            kind: WriteKind::Save,
        };
        assert_eq!(layer(&state).state, reading);
        let epoch = state.connection.epoch();
        let mut snapshot = state.connection.accepted.clone().unwrap();
        snapshot.corpus_revision += 1;
        snapshot.verified_at = Utc::now();
        snapshot.expires_at = snapshot.verified_at + chrono::Duration::hours(1);
        drop(crate::connection::testing::reverify(
            &mut state,
            Ok(snapshot),
        ));
        assert_eq!(state.connection.epoch(), epoch, "the same session");
        let synced = sync_account(&mut state);
        assert_eq!(layer(&state).state, reading, "not bound again");
        settle(&mut state, synced.task).await;
        settle_all(&mut state, held).await;
        assert!(matches!(layer(&state).state, LayerState::Settled { .. }));
        assert_eq!(api.collection_add_attempts(), 1);
    }

    #[tokio::test]
    async fn s9_account_switch_mid_operation_drops_the_late_result() {
        let dir = std::env::temp_dir()
            .join(format!("ferrex-collection-save-{}", Uuid::new_v4()));
        let path = dir.join("pending.bin");
        let (mut state, api, summary, media) =
            fixture_with(Some(SaveStore::at(path.clone()))).await;
        choose(&mut state, media, summary.identity.id).await;
        let read = ui(
            &mut state,
            CollectionSaveMessage::Activate(SaveActionKind::Submit),
        )
        .task;
        let held = run_once(&mut state, read).await;
        assert_eq!(layer(&state).state, LayerState::Saving);
        state.server_url = "https://replacement-server.test".into();
        crate::connection::testing::bind(&mut state);
        let switched = sync_account(&mut state);
        assert!(
            state
                .domains
                .ui
                .state
                .collection_save
                .view
                .recent
                .is_empty()
        );
        assert!(!state.domains.ui.state.collection_save.visible);
        settle(&mut state, switched.task).await;
        // The held add still runs against the old server, and its receipt is
        // dropped inside the controller.
        settle_all(&mut state, held).await;
        assert!(
            state
                .domains
                .ui
                .state
                .collection_save
                .view
                .recent
                .is_empty()
        );
        assert!(state.domains.ui.state.collection_save.view.layer.is_none());
        assert_eq!(api.collection_add_attempts(), 1);
        assert!(
            std::fs::metadata(&path).is_err(),
            "the dropped write is not kept"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
