//! Explicit, single-title collection saves. A failed write is reconciled, never retried.
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use ferrex_core::{
    api::types::collections::*,
    domain::users::rbac::{permissions, roles},
};
use ferrex_model::{LibraryId, MediaID};
use ferrex_player_api::services::api::ApiService;
use ferrex_player_auth::AuthenticationFlow;
use iced::{
    Task,
    widget::{Id, operation::scroll_to, scrollable::AbsoluteOffset},
};
use uuid::Uuid;

use super::{
    collections,
    messages::UiMessage,
    scroll_manager::ScrollState,
    shell_ui::Scope,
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
    state::State,
};

pub const PAGE_SIZE: usize = 4;
const MAX_READ_PAGES: usize = 1024;
const STALE_ORIGIN: &str =
    "Close and reopen Save from this title before viewing the collection.";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CollectionSavePhase {
    #[default]
    Idle,
    Loading,
    Choosing,
    NewCollection,
    Creating,
    CreationUncertain,
    Saving,
    Reconciling,
    Outcome,
    Undoing,
    Error,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectionSaveOutcome {
    Added,
    AlreadyPresent,
    Unavailable,
    PresentAfterUncertain,
    AbsentAfterUncertain,
    Removed,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollectionSaveFocus {
    Destination(CollectionId),
    PreviousPage,
    NextPage,
    Submit,
    Retry,
    Undo,
    ViewCollection,
    Dismiss,
    ChangeDestination,
    NewCollection,
    NewCollectionName,
    CreateAndSave,
    CancelNewCollection,
    ContinueCreation,
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Account {
    user: Uuid,
    server: String,
    api_identity: usize,
    admin: bool,
    content_scope: Option<(Uuid, i64, i64)>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestIdentity {
    session: Uuid,
    request: Uuid,
    account: Account,
    media: MediaID,
    destination: Option<CollectionId>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteKind {
    Save,
    Undo,
}
#[derive(Debug, Clone)]
pub struct MembershipReadback {
    summary: CollectionSummary,
    present: bool,
}
#[derive(Debug, Clone)]
struct Receipt {
    collection: CollectionId,
    media: MediaID,
    version: CollectionVersion,
}
#[derive(Debug, Clone)]
struct CreationAttempt {
    body: CreateManualCollectionOnceRequest,
}
#[derive(Debug, Clone)]
pub(crate) struct OriginContext {
    account: Account,
    history: Vec<ViewState>,
    view: ViewState,
    scope: Scope,
    active_tab: TabId,
    current_library: Option<LibraryId>,
    poster: Option<PosterInstanceKey>,
    background: BackgroundShaderState,
    carousel_focus: CarouselFocus,
    home_active_carousel: Option<CarouselKey>,
    tenfoot_detail: TenFootDetailState,
    tenfoot_home: TenFootHomeState,
    scroll: Option<(Id, f32)>,
    library: super::shell_ui::return_point::LibraryPresentationReturn,
    // Restoration data never serves as membership/write authority.
    search: Option<crate::domains::search::SearchState>,
}
#[derive(Debug, Clone)]
pub struct CollectionSaveState {
    pub visible: bool,
    pub media_id: Option<MediaID>,
    pub title: String,
    pub destinations: Vec<CollectionSummary>,
    pub selected: Option<CollectionId>,
    pub phase: CollectionSavePhase,
    pub outcome: Option<CollectionSaveOutcome>,
    pub error: Option<String>,
    pub focus: Option<CollectionSaveFocus>,
    pub destination_page: usize,
    pub new_collection_name: String,
    /// Creation and membership are separate writes. Undo never deletes this collection.
    pub created_collection: Option<CollectionId>,
    creation_destination_changed: bool,
    creation_attempt: Option<CreationAttempt>,
    session: Uuid,
    account: Option<Account>,
    library_id: Option<LibraryId>,
    pending: Option<RequestIdentity>,
    receipt: Option<Receipt>,
    uncertain: Option<WriteKind>,
    origin: Option<OriginContext>,
    revisit_requests: HashMap<CollectionId, RequestIdentity>,
    unresolved: HashMap<(MediaID, CollectionId), WriteKind>,
}
impl Default for CollectionSaveState {
    fn default() -> Self {
        Self {
            visible: false,
            media_id: None,
            title: String::new(),
            destinations: vec![],
            selected: None,
            phase: CollectionSavePhase::Idle,
            outcome: None,
            error: None,
            focus: None,
            destination_page: 0,
            new_collection_name: String::new(),
            created_collection: None,
            creation_destination_changed: false,
            creation_attempt: None,
            session: Uuid::new_v4(),
            account: None,
            library_id: None,
            pending: None,
            receipt: None,
            uncertain: None,
            origin: None,
            revisit_requests: HashMap::new(),
            unresolved: HashMap::new(),
        }
    }
}
impl CollectionSaveState {
    pub fn is_busy(&self) -> bool {
        matches!(
            self.phase,
            CollectionSavePhase::Loading
                | CollectionSavePhase::Saving
                | CollectionSavePhase::Reconciling
                | CollectionSavePhase::Undoing
                | CollectionSavePhase::Creating
        )
    }
    pub fn can_new_collection(&self) -> bool {
        self.phase == CollectionSavePhase::Choosing
            && self.pending.is_none()
            && self.uncertain.is_none()
            && self.account.is_some()
            && self.library_id.is_some()
    }
    pub fn can_create_and_save(&self) -> bool {
        self.phase == CollectionSavePhase::NewCollection
            && self.pending.is_none()
            && self.creation_attempt.is_none()
            && new_collection_name_error(&self.new_collection_name).is_none()
    }
    pub fn can_continue_creation(&self) -> bool {
        self.phase == CollectionSavePhase::CreationUncertain
            && self.pending.is_none()
            && self.creation_attempt.is_some()
    }
    pub fn can_save(&self) -> bool {
        self.destinations.iter().any(|summary| {
            Some(summary.identity.id) == self.selected
                && self.account.as_ref().zip(self.media_id).is_some_and(
                    |(account, media)| {
                        eligible(summary, account, media, self.library_id)
                    },
                )
        }) && !self.creation_destination_changed
            && self.pending.is_none()
            && self.uncertain.is_none()
            && (self.phase == CollectionSavePhase::Choosing
                || (self.phase == CollectionSavePhase::Outcome
                    && matches!(
                        self.outcome,
                        Some(
                            CollectionSaveOutcome::AbsentAfterUncertain
                                | CollectionSaveOutcome::Removed
                        )
                    )))
    }
    pub fn can_undo(&self) -> bool {
        self.pending.is_none()
            && self.outcome == Some(CollectionSaveOutcome::Added)
            && self.receipt.as_ref().is_some_and(|r| {
                Some(r.collection) == self.selected
                    && Some(r.media) == self.media_id
            })
    }
    pub fn can_view_collection(&self) -> bool {
        self.pending.is_none()
            && self.selected.is_some()
            && self.outcome.is_some()
    }
    pub fn can_change_destination(&self) -> bool {
        self.pending.is_none()
            && (self.phase == CollectionSavePhase::Outcome
                || (self.phase == CollectionSavePhase::Error
                    && self.uncertain.is_some()))
    }
    pub fn destination_needs_check(&self, id: CollectionId) -> bool {
        self.media_id
            .is_some_and(|media| self.unresolved.contains_key(&(media, id)))
    }
    pub fn can_retry(&self) -> bool {
        self.phase == CollectionSavePhase::Error
            && self.pending.is_none()
            && (self.uncertain.is_some() || self.library_id.is_some())
    }
    pub fn can_check_membership(&self) -> bool {
        self.uncertain.is_some()
    }
    pub fn selected_title(&self) -> Option<&str> {
        self.destinations
            .iter()
            .find(|s| Some(s.identity.id) == self.selected)
            .map(|s| s.title.as_str())
    }
    pub fn visible_destinations(&self) -> &[CollectionSummary] {
        let start =
            (self.destination_page * PAGE_SIZE).min(self.destinations.len());
        &self.destinations
            [start..(start + PAGE_SIZE).min(self.destinations.len())]
    }
    pub fn can_previous_page(&self) -> bool {
        self.phase == CollectionSavePhase::Choosing && self.destination_page > 0
    }
    pub fn can_next_page(&self) -> bool {
        self.phase == CollectionSavePhase::Choosing
            && (self.destination_page + 1) * PAGE_SIZE < self.destinations.len()
    }
    pub fn is_focused(&self, target: &CollectionSaveFocus) -> bool {
        self.focus.as_ref() == Some(target)
    }
    pub fn focus_targets(&self) -> Vec<CollectionSaveFocus> {
        use CollectionSaveFocus as F;
        if self.is_busy() {
            return vec![F::Dismiss];
        }
        let mut targets = Vec::new();
        if self.phase == CollectionSavePhase::Choosing
            && self.uncertain.is_none()
        {
            targets.extend(
                self.visible_destinations()
                    .iter()
                    .map(|s| F::Destination(s.identity.id)),
            );
            if self.can_previous_page() {
                targets.push(F::PreviousPage);
            }
            if self.can_next_page() {
                targets.push(F::NextPage);
            }
        }
        if self.can_save() {
            targets.push(F::Submit);
        }
        if self.can_new_collection() {
            targets.push(F::NewCollection);
        }
        if self.phase == CollectionSavePhase::NewCollection {
            targets.push(F::NewCollectionName);
            if self.can_create_and_save() {
                targets.push(F::CreateAndSave);
            }
            targets.push(F::CancelNewCollection);
        }
        if self.can_continue_creation() {
            targets.push(F::ContinueCreation);
        }
        if self.can_retry() {
            targets.push(F::Retry);
        }
        if self.can_undo() {
            targets.push(F::Undo);
        }
        if self.can_view_collection() {
            targets.push(F::ViewCollection);
        }
        if self.can_change_destination() {
            targets.push(F::ChangeDestination);
        }
        targets.push(F::Dismiss);
        targets
    }
    fn settle_focus(&mut self) {
        let targets = self.focus_targets();
        if !self.focus.as_ref().is_some_and(|f| targets.contains(f)) {
            self.focus = Some(CollectionSaveFocus::Dismiss);
        }
    }
    fn request(
        &mut self,
        destination: Option<CollectionId>,
    ) -> Option<RequestIdentity> {
        let request = RequestIdentity {
            session: self.session,
            request: Uuid::new_v4(),
            account: self.account.clone()?,
            media: self.media_id?,
            destination,
        };
        self.pending = Some(request.clone());
        Some(request)
    }
    fn accepts(&self, request: &RequestIdentity) -> bool {
        self.session == request.session
            && self.account.as_ref() == Some(&request.account)
            && self.media_id == Some(request.media)
            && self.pending.as_ref() == Some(request)
            && (request.destination.is_none()
                || request.destination == self.selected)
    }
    fn summary_mut(
        &mut self,
        id: CollectionId,
    ) -> Option<&mut CollectionSummary> {
        self.destinations.iter_mut().find(|s| s.identity.id == id)
    }
}

#[derive(Debug, Clone)]
pub enum CollectionSaveMessage {
    Open(MediaID),
    OpenFromPoster(MediaID, PosterInstanceKey),
    OpenFromSearch(MediaID),
    OpenSelectedSearch,
    Dismiss,
    Choose(CollectionId),
    Submit,
    Retry,
    Undo,
    ViewCollection,
    ChangeDestination,
    NewCollection,
    NewCollectionNameChanged(String),
    FocusNewCollectionName,
    CreateAndSave,
    CancelNewCollection,
    ContinueCreation,
    MoveFocus {
        backward: bool,
    },
    ActivateFocused,
    PreviousPage,
    NextPage,
    DestinationsLoaded {
        request: RequestIdentity,
        result: Result<Vec<CollectionSummary>, String>,
    },
    Created {
        request: RequestIdentity,
        result: Result<CreateManualCollectionOnceResponse, String>,
    },
    Saved {
        request: RequestIdentity,
        expected_revision: u64,
        result: Result<ManualAddCollectionItemsResponse, String>,
    },
    Undone {
        request: RequestIdentity,
        expected_revision: u64,
        result: Result<ManualRemoveCollectionItemsResponse, String>,
    },
    RevisitLoaded {
        request: RequestIdentity,
        result: Result<
            (CollectionDetail, collections::CollectionItemsPayload),
            String,
        >,
    },
    Reconciled {
        request: RequestIdentity,
        kind: WriteKind,
        result: Result<MembershipReadback, String>,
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

/// Native arrows and normalized controller input share the same admitted
/// modal actions. The existing reducer owns focus targets and operation gates.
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
        api_identity: Arc::as_ptr(&state.api_service) as *const () as usize,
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
/// Called before every UI update; logout also resets synchronously in the auth coordinator.
pub fn sync_account(state: &mut State) {
    let current = account(state);
    if state
        .domains
        .ui
        .state
        .collection_save
        .account
        .as_ref()
        .is_some_and(|old| Some(old) != current.as_ref())
    {
        state.domains.ui.state.collection_save = CollectionSaveState::default();
    }
}
fn eligible(
    summary: &CollectionSummary,
    account: &Account,
    media: MediaID,
    library: Option<LibraryId>,
) -> bool {
    collections::is_manual_collection(summary)
        && (account.admin
            || (summary.owner.owner_type == CollectionOwnerType::User
                && summary.owner.user_id == Some(account.user)))
        && summary.media_scope.allows_media(&media)
        && match summary.media_scope {
            CollectionMediaScope::Library { library_id, .. } => {
                library == Some(library_id)
            }
            _ => true,
        }
}
fn metadata(
    state: &State,
    media: MediaID,
) -> Result<(String, LibraryId), String> {
    if state.interface_mode.is_tenfoot()
        && let ViewState::CollectionDetail { collection_id } =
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
async fn load_destinations(
    api: Arc<dyn ApiService>,
) -> Result<Vec<CollectionSummary>, String> {
    let mut summaries = vec![];
    let mut cursor = None;
    let mut cursors = HashSet::new();
    let mut ids = HashSet::new();
    for _ in 0..MAX_READ_PAGES {
        let page = api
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
            .map_err(|e| e.to_string())?;
        for summary in page.collections {
            if !ids.insert(summary.identity.id) {
                return Err("Collection list changed while loading. Reload destinations.".into());
            }
            summaries.push(summary);
        }
        cursor = page.page.next_cursor;
        let Some(next) = &cursor else {
            return Ok(summaries);
        };
        if !cursors.insert(next.clone()) {
            return Err(
                "Collection pagination repeated a cursor. Reload destinations."
                    .into(),
            );
        }
    }
    Err("Collection list exceeded the read limit. Reload destinations.".into())
}
fn start_destinations(state: &mut State) -> DomainUpdateResult {
    let s = &mut state.domains.ui.state.collection_save;
    s.phase = CollectionSavePhase::Loading;
    s.error = None;
    s.focus = Some(CollectionSaveFocus::Dismiss);
    let Some(request) = s.request(None) else {
        return none();
    };
    DomainUpdateResult::task(Task::perform(
        load_destinations(state.api_service.clone()),
        move |result| {
            task_message(CollectionSaveMessage::DestinationsLoaded {
                request: request.clone(),
                result,
            })
        },
    ))
}
async fn read_membership(
    api: Arc<dyn ApiService>,
    collection: CollectionId,
    media: MediaID,
) -> Result<MembershipReadback, String> {
    let detail_request = || GetCollectionDetailRequest {
        include_rule: false,
        include_items_preview: false,
        include_shelf_placements: false,
    };
    let before = api
        .get_collection_detail_for_edit(collection, detail_request())
        .await
        .map_err(|e| e.to_string())?
        .collection
        .summary;
    if before.identity.id != collection
        || before.version.contract_version != COLLECTION_CONTRACT_VERSION
    {
        return Err("Membership check returned a different collection.".into());
    }
    let key = CollectionMemberKey::for_media(&media);
    let mut present = false;
    let mut cursor = None;
    let mut cursors = HashSet::new();
    for _ in 0..MAX_READ_PAGES {
        let page = api
            .list_collection_items_for_edit(
                collection,
                ListCollectionItemsRequest {
                    page: CollectionPagination {
                        cursor: cursor.clone(),
                        limit: DEFAULT_COLLECTION_PAGE_LIMIT,
                    },
                    availability: None,
                },
            )
            .await
            .map_err(|e| e.to_string())?;
        if page.collection_id != collection || page.version != before.version {
            return Err(
                "Collection changed during membership check. Check again."
                    .into(),
            );
        }
        present |= page.items.iter().any(|item| item.item_key == key);
        cursor = page.page.next_cursor;
        if let Some(next) = &cursor {
            if !cursors.insert(next.clone()) {
                return Err(
                    "Membership pagination repeated a cursor. Check again."
                        .into(),
                );
            }
        } else {
            let after = api
                .get_collection_detail_for_edit(collection, detail_request())
                .await
                .map_err(|e| e.to_string())?
                .collection
                .summary;
            if after.identity.id != collection
                || after.version != before.version
            {
                return Err(
                    "Collection changed during membership check. Check again."
                        .into(),
                );
            }
            return Ok(MembershipReadback {
                summary: after,
                present,
            });
        }
    }
    Err("Membership check exceeded the read limit. Check again.".into())
}
fn start_reconcile(state: &mut State, kind: WriteKind) -> DomainUpdateResult {
    let s = &mut state.domains.ui.state.collection_save;
    let Some(id) = s.selected else {
        return none();
    };
    s.receipt = None;
    s.unresolved.insert((s.media_id.unwrap(), id), kind);
    s.uncertain = Some(kind);
    s.phase = CollectionSavePhase::Reconciling;
    s.focus = Some(CollectionSaveFocus::Dismiss);
    let Some(request) = s.request(Some(id)) else {
        return none();
    };
    DomainUpdateResult::task(Task::perform(
        read_membership(state.api_service.clone(), id, request.media),
        move |result| {
            task_message(CollectionSaveMessage::Reconciled {
                request: request.clone(),
                kind,
                result,
            })
        },
    ))
}

pub fn update(
    state: &mut State,
    message: CollectionSaveMessage,
) -> DomainUpdateResult {
    sync_account(state);
    use CollectionSaveMessage as M;
    match message {
        M::Open(media) => open(state, media, None),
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
        M::Dismiss => {
            if !state.domains.ui.state.collection_save.visible {
                return none();
            }
            state.domains.ui.state.collection_save.visible = false;
            let origin = state.domains.ui.state.collection_save.origin.clone();
            if let Some(origin) = origin.filter(|o| o.is_current(state)) {
                return DomainUpdateResult::task(restore_origin(
                    state, &origin,
                ));
            }
            // A late dismissal must never navigate from a different caller.
            none()
        }
        M::ChangeDestination => {
            let s = &mut state.domains.ui.state.collection_save;
            if !s.visible || !s.can_change_destination() {
                return none();
            }
            s.receipt = None;
            s.outcome = None;
            s.uncertain = None;
            s.selected = None;
            s.error = None;
            s.created_collection = None;
            s.creation_destination_changed = false;
            s.creation_attempt = None;
            start_destinations(state)
        }
        M::NewCollection => {
            let s = &mut state.domains.ui.state.collection_save;
            if !s.visible || !s.can_new_collection() {
                return none();
            }
            s.phase = CollectionSavePhase::NewCollection;
            s.new_collection_name =
                if new_collection_name_error(&s.title).is_none() {
                    s.title.clone()
                } else {
                    "Saved titles".into()
                };
            s.error = None;
            s.focus = Some(CollectionSaveFocus::CreateAndSave);
            none()
        }
        M::NewCollectionNameChanged(value) => {
            let s = &mut state.domains.ui.state.collection_save;
            if s.visible && s.phase == CollectionSavePhase::NewCollection {
                s.new_collection_name = value;
                s.focus = Some(CollectionSaveFocus::NewCollectionName);
                s.error = new_collection_name_error(&s.new_collection_name)
                    .map(str::to_owned);
            }
            none()
        }
        M::FocusNewCollectionName => {
            let s = &mut state.domains.ui.state.collection_save;
            if s.visible && s.phase == CollectionSavePhase::NewCollection {
                s.focus = Some(CollectionSaveFocus::NewCollectionName);
            }
            none()
        }
        M::CancelNewCollection => {
            let s = &mut state.domains.ui.state.collection_save;
            if !s.visible || s.phase != CollectionSavePhase::NewCollection {
                return none();
            }
            s.phase = CollectionSavePhase::Choosing;
            s.error = None;
            s.focus = Some(CollectionSaveFocus::NewCollection);
            none()
        }
        M::CreateAndSave => {
            let s = &mut state.domains.ui.state.collection_save;
            if !s.visible || !s.can_create_and_save() {
                return none();
            }
            s.creation_attempt = Some(CreationAttempt {
                body: CreateManualCollectionOnceRequest {
                    request_id: Uuid::new_v4(),
                    collection: new_collection_request(
                        s.new_collection_name.trim().to_owned(),
                        s.account.as_ref().unwrap().user,
                    ),
                },
            });
            start_creation(state)
        }
        M::ContinueCreation => {
            let s = &state.domains.ui.state.collection_save;
            if !s.visible || !s.can_continue_creation() {
                return none();
            }
            start_creation(state)
        }
        M::Choose(id) => {
            let s = &mut state.domains.ui.state.collection_save;
            if !s.visible
                || s.phase != CollectionSavePhase::Choosing
                || s.uncertain.is_some()
                || !s.visible_destinations().iter().any(|d| d.identity.id == id)
            {
                return none();
            }
            s.selected = Some(id);
            s.phase = CollectionSavePhase::Choosing;
            s.outcome = None;
            s.error = None;
            s.receipt = None;
            s.focus = Some(CollectionSaveFocus::Destination(id));
            if let Some(kind) =
                s.unresolved.get(&(s.media_id.unwrap(), id)).copied()
            {
                start_reconcile(state, kind)
            } else {
                none()
            }
        }
        M::PreviousPage | M::NextPage => {
            let s = &mut state.domains.ui.state.collection_save;
            if !s.visible || s.uncertain.is_some() {
                return none();
            }
            if matches!(message, M::PreviousPage) && s.can_previous_page() {
                s.destination_page -= 1;
            } else if matches!(message, M::NextPage) && s.can_next_page() {
                s.destination_page += 1;
            }
            s.focus = s
                .visible_destinations()
                .first()
                .map(|d| CollectionSaveFocus::Destination(d.identity.id));
            s.settle_focus();
            none()
        }
        M::MoveFocus { backward } => {
            let s = &mut state.domains.ui.state.collection_save;
            if !s.visible {
                return none();
            }
            let targets = s.focus_targets();
            let len = targets.len();
            let index = s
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
            s.focus = Some(targets[index].clone());
            none()
        }
        M::ActivateFocused => {
            let s = &state.domains.ui.state.collection_save;
            if !s.visible {
                return none();
            }
            let Some(focus) =
                s.focus.clone().filter(|f| s.focus_targets().contains(f))
            else {
                return none();
            };
            let msg = match focus {
                CollectionSaveFocus::Destination(id) => M::Choose(id),
                CollectionSaveFocus::PreviousPage => M::PreviousPage,
                CollectionSaveFocus::NextPage => M::NextPage,
                CollectionSaveFocus::Submit => M::Submit,
                CollectionSaveFocus::Retry => M::Retry,
                CollectionSaveFocus::Undo => M::Undo,
                CollectionSaveFocus::ViewCollection => M::ViewCollection,
                CollectionSaveFocus::Dismiss => M::Dismiss,
                CollectionSaveFocus::ChangeDestination => M::ChangeDestination,
                CollectionSaveFocus::NewCollection => M::NewCollection,
                CollectionSaveFocus::NewCollectionName => M::CreateAndSave,
                CollectionSaveFocus::CreateAndSave => M::CreateAndSave,
                CollectionSaveFocus::CancelNewCollection => {
                    M::CancelNewCollection
                }
                CollectionSaveFocus::ContinueCreation => M::ContinueCreation,
            };
            update(state, msg)
        }
        M::Retry => {
            let s = &state.domains.ui.state.collection_save;
            if !s.visible || !s.can_retry() {
                return none();
            }
            if let Some(kind) = s.uncertain {
                start_reconcile(state, kind)
            } else if s.library_id.is_some() {
                start_destinations(state)
            } else {
                none()
            }
        }
        M::DestinationsLoaded { request, result } => {
            let s = &mut state.domains.ui.state.collection_save;
            if !s.accepts(&request) {
                return none();
            }
            s.pending = None;
            match result {
                Ok(list) => {
                    s.destinations = list
                        .into_iter()
                        .filter(|summary| {
                            eligible(
                                summary,
                                &request.account,
                                request.media,
                                s.library_id,
                            )
                        })
                        .collect();
                    s.destinations.sort_by(|a, b| {
                        a.title
                            .to_lowercase()
                            .cmp(&b.title.to_lowercase())
                            .then_with(|| {
                                a.identity
                                    .id
                                    .to_string()
                                    .cmp(&b.identity.id.to_string())
                            })
                    });
                    s.selected = None;
                    s.destination_page = 0;
                    s.phase = CollectionSavePhase::Choosing;
                    s.focus = s
                        .visible_destinations()
                        .first()
                        .map(|d| {
                            CollectionSaveFocus::Destination(d.identity.id)
                        })
                        .or(Some(CollectionSaveFocus::NewCollection));
                }
                Err(error) => {
                    s.phase = CollectionSavePhase::Error;
                    s.error = Some(error);
                }
            }
            s.settle_focus();
            none()
        }
        M::Submit => start_save(state, true),
        M::Created { request, result } => {
            let s = &mut state.domains.ui.state.collection_save;
            if !s.accepts(&request) || s.phase != CollectionSavePhase::Creating
            {
                return none();
            }
            s.pending = None;
            let expected = &s.creation_attempt.as_ref().unwrap().body;
            let valid = result.and_then(|response| {
                let summary = response.collection.summary;
                if response.request_id != expected.request_id
                    || summary.identity.id.to_uuid().is_nil()
                    || summary.version.contract_version != COLLECTION_CONTRACT_VERSION
                    || summary.owner.owner_type != CollectionOwnerType::User
                    || summary.owner.user_id != Some(request.account.user)
                {
                    return Err("The creation response did not identify this account's requested collection.".into());
                }
                Ok(summary)
            });
            match valid {
                Ok(summary) => {
                    s.creation_destination_changed = summary.visibility
                        != CollectionVisibility::Private
                        || summary.scope != CollectionScope::User;
                    let writable = !s.creation_destination_changed
                        && eligible(
                            &summary,
                            &request.account,
                            request.media,
                            s.library_id,
                        );
                    let id = summary.identity.id;
                    s.selected = Some(id);
                    s.created_collection = Some(id);
                    s.destinations.retain(|d| d.identity.id != id);
                    s.destinations.push(summary);
                    s.error = None;
                    s.outcome = None;
                    s.phase = CollectionSavePhase::Choosing;
                    if writable {
                        // The explicit create-and-save action remains authorized if
                        // its panel was closed. Account/request identity was checked above.
                        start_save(state, false)
                    } else {
                        s.error = Some("Collection creation was confirmed, but it is no longer writable for this title. Nothing was saved by this action.".into());
                        // A replay may return an existing, since-modified collection.
                        // Its membership cannot be inferred from creation alone.
                        start_reconcile(state, WriteKind::Save)
                    }
                }
                Err(error) => {
                    s.phase = CollectionSavePhase::CreationUncertain;
                    s.error =
                        Some(format!("Creation is not confirmed: {error}"));
                    s.focus = Some(CollectionSaveFocus::ContinueCreation);
                    none()
                }
            }
        }
        M::Saved {
            request,
            expected_revision,
            result,
        } => {
            let s = &mut state.domains.ui.state.collection_save;
            if !s.accepts(&request) {
                return none();
            }
            s.pending = None;
            let valid = result.and_then(|response| {
                validate_add(&request, expected_revision, response)
            });
            match valid {
                Ok((outcome, version)) => {
                    s.outcome = Some(outcome);
                    s.phase = CollectionSavePhase::Outcome;
                    s.error = None;
                    if let Some(summary) =
                        s.summary_mut(request.destination.unwrap())
                    {
                        summary.version = version.clone();
                    }
                    if outcome == CollectionSaveOutcome::Added {
                        s.receipt = Some(Receipt {
                            collection: request.destination.unwrap(),
                            media: request.media,
                            version,
                        });
                    }
                    s.focus = Some(CollectionSaveFocus::Dismiss);
                    none()
                }
                Err(error) => {
                    s.error = Some(format!(
                        "Save response was not confirmed: {error}"
                    ));
                    start_reconcile(state, WriteKind::Save)
                }
            }
        }
        M::Undo => {
            let s = &mut state.domains.ui.state.collection_save;
            if !s.visible || !s.can_undo() {
                return none();
            }
            let receipt = s.receipt.take().unwrap();
            let expected_revision = receipt.version.revision;
            let body = ManualRemoveCollectionItemsRequest {
                item_keys: vec![CollectionMemberKey::for_media(&receipt.media)],
                expected_revision: Some(expected_revision),
            };
            s.phase = CollectionSavePhase::Undoing;
            s.error = None;
            s.focus = Some(CollectionSaveFocus::Dismiss);
            let request = s.request(Some(receipt.collection)).unwrap();
            let api = state.api_service.clone();
            DomainUpdateResult::task(Task::perform(
                async move {
                    api.manual_remove_collection_items(receipt.collection, body)
                        .await
                        .map_err(|e| e.to_string())
                },
                move |result| {
                    task_message(M::Undone {
                        request: request.clone(),
                        expected_revision,
                        result,
                    })
                },
            ))
        }
        M::Undone {
            request,
            expected_revision,
            result,
        } => {
            let s = &mut state.domains.ui.state.collection_save;
            if !s.accepts(&request) {
                return none();
            }
            s.pending = None;
            let key = CollectionMemberKey::for_media(&request.media);
            match result {
                Ok(response)
                    if Some(response.collection_id) == request.destination
                        && response.removed_item_keys == vec![key.clone()]
                        && response.missing_item_keys.is_empty()
                        && Some(response.version.revision)
                            == expected_revision.checked_add(1)
                        && response.version.contract_version
                            == COLLECTION_CONTRACT_VERSION =>
                {
                    if let Some(summary) = s.summary_mut(response.collection_id)
                    {
                        summary.version = response.version;
                    }
                    s.phase = CollectionSavePhase::Outcome;
                    s.outcome = Some(CollectionSaveOutcome::Removed);
                    s.focus = Some(CollectionSaveFocus::Dismiss);
                    none()
                }
                _ => {
                    s.error = Some("Undo response was not confirmed. Checking current membership.".into());
                    start_reconcile(state, WriteKind::Undo)
                }
            }
        }
        M::Reconciled {
            request,
            kind,
            result,
        } => {
            let s = &mut state.domains.ui.state.collection_save;
            if !s.accepts(&request) || s.uncertain != Some(kind) {
                return none();
            }
            s.pending = None;
            s.receipt = None;
            match result {
                Ok(readback) => {
                    s.unresolved
                        .remove(&(request.media, request.destination.unwrap()));
                    let writable = eligible(
                        &readback.summary,
                        &request.account,
                        request.media,
                        s.library_id,
                    );
                    if let Some(summary) =
                        s.summary_mut(readback.summary.identity.id)
                    {
                        *summary = readback.summary;
                    }
                    s.phase = CollectionSavePhase::Outcome;
                    s.uncertain = None;
                    s.outcome = Some(if readback.present {
                        CollectionSaveOutcome::PresentAfterUncertain
                    } else if kind == WriteKind::Undo {
                        CollectionSaveOutcome::Removed
                    } else {
                        CollectionSaveOutcome::AbsentAfterUncertain
                    });
                    s.error = if s.creation_destination_changed {
                        Some("This collection's privacy or scope changed after creation. The title was not saved automatically. View it or choose a collection again.".into())
                    } else {
                        (!writable).then(|| "This collection is no longer writable for this title.".into())
                    };
                }
                Err(error) => {
                    s.phase = CollectionSavePhase::Error;
                    s.error =
                        Some(format!("Membership is still uncertain: {error}"));
                }
            }
            s.focus = Some(CollectionSaveFocus::Dismiss);
            none()
        }
        M::ViewCollection => view_collection(state),
        M::RevisitLoaded { request, result } => {
            let Some(id) = request.destination else {
                return none();
            };
            let s = &mut state.domains.ui.state.collection_save;
            if s.account.as_ref() != Some(&request.account)
                || s.revisit_requests.get(&id) != Some(&request)
            {
                return none();
            }
            s.revisit_requests.remove(&id);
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
    }
}
fn validate_add(
    request: &RequestIdentity,
    revision: u64,
    response: ManualAddCollectionItemsResponse,
) -> Result<(CollectionSaveOutcome, CollectionVersion), String> {
    if Some(response.collection_id) != request.destination
        || response.results.len() != 1
        || response.results[0].item_key
            != CollectionMemberKey::for_media(&request.media)
        || response.version.contract_version != COLLECTION_CONTRACT_VERSION
    {
        return Err("Mismatched collection save receipt.".into());
    }
    let outcome = match response.results[0].status {
        CollectionManualAddStatus::Added => CollectionSaveOutcome::Added,
        CollectionManualAddStatus::AlreadyPresent => {
            CollectionSaveOutcome::AlreadyPresent
        }
        CollectionManualAddStatus::Unavailable => {
            CollectionSaveOutcome::Unavailable
        }
        CollectionManualAddStatus::DuplicateSkipped => {
            CollectionSaveOutcome::AlreadyPresent
        }
    };
    let expected = if outcome == CollectionSaveOutcome::Added {
        revision.checked_add(1)
    } else {
        Some(revision)
    };
    if expected != Some(response.version.revision) {
        return Err("Unexpected collection revision in save receipt.".into());
    }
    Ok((outcome, response.version))
}

fn media_uuid(media: MediaID) -> Uuid {
    match media {
        MediaID::Movie(id) => id.0,
        MediaID::Series(id) => id.0,
        MediaID::Season(id) => id.0,
        MediaID::Episode(id) => id.0,
    }
}

fn same_route(a: &ViewState, b: &ViewState) -> bool {
    match (a, b) {
        (ViewState::Search(a), ViewState::Search(b)) => a == b,
        (
            ViewState::MovieDetail { movie_id: a, .. },
            ViewState::MovieDetail { movie_id: b, .. },
        ) => a == b,
        (
            ViewState::SeriesDetail { series_id: a, .. },
            ViewState::SeriesDetail { series_id: b, .. },
        ) => a == b,
        (
            ViewState::SeasonDetail {
                series_id: a,
                season_id: x,
                ..
            },
            ViewState::SeasonDetail {
                series_id: b,
                season_id: y,
                ..
            },
        ) => a == b && x == y,
        (
            ViewState::EpisodeDetail { episode_id: a, .. },
            ViewState::EpisodeDetail { episode_id: b, .. },
        ) => a == b,
        (
            ViewState::CollectionDetail { collection_id: a },
            ViewState::CollectionDetail { collection_id: b },
        ) => a == b,
        (
            ViewState::LoadingVideo { url: a },
            ViewState::LoadingVideo { url: b },
        ) => a == b,
        (
            ViewState::VideoError { message: a },
            ViewState::VideoError { message: b },
        ) => a == b,
        _ => std::mem::discriminant(a) == std::mem::discriminant(b),
    }
}

impl OriginContext {
    pub(crate) fn is_collections_directory(&self) -> bool {
        matches!(self.view, ViewState::Library)
            && self.scope == Scope::Collections
            && self.active_tab == TabId::Collections
    }

    pub(crate) fn is_parent_of_current(&self, state: &State) -> bool {
        let ui = &state.domains.ui.state;
        account(state).as_ref() == Some(&self.account)
            && ui.scope == self.scope
            && ui.current_library_id == self.current_library
            && state.tab_manager.active_tab_id() == self.active_tab
            && ui.navigation_history.len() == self.history.len() + 1
            && self
                .history_matches(&ui.navigation_history[..self.history.len()])
            && ui
                .navigation_history
                .last()
                .is_some_and(|view| same_route(view, &self.view))
    }

    pub(crate) fn is_collection_child(&self, state: &State) -> bool {
        let ui = &state.domains.ui.state;
        ui.scope == Scope::Collections
            && ui.current_library_id.is_none()
            && state.tab_manager.active_tab_id() == TabId::Collections
            && ui.navigation_history.len() == self.history.len() + 1
            && self
                .history_matches(&ui.navigation_history[..self.history.len()])
            && ui
                .navigation_history
                .last()
                .is_some_and(|view| same_route(view, &self.view))
    }

    pub(crate) fn return_to_origin(
        &self,
        state: &mut State,
    ) -> Task<DomainMessage> {
        state.domains.ui.state.navigation_history = self.history.clone();
        state.domains.ui.state.view = self.view.clone();
        state.domains.ui.state.scope = self.scope;
        restore_origin(state, self)
    }

    fn history_matches(&self, history: &[ViewState]) -> bool {
        history.len() == self.history.len()
            && history
                .iter()
                .zip(&self.history)
                .all(|(a, b)| same_route(a, b))
    }

    fn is_current(&self, state: &State) -> bool {
        let ui = &state.domains.ui.state;
        account(state).as_ref() == Some(&self.account)
            && same_route(&ui.view, &self.view)
            && ui.scope == self.scope
            && state.tab_manager.active_tab_id() == self.active_tab
            && ui.current_library_id == self.current_library
            && self.history_matches(&ui.navigation_history)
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
    let account = account(state)?;
    let ui = &state.domains.ui.state;
    let library =
        super::shell_ui::return_point::LibraryPresentationReturn::capture(
            state,
        );
    let scroll = library.viewport().or_else(|| match &ui.view {
        ViewState::MovieDetail { .. } | ViewState::SeriesDetail { .. } => {
            if super::views::tenfoot::detail::is_tenfoot_detail_route(state) {
                Some((
                    ui.tenfoot_detail.scrollable_id.clone(),
                    ui.tenfoot_detail.scroll_y,
                ))
            } else {
                Some((
                    super::views::detail::desktop_detail_scrollable_id(),
                    ui.background_shader_state.scroll_offset,
                ))
            }
        }
        ViewState::Library => {
            if state.interface_mode.is_tenfoot() && ui.scope == Scope::Home {
                Some((
                    ui.tenfoot_home.scrollable_id.clone(),
                    ui.tenfoot_home.scroll_y,
                ))
            } else if let Some(TabState::Home(home)) = state
                .tab_manager
                .get_tab(TabId::Home)
                .filter(|_| ui.scope == Scope::Home)
            {
                Some((home.focus.scrollable_id.clone(), home.focus.scroll_y))
            } else if ui.scope == Scope::Collections {
                match state.tab_manager.get_tab(TabId::Collections) {
                    Some(TabState::Collections(tab)) => Some((
                        tab.scrollable_id.clone(),
                        ui.scroll_manager
                            .get_tab_scroll(&TabId::Collections)
                            .map_or(0.0, |scroll| scroll.position),
                    )),
                    _ => None,
                }
            } else {
                state
                    .tab_manager
                    .active_tab()
                    .grid_state()
                    .map(|g| (g.scrollable_id.clone(), g.scroll_position))
            }
        }
        _ => None,
    });
    Some(OriginContext {
        account,
        history: ui.navigation_history.clone(),
        view: ui.view.clone(),
        scope: ui.scope,
        active_tab: state.tab_manager.active_tab_id(),
        current_library: ui.current_library_id,
        poster,
        background: ui.background_shader_state.clone(),
        carousel_focus: ui.carousel_focus.clone(),
        home_active_carousel: match state.tab_manager.get_tab(TabId::Home) {
            Some(TabState::Home(home)) => home.focus.active_carousel.clone(),
            _ => None,
        },
        tenfoot_detail: ui.tenfoot_detail.clone(),
        tenfoot_home: ui.tenfoot_home.clone(),
        scroll,
        library,
        search: state
            .domains
            .search
            .state
            .presentation
            .is_open()
            .then(|| state.domains.search.state.clone()),
    })
}

pub(crate) fn restore_origin(
    state: &mut State,
    origin: &OriginContext,
) -> Task<DomainMessage> {
    // Restore offsets/focus only. Keep current catalog, filters, layout and item counts.
    if !state.tab_manager.set_active_tab(origin.active_tab) {
        return Task::none();
    }
    stop_browse_motion(state);
    let ui = &mut state.domains.ui.state;
    ui.current_library_id = origin.current_library;
    ui.background_shader_state = origin.background.clone();
    ui.carousel_focus = origin.carousel_focus.clone();
    let detail_height = ui.tenfoot_detail.viewport_height;
    let home_height = ui.tenfoot_home.viewport_height;
    ui.tenfoot_detail = origin.tenfoot_detail.clone();
    ui.tenfoot_detail.viewport_height = detail_height;
    ui.tenfoot_home = origin.tenfoot_home.clone();
    ui.tenfoot_home.viewport_height = home_height;
    let mut scroll = origin.scroll.clone();
    if matches!(origin.view, ViewState::Library)
        && origin.library.viewport().is_none()
    {
        match state.tab_manager.get_tab_mut(origin.active_tab) {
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
                    ui.scroll_manager
                        .save_tab_scroll(&origin.active_tab, snapshot);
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
            scroll_to(
                crate::domains::search::types::SEARCH_RESULTS_SCROLL_ID,
                AbsoluteOffset {
                    x: 0.0,
                    y: search.window_scroll_offset,
                },
            ),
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
    let Some(index) = search.results.iter().position(|r| {
        r.media_ref.as_ref().and_then(search_media_id) == Some(media)
    }) else {
        return none();
    };
    if !super::search_surface::prepare_result(state, index) {
        return none();
    }
    state.domains.search.state.selected_index = Some(index);
    state.domains.search.state.escape_pending = true;
    state.domains.search.state.save_focused = true;
    let mut result = open(state, media, None);
    if state.domains.ui.state.collection_save.visible {
        result.task =
            super::search_surface::suspend_for_child(state).chain(result.task);
    }
    result
}

/// Capture precedes the deliberate selected-reference read. Reopening an
/// unresolved Save keeps its existing session and original caller.
pub(crate) fn open_prepared(
    state: &mut State,
    media: MediaID,
    poster: PosterInstanceKey,
    origin: Option<OriginContext>,
) -> DomainUpdateResult {
    let session = state.domains.ui.state.collection_save.session;
    let result = open(state, media, Some(poster));
    if state.domains.ui.state.collection_save.session != session {
        state.domains.ui.state.collection_save.origin = origin;
    }
    result
}

fn open(
    state: &mut State,
    media: MediaID,
    poster: Option<PosterInstanceKey>,
) -> DomainUpdateResult {
    let Some(account) = account(state) else {
        return none();
    };
    stop_browse_motion(state);
    if state.domains.ui.state.collection_save.is_busy()
        || state.domains.ui.state.collection_save.phase
            == CollectionSavePhase::CreationUncertain
    {
        // A dismissed write may still commit. Reopen its exact title and caller.
        clear_pointer_state(state, poster.as_ref());
        state.domains.ui.state.collection_save.visible = true;
        return none();
    }
    let origin = capture_origin(state, poster.clone());
    clear_pointer_state(state, poster.as_ref());
    if state.domains.ui.state.collection_save.media_id == Some(media)
        && (state.domains.ui.state.collection_save.outcome.is_some()
            || state.domains.ui.state.collection_save.uncertain.is_some()
            || state.domains.ui.state.collection_save.phase
                == CollectionSavePhase::NewCollection)
    {
        // The receipt may survive, but its earlier navigation caller must not.
        state.domains.ui.state.collection_save.origin = origin;
        if state.domains.ui.state.collection_save.error.as_deref()
            == Some(STALE_ORIGIN)
        {
            state.domains.ui.state.collection_save.error = None;
        }
        state.domains.ui.state.collection_save.visible = true;
        return none();
    }
    let metadata = metadata(state, media);
    let s = &mut state.domains.ui.state.collection_save;
    let revisits = std::mem::take(&mut s.revisit_requests);
    let unresolved = std::mem::take(&mut s.unresolved);
    *s = CollectionSaveState {
        visible: true,
        media_id: Some(media),
        account: Some(account),
        origin,
        revisit_requests: revisits,
        unresolved,
        ..Default::default()
    };
    match metadata {
        Ok((title, library)) => {
            s.title = title;
            s.library_id = Some(library);
            start_destinations(state)
        }
        Err(error) => {
            s.title = "Selected title".into();
            s.phase = CollectionSavePhase::Error;
            s.error = Some(error);
            s.focus = Some(CollectionSaveFocus::Dismiss);
            none()
        }
    }
}

fn new_collection_name_error(name: &str) -> Option<&'static str> {
    if name.trim().is_empty() {
        Some("Enter a collection name.")
    } else if name.trim().len() > 512 {
        Some(
            "This name is too long. Shorten it before creating the collection.",
        )
    } else {
        None
    }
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

fn start_creation(state: &mut State) -> DomainUpdateResult {
    let s = &mut state.domains.ui.state.collection_save;
    let Some(attempt) = &s.creation_attempt else {
        return none();
    };
    let body = attempt.body.clone();
    s.phase = CollectionSavePhase::Creating;
    s.error = None;
    s.outcome = None;
    s.receipt = None;
    s.selected = None;
    s.focus = Some(CollectionSaveFocus::Dismiss);
    let request = s.request(None).unwrap();
    let api = state.api_service.clone();
    DomainUpdateResult::task(Task::perform(
        async move {
            api.create_manual_collection_once(body)
                .await
                .map_err(|e| e.to_string())
        },
        move |result| {
            task_message(CollectionSaveMessage::Created {
                request: request.clone(),
                result,
            })
        },
    ))
}

fn start_save(state: &mut State, require_visible: bool) -> DomainUpdateResult {
    let s = &mut state.domains.ui.state.collection_save;
    if (require_visible && !s.visible) || !s.can_save() {
        return none();
    }
    let id = s.selected.unwrap();
    let media = s.media_id.unwrap();
    let Some(summary) = s.destinations.iter().find(|d| {
        d.identity.id == id
            && eligible(d, s.account.as_ref().unwrap(), media, s.library_id)
    }) else {
        return none();
    };
    let expected_revision = summary.version.revision;
    let body = ManualAddCollectionItemsRequest {
        items: vec![CollectionManualAddItem {
            media_id: media,
            title_override: Some(s.title.clone()),
            position: None,
        }],
        duplicate_policy: Some(CollectionDuplicatePolicy::DeduplicateMedia),
        expected_revision: Some(expected_revision),
    };
    s.phase = CollectionSavePhase::Saving;
    s.error = None;
    s.outcome = None;
    s.receipt = None;
    s.focus = Some(CollectionSaveFocus::Dismiss);
    let request = s.request(Some(id)).unwrap();
    let api = state.api_service.clone();
    DomainUpdateResult::task(Task::perform(
        async move {
            api.manual_add_collection_items(id, body)
                .await
                .map_err(|e| e.to_string())
        },
        move |result| {
            task_message(CollectionSaveMessage::Saved {
                request: request.clone(),
                expected_revision,
                result,
            })
        },
    ))
}

fn view_collection(state: &mut State) -> DomainUpdateResult {
    let s = &state.domains.ui.state.collection_save;
    if !s.visible || !s.can_view_collection() {
        return none();
    }
    let id = s.selected.unwrap();
    let Some(origin) = s.origin.clone().filter(|o| o.is_current(state)) else {
        state.domains.ui.state.collection_save.error =
            Some(STALE_ORIGIN.into());
        return none();
    };
    state.domains.ui.state.collection_save.visible = false;
    let entry =
        super::shell_ui::return_point::open_saved_collection(state, id, origin);
    // Mark existing caches loading, but replace their unfenced effects for this entry path.
    drop(collections::start_collection_detail_load(state, id));
    drop(collections::start_collection_items_load(
        state, id, None, false,
    ));
    let s = &mut state.domains.ui.state.collection_save;
    let request = RequestIdentity {
        session: s.session,
        request: Uuid::new_v4(),
        account: s.account.clone().unwrap(),
        media: s.media_id.unwrap(),
        destination: Some(id),
    };
    s.revisit_requests.insert(id, request.clone());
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
/// Compatibility entry for existing callers; shell is the sole return owner.
pub fn return_from_collection(state: &mut State) -> Option<DomainUpdateResult> {
    sync_account(state);
    super::shell_ui::return_point::return_from_collection(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use ferrex_core::domain::users::{rbac::UserPermissions, user::User};
    use ferrex_model::MovieID;
    use ferrex_player_api::testing::TestApiService;
    use ferrex_player_auth::types::AuthenticationMode;

    async fn fixture()
    -> (State, Arc<TestApiService>, CollectionSummary, MediaID) {
        let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
        let mut summary = api
            .list_collections(ListCollectionsRequest::default())
            .await
            .unwrap()
            .collections
            .remove(0);
        let mut state = State::new("http://127.0.0.1:9".into());
        state.api_service = api.clone();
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
        state.domains.auth.state.user_permissions = Some(UserPermissions {
            user_id: user,
            ..Default::default()
        });
        summary.owner.owner_type = CollectionOwnerType::User;
        summary.owner.user_id = Some(user);
        summary.media_scope = CollectionMediaScope::All;
        let media = MediaID::Movie(MovieID(Uuid::new_v4()));
        state.domains.ui.state.collection_save = CollectionSaveState {
            visible: true,
            media_id: Some(media),
            title: "A canonical title".into(),
            destinations: vec![summary.clone()],
            selected: Some(summary.identity.id),
            phase: CollectionSavePhase::Choosing,
            account: account(&state),
            library_id: Some(LibraryId(Uuid::new_v4())),
            ..Default::default()
        };
        (state, api, summary, media)
    }

    #[tokio::test]
    async fn collection_directory_child_captures_its_non_grid_scroll() {
        let (mut state, _, _, _) = fixture().await;
        state.domains.ui.state.collection_save = CollectionSaveState::default();
        state.domains.ui.state.view = ViewState::Library;
        state.domains.ui.state.scope = Scope::Collections;
        state.tab_manager.set_active_tab(TabId::Collections);
        state.domains.ui.state.scroll_manager.save_tab_scroll(
            &TabId::Collections,
            ScrollState::from_position(693.0),
        );
        let origin = capture_origin(&state, None).unwrap();
        assert!(origin.is_collections_directory());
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
        use ferrex_core::player_prelude::{Media, MovieBatchId};
        let (mut state, api, _, _) = fixture().await;
        state.interface_mode = crate::state::InterfaceMode::TenFoot;
        state.domains.ui.state.collection_save = CollectionSaveState::default();
        let libraries = api.fetch_libraries().await.unwrap();
        let library = libraries[0].id;
        *state.media_repo.write() = Some(
            crate::infra::repository::media_repo::MediaRepo::new(
                rkyv::to_bytes::<rkyv::rancor::Error>(&libraries).unwrap(),
            )
            .unwrap(),
        );
        let now = Utc::now();
        state.content_access = Some(ContentAccessSnapshot {
            account_id: account(&state).unwrap().user,
            server_id: Uuid::new_v4(),
            policy_revision: 1,
            corpus_revision: 1,
            permitted_library_ids: vec![library],
            verified_at: now,
            expires_at: now + chrono::Duration::hours(1),
        });
        api.set_content_access_snapshot(state.content_access.clone());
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
        state.domains.ui.state.navigation_history = vec![ViewState::Channels];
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
        use futures::StreamExt;
        for presentation in [
            SearchPresentation::Page,
            SearchPresentation::Overlay,
            SearchPresentation::DetachedWindow,
        ] {
            let (mut state, api, media) =
                tenfoot_search_fixture(presentation).await;
            let view = state.domains.ui.state.view.clone();
            let history = state.domains.ui.state.navigation_history.clone();
            let active = state.domains.ui.state.search_sessions.active;
            let tab = state.tab_manager.active_tab_id();
            let grant = state.content_access.clone();
            assert!(state.domains.ui.state.repo_accessor.get(&media).is_err());
            let result = super::super::update::update_ui(
                &mut state,
                CollectionSaveMessage::OpenFromSearch(media).into(),
            );
            assert!(state.domains.ui.state.collection_save.visible);
            assert_eq!(
                state.domains.ui.state.collection_save.media_id,
                Some(media)
            );
            assert_eq!(
                state.domains.ui.state.collection_save.title,
                "Movie 005"
            );
            assert_eq!(
                state.domains.search.state.presentation,
                SearchPresentation::Hidden
            );
            assert!(state.domains.ui.state.repo_accessor.get(&media).is_ok());
            if let Some(mut actions) =
                iced_runtime::task::into_stream(result.task)
            {
                while let Some(action) = actions.next().await {
                    if let iced_runtime::Action::Output(message) = action {
                        let DomainMessage::Ui(UiMessage::CollectionSave(
                            message,
                        )) = message
                        else {
                            panic!(
                                "Opening Search Save must only read shared destinations"
                            );
                        };
                        drop(super::super::update::update_ui(
                            &mut state,
                            message.into(),
                        ));
                    }
                }
            }
            assert_eq!(
                state.domains.ui.state.collection_save.phase,
                CollectionSavePhase::Choosing
            );
            assert!(state.domains.ui.state.collection_save.focus.is_some());
            drop(super::super::update::update_ui(
                &mut state,
                CollectionSaveMessage::Dismiss.into(),
            ));
            assert!(!state.domains.ui.state.collection_save.visible);
            assert!(same_route(&state.domains.ui.state.view, &view));
            assert_eq!(
                state.domains.ui.state.navigation_history.len(),
                history.len()
            );
            assert!(
                state
                    .domains
                    .ui
                    .state
                    .navigation_history
                    .iter()
                    .zip(&history)
                    .all(|(a, b)| same_route(a, b))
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
                "denied" => state
                    .content_access
                    .as_mut()
                    .unwrap()
                    .permitted_library_ids
                    .clear(),
                "expired" => {
                    state.content_access.as_mut().unwrap().expires_at =
                        Utc::now() - chrono::Duration::seconds(1)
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
            let session = state.domains.ui.state.search_sessions.active;
            let presentation = state.domains.search.state.presentation;
            drop(super::super::update::update_ui(
                &mut state,
                CollectionSaveMessage::OpenFromSearch(media).into(),
            ));
            let save = &state.domains.ui.state.collection_save;
            assert!(!save.visible, "{case}");
            assert!(save.origin.is_none() && save.pending.is_none(), "{case}");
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
            assert_eq!(
                state.interface_mode,
                crate::state::InterfaceMode::TenFoot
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
        let (mut state, api, first, _) = fixture().await;
        state.interface_mode = crate::state::InterfaceMode::TenFoot;
        state.domains.ui.state.collection_save.focus =
            Some(CollectionSaveFocus::Destination(first.identity.id));
        let mut ui = iced_test::Simulator::new(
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
        ui.simulate(
            std::iter::once(event(Named::ArrowDown, false))
                .chain((0..8).map(|_| event(Named::ArrowDown, true)))
                .chain(std::iter::once(event(Named::Enter, true))),
        );
        let messages = ui.into_messages().collect::<Vec<_>>();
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
            drop(super::super::update::update_ui(&mut state, message));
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
        fn key(state: &mut State, named: Named, repeat: bool) -> usize {
            let mut ui = iced_test::Simulator::new(
                crate::domains::ui::views::collection_save::view_collection_save(state).unwrap(),
            );
            if repeat {
                ui.simulate([iced::Event::Keyboard(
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
                ui.tap_key(named);
            }
            let messages = ui.into_messages().collect::<Vec<_>>();
            let count = messages.len();
            for message in messages {
                assert!(matches!(message, UiMessage::CollectionSave(_)));
                drop(super::super::update::update_ui(state, message));
            }
            count
        }
        let (mut state, api, first, _) = fixture().await;
        state.interface_mode = crate::state::InterfaceMode::TenFoot;
        let mut second = first.clone();
        second.identity.id = CollectionId(Uuid::new_v4());
        second.title = "Second destination".into();
        let second_id = second.identity.id;
        state
            .domains
            .ui
            .state
            .collection_save
            .destinations
            .push(second);
        state.domains.ui.state.collection_save.focus =
            Some(CollectionSaveFocus::Destination(first.identity.id));
        assert_eq!(key(&mut state, Named::ArrowDown, false), 1);
        assert_eq!(
            state.domains.ui.state.collection_save.focus,
            Some(CollectionSaveFocus::Destination(second_id))
        );
        assert_eq!(key(&mut state, Named::ArrowRight, false), 1);
        assert_eq!(
            state.domains.ui.state.collection_save.focus,
            Some(CollectionSaveFocus::Submit)
        );
        assert_eq!(key(&mut state, Named::ArrowLeft, false), 1);
        assert_eq!(
            state.domains.ui.state.collection_save.focus,
            Some(CollectionSaveFocus::Destination(second_id))
        );
        assert_eq!(key(&mut state, Named::Enter, false), 1);
        assert_eq!(
            state.domains.ui.state.collection_save.selected,
            Some(second_id)
        );
        assert_eq!(
            state.domains.ui.state.collection_save.phase,
            CollectionSavePhase::Choosing
        );
        assert_eq!(key(&mut state, Named::Enter, true), 0);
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

        // The existing busy gate admits only Dismiss; stale Submit cannot be
        // activated by native arrows or repeated OK.
        state.domains.ui.state.collection_save.phase =
            CollectionSavePhase::Saving;
        state.domains.ui.state.collection_save.focus =
            Some(CollectionSaveFocus::Submit);
        assert_eq!(key(&mut state, Named::ArrowDown, false), 1);
        assert_eq!(
            state.domains.ui.state.collection_save.focus,
            Some(CollectionSaveFocus::Dismiss)
        );
        assert_eq!(key(&mut state, Named::Enter, true), 0);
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
        assert_eq!(
            state.domains.ui.state.collection_save.phase,
            CollectionSavePhase::Saving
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
            state.content_access = Some(ContentAccessSnapshot {
                account_id: account(&state).unwrap().user,
                server_id: Uuid::new_v4(),
                policy_revision: 1,
                corpus_revision: 1,
                permitted_library_ids: Vec::new(),
                verified_at: now,
                expires_at: now + Duration::hours(24),
            });
            let authority = ContentTaskAuthority::capture(&state).unwrap();
            match variant {
                1 => {
                    state.content_access.as_mut().unwrap().policy_revision += 1
                }
                2 => {
                    if let AuthenticationFlow::Authenticated { user, .. } =
                        &mut state.domains.auth.state.auth_flow
                    {
                        user.id = Uuid::new_v4();
                    }
                }
                3 => {
                    state.server_url = "https://replacement-server.test".into()
                }
                4 => {
                    state.content_access.as_mut().unwrap().expires_at =
                        now - Duration::seconds(1)
                }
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

    fn begin_creation(
        state: &mut State,
    ) -> (RequestIdentity, CreateManualCollectionOnceRequest) {
        drop(update(state, CollectionSaveMessage::NewCollection));
        assert!(state.domains.ui.state.collection_save.can_create_and_save());
        drop(update(state, CollectionSaveMessage::CreateAndSave));
        let save = &state.domains.ui.state.collection_save;
        (
            save.pending.clone().unwrap(),
            save.creation_attempt.as_ref().unwrap().body.clone(),
        )
    }

    #[tokio::test]
    async fn empty_destinations_create_without_typing_and_membership_only_undo()
    {
        let (mut state, api, _, media) = fixture().await;
        state.domains.ui.state.collection_save.destinations.clear();
        state.domains.ui.state.collection_save.selected = None;
        let (creation, body) = begin_creation(&mut state);
        assert_eq!(body.collection.title, "A canonical title");
        assert_eq!(body.collection.visibility, CollectionVisibility::Private);
        assert_eq!(body.collection.owner.user_id, Some(creation.account.user));
        drop(update(&mut state, CollectionSaveMessage::CreateAndSave));
        assert_eq!(
            state.domains.ui.state.collection_save.pending.as_ref(),
            Some(&creation)
        );
        let created = api.create_manual_collection_once(body).await.unwrap();
        let id = created.collection.summary.identity.id;
        let revision = created.collection.summary.version.revision;
        drop(update(&mut state, CollectionSaveMessage::Dismiss));
        drop(update(
            &mut state,
            CollectionSaveMessage::Created {
                request: creation,
                result: Ok(created),
            },
        ));
        let save = &state.domains.ui.state.collection_save;
        assert!(
            !save.visible,
            "finishing creation must not reopen the chooser"
        );
        assert_eq!(save.phase, CollectionSavePhase::Saving);
        assert_eq!(save.created_collection, Some(id));
        let request = save.pending.clone().unwrap();
        let added = api
            .manual_add_collection_items(
                id,
                ManualAddCollectionItemsRequest {
                    items: vec![CollectionManualAddItem {
                        media_id: media,
                        title_override: None,
                        position: None,
                    }],
                    duplicate_policy: Some(
                        CollectionDuplicatePolicy::DeduplicateMedia,
                    ),
                    expected_revision: Some(revision),
                },
            )
            .await
            .unwrap();
        let revision = added.version.revision;
        drop(update(
            &mut state,
            CollectionSaveMessage::Saved {
                request,
                expected_revision: revision - 1,
                result: Ok(added),
            },
        ));
        drop(update(&mut state, CollectionSaveMessage::Open(media)));
        assert!(state.domains.ui.state.collection_save.can_undo());
        drop(update(&mut state, CollectionSaveMessage::Undo));
        let request = state
            .domains
            .ui
            .state
            .collection_save
            .pending
            .clone()
            .unwrap();
        let removed = api
            .manual_remove_collection_items(
                id,
                ManualRemoveCollectionItemsRequest {
                    item_keys: vec![CollectionMemberKey::for_media(&media)],
                    expected_revision: Some(revision),
                },
            )
            .await
            .unwrap();
        drop(update(
            &mut state,
            CollectionSaveMessage::Undone {
                request,
                expected_revision: revision,
                result: Ok(removed),
            },
        ));
        let detail = api
            .get_collection_detail_for_edit(
                id,
                GetCollectionDetailRequest::default(),
            )
            .await
            .unwrap();
        assert_eq!(
            detail.collection.summary.identity.id, id,
            "Undo must retain the newly created collection"
        );
        assert!(
            !read_membership(api.clone(), id, media)
                .await
                .unwrap()
                .present
        );
        assert_eq!(api.collection_create_attempts(), 1);
        assert_eq!(
            state.domains.ui.state.collection_save.outcome,
            Some(CollectionSaveOutcome::Removed)
        );
    }

    #[tokio::test]
    async fn uncertain_creation_retains_immutable_operation_and_rejects_late_response()
     {
        let (mut state, api, _, media) = fixture().await;
        let (first, body) = begin_creation(&mut state);
        api.lose_next_collection_create_response();
        let result = api
            .create_manual_collection_once(body.clone())
            .await
            .map_err(|e| e.to_string());
        assert!(result.is_err());
        drop(update(
            &mut state,
            CollectionSaveMessage::Created {
                request: first.clone(),
                result,
            },
        ));
        assert!(
            state
                .domains
                .ui
                .state
                .collection_save
                .can_continue_creation()
        );
        drop(update(&mut state, CollectionSaveMessage::Dismiss));
        drop(update(
            &mut state,
            CollectionSaveMessage::Open(MediaID::Movie(
                MovieID(Uuid::new_v4()),
            )),
        ));
        drop(update(
            &mut state,
            CollectionSaveMessage::NewCollectionNameChanged(
                "Another name".into(),
            ),
        ));
        drop(update(&mut state, CollectionSaveMessage::CreateAndSave));
        let save = &state.domains.ui.state.collection_save;
        assert_eq!(save.media_id, Some(media));
        assert_eq!(save.creation_attempt.as_ref().unwrap().body, body);
        assert_eq!(save.new_collection_name, body.collection.title);
        drop(update(&mut state, CollectionSaveMessage::ContinueCreation));
        let retry = state
            .domains
            .ui
            .state
            .collection_save
            .pending
            .clone()
            .unwrap();
        assert_ne!(retry.request, first.request);
        let response = api.create_manual_collection_once(body).await.unwrap();
        assert!(response.replayed);
        let id = response.collection.summary.identity.id;
        drop(update(
            &mut state,
            CollectionSaveMessage::Created {
                request: first,
                result: Ok(response.clone()),
            },
        ));
        assert_eq!(
            state.domains.ui.state.collection_save.pending.as_ref(),
            Some(&retry)
        );
        assert_eq!(
            state.domains.ui.state.collection_save.created_collection,
            None
        );
        drop(update(
            &mut state,
            CollectionSaveMessage::Created {
                request: retry,
                result: Ok(response),
            },
        ));
        assert_eq!(state.domains.ui.state.collection_save.selected, Some(id));
        assert_eq!(
            state.domains.ui.state.collection_save.phase,
            CollectionSavePhase::Saving
        );
        assert!(
            !state.domains.ui.state.collection_save.can_undo(),
            "creation replay alone cannot attribute membership"
        );
        assert_eq!(api.collection_create_attempts(), 2);
    }

    #[tokio::test]
    async fn creation_response_is_fenced_by_operation_and_account_before_adding()
     {
        let (mut state, api, _, _) = fixture().await;
        let (request, body) = begin_creation(&mut state);
        let valid = api.create_manual_collection_once(body).await.unwrap();
        let mut wrong = valid.clone();
        wrong.request_id = Uuid::new_v4();
        drop(update(
            &mut state,
            CollectionSaveMessage::Created {
                request,
                result: Ok(wrong),
            },
        ));
        assert_eq!(
            state.domains.ui.state.collection_save.created_collection,
            None
        );
        assert!(
            state
                .domains
                .ui
                .state
                .collection_save
                .can_continue_creation()
        );
        drop(update(&mut state, CollectionSaveMessage::ContinueCreation));
        let request = state
            .domains
            .ui
            .state
            .collection_save
            .pending
            .clone()
            .unwrap();
        state.server_url = "http://127.0.0.1:10".into();
        drop(update(
            &mut state,
            CollectionSaveMessage::Created {
                request,
                result: Ok(valid),
            },
        ));
        assert_eq!(
            state.domains.ui.state.collection_save.phase,
            CollectionSavePhase::Idle
        );
        assert_eq!(state.domains.ui.state.collection_save.media_id, None);
        assert_eq!(
            api.collection_add_attempts(),
            0,
            "late old-account creation must not schedule membership"
        );
    }

    #[tokio::test]
    async fn failed_add_preserves_confirmed_creation_and_checks_membership() {
        let (mut state, api, _, media) = fixture().await;
        let (request, body) = begin_creation(&mut state);
        let response = api.create_manual_collection_once(body).await.unwrap();
        let id = response.collection.summary.identity.id;
        let revision = response.collection.summary.version.revision;
        drop(update(
            &mut state,
            CollectionSaveMessage::Created {
                request,
                result: Ok(response),
            },
        ));
        let request = state
            .domains
            .ui
            .state
            .collection_save
            .pending
            .clone()
            .unwrap();
        drop(update(
            &mut state,
            CollectionSaveMessage::Saved {
                request,
                expected_revision: revision,
                result: Err("write rejected".into()),
            },
        ));
        let request = state
            .domains
            .ui
            .state
            .collection_save
            .pending
            .clone()
            .unwrap();
        let result = read_membership(api.clone(), id, media).await;
        drop(update(
            &mut state,
            CollectionSaveMessage::Reconciled {
                request,
                kind: WriteKind::Save,
                result,
            },
        ));
        let save = &state.domains.ui.state.collection_save;
        assert_eq!(save.created_collection, Some(id));
        assert_eq!(
            save.outcome,
            Some(CollectionSaveOutcome::AbsentAfterUncertain)
        );
        assert!(save.can_save());
        assert!(save.can_view_collection());
        assert!(!save.can_undo());
        assert_eq!(api.collection_create_attempts(), 1);
    }

    #[tokio::test]
    async fn creation_replay_that_became_public_requires_a_new_destination_decision()
     {
        let (mut state, api, _, media) = fixture().await;
        let (request, body) = begin_creation(&mut state);
        let response = api
            .create_manual_collection_once(body.clone())
            .await
            .unwrap();
        let id = response.collection.summary.identity.id;
        api.update_collection(
            id,
            UpdateCollectionRequest {
                visibility: Some(CollectionVisibility::Public),
                expected_revision: Some(
                    response.collection.summary.version.revision,
                ),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let response = api.create_manual_collection_once(body).await.unwrap();
        assert!(response.replayed);
        drop(update(
            &mut state,
            CollectionSaveMessage::Created {
                request,
                result: Ok(response),
            },
        ));
        assert_eq!(
            state.domains.ui.state.collection_save.phase,
            CollectionSavePhase::Reconciling,
            "privacy change must not trigger membership add"
        );
        assert_eq!(
            state.domains.ui.state.collection_save.created_collection,
            Some(id)
        );
        let request = state
            .domains
            .ui
            .state
            .collection_save
            .pending
            .clone()
            .unwrap();
        let result = read_membership(api.clone(), id, media).await;
        drop(update(
            &mut state,
            CollectionSaveMessage::Reconciled {
                request,
                kind: WriteKind::Save,
                result,
            },
        ));
        let save = &state.domains.ui.state.collection_save;
        assert!(!save.can_save());
        assert!(!save.can_undo());
        assert!(save.can_view_collection());
        assert!(save.can_change_destination());
        assert!(
            save.error
                .as_ref()
                .unwrap()
                .contains("privacy or scope changed")
        );
        assert_eq!(api.collection_add_attempts(), 0);
    }

    #[tokio::test]
    async fn invalid_name_stays_editable_before_creation_identity_is_allocated()
    {
        let (mut state, api, _, _) = fixture().await;
        drop(update(&mut state, CollectionSaveMessage::NewCollection));
        for name in [" ".to_owned(), "é".repeat(257)] {
            drop(update(
                &mut state,
                CollectionSaveMessage::NewCollectionNameChanged(name.clone()),
            ));
            drop(update(&mut state, CollectionSaveMessage::CreateAndSave));
            let save = &state.domains.ui.state.collection_save;
            assert_eq!(save.phase, CollectionSavePhase::NewCollection);
            assert_eq!(
                save.new_collection_name, name,
                "do not silently truncate user input"
            );
            assert!(save.creation_attempt.is_none());
            assert!(save.error.is_some());
        }
        drop(update(
            &mut state,
            CollectionSaveMessage::NewCollectionNameChanged("é".repeat(256)),
        ));
        assert!(state.domains.ui.state.collection_save.can_create_and_save());
        assert!(state.domains.ui.state.collection_save.error.is_none());
        assert_eq!(api.collection_create_attempts(), 0);
    }

    fn added(
        request: &RequestIdentity,
        revision: u64,
    ) -> ManualAddCollectionItemsResponse {
        ManualAddCollectionItemsResponse {
            collection_id: request.destination.unwrap(),
            results: vec![CollectionManualAddResult {
                item_key: CollectionMemberKey::for_media(&request.media),
                status: CollectionManualAddStatus::Added,
                message: None,
            }],
            version: CollectionVersion {
                revision: revision + 1,
                ..Default::default()
            },
        }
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
        // A conclusive previous receipt allows Open without inventing repo content.
        state.domains.ui.state.collection_save.phase =
            CollectionSavePhase::Outcome;
        state.domains.ui.state.collection_save.outcome =
            Some(CollectionSaveOutcome::Removed);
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
        let ui = &mut state.domains.ui.state;
        ui.hovered_media_id = Some(poster.clone());
        ui.poster_menu_open = Some(poster.clone());
        let mut menu =
            super::super::menu::PosterMenuState::new(std::time::Instant::now());
        menu.angle = std::f32::consts::PI;
        menu.target_face = PosterFace::Back;
        ui.poster_menu_states.insert(poster.clone(), menu);
        ui.motion_controller.start(1);
        ui.carousel_registry.ensure_default(
            rail.clone(),
            100,
            800.0,
            CarouselConfig::poster_defaults(),
            1.0,
        );
        ui.carousel_registry
            .ensure_scroller_with_config(&rail, Default::default())
            .start(1);
        ui.carousel_registry.begin_hold_index_at(&rail, 2.0);
        ui.carousel_registry.ensure_animator(&rail).start_at(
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
        assert!(!state.domains.ui.state.motion_controller.is_active());
        assert!(
            !state
                .domains
                .ui
                .state
                .carousel_registry
                .get_scroller(&rail)
                .unwrap()
                .is_active()
        );
        assert!(
            !state
                .domains
                .ui
                .state
                .carousel_registry
                .get_animator(&rail)
                .unwrap()
                .is_active()
        );
        assert!(
            state
                .domains
                .ui
                .state
                .carousel_registry
                .end_hold_elapsed_ms(&rail)
                .is_none()
        );
        assert!(
            state
                .domains
                .ui
                .state
                .carousel_registry
                .end_hold_moved_units_index(&rail, 2.0)
                .is_none()
        );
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
        let ui = &state.domains.ui.state;
        assert!(!ui.collection_save.visible);
        assert_eq!(state.tab_manager.active_tab_id(), TabId::Library(library));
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
            state
                .tab_manager
                .active_tab()
                .grid_state()
                .unwrap()
                .total_items,
            120
        );
        assert_eq!(
            ui.scroll_manager
                .get_tab_scroll(&TabId::Library(library))
                .unwrap()
                .position,
            317.0
        );
        assert_eq!(ui.background_shader_state.scroll_offset, 317.0);
        assert!(ui.hovered_media_id.is_none());
        assert!(ui.carousel_focus.hovered_key.is_none());
        assert!(ui.poster_menu_open.is_none());
        assert_eq!(
            ui.poster_menu_states[&poster].face_from_angle(),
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
        drop(update(
            &mut state,
            CollectionSaveMessage::OpenFromPoster(media, poster),
        ));
        drop(update(&mut state, CollectionSaveMessage::Submit));
        let request = state
            .domains
            .ui
            .state
            .collection_save
            .pending
            .clone()
            .unwrap();
        drop(update(
            &mut state,
            CollectionSaveMessage::Saved {
                request: request.clone(),
                expected_revision: summary.version.revision,
                result: Ok(added(&request, summary.version.revision)),
            },
        ));
        drop(update(&mut state, CollectionSaveMessage::ViewCollection));
        assert_eq!(state.domains.ui.state.scope, Scope::Collections);
        assert_eq!(state.tab_manager.active_tab_id(), TabId::Collections);
        assert!(state.domains.ui.state.current_library_id.is_none());
        assert!(
            matches!(state.domains.ui.state.view, ViewState::CollectionDetail { collection_id } if collection_id == summary.identity.id)
        );
        state
            .domains
            .ui
            .state
            .navigation_history
            .push(state.domains.ui.state.view.clone());
        state.domains.ui.state.view = ViewState::MovieDetail {
            movie_id: MovieID(Uuid::new_v4()),
            backdrop_handle: None,
        };
        assert!(
            return_from_collection(&mut state).is_none(),
            "child inspection must not consume collection return"
        );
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
        assert!(state.domains.ui.state.navigation_history.is_empty());
        assert!(state.domains.ui.state.collection_save.can_undo());
        // Reopen the retained receipt after moving to another library: current caller wins.
        let other = LibraryId(Uuid::new_v4());
        browse_origin(&mut state, other, 521.0);
        state.domains.ui.state.collection_save.outcome =
            Some(CollectionSaveOutcome::Added);
        drop(update(&mut state, CollectionSaveMessage::Open(media)));
        drop(update(&mut state, CollectionSaveMessage::ViewCollection));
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
        assert!(state.domains.ui.state.collection_save.can_undo());
    }

    #[tokio::test]
    async fn busy_poster_reopen_and_late_dismiss_cannot_retarget_or_navigate() {
        let (mut state, _, summary, media) = fixture().await;
        let first = LibraryId(Uuid::new_v4());
        browse_origin(&mut state, first, 317.0);
        let poster = PosterInstanceKey::standalone(media_uuid(media));
        drop(update(
            &mut state,
            CollectionSaveMessage::OpenFromPoster(media, poster),
        ));
        drop(update(&mut state, CollectionSaveMessage::Submit));
        let request = state
            .domains
            .ui
            .state
            .collection_save
            .pending
            .clone()
            .unwrap();
        drop(update(&mut state, CollectionSaveMessage::Dismiss));
        let other = LibraryId(Uuid::new_v4());
        state.tab_manager.register_library(
            other,
            ferrex_core::player_prelude::LibraryType::Series,
        );
        state.tab_manager.set_active_tab(TabId::Library(other));
        state.domains.ui.state.scope = Scope::Library(other);
        state.domains.ui.state.current_library_id = Some(other);
        let different = MediaID::Series(ferrex_model::SeriesID(Uuid::new_v4()));
        drop(update(
            &mut state,
            CollectionSaveMessage::OpenFromPoster(
                different,
                PosterInstanceKey::standalone(media_uuid(different)),
            ),
        ));
        assert_eq!(
            state.domains.ui.state.collection_save.media_id,
            Some(media)
        );
        assert_eq!(
            state
                .domains
                .ui
                .state
                .collection_save
                .origin
                .as_ref()
                .unwrap()
                .active_tab,
            TabId::Library(first)
        );
        drop(update(
            &mut state,
            CollectionSaveMessage::Saved {
                request: request.clone(),
                expected_revision: summary.version.revision,
                result: Ok(added(&request, summary.version.revision)),
            },
        ));
        drop(update(&mut state, CollectionSaveMessage::ViewCollection));
        assert_eq!(state.domains.ui.state.scope, Scope::Library(other));
        assert_eq!(state.tab_manager.active_tab_id(), TabId::Library(other));
        assert_eq!(state.domains.ui.state.current_library_id, Some(other));
        assert!(matches!(state.domains.ui.state.view, ViewState::Library));
        assert!(state.domains.ui.state.collection_save.error.is_some());
        drop(update(&mut state, CollectionSaveMessage::Dismiss));
        assert_eq!(state.tab_manager.active_tab_id(), TabId::Library(other));
        assert_eq!(state.domains.ui.state.scope, Scope::Library(other));
        assert_eq!(state.domains.ui.state.current_library_id, Some(other));
        assert!(state.domains.ui.state.navigation_history.is_empty());
        // A mismatched poster cannot overwrite the retained target or caller.
        drop(update(
            &mut state,
            CollectionSaveMessage::OpenFromPoster(
                media,
                PosterInstanceKey::standalone(Uuid::new_v4()),
            ),
        ));
        assert!(!state.domains.ui.state.collection_save.visible);
        state.domains.auth.state.is_authenticated = false;
        drop(update(&mut state, CollectionSaveMessage::Dismiss));
        assert!(state.domains.ui.state.collection_save.origin.is_none());
    }

    #[tokio::test]
    async fn dismissed_save_finishes_without_reopening_and_fences_wrong_identity()
     {
        let (mut state, _, summary, _) = fixture().await;
        drop(update(&mut state, CollectionSaveMessage::Submit));
        let request = state
            .domains
            .ui
            .state
            .collection_save
            .pending
            .clone()
            .unwrap();
        drop(update(&mut state, CollectionSaveMessage::Dismiss));
        let mut wrong = request.clone();
        wrong.destination = Some(CollectionId::new());
        drop(update(
            &mut state,
            CollectionSaveMessage::Saved {
                request: wrong.clone(),
                expected_revision: summary.version.revision,
                result: Ok(added(&wrong, summary.version.revision)),
            },
        ));
        assert!(state.domains.ui.state.collection_save.pending.is_some());
        drop(update(
            &mut state,
            CollectionSaveMessage::Saved {
                request: request.clone(),
                expected_revision: summary.version.revision,
                result: Ok(added(&request, summary.version.revision)),
            },
        ));
        let s = &state.domains.ui.state.collection_save;
        assert!(!s.visible);
        assert_eq!(s.outcome, Some(CollectionSaveOutcome::Added));
        assert!(s.can_undo());
        // Replacing the session, including logout/login of the same user, rejects its old reply.
        state.domains.ui.state.collection_save.session = Uuid::new_v4();
        state.domains.ui.state.collection_save.pending = Some(request.clone());
        assert!(!state.domains.ui.state.collection_save.accepts(&request));
        state
            .domains
            .auth
            .state
            .user_permissions
            .as_mut()
            .unwrap()
            .user_id = Uuid::new_v4();
        sync_account(&mut state);
        assert!(state.domains.ui.state.collection_save.media_id.is_none());
    }

    #[tokio::test]
    async fn undo_consumes_only_exact_added_receipt_and_never_blindly_retries()
    {
        let (mut state, _, summary, media) = fixture().await;
        drop(update(&mut state, CollectionSaveMessage::Submit));
        let request = state
            .domains
            .ui
            .state
            .collection_save
            .pending
            .clone()
            .unwrap();
        let mut malformed = added(&request, summary.version.revision);
        malformed.results.push(malformed.results[0].clone());
        assert!(
            validate_add(&request, summary.version.revision, malformed)
                .is_err()
        );
        drop(update(
            &mut state,
            CollectionSaveMessage::Saved {
                request: request.clone(),
                expected_revision: summary.version.revision,
                result: Ok(added(&request, summary.version.revision)),
            },
        ));
        assert!(state.domains.ui.state.collection_save.can_undo());
        drop(update(&mut state, CollectionSaveMessage::Undo));
        let undo = state
            .domains
            .ui
            .state
            .collection_save
            .pending
            .clone()
            .unwrap();
        assert!(!state.domains.ui.state.collection_save.can_undo());
        drop(update(&mut state, CollectionSaveMessage::Undo));
        assert_eq!(
            state.domains.ui.state.collection_save.pending.as_ref(),
            Some(&undo)
        );
        drop(update(
            &mut state,
            CollectionSaveMessage::Undone {
                request: undo,
                expected_revision: summary.version.revision + 1,
                result: Err("revision conflict".into()),
            },
        ));
        let check = state
            .domains
            .ui
            .state
            .collection_save
            .pending
            .clone()
            .unwrap();
        drop(update(
            &mut state,
            CollectionSaveMessage::Reconciled {
                request: check,
                kind: WriteKind::Undo,
                result: Ok(MembershipReadback {
                    summary,
                    present: true,
                }),
            },
        ));
        let s = &state.domains.ui.state.collection_save;
        assert_eq!(s.media_id, Some(media));
        assert_eq!(
            s.outcome,
            Some(CollectionSaveOutcome::PresentAfterUncertain)
        );
        assert!(!s.can_undo());
        assert!(!s.can_save());
        assert!(!s.focus_targets().iter().any(|target| matches!(
            target,
            CollectionSaveFocus::Destination(_)
        )));
    }

    #[tokio::test]
    async fn failed_readback_preserves_destination_until_explicit_versioned_absence()
     {
        let (mut state, _, mut summary, media) = fixture().await;
        drop(update(&mut state, CollectionSaveMessage::Submit));
        let request = state
            .domains
            .ui
            .state
            .collection_save
            .pending
            .clone()
            .unwrap();
        drop(update(
            &mut state,
            CollectionSaveMessage::Saved {
                request,
                expected_revision: summary.version.revision,
                result: Err("response lost".into()),
            },
        ));
        let check = state
            .domains
            .ui
            .state
            .collection_save
            .pending
            .clone()
            .unwrap();
        drop(update(
            &mut state,
            CollectionSaveMessage::Reconciled {
                request: check,
                kind: WriteKind::Save,
                result: Err("concurrent page revision".into()),
            },
        ));
        drop(update(&mut state, CollectionSaveMessage::Dismiss));
        drop(update(&mut state, CollectionSaveMessage::Open(media)));
        assert_eq!(
            state.domains.ui.state.collection_save.media_id,
            Some(media)
        );
        assert!(!state.domains.ui.state.collection_save.can_save());
        assert!(
            state
                .domains
                .ui
                .state
                .collection_save
                .can_check_membership()
        );
        drop(update(&mut state, CollectionSaveMessage::Retry));
        let check = state
            .domains
            .ui
            .state
            .collection_save
            .pending
            .clone()
            .unwrap();
        summary.version.revision += 3;
        drop(update(
            &mut state,
            CollectionSaveMessage::Reconciled {
                request: check,
                kind: WriteKind::Save,
                result: Ok(MembershipReadback {
                    summary: summary.clone(),
                    present: false,
                }),
            },
        ));
        assert!(state.domains.ui.state.collection_save.can_save());
        assert!(!state.domains.ui.state.collection_save.can_undo());
        assert_eq!(
            state.domains.ui.state.collection_save.destinations[0].version,
            summary.version
        );
        state.domains.ui.state.collection_save.destinations[0]
            .timestamps
            .archived_at = Some(Utc::now());
        assert!(
            !state.domains.ui.state.collection_save.can_save(),
            "known absence in an archived collection cannot offer Save"
        );
        assert!(
            !state
                .domains
                .ui
                .state
                .collection_save
                .can_check_membership(),
            "known membership is not an ambiguous write"
        );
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
        let found = read_membership(api.clone(), id, media).await.unwrap();
        assert!(found.present);
        assert!(
            !read_membership(
                api.clone(),
                id,
                MediaID::Movie(MovieID(Uuid::new_v4()))
            )
            .await
            .unwrap()
            .present
        );
        assert_eq!(api.collection_add_attempts(), 0);
    }

    #[tokio::test]
    async fn destination_filter_rejects_foreign_archived_smart_and_wrong_library()
     {
        let (state, _, summary, media) = fixture().await;
        let s = &state.domains.ui.state.collection_save;
        let account = s.account.as_ref().unwrap();
        assert!(eligible(&summary, account, media, s.library_id));
        let mut changed = summary.clone();
        changed.owner.user_id = Some(Uuid::new_v4());
        assert!(!eligible(&changed, account, media, s.library_id));
        changed = summary.clone();
        changed.timestamps.archived_at = Some(Utc::now());
        assert!(!eligible(&changed, account, media, s.library_id));
        changed = summary.clone();
        changed.kind = CollectionKind::DynamicRule;
        assert!(!eligible(&changed, account, media, s.library_id));
        changed = summary;
        changed.media_scope = CollectionMediaScope::Library {
            library_id: LibraryId(Uuid::new_v4()),
            media_types: vec![],
        };
        assert!(!eligible(&changed, account, media, s.library_id));
        assert!(!eligible(&changed, account, media, None));
    }
    #[tokio::test]
    async fn revisit_returns_exact_detail_and_late_reads_cannot_reopen_or_retarget()
     {
        let (mut state, _, summary, media) = fixture().await;
        let MediaID::Movie(movie_id) = media else {
            unreachable!()
        };
        state.domains.ui.state.view = ViewState::MovieDetail {
            movie_id,
            backdrop_handle: None,
        };
        state
            .domains
            .ui
            .state
            .navigation_history
            .push(ViewState::Library);
        state.domains.ui.state.background_shader_state.scroll_offset = 317.0;
        drop(update(&mut state, CollectionSaveMessage::Submit));
        let request = state
            .domains
            .ui
            .state
            .collection_save
            .pending
            .clone()
            .unwrap();
        drop(update(
            &mut state,
            CollectionSaveMessage::Saved {
                request: request.clone(),
                expected_revision: summary.version.revision,
                result: Ok(added(&request, summary.version.revision)),
            },
        ));
        drop(update(&mut state, CollectionSaveMessage::Dismiss));
        drop(update(&mut state, CollectionSaveMessage::Open(media)));
        assert!(
            state.domains.ui.state.collection_save.can_undo(),
            "closing/reopening the same title must preserve its receipt"
        );
        drop(update(&mut state, CollectionSaveMessage::ViewCollection));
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
        let origin = state.domains.ui.state.navigation_history.pop().unwrap();
        state
            .domains
            .ui
            .state
            .navigation_history
            .push(ViewState::Library);
        assert!(
            return_from_collection(&mut state).is_none(),
            "an unrelated history origin must not consume this return"
        );
        state.domains.ui.state.navigation_history.pop();
        state.domains.ui.state.navigation_history.push(origin);
        drop(return_from_collection(&mut state).expect("owned return"));
        assert!(
            matches!(state.domains.ui.state.view, ViewState::MovieDetail { movie_id: current, .. } if current == movie_id)
        );
        assert_eq!(state.domains.ui.state.navigation_history.len(), 1);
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
        drop(update(&mut state, CollectionSaveMessage::Open(media)));
        drop(update(&mut state, CollectionSaveMessage::ChangeDestination));
        assert!(!state.domains.ui.state.collection_save.can_undo());
        assert_eq!(
            state.domains.ui.state.collection_save.phase,
            CollectionSavePhase::Loading
        );
        state.domains.auth.state.is_authenticated = false;
        drop(update(
            &mut state,
            CollectionSaveMessage::RevisitLoaded {
                request,
                result: Err("previous account".into()),
            },
        ));
        assert!(state.domains.ui.state.collection_save.account.is_none());
        assert!(!state.domains.ui.state.collection_save.visible);
    }
    #[tokio::test]
    async fn inaccessible_uncertain_pair_allows_other_destination_but_requires_check_on_return()
     {
        let (mut state, _, summary, media) = fixture().await;
        let mut other = summary.clone();
        other.identity = CollectionIdentity::for_id(CollectionId::new());
        other.title = "Other collection".into();
        drop(update(&mut state, CollectionSaveMessage::Submit));
        let request = state
            .domains
            .ui
            .state
            .collection_save
            .pending
            .clone()
            .unwrap();
        drop(update(
            &mut state,
            CollectionSaveMessage::Saved {
                request,
                expected_revision: summary.version.revision,
                result: Err("response lost".into()),
            },
        ));
        let request = state
            .domains
            .ui
            .state
            .collection_save
            .pending
            .clone()
            .unwrap();
        drop(update(
            &mut state,
            CollectionSaveMessage::Reconciled {
                request,
                kind: WriteKind::Save,
                result: Err("403 no longer permitted".into()),
            },
        ));
        assert!(
            state
                .domains
                .ui
                .state
                .collection_save
                .can_change_destination()
        );
        drop(update(&mut state, CollectionSaveMessage::ChangeDestination));
        let request = state
            .domains
            .ui
            .state
            .collection_save
            .pending
            .clone()
            .unwrap();
        drop(update(
            &mut state,
            CollectionSaveMessage::DestinationsLoaded {
                request,
                result: Ok(vec![summary.clone(), other.clone()]),
            },
        ));
        assert!(
            state
                .domains
                .ui
                .state
                .collection_save
                .destination_needs_check(summary.identity.id)
        );
        drop(update(
            &mut state,
            CollectionSaveMessage::Choose(other.identity.id),
        ));
        assert!(state.domains.ui.state.collection_save.can_save());
        drop(update(&mut state, CollectionSaveMessage::Submit));
        let request = state
            .domains
            .ui
            .state
            .collection_save
            .pending
            .clone()
            .unwrap();
        assert_eq!(request.destination, Some(other.identity.id));
        drop(update(
            &mut state,
            CollectionSaveMessage::Saved {
                request: request.clone(),
                expected_revision: other.version.revision,
                result: Ok(added(&request, other.version.revision)),
            },
        ));
        drop(update(&mut state, CollectionSaveMessage::ChangeDestination));
        let request = state
            .domains
            .ui
            .state
            .collection_save
            .pending
            .clone()
            .unwrap();
        drop(update(
            &mut state,
            CollectionSaveMessage::DestinationsLoaded {
                request,
                result: Ok(vec![summary.clone(), other]),
            },
        ));
        drop(update(
            &mut state,
            CollectionSaveMessage::Choose(summary.identity.id),
        ));
        assert_eq!(
            state.domains.ui.state.collection_save.phase,
            CollectionSavePhase::Reconciling
        );
        assert!(!state.domains.ui.state.collection_save.can_save());
        let request = state
            .domains
            .ui
            .state
            .collection_save
            .pending
            .clone()
            .unwrap();
        drop(update(&mut state, CollectionSaveMessage::Submit));
        assert_eq!(
            state.domains.ui.state.collection_save.pending.as_ref(),
            Some(&request),
            "reselecting the original pair cannot retry its mutation"
        );
        assert_eq!(request.media, media);
        drop(update(
            &mut state,
            CollectionSaveMessage::Reconciled {
                request,
                kind: WriteKind::Save,
                result: Ok(MembershipReadback {
                    summary: summary.clone(),
                    present: true,
                }),
            },
        ));
        assert!(
            !state
                .domains
                .ui
                .state
                .collection_save
                .destination_needs_check(summary.identity.id)
        );
        assert!(!state.domains.ui.state.collection_save.can_undo());
    }
}
