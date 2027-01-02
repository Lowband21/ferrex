/// Called by the shell when departing a collection route. Authorized metadata
/// may still arrive, but a previous visit cannot cause navigation or playback.
pub fn member_media_route_left(state: &mut crate::state::State) {
    let tab = collections_tab_mut(state);
    for workspace in tab.workspaces.values_mut() {
        workspace.media_hydration.action = None;
        workspace.media_hydration.visit = uuid::Uuid::new_v4();
    }
}

pub mod authoring;
pub(crate) mod candidates;
pub mod commands;
pub(crate) mod draft_actions;
pub mod editor;
pub(crate) mod hydration;
pub(crate) mod member_media;
mod paging;
pub(crate) mod projection;

/// Reconcile presentation after shared capability/cache completion. Admission,
/// occurrence, visit and revision fencing remain owned by the shared cache.
pub(crate) fn presentation_changed(state: &mut State) -> Task<DomainMessage> {
    match state.domains.ui.state.view {
        ViewState::CollectionDetail { collection_id } => {
            member_media::ensure_presentation(state, collection_id)
        }
        _ => Task::none(),
    }
}

pub mod model;
pub mod ordered;
pub(crate) mod readback;
pub mod recovery;
pub mod state;
pub mod view;

#[cfg(test)]
#[path = "collections/tests.rs"]
mod workspace_tests;

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use uuid::Uuid;

use crate::{
    common::messages::{DomainMessage, DomainUpdateResult},
    domains::ui::{
        messages::UiMessage,
        tabs::{
            CollectionDetailLoadState, CollectionEditFormState,
            CollectionItemMutationKind, CollectionItemsLoadState,
            CollectionItemsState, CollectionMediaScopeChoice,
            CollectionPickerItem, CollectionsLoadState, CollectionsTabState,
            TabId, TabState,
        },
        types::ViewState,
    },
    state::State,
};
use ferrex_core::{
    api::types::collections::{
        ArchiveCollectionRequest, ArchiveCollectionResponse, CollectionDetail,
        CollectionDuplicatePolicy, CollectionId, CollectionKind,
        CollectionManualAddItem, CollectionManualAddResult,
        CollectionManualAddStatus, CollectionManualOrder,
        CollectionMaterializationStatus, CollectionMediaKind,
        CollectionMediaScope, CollectionMember, CollectionMemberKey,
        CollectionOwnerType, CollectionPageInfo, CollectionPagination,
        CollectionSource, CollectionSummary, CollectionVersion,
        CreateCollectionRequest, DEFAULT_COLLECTION_PAGE_LIMIT,
        GetCollectionDetailRequest, ListCollectionItemsRequest,
        ListCollectionsRequest, MAX_COLLECTION_PAGE_LIMIT,
        ManualAddCollectionItemsRequest, ManualAddCollectionItemsResponse,
        ManualRemoveCollectionItemsRequest,
        ManualRemoveCollectionItemsResponse,
        ManualReorderCollectionItemsRequest,
        ManualReorderCollectionItemsResponse, RefreshCollectionRuleRequest,
        UpdateCollectionRequest, UpdateCollectionResponse,
    },
    query::types::SearchField,
};
use ferrex_model::{Media, MediaID};
use ferrex_player_api::services::api::ApiService;
use ferrex_player_auth::AuthenticationFlow;
use ferrex_player_search::{SearchResponse, SearchService};
use iced::{Task, widget::scrollable::AbsoluteOffset};

#[derive(Debug, Clone)]
pub struct CollectionListPayload {
    pub summaries: Vec<CollectionSummary>,
    pub page: CollectionPageInfo,
}

#[derive(Debug, Clone)]
pub struct CollectionItemsPayload {
    pub version: CollectionVersion,
    pub items: Vec<CollectionMember>,
    pub page: CollectionPageInfo,
    pub materialization: CollectionMaterializationStatus,
}

#[derive(Debug, Clone)]
pub struct CollectionRefreshPayload {
    pub materialization: CollectionMaterializationStatus,
    pub version: CollectionVersion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectionItemMoveDirection {
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum CollectionOperation {
    List,
    Create,
    Detail(CollectionId),
    EditRead(CollectionId),
    Ordered(CollectionId),
    OrderedDirectory,
    Items(CollectionId),
    Refresh(CollectionId),
    Picker(CollectionId),
    Mutation(CollectionId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CollectionAccount {
    user: Option<Uuid>,
    authenticated: bool,
    server: String,
    api_identity: usize,
}

#[derive(Debug, Default)]
pub(crate) struct CollectionAsyncState {
    account: Option<CollectionAccount>,
    requests: HashMap<CollectionOperation, Uuid>,
    metadata_reload: HashSet<CollectionId>,
    directory: Option<DirectoryRead>,
    picker: Option<ordered::Picker>,
    // Account-scoped, and useful only after rereading the directory.
    last_addition: Option<CollectionId>,
    item_cursors: HashMap<CollectionId, paging::Read>,
}

/// Empty directories publish pages immediately. A refresh of an existing
/// directory keeps the old ordered list intact until its replacement is
/// complete. Each page is its own generation- and account-guarded request.
#[derive(Debug, Default)]
struct DirectoryRead {
    cursors: HashSet<String>,
    replacement: Option<Vec<CollectionSummary>>,
}
impl DirectoryRead {
    fn advance(
        &mut self,
        page: &CollectionPageInfo,
    ) -> Result<Option<String>, String> {
        match page.next_cursor.as_ref() {
            None => Ok(None),
            Some(cursor) if !cursor.is_empty() && self.cursors.insert(cursor.clone()) => Ok(Some(cursor.clone())),
            Some(_) => Err("The server repeated a collections page. Retry to refresh the list.".into()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CollectionRequest {
    operation: CollectionOperation,
    generation: Uuid,
    account: CollectionAccount,
}

fn collection_account(state: &State) -> CollectionAccount {
    let user = match &state.domains.auth.state.auth_flow {
        AuthenticationFlow::Authenticated { user, .. } => Some(user.id),
        _ => None,
    };
    CollectionAccount {
        user,
        authenticated: state.is_authenticated
            && state.domains.auth.state.is_authenticated,
        server: state.server_url.clone(),
        api_identity: Arc::as_ptr(&state.api_service) as *const () as usize,
    }
}

/// Revoke callbacks before logout cleanup is queued, including same-user relogin.
pub(crate) fn reset_collection_session(state: &mut State) {
    if let Some(TabState::Collections(tab)) =
        state.tab_manager.get_tab_mut(TabId::Collections)
    {
        **tab = CollectionsTabState::new();
    }
}

fn sync_collection_account(state: &mut State) {
    let current = collection_account(state);
    let tab = collections_tab_mut(state);
    if tab
        .async_state
        .account
        .as_ref()
        .is_some_and(|old| old != &current)
    {
        // Do not retain one account's drafts, cache or busy flags in another session.
        *tab = CollectionsTabState::new();
    }
    tab.async_state.account = Some(current);
}

fn begin_collection_request(
    state: &mut State,
    operation: CollectionOperation,
) -> CollectionRequest {
    sync_collection_account(state);
    let account = collection_account(state);
    let generation = Uuid::new_v4();
    collections_tab_mut(state)
        .async_state
        .requests
        .insert(operation, generation);
    CollectionRequest {
        operation,
        generation,
        account,
    }
}

fn guarded_collection_task(
    state: &mut State,
    operation: CollectionOperation,
    task: Task<DomainMessage>,
) -> Task<DomainMessage> {
    let request = begin_collection_request(state, operation);
    task.map(move |message| match message {
        DomainMessage::Ui(UiMessage::Collections(completion)) => {
            DomainMessage::Ui(
                CollectionsMessage::RequestCompleted {
                    request: request.clone(),
                    completion: Box::new(completion),
                }
                .into(),
            )
        }
        other => other,
    })
}

fn collection_mutation_pending(state: &State, id: CollectionId) -> bool {
    collections_tab(state).is_some_and(|tab| {
        tab.edit_forms
            .get(&id)
            .is_some_and(|form| form.saving || form.archiving)
            || tab
                .picker_states
                .get(&id)
                .is_some_and(|picker| picker.adding.is_some())
            || tab
                .item_action_states
                .get(&id)
                .is_some_and(|action| action.in_flight.is_some())
    })
}

#[derive(Debug, Clone)]
pub enum CollectionsMessage {
    Ordered(ordered::Action),
    HydratedMemberAction { collection_id: CollectionId, item_key: CollectionMemberKey, play: bool, visit: Uuid },
    EnsureMemberMedia(CollectionId),
    MemberMediaScrolled(CollectionId, iced::widget::scrollable::Viewport),
    MemberMediaLoaded { collection_id: CollectionId, flight: hydration::HydrationFlight, result: Result<ferrex_player_api::media_references::ReferenceHydrationResponse, String> },
    Toolbar {
        collection_id: CollectionId,
        action: state::CollectionToolbarAction,
    },
    Candidates {collection_id:CollectionId,action:candidates::CandidateAction},
    CandidateSeedLoaded { collection_id: CollectionId, generation: Uuid, result: Result<candidates::CandidateSeed, String> },
    CandidatesLoaded {collection_id:CollectionId,generation:Uuid,query:String,result:Result<Vec<CollectionPickerItem>,String>},
    QualifiedEditSnapshotLoaded {collection_id:CollectionId,generation:Uuid,result:Result<(ferrex_player_api::collection_authoring::CollectionAuthoringSession,ferrex_player_api::collection_authoring::QualifiedCollectionEditSnapshot,Option<ferrex_player_api::collection_authoring::StoredAuthoringWrite>),String>},
    EditsReadbackLoaded {collection_id:CollectionId,generation:Uuid,operation:Uuid,result:Result<readback::Readback,String>},
    /// Asks once more for the titles of the last save.
    ReadSavedTitles(CollectionId),
    SubmitEdits(CollectionId),
    CheckEditsResult(CollectionId),
    RetryEditsOriginal(CollectionId),
    StagePickerItem { collection_id: CollectionId, item: CollectionPickerItem },
    EditsCompleted {collection_id:CollectionId,generation:Uuid,operation:Uuid,result:Result<authoring::WriteOutcome,authoring::SubmitFailure>},
    BeginBrowseSave(ferrex_player_api::collection_authoring::BrowseCollectionInput),
    BrowseSaveTitleChanged(String),
    CancelBrowseSave,
    SubmitBrowseSave,
    CheckBrowseSaveResult,
    RetryBrowseSaveOriginal,
    OpenBrowseSaved,
    BrowseSaveFocusNext(bool),
    BrowseSaveLoaded { generation: Uuid, result: Result<authoring::BrowseReady, String> },
    BrowseSaveCompleted { generation: Uuid, operation: Uuid, result: Result<authoring::WriteOutcome, authoring::SubmitFailure> },
    LoadEditSnapshot(CollectionId),
    EditSnapshotLoaded { collection_id: CollectionId, result: Result<(ferrex_player_api::collection_authoring::CollectionAuthoringSession, ferrex_player_api::collection_authoring::CollectionEditableSnapshot, Option<ferrex_player_api::collection_authoring::StoredAuthoringWrite>), String> },
    ChangeViewMode {
        collection_id: CollectionId,
        mode: crate::domains::ui::views::library_surface::ViewMode,
    },
    MemberAction {
        collection_id: CollectionId,
        item_key: CollectionMemberKey,
        play: bool,
    },
    Workspace {
        collection_id: CollectionId,
        command: commands::CollectionWorkspaceCommand,
    },
    RequestCompleted {
        request: CollectionRequest,
        completion: Box<CollectionsMessage>,
    },
    Refresh,
    Retry,
    Loaded(Result<CollectionListPayload, String>),
    DetailLoaded {
        collection_id: CollectionId,
        result: Result<CollectionDetail, String>,
    },
    RetryDetailItems(CollectionId),
    LoadMoreItems(CollectionId),
    ItemsLoaded {
        collection_id: CollectionId,
        append: bool,
        result: Result<CollectionItemsPayload, String>,
    },
    RefreshMaterialization(CollectionId),
    MaterializationRefreshed {
        collection_id: CollectionId,
        result: Result<CollectionRefreshPayload, String>,
    },
    ToggleCreateForm,
    ToggleEditor(CollectionId),
    ToggleDetails(CollectionId),
    CreateTitleChanged(String),
    CreateDescriptionChanged(String),
    CreateScopeChanged(CollectionMediaScopeChoice),
    SubmitCreate,
    CreateCompleted(Result<CollectionDetail, String>),
    EditTitleChanged(CollectionId, String),
    EditDescriptionChanged(CollectionId, String),
    EditScopeChanged(CollectionId, CollectionMediaScopeChoice),
    SaveMetadata(CollectionId),
    MetadataSaved {
        collection_id: CollectionId,
        result: Result<UpdateCollectionResponse, String>,
    },
    Archive(CollectionId),
    ArchiveCompleted {
        collection_id: CollectionId,
        result: Result<ArchiveCollectionResponse, String>,
    },
    ReloadAfterConflict(CollectionId),
    PickerQueryChanged(CollectionId, String),
    SearchPicker(CollectionId),
    PickerSearchLoaded {
        collection_id: CollectionId,
        result: Result<Vec<CollectionPickerItem>, String>,
    },
    AddPickerItem {
        collection_id: CollectionId,
        item: CollectionPickerItem,
    },
    PickerItemAdded {
        collection_id: CollectionId,
        result: Result<ManualAddCollectionItemsResponse, String>,
    },
    RemoveItem {
        collection_id: CollectionId,
        item_key: CollectionMemberKey,
    },
    ItemRemoved {
        collection_id: CollectionId,
        result: Result<ManualRemoveCollectionItemsResponse, String>,
    },
    MoveItem {
        collection_id: CollectionId,
        item_key: CollectionMemberKey,
        direction: CollectionItemMoveDirection,
    },
    ItemReordered {
        collection_id: CollectionId,
        result: Result<ManualReorderCollectionItemsResponse, String>,
    },
}

impl From<CollectionsMessage> for UiMessage {
    fn from(message: CollectionsMessage) -> Self {
        UiMessage::Collections(message)
    }
}

impl CollectionsMessage {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Ordered(_) => "UI::OrderedCollection",
            Self::Candidates { .. }
            | Self::CandidatesLoaded { .. }
            | Self::CandidateSeedLoaded { .. } => "UI::CollectionCandidates",
            Self::QualifiedEditSnapshotLoaded { .. } => {
                "UI::CollectionQualifiedEditSnapshot"
            }
            Self::EditsReadbackLoaded { .. } => "UI::CollectionSaveReadback",
            Self::ReadSavedTitles(_) => "UI::CollectionReadSavedTitles",
            Self::Toolbar { .. } => "UI::CollectionToolbar",
            Self::SubmitEdits(_)
            | Self::CheckEditsResult(_)
            | Self::RetryEditsOriginal(_)
            | Self::EditsCompleted { .. }
            | Self::StagePickerItem { .. } => "UI::CollectionStagedSave",
            Self::BeginBrowseSave(_)
            | Self::BrowseSaveTitleChanged(_)
            | Self::CancelBrowseSave
            | Self::SubmitBrowseSave
            | Self::CheckBrowseSaveResult
            | Self::RetryBrowseSaveOriginal
            | Self::OpenBrowseSaved
            | Self::BrowseSaveFocusNext(_)
            | Self::BrowseSaveLoaded { .. }
            | Self::BrowseSaveCompleted { .. } => "UI::BrowseCollectionSave",
            Self::LoadEditSnapshot(_) => "UI::CollectionEditSnapshot",
            Self::EditSnapshotLoaded { .. } => {
                "UI::CollectionEditSnapshotLoaded"
            }
            Self::ChangeViewMode { .. } => "UI::CollectionViewMode",
            Self::EnsureMemberMedia(_) => "UI::CollectionEnsureMemberMedia",
            Self::MemberMediaScrolled(..) => {
                "UI::CollectionMemberMediaScrolled"
            }
            Self::MemberMediaLoaded { .. } => "UI::CollectionMemberMediaLoaded",
            Self::MemberAction { .. } => "UI::CollectionMemberAction",
            Self::HydratedMemberAction { .. } => {
                "UI::CollectionHydratedMemberAction"
            }
            Self::Workspace { .. } => "UI::CollectionWorkspace",
            Self::RequestCompleted { completion, .. } => completion.name(),
            Self::Refresh => "UI::CollectionsRefresh",
            Self::Retry => "UI::CollectionsRetry",
            Self::Loaded(_) => "UI::CollectionsLoaded",
            Self::DetailLoaded { .. } => "UI::CollectionDetailLoaded",
            Self::RetryDetailItems(_) => "UI::CollectionItemsRetry",
            Self::LoadMoreItems(_) => "UI::CollectionItemsLoadMore",
            Self::ItemsLoaded { .. } => "UI::CollectionItemsLoaded",
            Self::RefreshMaterialization(_) => {
                "UI::CollectionRefreshMaterialization"
            }
            Self::MaterializationRefreshed { .. } => {
                "UI::CollectionMaterializationRefreshed"
            }
            Self::ToggleCreateForm => "UI::CollectionToggleCreateForm",
            Self::ToggleEditor(_) => "UI::CollectionToggleEditor",
            Self::ToggleDetails(_) => "UI::CollectionToggleDetails",
            Self::CreateTitleChanged(_) => "UI::CollectionCreateTitleChanged",
            Self::CreateDescriptionChanged(_) => {
                "UI::CollectionCreateDescriptionChanged"
            }
            Self::CreateScopeChanged(_) => "UI::CollectionCreateScopeChanged",
            Self::SubmitCreate => "UI::CollectionCreateSubmit",
            Self::CreateCompleted(_) => "UI::CollectionCreateCompleted",
            Self::EditTitleChanged(_, _) => "UI::CollectionEditTitleChanged",
            Self::EditDescriptionChanged(_, _) => {
                "UI::CollectionEditDescriptionChanged"
            }
            Self::EditScopeChanged(_, _) => "UI::CollectionEditScopeChanged",
            Self::SaveMetadata(_) => "UI::CollectionSaveMetadata",
            Self::MetadataSaved { .. } => "UI::CollectionMetadataSaved",
            Self::Archive(_) => "UI::CollectionArchive",
            Self::ArchiveCompleted { .. } => "UI::CollectionArchiveCompleted",
            Self::ReloadAfterConflict(_) => "UI::CollectionReloadAfterConflict",
            Self::PickerQueryChanged(_, _) => {
                "UI::CollectionPickerQueryChanged"
            }
            Self::SearchPicker(_) => "UI::CollectionPickerSearch",
            Self::PickerSearchLoaded { .. } => {
                "UI::CollectionPickerSearchLoaded"
            }
            Self::AddPickerItem { .. } => "UI::CollectionPickerAddItem",
            Self::PickerItemAdded { .. } => "UI::CollectionPickerItemAdded",
            Self::RemoveItem { .. } => "UI::CollectionRemoveItem",
            Self::ItemRemoved { .. } => "UI::CollectionItemRemoved",
            Self::MoveItem { .. } => "UI::CollectionMoveItem",
            Self::ItemReordered { .. } => "UI::CollectionItemReordered",
        }
    }
}

pub async fn load_collection_summaries(
    api_service: Arc<dyn ApiService>,
) -> Result<CollectionListPayload, String> {
    let mut read = DirectoryRead::default();
    let mut summaries = Vec::new();
    let mut cursor = None;
    loop {
        let payload = load_directory_page(api_service.clone(), cursor).await?;
        cursor = read.advance(&payload.page)?;
        summaries.extend(payload.summaries);
        if cursor.is_none() {
            return Ok(CollectionListPayload {
                summaries,
                page: payload.page,
            });
        }
    }
}

async fn load_directory_page(
    api_service: Arc<dyn ApiService>,
    cursor: Option<String>,
) -> Result<CollectionListPayload, String> {
    let response = api_service
        .list_collections(ListCollectionsRequest {
            page: CollectionPagination {
                cursor,
                limit: DEFAULT_COLLECTION_PAGE_LIMIT
                    .min(MAX_COLLECTION_PAGE_LIMIT),
            },
            include_archived: false,
            include_item_counts: true,
            ..Default::default()
        })
        .await
        .map_err(|error| error.to_string())?;
    Ok(CollectionListPayload {
        summaries: response.collections,
        page: response.page,
    })
}

pub async fn load_collection_detail(
    api_service: Arc<dyn ApiService>,
    collection_id: CollectionId,
) -> Result<CollectionDetail, String> {
    api_service
        .get_collection_detail(
            collection_id,
            GetCollectionDetailRequest {
                include_rule: true,
                include_items_preview: true,
                include_shelf_placements: true,
            },
        )
        .await
        .map(|response| response.collection)
        .map_err(|error| error.to_string())
}

pub async fn load_collection_items(
    api_service: Arc<dyn ApiService>,
    collection_id: CollectionId,
    cursor: Option<String>,
) -> Result<CollectionItemsPayload, String> {
    // Keep the first paint quick. Use the server's larger, bounded page
    // size for continuations, especially when ordering all the titles.
    let page_limit = if cursor.is_some() {
        MAX_COLLECTION_PAGE_LIMIT
    } else {
        DEFAULT_COLLECTION_PAGE_LIMIT.min(MAX_COLLECTION_PAGE_LIMIT)
    };
    api_service
        .list_collection_items(
            collection_id,
            ListCollectionItemsRequest {
                page: CollectionPagination {
                    cursor,
                    limit: page_limit,
                },
                availability: None,
            },
        )
        .await
        .map_err(|error| error.to_string())
        .and_then(|response| {
            if response.collection_id != collection_id {
                return Err("Unexpected collection in title list".into());
            }
            Ok(CollectionItemsPayload {
                version: response.version,
                items: response.items,
                page: response.page,
                materialization: response.materialization,
            })
        })
}

pub async fn refresh_collection_materialization(
    api_service: Arc<dyn ApiService>,
    collection_id: CollectionId,
    expected_rule_hash: Option<String>,
) -> Result<CollectionRefreshPayload, String> {
    api_service
        .refresh_collection_rule(
            collection_id,
            RefreshCollectionRuleRequest {
                force: false,
                expected_rule_hash,
            },
        )
        .await
        .map(|response| CollectionRefreshPayload {
            materialization: response.materialization,
            version: response.version,
        })
        .map_err(|error| error.to_string())
}

pub async fn create_manual_collection(
    api_service: Arc<dyn ApiService>,
    request: CreateCollectionRequest,
) -> Result<CollectionDetail, String> {
    api_service
        .create_collection(request)
        .await
        .map(|response| response.collection)
        .map_err(|error| error.to_string())
}

pub async fn update_collection_metadata(
    api_service: Arc<dyn ApiService>,
    collection_id: CollectionId,
    request: UpdateCollectionRequest,
) -> Result<UpdateCollectionResponse, String> {
    api_service
        .update_collection(collection_id, request)
        .await
        .map_err(|error| error.to_string())
}

pub async fn archive_collection(
    api_service: Arc<dyn ApiService>,
    collection_id: CollectionId,
    request: ArchiveCollectionRequest,
) -> Result<ArchiveCollectionResponse, String> {
    api_service
        .archive_collection(collection_id, request)
        .await
        .map_err(|error| error.to_string())
}

pub async fn add_manual_collection_item(
    api_service: Arc<dyn ApiService>,
    collection_id: CollectionId,
    request: ManualAddCollectionItemsRequest,
) -> Result<ManualAddCollectionItemsResponse, String> {
    api_service
        .manual_add_collection_items(collection_id, request)
        .await
        .map_err(|error| error.to_string())
}

pub async fn remove_manual_collection_item(
    api_service: Arc<dyn ApiService>,
    collection_id: CollectionId,
    request: ManualRemoveCollectionItemsRequest,
) -> Result<ManualRemoveCollectionItemsResponse, String> {
    api_service
        .manual_remove_collection_items(collection_id, request)
        .await
        .map_err(|error| error.to_string())
}

pub async fn reorder_manual_collection_items(
    api_service: Arc<dyn ApiService>,
    collection_id: CollectionId,
    request: ManualReorderCollectionItemsRequest,
) -> Result<ManualReorderCollectionItemsResponse, String> {
    api_service
        .manual_reorder_collection_items(collection_id, request)
        .await
        .map_err(|error| error.to_string())
}

async fn search_collection_picker_scoped(
    search_service: Arc<SearchService>,
    query: String,
    scope: CollectionMediaScope,
) -> Result<Vec<CollectionPickerItem>, String> {
    search_collection_picker_filtered(
        search_service,
        query,
        scope,
        candidates::CandidateMediaType::AllAllowed,
    )
    .await
}
async fn search_collection_picker_filtered(
    search_service: Arc<SearchService>,
    query: String,
    scope: CollectionMediaScope,
    selected_type: candidates::CandidateMediaType,
) -> Result<Vec<CollectionPickerItem>, String> {
    if !selected_type.allowed_in(&scope) {
        return Ok(Vec::new());
    }
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let (library_ids, media_types) = match scope {
        CollectionMediaScope::All => (Vec::new(), Vec::new()),
        CollectionMediaScope::ExplicitItems { item_keys } => {
            if item_keys.is_empty() {
                return Ok(Vec::new());
            }
            (Vec::new(), Vec::new())
        }
        CollectionMediaScope::Types { media_types } => {
            (Vec::new(), media_types)
        }
        CollectionMediaScope::Library {
            library_id,
            media_types,
        } => (vec![library_id.0], media_types),
    };
    let media_types =
        selected_type.kind().map_or(media_types, |kind| vec![kind]);
    let media_type = match media_types.as_slice() {
        [CollectionMediaKind::Movie] => {
            Some(ferrex_core::query::types::MediaTypeFilter::Movie)
        }
        [CollectionMediaKind::Series] => {
            Some(ferrex_core::query::types::MediaTypeFilter::Series)
        }
        [CollectionMediaKind::Season] => {
            Some(ferrex_core::query::types::MediaTypeFilter::Season)
        }
        [CollectionMediaKind::Episode] => {
            Some(ferrex_core::query::types::MediaTypeFilter::Episode)
        }
        _ => None,
    };
    search_picker_with_filters(
        search_service,
        query,
        ferrex_core::query::types::MediaFilters {
            media_type,
            library_ids,
            ..Default::default()
        },
    )
    .await
}

/// Scope the query before the shared result limit, so matches outside
/// the selected libraries cannot crowd out eligible titles.
pub(super) async fn search_picker_with_filters(
    search_service: Arc<SearchService>,
    query: &str,
    filters: ferrex_core::query::types::MediaFilters,
) -> Result<Vec<CollectionPickerItem>, String> {
    search_service
        .search_page_with_filters(
            query,
            &[SearchField::Title],
            None,
            filters,
            true,
            50,
            None,
        )
        .await
        .map(|page| {
            page.results
                .into_iter()
                .filter_map(collection_picker_item_from_search)
                .collect()
        })
        .map_err(|error| error.to_string())
}

pub fn update_collections_ui(
    state: &mut State,
    message: CollectionsMessage,
) -> DomainUpdateResult {
    sync_collection_account(state);
    if let CollectionsMessage::Ordered(ordered::Action::Play {
        collection_id,
        revision,
    }) = &message
    {
        return super::playback_ui::orders::play_collection(
            state,
            *collection_id,
            *revision,
        );
    }
    match message {
        CollectionsMessage::Ordered(action) => ordered::update(state, action),
        CollectionsMessage::Toolbar {
            collection_id,
            action,
        } => {
            use crate::domains::ui::views::library_surface::{self, SurfaceId};
            use state::{
                CollectionToolbarAction as A, CollectionToolbarPanel as P,
            };
            let mode = library_surface::retained(state)
                .preferences
                .mode(SurfaceId::Collection(collection_id));
            let Some(workspace) = collections_tab_mut(state)
                .workspaces
                .get_mut(&collection_id)
            else {
                return DomainUpdateResult::task(Task::none());
            };
            let focus = |target| {
                iced::advanced::widget::operate(FocusCollectionMember {
                    target: iced::widget::Id::from(target),
                    entering: false,
                    inside: false,
                    focused: false,
                })
                .map(|_| DomainMessage::NoOp)
            };
            let task = match action {
                A::Open(panel) => {
                    if workspace.toolbar_panel.is_none() {
                        workspace.toolbar_origin = Some(panel);
                    }
                    workspace.toolbar_panel = Some(panel);
                    let initial = if panel == P::OriginalSave {
                        iced::widget::operation::focus(iced::widget::Id::new(
                            "collection-toolbar-panel-close",
                        ))
                    } else if matches!(panel, P::Query | P::Rename) {
                        iced::widget::operation::focus(iced::widget::Id::new(
                            if panel == P::Query {
                                "collection-title-filter"
                            } else {
                                "collection-draft-title"
                            },
                        ))
                    } else {
                        focus("collection-toolbar-panel-scroll")
                    };
                    initial.chain(iced::advanced::widget::operate(
                        ferrex_player_kit::focus::reveal(),
                    ))
                }
                A::Close => close_toolbar(workspace, mode),
                A::FocusNext(backwards) => {
                    use ferrex_player_kit::focus::{next, previous};
                    use iced::advanced::widget::{operate, operation::scope};
                    let panel =
                        iced::widget::Id::new("collection-toolbar-panel");
                    match (workspace.toolbar_panel, backwards) {
                        (None, _) => Task::none(),
                        (Some(_), true) => operate(scope(panel, previous())),
                        (Some(_), false) => operate(scope(panel, next())),
                    }
                }
                A::CheckOriginal => {
                    if !workspace.write.as_ref().is_some_and(|w| {
                        matches!(
                            w.phase,
                            authoring::CollectionWritePhase::Unknown
                        )
                    }) {
                        return DomainUpdateResult::task(Task::none());
                    }
                    if workspace.toolbar_panel.is_none() {
                        workspace.toolbar_origin = Some(P::OriginalSave);
                    }
                    workspace.toolbar_panel = Some(P::OriginalSave);
                    Task::batch([
                        iced::widget::operation::focus(iced::widget::Id::new(
                            "collection-toolbar-panel-close",
                        )),
                        Task::done(DomainMessage::Ui(
                            CollectionsMessage::CheckEditsResult(collection_id)
                                .into(),
                        )),
                    ])
                }
            };
            DomainUpdateResult::task(task)
        }
        CollectionsMessage::Candidates {
            collection_id,
            action,
        } => candidates::update(state, collection_id, action),
        CollectionsMessage::CandidateSeedLoaded {
            collection_id,
            generation,
            result,
        } => candidates::seed_loaded(state, collection_id, generation, result),
        CollectionsMessage::CandidatesLoaded {
            collection_id,
            generation,
            query,
            result,
        } => {
            candidates::loaded(state, collection_id, generation, query, result)
        }
        CollectionsMessage::EditsReadbackLoaded {
            collection_id,
            generation,
            operation,
            result,
        } => readback::loaded(
            state,
            collection_id,
            generation,
            operation,
            result,
        ),
        CollectionsMessage::ReadSavedTitles(id) => readback::again(state, id),
        CollectionsMessage::QualifiedEditSnapshotLoaded {
            collection_id,
            generation,
            result,
        } => {
            let current = collections_tab(state)
                .and_then(|t| t.workspaces.get(&collection_id))
                .is_some_and(|w| {
                    w.edit_loading
                        && w.edit_generation == Some(generation)
                        && !w.is_editing()
                });
            if !current {
                return DomainUpdateResult::task(Task::none());
            }
            let qualified = result.as_ref().ok().map(|(_, q, _)| q.clone());
            let result = result.map(|(session, q, pending)| {
                (session, q.snapshot().clone(), pending)
            });
            let update = update_collections_ui(
                state,
                CollectionsMessage::EditSnapshotLoaded {
                    collection_id,
                    result,
                },
            );
            if let Some(w) = collections_tab_mut(state)
                .workspaces
                .get_mut(&collection_id)
                .filter(|w| w.error.is_none() && w.is_editing())
            {
                w.qualified_source = qualified;
            }
            update
        }
        message @ (CollectionsMessage::SubmitEdits(_)
        | CollectionsMessage::CheckEditsResult(_)
        | CollectionsMessage::RetryEditsOriginal(_)
        | CollectionsMessage::EditsCompleted { .. }) => {
            authoring::update_edits(state, message)
        }
        CollectionsMessage::StagePickerItem {
            collection_id,
            item,
        } => {
            let valid = collections_tab(state)
                .and_then(|tab| tab.picker_states.get(&collection_id))
                .is_some_and(|picker| {
                    picker.results.iter().any(|candidate| candidate == &item)
                });
            if !valid {
                return DomainUpdateResult::task(Task::none());
            }
            let mut member =
                CollectionMember::new(item.media_id, item.title, 0);
            member.item_key =
                CollectionMemberKey::new(format!("added:{}", Uuid::new_v4()));
            update_collections_ui(
                state,
                CollectionsMessage::Workspace {
                    collection_id,
                    command: commands::CollectionWorkspaceCommand::Add(member),
                },
            )
        }
        message @ (CollectionsMessage::BeginBrowseSave(_)
        | CollectionsMessage::BrowseSaveTitleChanged(_)
        | CollectionsMessage::CancelBrowseSave
        | CollectionsMessage::SubmitBrowseSave
        | CollectionsMessage::CheckBrowseSaveResult
        | CollectionsMessage::RetryBrowseSaveOriginal
        | CollectionsMessage::OpenBrowseSaved
        | CollectionsMessage::BrowseSaveFocusNext(_)
        | CollectionsMessage::BrowseSaveLoaded { .. }
        | CollectionsMessage::BrowseSaveCompleted { .. }) => {
            authoring::update_browse(state, message)
        }
        CollectionsMessage::LoadEditSnapshot(collection_id) => {
            let allowed = collections_tab(state)
                .and_then(|tab| collection_summary_for(tab, collection_id))
                .is_some_and(|summary| can_edit_collection(state, summary));
            let Some(authority) = state
                .content_access
                .as_ref()
                .filter(|authority| authority.is_current(crate::host_now()))
            else {
                return DomainUpdateResult::task(Task::none());
            };
            if !allowed {
                return DomainUpdateResult::task(Task::none());
            }
            let capture = state.api_service.collection_authoring_session(
                authority.account_id,
                authority.server_id,
            );
            let workspace = collections_tab_mut(state)
                .workspaces
                .entry(collection_id)
                .or_default();
            if workspace.edit_loading || workspace.is_editing() {
                return DomainUpdateResult::task(Task::none());
            }
            let generation = Uuid::new_v4();
            workspace.edit_generation = Some(generation);
            workspace.edit_loading = true;
            workspace.error = None;
            let task = Task::perform(
                async move {
                    let session = capture
                        .await
                        .map_err(commands::authoring_error_message)?;
                    let snapshot = session
                        .qualified_snapshot(collection_id)
                        .await
                        .map_err(commands::authoring_error_message)?;
                    let scope = recovery::Scope {
                        origin: session
                            .storage_origin()
                            .map_err(commands::authoring_error_message)?,
                        server: session.authority().server_id,
                        account: session.account_id(),
                    };
                    let pending = authoring::pending(scope)
                        .await?
                        .into_iter()
                        .find(|record| {
                            record.intent.collection_id() == Some(collection_id)
                                && matches!(
                                    record.phase,
                                    recovery::Phase::Dispatching
                                )
                        })
                        .map(|record| record.intent);
                    Ok((session, snapshot, pending))
                },
                move |result| {
                    DomainMessage::Ui(
                        CollectionsMessage::QualifiedEditSnapshotLoaded {
                            collection_id,
                            generation,
                            result,
                        }
                        .into(),
                    )
                },
            );
            DomainUpdateResult::task(guarded_collection_task(
                state,
                CollectionOperation::EditRead(collection_id),
                task,
            ))
        }

        CollectionsMessage::EditSnapshotLoaded {
            collection_id,
            result,
        } => {
            let presentation = crate::domains::ui::views::library_surface::retained(state).surfaces
                .get(&crate::domains::ui::views::library_surface::SurfaceId::Collection(collection_id))
                .map(|surface| self::state::CollectionPresentationReturn { scroll_y:surface.scroll_y, anchor:surface.anchor.as_ref().map(|key| key.0.clone()), focused:surface.focused.as_ref().map(|key| key.0.clone()) });
            let edit_authority =
                crate::common::messages::ContentTaskAuthority::capture(state);
            if let Some(workspace) = collections_tab_mut(state)
                .workspaces
                .get_mut(&collection_id)
            {
                workspace.edit_loading = false;
                workspace.error = match result {
                    Ok((session, snapshot, pending)) => {
                        if let (Some(intent), Some(authority)) =
                            (pending, edit_authority)
                        {
                            workspace.write = Some(
                                authoring::CollectionWrite {
                                    generation: Uuid::new_v4(),
                                    draft_generation: None,
                                    original_title: None,
                                    original_actions: vec![],
                                    authority,
                                    intent,
                                    phase:
                                        authoring::CollectionWritePhase::Unknown,
                                },
                            );
                        }
                        let result = workspace
                            .install_edit_snapshot(snapshot, session)
                            .and_then(|_| workspace.begin_edit());
                        if result.is_ok() {
                            workspace.presentation_return = presentation;
                        }
                        result.err().map(str::to_owned)
                    }
                    Err(error) => Some(error),
                };
            }
            // A complete edit base supersedes even an in-flight automatic
            // page. A late response must never replace it or stale the draft.
            let tab = collections_tab_mut(state);
            if tab
                .workspaces
                .get(&collection_id)
                .is_some_and(|w| w.is_editing())
            {
                tab.async_state
                    .requests
                    .remove(&CollectionOperation::Items(collection_id));
                tab.async_state.item_cursors.remove(&collection_id);
                if let Some(items) = tab.item_states.get_mut(&collection_id) {
                    items.load_state = CollectionItemsLoadState::Loaded;
                }
            }
            DomainUpdateResult::task(member_media::ensure_presentation(
                state,
                collection_id,
            ))
        }
        CollectionsMessage::ChangeViewMode {
            collection_id,
            mode,
        } => {
            use crate::domains::ui::{
                library_ui::{LibraryUiMessage, update_library_ui},
                views::{
                    collections::geometry,
                    library_surface::{self, ItemKey, SurfaceId},
                },
            };
            let id = SurfaceId::Collection(collection_id);
            let shown = library_surface::retained(state).preferences.mode(id);
            let old = geometry(state, shown);
            let new = geometry(state, mode);
            let scroll_y = library_surface::retained(state)
                .surfaces
                .get(&id)
                .map_or(0.0, |s| s.scroll_y);
            let (first, anchor) = collections_tab(state)
                .and_then(|tab| tab.workspaces.get(&collection_id))
                .and_then(|w| w.library_input())
                .map_or((0, None), |input| {
                    let first = ((scroll_y / old.row_height).floor().max(0.0)
                        as usize
                        * old.columns)
                        .min(input.rows.len().saturating_sub(1));
                    (
                        first,
                        input.rows.get(first).map(|member| {
                            ItemKey(format!(
                                "collection:{collection_id}:{}",
                                member.item_key
                            ))
                        }),
                    )
                });
            let surface = library_surface::retained_mut(state).surface_mut(id);
            surface.anchor = anchor;
            surface.scroll_y = (first / new.columns) as f32 * new.row_height;
            let scroll = iced::widget::operation::scroll_to(
                surface.scroll_id.clone(),
                AbsoluteOffset {
                    x: 0.0,
                    y: surface.scroll_y,
                },
            );
            let result = update_library_ui(
                state,
                LibraryUiMessage::SetViewMode(id, mode),
            );
            let focus = collections_tab_mut(state)
                .workspaces
                .get_mut(&collection_id)
                .map_or_else(Task::none, |w| close_toolbar(w, mode));
            DomainUpdateResult::with_events(
                Task::batch([
                    result.task,
                    focus,
                    scroll,
                    member_media::ensure_presentation(state, collection_id),
                ]),
                result.events,
            )
        }
        CollectionsMessage::HydratedMemberAction {
            collection_id,
            item_key,
            play,
            visit,
        } => {
            if !collections_tab(state)
                .and_then(|t| t.workspaces.get(&collection_id))
                .is_some_and(|w| w.media_hydration.visit == visit)
            {
                return DomainUpdateResult::task(Task::none());
            }
            update_collections_ui(
                state,
                CollectionsMessage::MemberAction {
                    collection_id,
                    item_key,
                    play,
                },
            )
        }
        CollectionsMessage::EnsureMemberMedia(id) => DomainUpdateResult::task(
            member_media::ensure_presentation(state, id),
        ),
        CollectionsMessage::MemberMediaScrolled(id, viewport) => {
            crate::domains::ui::views::library_surface::retained_mut(state).surface_mut(crate::domains::ui::views::library_surface::SurfaceId::Collection(id)).scrolled(viewport);
            DomainUpdateResult::task(member_media::ensure_presentation(
                state, id,
            ))
        }
        CollectionsMessage::MemberMediaLoaded {
            collection_id,
            flight,
            result,
        } => hydration::loaded(state, collection_id, flight, result),
        CollectionsMessage::MemberAction {
            collection_id,
            item_key,
            play,
        } => {
            let Some(media) =
                member_media::enabled_member(state, collection_id, &item_key)
            else {
                return DomainUpdateResult::task(Task::none());
            };
            if let Some(workspace) = collections_tab(state)
                .and_then(|tab| tab.workspaces.get(&collection_id))
                && workspace
                    .library_input()
                    .and_then(|input| input.rows.get_by_key(&item_key))
                    .is_some_and(|member| member.catalog.is_some())
            {
                let visit = workspace.media_hydration.visit;
                return DomainUpdateResult::task(
                    super::catalog::member::lookup(
                        state,
                        collection_id,
                        item_key,
                        media,
                        play,
                        visit,
                    )
                    .unwrap_or_default(),
                );
            }
            if member_media::resolve(state, collection_id, media).is_none() {
                return DomainUpdateResult::task(hydration::start_action(
                    state,
                    collection_id,
                    item_key,
                    play,
                ));
            }
            use crate::domains::ui::{
                playback_ui::PlaybackMessage,
                shell_ui::UiShellMessage,
                views::library_surface::{self, ItemKey, SurfaceId},
            };
            library_surface::retained_mut(state)
                .surface_mut(SurfaceId::Collection(collection_id))
                .focused =
                Some(ItemKey(format!("collection:{collection_id}:{item_key}")));
            if let Some(workspace) = collections_tab_mut(state)
                .workspaces
                .get_mut(&collection_id)
            {
                workspace.return_action = Some((item_key, play));
            }
            let action: UiMessage = match (media, play) {
                (MediaID::Movie(_), true) => {
                    PlaybackMessage::PlayMediaWithId(media).into()
                }
                (MediaID::Series(id), true) => {
                    PlaybackMessage::PlaySeriesNextEpisode(id).into()
                }
                (MediaID::Movie(id), false) => {
                    UiShellMessage::ViewMovieDetails(id).into()
                }
                (MediaID::Series(id), false) => {
                    UiShellMessage::ViewTvShow(id).into()
                }
                (MediaID::Episode(id), false) => {
                    UiShellMessage::ViewEpisode(id).into()
                }
                _ => return DomainUpdateResult::task(Task::none()),
            };
            DomainUpdateResult::task(Task::done(DomainMessage::Ui(action)))
        }
        CollectionsMessage::Workspace {
            collection_id,
            command,
        } => {
            let edits = matches!(
                &command,
                commands::CollectionWorkspaceCommand::BeginEdit
                    | commands::CollectionWorkspaceCommand::Undo
                    | commands::CollectionWorkspaceCommand::Title(_)
                    | commands::CollectionWorkspaceCommand::CandidateMediaType(
                        _
                    )
                    | commands::CollectionWorkspaceCommand::ClearOverlay(_)
                    | commands::CollectionWorkspaceCommand::Add(_)
                    | commands::CollectionWorkspaceCommand::Remove(_)
                    | commands::CollectionWorkspaceCommand::RemoveSelected
                    | commands::CollectionWorkspaceCommand::Move { .. }
            );
            if edits
                && !collections_tab(state)
                    .and_then(|tab| collection_summary_for(tab, collection_id))
                    .is_some_and(|summary| can_edit_collection(state, summary))
            {
                return DomainUpdateResult::task(Task::none());
            }
            if (edits
                || matches!(
                    &command,
                    commands::CollectionWorkspaceCommand::CancelEdit
                ))
                && collections_tab(state)
                    .and_then(|t| t.workspaces.get(&collection_id))
                    .and_then(|w| w.write.as_ref())
                    .is_some_and(|w| {
                        matches!(
                            w.phase,
                            authoring::CollectionWritePhase::Submitting
                                | authoring::CollectionWritePhase::Unknown
                        )
                    })
            {
                return DomainUpdateResult::task(Task::none());
            }
            use crate::domains::ui::views::library_surface::{
                self, ItemKey, SurfaceId,
            };
            let surface_id = SurfaceId::Collection(collection_id);
            let reset = matches!(
                &command,
                commands::CollectionWorkspaceCommand::Query(_)
                    | commands::CollectionWorkspaceCommand::Order(_)
                    | commands::CollectionWorkspaceCommand::MediaKind(_)
                    | commands::CollectionWorkspaceCommand::CandidateMediaType(
                        _
                    )
                    | commands::CollectionWorkspaceCommand::ResetView
            );
            let candidate_query = matches!(
                &command,
                commands::CollectionWorkspaceCommand::Query(_)
                    | commands::CollectionWorkspaceCommand::ResetView
                    | commands::CollectionWorkspaceCommand::CandidateMediaType(
                        _
                    )
            ) && collections_tab(state)
                .and_then(|t| t.workspaces.get(&collection_id))
                .is_some_and(|w| w.candidates.is_some());
            let cancel = matches!(
                &command,
                commands::CollectionWorkspaceCommand::CancelEdit
            );
            let preserve_candidate_selection = matches!(
                &command,
                commands::CollectionWorkspaceCommand::CandidateMediaType(_)
            );
            let candidate_return = if cancel {
                candidates::update(
                    state,
                    collection_id,
                    candidates::CandidateAction::Back,
                )
                .task
            } else {
                Task::none()
            };
            let mut restore = None;
            let mut focus = Task::none();
            let mode = library_surface::retained(state)
                .preferences
                .mode(surface_id);
            if let Some(workspace) = collections_tab_mut(state)
                .workspaces
                .get_mut(&collection_id)
            {
                if cancel {
                    restore = workspace.presentation_return.take();
                }
                // A single choice finishes a menu. Keep the search field
                // open for further typing, including clearing its last letter.
                let typing = matches!(
                    &command,
                    commands::CollectionWorkspaceCommand::Query(_)
                ) && workspace.toolbar_panel
                    == Some(self::state::CollectionToolbarPanel::Query);
                workspace.error =
                    workspace.update(command).err().map(str::to_owned);
                if reset && !typing && workspace.error.is_none() {
                    focus = close_toolbar(workspace, mode);
                }
            }
            let search = Task::batch([
                candidate_return,
                if candidate_query
                    && collections_tab(state)
                        .and_then(|t| t.workspaces.get(&collection_id))
                        .is_some_and(|w| w.error.is_none())
                {
                    if preserve_candidate_selection {
                        candidates::search_preserving_selection(
                            state,
                            collection_id,
                        )
                    } else {
                        candidates::search(state, collection_id)
                    }
                } else {
                    Task::none()
                },
            ]);
            if reset || restore.is_some() {
                crate::domains::ui::menu::update::leave_grid(state, surface_id);
                let surface = library_surface::retained_mut(state)
                    .surface_mut(surface_id);
                if let Some(restore) = restore {
                    surface.scroll_y = restore.scroll_y;
                    surface.anchor = restore.anchor.map(ItemKey);
                    surface.focused = restore.focused.map(ItemKey);
                } else {
                    surface.scroll_y = 0.0;
                    surface.anchor = None;
                }
                let scroll = iced::widget::operation::scroll_to(
                    surface.scroll_id.clone(),
                    AbsoluteOffset {
                        x: 0.0,
                        y: surface.scroll_y,
                    },
                );
                return DomainUpdateResult::task(Task::batch([
                    search,
                    focus,
                    scroll,
                    member_media::ensure_presentation(state, collection_id),
                ]));
            }
            DomainUpdateResult::task(Task::batch([
                search,
                member_media::ensure_presentation(state, collection_id),
            ]))
        }
        CollectionsMessage::RequestCompleted {
            request,
            completion,
        } => {
            let current = collection_account(state);
            let requests = &mut collections_tab_mut(state).async_state.requests;
            if request.account != current
                || requests.get(&request.operation) != Some(&request.generation)
            {
                return DomainUpdateResult::task(Task::none());
            }
            requests.remove(&request.operation);
            // Earlier cache reads must not roll back a newly acknowledged write.
            let successful_mutation = matches!(
                completion.as_ref(),
                CollectionsMessage::MetadataSaved { result: Ok(_), .. }
                    | CollectionsMessage::ArchiveCompleted {
                        result: Ok(_),
                        ..
                    }
                    | CollectionsMessage::PickerItemAdded { result: Ok(_), .. }
                    | CollectionsMessage::ItemRemoved { result: Ok(_), .. }
                    | CollectionsMessage::ItemReordered { result: Ok(_), .. }
            );
            if let CollectionOperation::Mutation(id) = request.operation
                && successful_mutation
            {
                let invalidated_list =
                    requests.remove(&CollectionOperation::List).is_some();
                requests.remove(&CollectionOperation::Detail(id));
                requests.remove(&CollectionOperation::Items(id));
                if invalidated_list {
                    let tab = collections_tab_mut(state);
                    tab.async_state.directory = None;
                    tab.load_state = CollectionsLoadState::NotLoaded;
                }
            }
            update_collections_ui(state, *completion)
        }
        CollectionsMessage::Refresh | CollectionsMessage::Retry => {
            DomainUpdateResult::task(start_collections_refresh(state))
        }
        CollectionsMessage::Loaded(result) => {
            let tab = collections_tab_mut(state);
            let mut read = tab.async_state.directory.take();
            let result = result.and_then(|page| {
                let next = match &mut read {
                    Some(read) => read.advance(&page.page)?,
                    None => None,
                };
                Ok((page, next))
            });
            let loaded = result.is_ok();
            match result {
                Ok((mut payload, next)) => {
                    if let Some(mut read) = read {
                        let summaries = read
                            .replacement
                            .as_mut()
                            .unwrap_or(&mut tab.summaries);
                        summaries.append(&mut payload.summaries);
                        if let Some(cursor) = next {
                            if read.replacement.is_none() {
                                tab.page = Some(payload.page);
                            }
                            tab.async_state.directory = Some(read);
                            return DomainUpdateResult::task(
                                request_directory_page(state, Some(cursor)),
                            );
                        }
                        payload.summaries =
                            read.replacement.unwrap_or_else(|| {
                                std::mem::take(&mut tab.summaries)
                            });
                    }
                    tab.mark_loaded(payload.summaries, payload.page);
                }
                Err(message) => tab.mark_error(message),
            }
            // Refresh also reconciles an open detail against the new directory
            // revision, through the same guarded detail/items reads as entry.
            let task = match state.domains.ui.state.view {
                ViewState::CollectionDetail { collection_id } if loaded => {
                    ensure_collection_detail_loaded(state, collection_id)
                }
                _ => Task::none(),
            };
            DomainUpdateResult::task(task)
        }
        CollectionsMessage::DetailLoaded {
            collection_id,
            result,
        } => {
            let tab = collections_tab_mut(state);
            match result {
                Ok(detail) => {
                    let replace_rejected_draft =
                        tab.async_state.metadata_reload.remove(&collection_id);
                    if replace_rejected_draft
                        && let Some(form) =
                            tab.edit_forms.get_mut(&collection_id)
                        && form.conflict
                        && !form.saving
                        && !form.archiving
                    {
                        form.is_dirty = false;
                    }
                    tab.mark_detail_loaded(detail);
                    observe_collection_workspace(tab, collection_id);
                }
                Err(message) => {
                    tab.async_state.metadata_reload.remove(&collection_id);
                    tab.mark_detail_error(collection_id, message);
                }
            }
            DomainUpdateResult::task(Task::batch([
                member_media::ensure_presentation(state, collection_id),
                ordered::inspect(state, collection_id),
            ]))
        }
        CollectionsMessage::RetryDetailItems(collection_id) => {
            DomainUpdateResult::task(start_collection_items_load(
                state,
                collection_id,
                None,
                false,
            ))
        }
        CollectionsMessage::LoadMoreItems(collection_id) => {
            DomainUpdateResult::task(start_collection_items_load_more(
                state,
                collection_id,
            ))
        }
        CollectionsMessage::ItemsLoaded {
            collection_id,
            append,
            result,
        } => {
            let tab = collections_tab_mut(state);
            let result = result.and_then(|payload| {
                paging::validate(tab, collection_id, payload, append)
            });
            match result {
                Ok(payload) => {
                    let start = tab.mark_items_loaded(
                        collection_id,
                        payload.items,
                        payload.page,
                        payload.materialization,
                        append,
                    );
                    if start == 0 || !paging::extend(tab, collection_id, start)
                    {
                        observe_collection_workspace(tab, collection_id);
                    }
                    if !append {
                        if let Some(picker) =
                            tab.picker_states.get_mut(&collection_id)
                            && picker.conflict
                            && picker.adding.is_none()
                        {
                            picker.adding = None;
                            picker.error = None;
                            picker.conflict = false;
                        }
                        if let Some(action) =
                            tab.item_action_states.get_mut(&collection_id)
                            && action.conflict
                            && action.in_flight.is_none()
                        {
                            action.in_flight = None;
                            action.error = None;
                            action.conflict = false;
                        }
                    }
                }
                Err(message) => tab.mark_items_error(collection_id, message),
            }
            DomainUpdateResult::task(member_media::ensure_presentation(
                state,
                collection_id,
            ))
        }
        CollectionsMessage::RefreshMaterialization(collection_id) => {
            DomainUpdateResult::task(start_collection_materialization_refresh(
                state,
                collection_id,
            ))
        }
        CollectionsMessage::MaterializationRefreshed {
            collection_id,
            result,
        } => match result {
            Ok(payload) => {
                collections_tab_mut(state).mark_refresh_succeeded(
                    collection_id,
                    payload.materialization,
                    payload.version,
                );
                DomainUpdateResult::task(start_collection_items_load(
                    state,
                    collection_id,
                    None,
                    false,
                ))
            }
            Err(message) => {
                collections_tab_mut(state)
                    .mark_refresh_error(collection_id, message);
                DomainUpdateResult::task(Task::none())
            }
        },
        CollectionsMessage::ToggleCreateForm => {
            let form = &mut collections_tab_mut(state).create_form;
            form.is_open = !form.is_open;
            form.error = None;
            let target = if form.is_open {
                "collection-title"
            } else {
                "collection-new"
            };
            DomainUpdateResult::task(if state.interface_mode.is_tenfoot() {
                Task::none()
            } else {
                crate::common::input_focus::main(target)
            })
        }
        CollectionsMessage::ToggleEditor(collection_id) => {
            let allowed = collections_tab(state)
                .and_then(|tab| collection_summary_for(tab, collection_id))
                .is_some_and(|summary| can_edit_collection(state, summary));
            let tab = collections_tab_mut(state);
            let open = tab.editor_is_open(collection_id);
            if open || allowed {
                tab.set_editor_open(collection_id, !open);
            }
            DomainUpdateResult::task(Task::none())
        }
        CollectionsMessage::ToggleDetails(collection_id) => {
            let panel_open = collections_tab(state)
                .and_then(|tab| tab.workspaces.get(&collection_id))
                .is_some_and(|workspace| workspace.toolbar_panel.is_some());
            collections_tab_mut(state).toggle_details(collection_id);
            let restore_scroll = if collections_tab(state)
                .is_some_and(|tab| tab.details_are_open(collection_id))
            {
                Task::none()
            } else {
                Task::batch([
                    restore_collection_detail_scroll(state, collection_id),
                    member_media::ensure_presentation(state, collection_id),
                ])
            };
            let mut result = if panel_open {
                update_collections_ui(
                    state,
                    CollectionsMessage::Toolbar {
                        collection_id,
                        action: self::state::CollectionToolbarAction::Close,
                    },
                )
            } else {
                DomainUpdateResult::task(
                    iced::advanced::widget::operate(ReturnToolbarFocus {
                        preferred: [
                            "collection-toolbar-details",
                            "collection-toolbar-actions",
                            "collection-toolbar-more",
                            "collection-toolbar-edit",
                        ]
                        .map(iced::widget::Id::new)
                        .into(),
                        available: vec![],
                    })
                    .map(|_| DomainMessage::NoOp),
                )
            };
            result.task = Task::batch([result.task, restore_scroll]);
            result
        }
        CollectionsMessage::CreateTitleChanged(value) => {
            let form = &mut collections_tab_mut(state).create_form;
            form.title = value;
            form.error = None;
            DomainUpdateResult::task(Task::none())
        }
        CollectionsMessage::CreateDescriptionChanged(value) => {
            let form = &mut collections_tab_mut(state).create_form;
            form.description = value;
            form.error = None;
            DomainUpdateResult::task(Task::none())
        }
        CollectionsMessage::CreateScopeChanged(scope) => {
            let form = &mut collections_tab_mut(state).create_form;
            form.media_scope = scope;
            form.error = None;
            DomainUpdateResult::task(Task::none())
        }
        CollectionsMessage::SubmitCreate => submit_create(state),
        CollectionsMessage::CreateCompleted(result) => {
            handle_create_completed(state, result)
        }
        CollectionsMessage::EditTitleChanged(collection_id, value) => {
            let form =
                collections_tab_mut(state).ensure_edit_form(collection_id);
            if form.saving || form.archiving {
                return DomainUpdateResult::task(Task::none());
            }
            form.title = value;
            form.is_dirty = true;
            form.error = None;
            form.conflict = false;
            DomainUpdateResult::task(Task::none())
        }
        CollectionsMessage::EditDescriptionChanged(collection_id, value) => {
            let form =
                collections_tab_mut(state).ensure_edit_form(collection_id);
            if form.saving || form.archiving {
                return DomainUpdateResult::task(Task::none());
            }
            form.description = value;
            form.is_dirty = true;
            form.error = None;
            form.conflict = false;
            DomainUpdateResult::task(Task::none())
        }
        CollectionsMessage::EditScopeChanged(collection_id, scope) => {
            let form =
                collections_tab_mut(state).ensure_edit_form(collection_id);
            if form.saving || form.archiving {
                return DomainUpdateResult::task(Task::none());
            }
            form.media_scope = scope;
            form.is_dirty = true;
            form.error = None;
            form.conflict = false;
            DomainUpdateResult::task(Task::none())
        }
        CollectionsMessage::SaveMetadata(collection_id) => {
            submit_metadata_save(state, collection_id)
        }
        CollectionsMessage::MetadataSaved {
            collection_id,
            result,
        } => handle_metadata_saved(state, collection_id, result),
        CollectionsMessage::Archive(collection_id) => {
            submit_archive(state, collection_id)
        }
        CollectionsMessage::ArchiveCompleted {
            collection_id,
            result,
        } => handle_archive_completed(state, collection_id, result),
        CollectionsMessage::ReloadAfterConflict(collection_id) => {
            if collection_mutation_pending(state, collection_id) {
                return DomainUpdateResult::task(Task::none());
            }
            mark_conflict_reloading(state, collection_id);
            DomainUpdateResult::task(Task::batch(vec![
                start_collection_detail_load(state, collection_id),
                start_collection_items_load(state, collection_id, None, false),
            ]))
        }
        CollectionsMessage::PickerQueryChanged(collection_id, value) => {
            collections_tab_mut(state)
                .async_state
                .requests
                .remove(&CollectionOperation::Picker(collection_id));
            let picker =
                collections_tab_mut(state).picker_state_mut(collection_id);
            picker.query = value;
            picker.searching = false;
            picker.error = None;
            picker.conflict = false;
            DomainUpdateResult::task(Task::none())
        }
        CollectionsMessage::SearchPicker(collection_id) => {
            submit_picker_search(state, collection_id)
        }
        CollectionsMessage::PickerSearchLoaded {
            collection_id,
            result,
        } => {
            let picker =
                collections_tab_mut(state).picker_state_mut(collection_id);
            picker.searching = false;
            match result {
                Ok(results) => {
                    picker.results = results;
                    picker.error = None;
                }
                Err(message) => picker.error = Some(message),
            }
            DomainUpdateResult::task(Task::none())
        }
        CollectionsMessage::AddPickerItem {
            collection_id,
            item,
        } => submit_add_picker_item(state, collection_id, item),
        CollectionsMessage::PickerItemAdded {
            collection_id,
            result,
        } => handle_picker_item_added(state, collection_id, result),
        CollectionsMessage::RemoveItem {
            collection_id,
            item_key,
        } => submit_remove_item(state, collection_id, item_key),
        CollectionsMessage::ItemRemoved {
            collection_id,
            result,
        } => handle_item_removed(state, collection_id, result),
        CollectionsMessage::MoveItem {
            collection_id,
            item_key,
            direction,
        } => submit_move_item(state, collection_id, item_key, direction),
        CollectionsMessage::ItemReordered {
            collection_id,
            result,
        } => handle_item_reordered(state, collection_id, result),
    }
}

fn submit_create(state: &mut State) -> DomainUpdateResult {
    sync_collection_account(state);
    let request = {
        let tab = collections_tab_mut(state);
        let form = &mut tab.create_form;
        if form.submitting {
            return DomainUpdateResult::task(Task::none());
        }
        let title = form.title.trim().to_string();
        if title.is_empty() {
            form.error = Some("Give the collection a name.".to_string());
            return DomainUpdateResult::task(Task::none());
        }

        form.submitting = true;
        form.error = None;
        CreateCollectionRequest {
            title,
            description: optional_trimmed(&form.description),
            kind: CollectionKind::Manual,
            source: CollectionSource::Manual,
            media_scope: form.media_scope.as_scope(),
            duplicate_policy: CollectionDuplicatePolicy::DeduplicateMedia,
            ..default_manual_collection_request()
        }
    };
    let api_service = state.api_service.clone();

    DomainUpdateResult::task(guarded_collection_task(
        state,
        CollectionOperation::Create,
        Task::perform(
            create_manual_collection(api_service, request),
            |result| {
                DomainMessage::Ui(
                    CollectionsMessage::CreateCompleted(result).into(),
                )
            },
        ),
    ))
}

fn handle_create_completed(
    state: &mut State,
    result: Result<CollectionDetail, String>,
) -> DomainUpdateResult {
    match result {
        Ok(detail) => {
            let collection_id = detail.summary.identity.id;
            {
                let tab = collections_tab_mut(state);
                tab.create_form.submitting = false;
                tab.create_form.reset_after_success();
                tab.create_form.is_open = false;
                if !tab
                    .summaries
                    .iter()
                    .any(|summary| summary.identity.id == collection_id)
                {
                    tab.summaries.push(detail.summary.clone());
                    tab.load_state = CollectionsLoadState::Loaded;
                }
                tab.mark_detail_loaded(detail);
                // A concurrent list was ordered before this create. Drop
                // its cursor and keep the new shelf visible on return.
                if tab
                    .async_state
                    .requests
                    .remove(&CollectionOperation::List)
                    .is_some()
                {
                    tab.async_state.directory = None;
                    tab.load_state = CollectionsLoadState::NotLoaded;
                }
            }
            open_collection_detail(state, collection_id)
        }
        Err(message) => {
            let form = &mut collections_tab_mut(state).create_form;
            form.submitting = false;
            form.error = Some(message);
            DomainUpdateResult::task(Task::none())
        }
    }
}

fn submit_metadata_save(
    state: &mut State,
    collection_id: CollectionId,
) -> DomainUpdateResult {
    sync_collection_account(state);
    if collection_mutation_pending(state, collection_id) {
        return DomainUpdateResult::task(Task::none());
    }

    if !is_manual_collection_in_state(state, collection_id) {
        collections_tab_mut(state)
            .ensure_edit_form(collection_id)
            .error =
            Some("Only manual collections can be edited here.".to_string());
        return DomainUpdateResult::task(Task::none());
    }

    let (expected_revision, current_scope_choice, current_description) =
        collections_tab(state)
            .and_then(|tab| collection_summary_for(tab, collection_id))
            .map(|summary| {
                (
                    Some(summary.version.revision),
                    Some(CollectionMediaScopeChoice::from_scope(
                        &summary.media_scope,
                    )),
                    summary.description.clone(),
                )
            })
            .unwrap_or((None, None, None));
    let request = {
        let tab = collections_tab_mut(state);
        let form = tab.ensure_edit_form(collection_id);
        if form.saving || form.archiving || !form.is_dirty {
            return DomainUpdateResult::task(Task::none());
        }
        let title = form.title.trim().to_string();
        if title.is_empty() {
            form.error = Some("Give the collection a name.".to_string());
            return DomainUpdateResult::task(Task::none());
        }

        form.saving = true;
        form.error = None;
        form.conflict = false;
        let description = form.description.trim().to_string();
        let description = (current_description.as_deref().unwrap_or("")
            != description)
            .then_some(description);
        let media_scope = (current_scope_choice != Some(form.media_scope))
            .then(|| form.media_scope.as_scope());
        UpdateCollectionRequest {
            title: Some(title),
            description,
            media_scope,
            expected_revision,
            ..UpdateCollectionRequest::default()
        }
    };
    let api_service = state.api_service.clone();

    DomainUpdateResult::task(guarded_collection_task(
        state,
        CollectionOperation::Mutation(collection_id),
        Task::perform(
            update_collection_metadata(api_service, collection_id, request),
            move |result| {
                DomainMessage::Ui(
                    CollectionsMessage::MetadataSaved {
                        collection_id,
                        result,
                    }
                    .into(),
                )
            },
        ),
    ))
}

fn handle_metadata_saved(
    state: &mut State,
    collection_id: CollectionId,
    result: Result<UpdateCollectionResponse, String>,
) -> DomainUpdateResult {
    let succeeded = result.is_ok();
    let tab = collections_tab_mut(state);
    match result {
        Ok(response) => {
            let detail = response.collection;
            tab.mark_detail_loaded(detail.clone());
            tab.edit_forms.insert(
                collection_id,
                CollectionEditFormState::from_summary(&detail.summary),
            );
        }
        Err(message) => {
            let conflict = is_version_conflict(&message);
            let form = tab.ensure_edit_form(collection_id);
            form.saving = false;
            form.error = Some(message);
            form.conflict = conflict;
        }
    }
    if succeeded {
        DomainUpdateResult::task(start_collection_items_load(
            state,
            collection_id,
            None,
            false,
        ))
    } else {
        DomainUpdateResult::task(Task::none())
    }
}

fn submit_archive(
    state: &mut State,
    collection_id: CollectionId,
) -> DomainUpdateResult {
    sync_collection_account(state);
    if collection_mutation_pending(state, collection_id) {
        return DomainUpdateResult::task(Task::none());
    }

    if !is_manual_collection_in_state(state, collection_id) {
        collections_tab_mut(state)
            .ensure_edit_form(collection_id)
            .error =
            Some("Only manual collections can be archived here.".to_string());
        return DomainUpdateResult::task(Task::none());
    }

    let expected_revision =
        collection_expected_revision_in_state(state, collection_id);
    collections_tab_mut(state)
        .ensure_edit_form(collection_id)
        .archiving = true;
    let api_service = state.api_service.clone();
    let request = ArchiveCollectionRequest {
        archived: true,
        reason: Some("Archived from the desktop collection editor".into()),
        expected_revision,
    };

    DomainUpdateResult::task(guarded_collection_task(
        state,
        CollectionOperation::Mutation(collection_id),
        Task::perform(
            archive_collection(api_service, collection_id, request),
            move |result| {
                DomainMessage::Ui(
                    CollectionsMessage::ArchiveCompleted {
                        collection_id,
                        result,
                    }
                    .into(),
                )
            },
        ),
    ))
}

fn handle_archive_completed(
    state: &mut State,
    collection_id: CollectionId,
    result: Result<ArchiveCollectionResponse, String>,
) -> DomainUpdateResult {
    match result {
        Ok(_response) => {
            collections_tab_mut(state).remove_collection(collection_id);
            // The deleted collection's frame ended on its own: Back skips it.
            let expired = if matches!(state.domains.ui.state.view,
                ViewState::CollectionDetail { collection_id: current } if current == collection_id)
            {
                let frame = state.domains.ui.state.navigation.view().top.id;
                crate::domains::ui::shell_ui::navigation::expire(state, frame)
            } else {
                Task::none()
            };
            DomainUpdateResult::task(Task::batch([
                expired,
                start_collections_refresh(state),
            ]))
        }
        Err(message) => {
            let conflict = is_version_conflict(&message);
            let form =
                collections_tab_mut(state).ensure_edit_form(collection_id);
            form.archiving = false;
            form.error = Some(message);
            form.conflict = conflict;
            DomainUpdateResult::task(Task::none())
        }
    }
}

fn mark_conflict_reloading(state: &mut State, collection_id: CollectionId) {
    let tab = collections_tab_mut(state);
    if let Some(form) = tab.edit_forms.get_mut(&collection_id)
        && form.conflict
    {
        // Only a successful explicit metadata reload replaces the rejected draft.
        tab.async_state.metadata_reload.insert(collection_id);
    }
    if let Some(picker) = tab.picker_states.get_mut(&collection_id) {
        picker.error = None;
        picker.conflict = true;
    }
    if let Some(action) = tab.item_action_states.get_mut(&collection_id) {
        action.error = None;
        action.conflict = true;
    }
}

fn submit_picker_search(
    state: &mut State,
    collection_id: CollectionId,
) -> DomainUpdateResult {
    sync_collection_account(state);
    let query = {
        let picker = collections_tab_mut(state).picker_state_mut(collection_id);
        let query = picker.query.trim().to_string();
        if query.is_empty() {
            picker.error = Some("Enter a title to search.".to_string());
            return DomainUpdateResult::task(Task::none());
        }
        picker.searching = true;
        picker.error = None;
        picker.conflict = false;
        query
    };
    let search_service =
        Arc::new(SearchService::new(Some(state.api_service.clone()), None));
    let scope = collections_tab(state)
        .and_then(|tab| collection_summary_for(tab, collection_id))
        .map(|summary| summary.media_scope.clone())
        .unwrap_or(CollectionMediaScope::All);

    DomainUpdateResult::task(guarded_collection_task(
        state,
        CollectionOperation::Picker(collection_id),
        Task::perform(
            search_collection_picker_scoped(search_service, query, scope),
            move |result| {
                DomainMessage::Ui(
                    CollectionsMessage::PickerSearchLoaded {
                        collection_id,
                        result,
                    }
                    .into(),
                )
            },
        ),
    ))
}

fn submit_add_picker_item(
    state: &mut State,
    collection_id: CollectionId,
    item: CollectionPickerItem,
) -> DomainUpdateResult {
    sync_collection_account(state);
    if collection_mutation_pending(state, collection_id) {
        return DomainUpdateResult::task(Task::none());
    }

    let expected_revision =
        match validate_picker_item(state, collection_id, &item) {
            Ok(expected_revision) => expected_revision,
            Err(message) => {
                collections_tab_mut(state)
                    .picker_state_mut(collection_id)
                    .error = Some(message);
                return DomainUpdateResult::task(Task::none());
            }
        };

    collections_tab_mut(state)
        .picker_state_mut(collection_id)
        .adding = Some(item.media_id);
    let api_service = state.api_service.clone();
    let request = ManualAddCollectionItemsRequest {
        items: vec![CollectionManualAddItem {
            media_id: item.media_id,
            title_override: Some(item.title),
            position: None,
        }],
        duplicate_policy: None,
        expected_revision,
    };

    DomainUpdateResult::task(guarded_collection_task(
        state,
        CollectionOperation::Mutation(collection_id),
        Task::perform(
            add_manual_collection_item(api_service, collection_id, request),
            move |result| {
                DomainMessage::Ui(
                    CollectionsMessage::PickerItemAdded {
                        collection_id,
                        result,
                    }
                    .into(),
                )
            },
        ),
    ))
}

fn handle_picker_item_added(
    state: &mut State,
    collection_id: CollectionId,
    result: Result<ManualAddCollectionItemsResponse, String>,
) -> DomainUpdateResult {
    match result {
        Ok(response) => {
            let feedback = manual_add_feedback(&response.results);
            let tab = collections_tab_mut(state);
            tab.apply_collection_version(collection_id, response.version);
            let picker = tab.picker_state_mut(collection_id);
            picker.adding = None;
            picker.error = feedback;
            picker.conflict = false;
            DomainUpdateResult::task(reload_collection_after_manual_mutation(
                state,
                collection_id,
            ))
        }
        Err(message) => {
            let conflict = is_version_conflict(&message);
            let picker =
                collections_tab_mut(state).picker_state_mut(collection_id);
            picker.adding = None;
            picker.error = Some(message);
            picker.conflict = conflict;
            DomainUpdateResult::task(Task::none())
        }
    }
}

fn submit_remove_item(
    state: &mut State,
    collection_id: CollectionId,
    item_key: CollectionMemberKey,
) -> DomainUpdateResult {
    sync_collection_account(state);
    if collection_mutation_pending(state, collection_id) {
        return DomainUpdateResult::task(Task::none());
    }

    let expected_revision =
        match validate_manual_item_mutation(state, collection_id) {
            Ok(expected_revision) => expected_revision,
            Err(message) => {
                collections_tab_mut(state)
                    .item_action_state_mut(collection_id)
                    .error = Some(message);
                return DomainUpdateResult::task(Task::none());
            }
        };

    collections_tab_mut(state)
        .item_action_state_mut(collection_id)
        .in_flight =
        Some(CollectionItemMutationKind::Removing(item_key.clone()));
    let api_service = state.api_service.clone();
    let request = ManualRemoveCollectionItemsRequest {
        item_keys: vec![item_key],
        expected_revision,
    };

    DomainUpdateResult::task(guarded_collection_task(
        state,
        CollectionOperation::Mutation(collection_id),
        Task::perform(
            remove_manual_collection_item(api_service, collection_id, request),
            move |result| {
                DomainMessage::Ui(
                    CollectionsMessage::ItemRemoved {
                        collection_id,
                        result,
                    }
                    .into(),
                )
            },
        ),
    ))
}

fn handle_item_removed(
    state: &mut State,
    collection_id: CollectionId,
    result: Result<ManualRemoveCollectionItemsResponse, String>,
) -> DomainUpdateResult {
    match result {
        Ok(response) => {
            let missing = response.missing_item_keys.clone();
            let tab = collections_tab_mut(state);
            tab.apply_collection_version(collection_id, response.version);
            let action = tab.item_action_state_mut(collection_id);
            action.in_flight = None;
            action.error = if missing.is_empty() {
                None
            } else {
                Some(format!(
                    "{} item{} could not be removed because the server no longer has them.",
                    missing.len(),
                    if missing.len() == 1 { "" } else { "s" }
                ))
            };
            action.conflict = false;
            DomainUpdateResult::task(reload_collection_after_manual_mutation(
                state,
                collection_id,
            ))
        }
        Err(message) => {
            let conflict = is_version_conflict(&message);
            let action =
                collections_tab_mut(state).item_action_state_mut(collection_id);
            action.in_flight = None;
            action.error = Some(message);
            action.conflict = conflict;
            DomainUpdateResult::task(Task::none())
        }
    }
}

fn submit_move_item(
    state: &mut State,
    collection_id: CollectionId,
    item_key: CollectionMemberKey,
    direction: CollectionItemMoveDirection,
) -> DomainUpdateResult {
    sync_collection_account(state);
    if collection_mutation_pending(state, collection_id) {
        return DomainUpdateResult::task(Task::none());
    }

    let expected_revision =
        match validate_manual_item_mutation(state, collection_id) {
            Ok(expected_revision) => expected_revision,
            Err(message) => {
                collections_tab_mut(state)
                    .item_action_state_mut(collection_id)
                    .error = Some(message);
                return DomainUpdateResult::task(Task::none());
            }
        };

    let ordering =
        match reorder_for_move(state, collection_id, &item_key, direction) {
            Ok(ordering) => ordering,
            Err(message) => {
                collections_tab_mut(state)
                    .item_action_state_mut(collection_id)
                    .error = Some(message);
                return DomainUpdateResult::task(Task::none());
            }
        };

    collections_tab_mut(state)
        .item_action_state_mut(collection_id)
        .in_flight = Some(CollectionItemMutationKind::Reordering(item_key));
    let api_service = state.api_service.clone();
    let request = ManualReorderCollectionItemsRequest {
        ordering,
        expected_revision,
    };

    DomainUpdateResult::task(guarded_collection_task(
        state,
        CollectionOperation::Mutation(collection_id),
        Task::perform(
            reorder_manual_collection_items(
                api_service,
                collection_id,
                request,
            ),
            move |result| {
                DomainMessage::Ui(
                    CollectionsMessage::ItemReordered {
                        collection_id,
                        result,
                    }
                    .into(),
                )
            },
        ),
    ))
}

fn handle_item_reordered(
    state: &mut State,
    collection_id: CollectionId,
    result: Result<ManualReorderCollectionItemsResponse, String>,
) -> DomainUpdateResult {
    match result {
        Ok(response) => {
            let tab = collections_tab_mut(state);
            tab.apply_collection_version(collection_id, response.version);
            let action = tab.item_action_state_mut(collection_id);
            action.in_flight = None;
            action.error = None;
            action.conflict = false;
            DomainUpdateResult::task(reload_collection_after_manual_mutation(
                state,
                collection_id,
            ))
        }
        Err(message) => {
            let conflict = is_version_conflict(&message);
            let action =
                collections_tab_mut(state).item_action_state_mut(collection_id);
            action.in_flight = None;
            action.error = Some(message);
            action.conflict = conflict;
            DomainUpdateResult::task(Task::none())
        }
    }
}

pub fn ensure_collections_loaded(state: &mut State) -> Task<DomainMessage> {
    sync_collection_account(state);
    let should_load = collections_tab_mut(state).should_load_initial();
    if should_load {
        start_collections_refresh(state)
    } else {
        Task::none()
    }
}

pub fn start_collections_refresh(state: &mut State) -> Task<DomainMessage> {
    sync_collection_account(state);
    let tab = collections_tab_mut(state);
    tab.mark_loading();
    tab.async_state.directory = Some(DirectoryRead {
        replacement: (!tab.summaries.is_empty()).then(Vec::new),
        ..Default::default()
    });
    request_directory_page(state, None)
}

fn request_directory_page(
    state: &mut State,
    cursor: Option<String>,
) -> Task<DomainMessage> {
    let api_service = state.api_service.clone();
    guarded_collection_task(
        state,
        CollectionOperation::List,
        Task::perform(load_directory_page(api_service, cursor), |result| {
            DomainMessage::Ui(CollectionsMessage::Loaded(result).into())
        }),
    )
}

pub fn open_collection_detail(
    state: &mut State,
    collection_id: CollectionId,
) -> DomainUpdateResult {
    let new_view = ViewState::CollectionDetail { collection_id };
    let opened = if matches!(
        state.domains.ui.state.view,
        ViewState::CollectionDetail { collection_id: current }
            if current == collection_id
    ) {
        Task::none()
    } else {
        crate::domains::ui::shell_ui::navigation::open(
            state,
            new_view.clone(),
            None,
        )
        .unwrap_or_else(Task::none)
    };
    state
        .domains
        .ui
        .state
        .background_shader_state
        .reset_to_library_colors();
    state
        .domains
        .ui
        .state
        .background_shader_state
        .update_depth_lines(
            &new_view,
            state.window_size.width,
            state.window_size.height,
            None,
        );
    DomainUpdateResult::task(Task::batch([
        opened,
        ensure_collection_detail_loaded(state, collection_id),
    ]))
}

pub fn ensure_collection_detail_loaded(
    state: &mut State,
    collection_id: CollectionId,
) -> Task<DomainMessage> {
    sync_collection_account(state);
    crate::domains::ui::views::library_surface::retained_mut(state)
        .surface_mut(
            crate::domains::ui::views::library_surface::SurfaceId::Collection(
                collection_id,
            ),
        );
    let (should_load_detail, should_load_items) = {
        let tab = collections_tab_mut(state);
        // Re-entry must not replace a complete, verified Save readback with a
        // retained paginated preview. New read completions observe their source.
        if tab
            .workspaces
            .get(&collection_id)
            .is_none_or(|workspace| workspace.published().is_none())
        {
            observe_collection_workspace(tab, collection_id);
        }
        let detail_state = tab.detail_state(collection_id);
        let newer_directory_revision = match &detail_state {
            CollectionDetailLoadState::Loaded(detail) => {
                tab.summary(collection_id).is_some_and(|summary| {
                    summary.version.revision > detail.summary.version.revision
                })
            }
            _ => false,
        };
        let items_state = tab.item_states.get(&collection_id);
        (
            newer_directory_revision
                || matches!(
                    detail_state,
                    CollectionDetailLoadState::NotLoaded
                        | CollectionDetailLoadState::Error(_)
                ),
            newer_directory_revision
                || items_state.is_none_or(|items| match items.load_state {
                    CollectionItemsLoadState::NotLoaded => true,
                    CollectionItemsLoadState::Error(_) => !items.has_more(),
                    _ => false,
                }),
        )
    };

    let mut tasks = Vec::new();
    if should_load_detail {
        tasks.push(start_collection_detail_load(state, collection_id));
    }
    if should_load_items {
        tasks.push(start_collection_items_load(
            state,
            collection_id,
            None,
            false,
        ));
    }

    tasks.push(member_media::ensure_presentation(state, collection_id));
    Task::batch(tasks)
}

pub fn start_collection_detail_load(
    state: &mut State,
    collection_id: CollectionId,
) -> Task<DomainMessage> {
    sync_collection_account(state);
    collections_tab_mut(state).mark_detail_loading(collection_id);
    let api_service = state.api_service.clone();

    guarded_collection_task(
        state,
        CollectionOperation::Detail(collection_id),
        Task::perform(
            load_collection_detail(api_service, collection_id),
            move |result| {
                DomainMessage::Ui(
                    CollectionsMessage::DetailLoaded {
                        collection_id,
                        result,
                    }
                    .into(),
                )
            },
        ),
    )
}

pub fn start_collection_items_load(
    state: &mut State,
    collection_id: CollectionId,
    cursor: Option<String>,
    append: bool,
) -> Task<DomainMessage> {
    sync_collection_account(state);
    collections_tab_mut(state).mark_items_loading(collection_id, append);
    let api_service = state.api_service.clone();

    guarded_collection_task(
        state,
        CollectionOperation::Items(collection_id),
        Task::perform(
            load_collection_items(api_service, collection_id, cursor),
            move |result| {
                DomainMessage::Ui(
                    CollectionsMessage::ItemsLoaded {
                        collection_id,
                        append,
                        result,
                    }
                    .into(),
                )
            },
        ),
    )
}

pub fn start_collection_items_load_more(
    state: &mut State,
    collection_id: CollectionId,
) -> Task<DomainMessage> {
    let maybe_cursor = {
        collections_tab(state)
            .and_then(|tab| tab.item_states.get(&collection_id))
            .filter(|items| !items.load_state.is_loading())
            .and_then(CollectionItemsState::next_cursor)
    };

    match maybe_cursor {
        Some(cursor) => start_collection_items_load(
            state,
            collection_id,
            Some(cursor),
            true,
        ),
        None => Task::none(),
    }
}

/// What loads titles that did not come. If only the next ones are missing,
/// the others stay.
pub(crate) fn retry_items(
    id: CollectionId,
    items: &CollectionItemsState,
) -> UiMessage {
    if items.has_more() && !items.items.is_empty() {
        CollectionsMessage::LoadMoreItems(id).into()
    } else {
        CollectionsMessage::RetryDetailItems(id).into()
    }
}

pub fn start_collection_materialization_refresh(
    state: &mut State,
    collection_id: CollectionId,
) -> Task<DomainMessage> {
    sync_collection_account(state);
    let expected_rule_hash = collections_tab(state)
        .and_then(|tab| tab.summary(collection_id))
        .and_then(|summary| {
            summary
                .materialization
                .rule_hash
                .clone()
                .or_else(|| summary.provenance.rule_hash.clone())
        });

    collections_tab_mut(state).mark_refreshing(collection_id);
    let api_service = state.api_service.clone();

    guarded_collection_task(
        state,
        CollectionOperation::Refresh(collection_id),
        Task::perform(
            refresh_collection_materialization(
                api_service,
                collection_id,
                expected_rule_hash,
            ),
            move |result| {
                DomainMessage::Ui(
                    CollectionsMessage::MaterializationRefreshed {
                        collection_id,
                        result,
                    }
                    .into(),
                )
            },
        ),
    )
}

pub fn restore_collections_scroll(state: &State) -> Task<DomainMessage> {
    let Some(TabState::Collections(collections)) =
        state.tab_manager.get_tab(TabId::Collections)
    else {
        return Task::none();
    };

    let position = state
        .domains
        .ui
        .state
        .scroll_manager
        .get_tab_scroll(&TabId::Collections)
        .map(|scroll| scroll.position)
        .unwrap_or(0.0);

    iced::widget::operation::scroll_to::<DomainMessage>(
        collections.scrollable_id.clone(),
        AbsoluteOffset {
            x: 0.0,
            y: position,
        },
    )
}

fn default_manual_collection_request() -> CreateCollectionRequest {
    CreateCollectionRequest {
        title: String::new(),
        description: None,
        kind: CollectionKind::Manual,
        source: CollectionSource::Manual,
        owner: Default::default(),
        scope: Default::default(),
        visibility: Default::default(),
        presentation: Default::default(),
        media_scope: CollectionMediaScope::All,
        duplicate_policy: CollectionDuplicatePolicy::DeduplicateMedia,
        artwork: Default::default(),
        theme: Default::default(),
        provenance: None,
        rule: None,
    }
}

fn optional_trimmed(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

pub fn is_manual_collection(summary: &CollectionSummary) -> bool {
    matches!(summary.kind, CollectionKind::Manual)
        && matches!(summary.source, CollectionSource::Manual)
        && summary.timestamps.archived_at.is_none()
}

/// Only owners can edit a manual collection. The server checks every write.
pub fn can_edit_collection(state: &State, summary: &CollectionSummary) -> bool {
    if !is_manual_collection(summary)
        || !state.is_authenticated
        || !state.domains.auth.state.is_authenticated
    {
        return false;
    }
    let AuthenticationFlow::Authenticated { user, .. } =
        &state.domains.auth.state.auth_flow
    else {
        return false;
    };
    let Some(p) = &state.domains.auth.state.user_permissions else {
        return false;
    };
    if p.user_id != user.id {
        return false;
    }
    summary.owner.owner_type == CollectionOwnerType::User
        && summary.owner.user_id == Some(user.id)
}

fn is_manual_collection_in_state(
    state: &State,
    collection_id: CollectionId,
) -> bool {
    collections_tab(state)
        .and_then(|tab| collection_summary_for(tab, collection_id))
        .is_some_and(is_manual_collection)
}

fn collection_expected_revision_in_state(
    state: &State,
    collection_id: CollectionId,
) -> Option<u64> {
    collections_tab(state)
        .and_then(|tab| collection_summary_for(tab, collection_id))
        .map(|summary| summary.version.revision)
}

fn collection_summary_for(
    tab: &CollectionsTabState,
    collection_id: CollectionId,
) -> Option<&CollectionSummary> {
    tab.detail_states
        .get(&collection_id)
        .and_then(|state| match state {
            CollectionDetailLoadState::Loaded(detail) => Some(&detail.summary),
            CollectionDetailLoadState::NotLoaded
            | CollectionDetailLoadState::Loading
            | CollectionDetailLoadState::Error(_) => None,
        })
        .or_else(|| tab.summary(collection_id))
}

fn validate_picker_item(
    state: &State,
    collection_id: CollectionId,
    item: &CollectionPickerItem,
) -> Result<Option<u64>, String> {
    let tab = collections_tab(state)
        .ok_or_else(|| "Collections are not loaded yet.".to_string())?;
    let summary = collection_summary_for(tab, collection_id)
        .ok_or_else(|| "Collection detail is not loaded yet.".to_string())?;
    if !is_manual_collection(summary) {
        return Err("Only manual collections can accept added media.".into());
    }
    validate_media_scope_for_picker(summary, item)?;

    let item_key = CollectionMemberKey::for_media(&item.media_id);
    if tab.item_states.get(&collection_id).is_some_and(|state| {
        state.items.iter().any(|member| member.item_key == item_key)
    }) {
        return Err(format!("{} is already in this collection.", item.title));
    }

    Ok(Some(summary.version.revision))
}

fn validate_manual_item_mutation(
    state: &State,
    collection_id: CollectionId,
) -> Result<Option<u64>, String> {
    let tab = collections_tab(state)
        .ok_or_else(|| "Collections are not loaded yet.".to_string())?;
    let summary = collection_summary_for(tab, collection_id)
        .ok_or_else(|| "Collection detail is not loaded yet.".to_string())?;
    if !is_manual_collection(summary) {
        return Err(
            "Only manual collections can change item membership.".into()
        );
    }
    Ok(Some(summary.version.revision))
}

pub fn validate_media_scope_for_picker(
    summary: &CollectionSummary,
    item: &CollectionPickerItem,
) -> Result<(), String> {
    match &summary.media_scope {
        CollectionMediaScope::All => Ok(()),
        CollectionMediaScope::Types { media_types } => {
            if media_types.is_empty() || media_types.contains(&item.media_kind)
            {
                Ok(())
            } else {
                Err(format!(
                    "{} cannot be added because this collection accepts {}.",
                    item.title,
                    media_scope_label_for_error(&summary.media_scope)
                ))
            }
        }
        CollectionMediaScope::Library {
            library_id,
            media_types,
        } => {
            if item
                .library_id
                .is_some_and(|item_library| item_library != *library_id)
            {
                return Err(format!(
                    "{} belongs to a different library than this collection.",
                    item.title
                ));
            }
            if media_types.is_empty() || media_types.contains(&item.media_kind)
            {
                Ok(())
            } else {
                Err(format!(
                    "{} cannot be added because this collection accepts {}.",
                    item.title,
                    media_scope_label_for_error(&summary.media_scope)
                ))
            }
        }
        CollectionMediaScope::ExplicitItems { item_keys } => {
            let item_key = CollectionMemberKey::for_media(&item.media_id);
            if item_keys.contains(&item_key) {
                Ok(())
            } else {
                Err(format!(
                    "{} is not part of this explicit-item collection scope.",
                    item.title
                ))
            }
        }
    }
}

fn media_scope_label_for_error(scope: &CollectionMediaScope) -> String {
    match scope {
        CollectionMediaScope::All => "all media".to_string(),
        CollectionMediaScope::Types { media_types } => {
            media_kind_list(media_types)
        }
        CollectionMediaScope::Library { media_types, .. } => {
            if media_types.is_empty() {
                "items from its library".to_string()
            } else {
                media_kind_list(media_types)
            }
        }
        CollectionMediaScope::ExplicitItems { .. } => {
            "preselected explicit items".to_string()
        }
    }
}

fn media_kind_list(media_types: &[CollectionMediaKind]) -> String {
    if media_types.is_empty() {
        return "all media types".to_string();
    }
    media_types
        .iter()
        .map(|kind| match kind {
            CollectionMediaKind::Movie => "movies",
            CollectionMediaKind::Series => "series",
            CollectionMediaKind::Season => "seasons",
            CollectionMediaKind::Episode => "episodes",
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn reload_collection_after_manual_mutation(
    state: &mut State,
    collection_id: CollectionId,
) -> Task<DomainMessage> {
    Task::batch(vec![
        start_collection_detail_load(state, collection_id),
        start_collection_items_load(state, collection_id, None, false),
    ])
}

fn reorder_for_move(
    state: &State,
    collection_id: CollectionId,
    item_key: &CollectionMemberKey,
    direction: CollectionItemMoveDirection,
) -> Result<Vec<CollectionManualOrder>, String> {
    let item_state = collections_tab(state)
        .and_then(|tab| tab.item_states.get(&collection_id))
        .ok_or_else(|| {
            "Load collection items before reordering.".to_string()
        })?;
    if item_state.has_more() {
        return Err(
            "Load all items before reordering so the saved order is stable."
                .to_string(),
        );
    }

    let mut items = item_state.items.clone();
    items.sort_by(|left, right| {
        left.position
            .cmp(&right.position)
            .then_with(|| left.item_key.cmp(&right.item_key))
    });
    let index = items
        .iter()
        .position(|member| &member.item_key == item_key)
        .ok_or_else(|| "That item is no longer loaded.".to_string())?;
    let target = match direction {
        CollectionItemMoveDirection::Up if index == 0 => {
            return Err("This item is already first.".to_string());
        }
        CollectionItemMoveDirection::Up => index - 1,
        CollectionItemMoveDirection::Down if index + 1 >= items.len() => {
            return Err("This item is already last.".to_string());
        }
        CollectionItemMoveDirection::Down => index + 1,
    };
    items.swap(index, target);

    Ok(items
        .into_iter()
        .enumerate()
        .map(|(index, member)| CollectionManualOrder {
            item_key: member.item_key,
            position: (index as u32).saturating_add(1),
        })
        .collect())
}

fn manual_add_feedback(
    results: &[CollectionManualAddResult],
) -> Option<String> {
    let messages = results
        .iter()
        .filter(|result| result.status != CollectionManualAddStatus::Added)
        .map(|result| {
            result
                .message
                .clone()
                .unwrap_or_else(|| match result.status {
                    CollectionManualAddStatus::Added => "Added".to_string(),
                    CollectionManualAddStatus::AlreadyPresent
                    | CollectionManualAddStatus::DuplicateSkipped => {
                        "Item is already present in this collection".to_string()
                    }
                    CollectionManualAddStatus::Unavailable => {
                        "Item is unavailable for this collection".to_string()
                    }
                })
        })
        .collect::<Vec<_>>();

    (!messages.is_empty()).then(|| messages.join("; "))
}

fn is_version_conflict(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("version conflict")
        || lower.contains("revision conflict")
        || lower.contains("expected revision")
        || lower.contains("stale")
}

fn collection_picker_item_from_search(
    response: SearchResponse,
) -> Option<CollectionPickerItem> {
    let media = response.media_ref.as_ref()?;
    let actual_library = match media {
        Media::Movie(m) => m.library_id,
        Media::Series(m) => m.library_id,
        Media::Season(m) => m.library_id,
        Media::Episode(m) => m.library_id,
    };
    if response.library_id != Some(actual_library) {
        return None;
    }
    let media_id = media_id_from_media(media);
    Some(CollectionPickerItem {
        media_id,
        title: response.title,
        subtitle: response.subtitle,
        media_kind: CollectionMediaKind::from(&media_id),
        library_id: response.library_id,
    })
}

fn media_id_from_media(media: &Media) -> MediaID {
    match media {
        Media::Movie(movie) => MediaID::Movie(movie.id),
        Media::Series(series) => MediaID::Series(series.id),
        Media::Season(season) => MediaID::Season(season.id),
        Media::Episode(episode) => MediaID::Episode(episode.id),
    }
}

/// Install read-only published observations after the caller's request/account fence.
/// Revisit owners call once after installing both detail and member reads.
/// Paginated legacy reads do not establish an atomic edit base, even at last page.
pub(crate) fn observe_collection_workspace(
    tab: &mut CollectionsTabState,
    id: CollectionId,
) {
    let Some(CollectionDetailLoadState::Loaded(detail)) =
        tab.detail_states.get(&id)
    else {
        return;
    };
    let members = tab
        .item_states
        .get(&id)
        .filter(|items| {
            !matches!(
                items.load_state,
                CollectionItemsLoadState::NotLoaded
                    | CollectionItemsLoadState::Loading
            ) || !items.items.is_empty()
        })
        .map(|items| items.items.clone())
        .unwrap_or_else(|| detail.items_preview.clone());
    let published = model::PublishedCollection {
        detail: detail.clone(),
        members,
        complete: false,
    };
    let workspace = tab.workspaces.entry(id).or_default();
    if let Err(error) = workspace.observe(published) {
        workspace.error = Some(error.into());
    }
}

pub fn collections_tab(state: &State) -> Option<&CollectionsTabState> {
    match state.tab_manager.get_tab(TabId::Collections) {
        Some(TabState::Collections(tab)) => Some(tab),
        _ => None,
    }
}

pub(crate) fn collections_tab_mut(
    state: &mut State,
) -> &mut CollectionsTabState {
    match state.tab_manager.get_or_create_tab(TabId::Collections) {
        TabState::Collections(tab) => tab,
        _ => {
            unreachable!("collections tab id must resolve to collections state")
        }
    }
}

#[cfg(test)]
mod landing_tests {
    use super::*;
    use ferrex_player_api::testing::TestApiService;

    #[tokio::test]
    async fn production_reads_remain_read_only_and_local_view_commands_preserve_members()
     {
        let (mut state, detail) = editor_fixture().await;
        let id = detail.summary.identity.id;
        update_collections_ui(
            &mut state,
            CollectionsMessage::DetailLoaded {
                collection_id: id,
                result: Ok(detail.clone()),
            },
        );
        let original = collections_tab(&state).unwrap().workspaces[&id]
            .published()
            .unwrap()
            .clone();
        assert!(!original.complete);
        for command in [
            commands::CollectionWorkspaceCommand::Query(
                "no matching title".into(),
            ),
            commands::CollectionWorkspaceCommand::Order(
                model::CollectionViewOrder::TitleDescending,
            ),
            commands::CollectionWorkspaceCommand::BeginEdit,
        ] {
            update_collections_ui(
                &mut state,
                CollectionsMessage::Workspace {
                    collection_id: id,
                    command,
                },
            );
        }
        let workspace = &collections_tab(&state).unwrap().workspaces[&id];
        assert!(!workspace.is_editing());
        assert_eq!(workspace.published(), Some(&original));
        update_collections_ui(
            &mut state,
            CollectionsMessage::Workspace {
                collection_id: id,
                command: commands::CollectionWorkspaceCommand::ResetView,
            },
        );
        let workspace = &collections_tab(&state).unwrap().workspaces[&id];
        assert_eq!(workspace.view, model::CollectionViewState::default());
        assert_eq!(workspace.published(), Some(&original));
    }

    #[tokio::test]
    async fn edit035_unknown_locks_original_and_late_results_preserve_newer_draft()
     {
        use crate::common::messages::ContentTaskAuthority;
        use authoring::{
            CollectionWrite, CollectionWritePhase, WriteOutcome, WriteResult,
        };
        use ferrex_player_api::collection_authoring::CollectionAuthoringReceipt;
        let (mut state, _) = editor_fixture().await;
        let mut w =
            super::workspace_tests::qualified_workspace(false, false, true)
                .await;
        let account = w.authoring_session.as_ref().unwrap().account_id();
        if let AuthenticationFlow::Authenticated { user, .. } =
            &mut state.domains.auth.state.auth_flow
        {
            user.id = account;
        }
        state.domains.auth.state.user_permissions =
            Some(ferrex_core::domain::users::rbac::UserPermissions {
                user_id: account,
                ..Default::default()
            });
        w.published
            .as_mut()
            .unwrap()
            .detail
            .summary
            .owner
            .owner_type = CollectionOwnerType::User;
        w.published.as_mut().unwrap().detail.summary.owner.user_id =
            Some(account);
        w.draft.as_mut().unwrap().base = w.published.clone().unwrap();
        w.stage_title("Original prepared title".into()).unwrap();
        let id = w.published().unwrap().detail.summary.identity.id;
        let generation = Uuid::new_v4();
        let operation = Uuid::new_v4();
        let intent = w
            .authoring_session
            .as_ref()
            .unwrap()
            .prepare_edits_with_snapshot(
                w.qualified_source.as_ref().unwrap(),
                w.edit_request(operation).unwrap(),
            )
            .unwrap()
            .stored_intent()
            .unwrap();
        let original_bytes = intent.request_bytes().to_vec();
        let base = w.edit_source.as_ref().unwrap().state.definition_revision;
        let receipt = CollectionAuthoringReceipt {
            schema_version: 1,
            operation_id: operation,
            payload_hash: intent.expected_payload_hash().unwrap().unwrap(),
            collection_id: id,
            base_revision: Some(base),
            result_revision: base + 1,
            definition_hash: "definition".into(),
            membership_hash: "membership".into(),
            member_count: w.published().unwrap().members.len(),
            outcomes: vec![],
            live_version: None,
            available: true,
            replayed: false,
        };
        let scope = recovery::Scope::of(&intent);
        w.write = Some(CollectionWrite {
            generation,
            draft_generation: Some(w.draft.as_ref().unwrap().generation),
            original_title: Some("Original prepared title".into()),
            original_actions: vec![],
            authority: ContentTaskAuthority::capture(&state).unwrap(),
            intent,
            phase: CollectionWritePhase::Unknown,
        });
        let key = w.draft.as_ref().unwrap().members[0].item_key.clone();
        sync_collection_account(&mut state);
        let tab = collections_tab_mut(&mut state);
        tab.summaries.retain(|s| s.identity.id != id);
        tab.summaries
            .push(w.published().unwrap().detail.summary.clone());
        tab.workspaces.insert(id, w);
        for command in [
            commands::CollectionWorkspaceCommand::Undo,
            commands::CollectionWorkspaceCommand::Title("Forbidden".into()),
            commands::CollectionWorkspaceCommand::Remove(key),
            commands::CollectionWorkspaceCommand::CancelEdit,
        ] {
            let _ = update_collections_ui(
                &mut state,
                CollectionsMessage::Workspace {
                    collection_id: id,
                    command,
                },
            );
        }
        let w = &collections_tab(&state).unwrap().workspaces[&id];
        assert_eq!(
            w.draft.as_ref().unwrap().definition.summary.title,
            "Original prepared title"
        );
        assert_eq!(w.original_save().unwrap().request_bytes(), original_bytes);
        assert_eq!(w.original_save().unwrap().operation_id(), operation);
        assert!(w.context_text().unwrap().contains("unknown"));
        let completion = CollectionsMessage::EditsCompleted {
            collection_id: id,
            generation,
            operation,
            result: Ok(WriteOutcome {
                scope,
                operation,
                result: WriteResult::Saved(receipt),
            }),
        };
        let _ = update_collections_ui(&mut state, completion.clone());
        let w = collections_tab_mut(&mut state)
            .workspaces
            .get_mut(&id)
            .unwrap();
        assert!(!w.is_editing());
        assert_eq!(
            w.saved_context.as_ref().unwrap().status,
            readback::ReadbackStatus::Updating
        );
        assert_eq!(
            w.published().unwrap().detail.summary.version.revision,
            base,
            "ack is not current-row evidence"
        );
        // Asking again waits until an answer did not come.
        let read = || CollectionsMessage::ReadSavedTitles(id);
        let again = update_collections_ui(&mut state, read());
        assert_eq!(again.task.units(), 0);
        let failed = CollectionsMessage::EditsReadbackLoaded {
            collection_id: id,
            generation,
            operation,
            result: Err("No answer".into()),
        };
        let _ = update_collections_ui(&mut state, failed);
        let w = &collections_tab(&state).unwrap().workspaces[&id];
        assert_eq!(w.error.as_deref(), Some("No answer"));
        assert!(w.lacks_saved_titles());
        let again = update_collections_ui(&mut state, read());
        assert_eq!(again.task.units(), 1);
        let w = collections_tab_mut(&mut state)
            .workspaces
            .get_mut(&id)
            .unwrap();
        assert!(w.error.is_none());
        w.edit_generation = Some(Uuid::new_v4());
        w.begin_edit().unwrap();
        w.stage_title("Newer local draft".into()).unwrap();
        let newer = w.draft.as_ref().unwrap().generation;
        let _ = update_collections_ui(&mut state, completion);
        let _ = update_collections_ui(
            &mut state,
            CollectionsMessage::EditsReadbackLoaded {
                collection_id: id,
                generation,
                operation,
                result: Err("late read".into()),
            },
        );
        let w = &collections_tab(&state).unwrap().workspaces[&id];
        assert_eq!(w.draft.as_ref().unwrap().generation, newer);
        assert_eq!(
            w.draft.as_ref().unwrap().definition.summary.title,
            "Newer local draft"
        );
        assert!(w.error.is_none());
        assert_eq!(w.original_save().unwrap().request_bytes(), original_bytes);
    }

    #[tokio::test]
    async fn reentry_retains_verified_save_membership_and_status() {
        use ferrex_player_api::collection_authoring::CollectionAuthoringReceipt;
        let (mut state, _) = editor_fixture().await;
        let mut workspace =
            super::workspace_tests::qualified_workspace(false, false, true)
                .await;
        let account =
            workspace.authoring_session.as_ref().unwrap().account_id();
        if let AuthenticationFlow::Authenticated { user, .. } =
            &mut state.domains.auth.state.auth_flow
        {
            user.id = account;
        }
        sync_collection_account(&mut state);
        workspace.cancel_edit();
        let source = workspace.edit_source.as_ref().unwrap().clone();
        let observation = &source.observation;
        let id = source.state.collection_id;
        workspace.saved_context = Some(readback::SavedContext {
            receipt: CollectionAuthoringReceipt {
                schema_version: 1,
                operation_id: Uuid::new_v4(),
                payload_hash: "verified-payload".into(),
                collection_id: id,
                base_revision: None,
                result_revision: observation.definition_revision,
                definition_hash: "verified-definition".into(),
                membership_hash: observation.ordered_membership_hash.clone(),
                member_count: observation.member_count,
                outcomes: vec![],
                live_version: observation.live_version,
                available: true,
                replayed: false,
            },
            status: readback::ReadbackStatus::Matched,
            generation: Uuid::new_v4(),
            edit_epoch: workspace.edit_generation,
        });
        let published = workspace.published().unwrap().clone();
        let status = workspace.context_text();
        let tab = collections_tab_mut(&mut state);
        tab.mark_detail_loaded(published.detail.clone());
        tab.item_states.entry(id).or_default().load_state =
            CollectionItemsLoadState::Loaded;
        tab.workspaces.insert(id, workspace);

        let task = ensure_collection_detail_loaded(&mut state, id);
        assert_eq!(task.units(), 0, "same revision needs no competing read");
        let workspace = &collections_tab(&state).unwrap().workspaces[&id];
        assert_eq!(workspace.published(), Some(&published));
        assert_eq!(
            serde_json::to_value(workspace.edit_source.as_ref().unwrap())
                .unwrap(),
            serde_json::to_value(&source).unwrap(),
        );
        assert!(workspace.qualified_source.is_some());
        assert_eq!(workspace.context_text(), status);
        assert_eq!(
            workspace.saved_context.as_ref().unwrap().status,
            readback::ReadbackStatus::Matched
        );
    }

    #[tokio::test]
    async fn refreshed_directory_revision_reloads_details_and_preserves_draft()
    {
        for editing in [false, true] {
            let (mut state, detail) = editor_fixture().await;
            let id = detail.summary.identity.id;
            let mut workspace = self::state::CollectionWorkspace::default();
            workspace
                .observe(model::PublishedCollection {
                    detail: detail.clone(),
                    members: detail.items_preview.clone(),
                    complete: true,
                })
                .unwrap();
            let generation = if editing {
                workspace.begin_edit().unwrap();
                workspace.stage_title("Local name retained".into()).unwrap();
                Some(workspace.draft.as_ref().unwrap().generation)
            } else {
                workspace.error = Some(self::state::EDIT_SOURCE_CHANGED.into());
                None
            };
            let tab = collections_tab_mut(&mut state);
            tab.item_states.entry(id).or_default().load_state =
                CollectionItemsLoadState::Loaded;
            tab.workspaces.insert(id, workspace);
            state.domains.ui.state.view = if editing {
                ViewState::CollectionDetail { collection_id: id }
            } else {
                ViewState::Library
            };
            let mut current = detail.clone();
            current.summary.version.revision += 2;
            current.summary.title = "Supported remote rename".into();
            let _ = update_collections_ui(
                &mut state,
                CollectionsMessage::Loaded(Ok(CollectionListPayload {
                    summaries: vec![current.summary.clone()],
                    page: Default::default(),
                })),
            );
            if !editing {
                drop(ensure_collection_detail_loaded(&mut state, id));
            }
            let tab = collections_tab(&state).unwrap();
            assert!(
                tab.async_state
                    .requests
                    .contains_key(&CollectionOperation::Detail(id))
            );
            assert!(
                tab.async_state
                    .requests
                    .contains_key(&CollectionOperation::Items(id))
            );
            assert_eq!(tab.workspaces[&id].published().unwrap().detail, detail);
            let _ = update_collections_ui(
                &mut state,
                CollectionsMessage::DetailLoaded {
                    collection_id: id,
                    result: Ok(current),
                },
            );
            let workspace = &collections_tab(&state).unwrap().workspaces[&id];
            if let Some(generation) = generation {
                let draft = workspace.draft.as_ref().unwrap();
                assert_eq!(draft.generation, generation);
                assert_eq!(
                    draft.definition.summary.title,
                    "Local name retained"
                );
                assert_eq!(draft.base.detail, detail);
                assert!(workspace.draft_is_stale());
            } else {
                assert!(workspace.error.is_none());
            }
        }
    }

    #[tokio::test]
    #[ignore = "explicit first visible page and complete directory profile"]
    async fn first_display_profile_collections() {
        use ferrex_core::api::types::collections::ListCollectionsResponse;
        use ferrex_player_api::{
            ApiClient,
            adapters::ApiClientAdapter,
            testing::http::{Http, Reply},
        };
        use futures::StreamExt;
        use std::time::{Duration, Instant};

        let (_, detail) = editor_fixture().await;
        for delay_ms in [0, 60] {
            let template = detail.summary.clone();
            let http = Http::new(move |request| {
                let offset = if request.target.contains("cursor=100") {
                    100
                } else if request.target.contains("cursor=50") {
                    50
                } else {
                    0
                };
                std::thread::sleep(Duration::from_millis(delay_ms));
                Reply::data(ListCollectionsResponse {
                    collections: (offset..offset + 50)
                        .map(|i| {
                            let mut summary = template.clone();
                            summary.identity.id =
                                CollectionId(Uuid::from_u128(1000 + i));
                            summary.title = format!("Collection {i}");
                            summary
                        })
                        .collect(),
                    page: CollectionPageInfo {
                        next_cursor: (offset < 100)
                            .then(|| (offset + 50).to_string()),
                        total: 150,
                        limit: 50,
                    },
                })
            });
            for run in 0..5 {
                let (mut state, _) = editor_fixture().await;
                state.api_service = Arc::new(ApiClientAdapter::new(Arc::new(
                    ApiClient::new(http.url.clone()),
                )));
                let mut tasks = Vec::new();
                let mut first_ms = None;
                let start = Instant::now();
                tasks.push(start_collections_refresh(&mut state));
                while let Some(task) = tasks.pop() {
                    let Some(mut stream) =
                        iced_runtime::task::into_stream(task)
                    else {
                        continue;
                    };
                    while let Some(action) = stream.next().await {
                        if let iced_runtime::Action::Output(
                            DomainMessage::Ui(UiMessage::Collections(msg)),
                        ) = action
                        {
                            tasks.push(
                                update_collections_ui(&mut state, msg).task,
                            );
                            if !collections_tab_mut(&mut state)
                                .summaries
                                .is_empty()
                            {
                                first_ms.get_or_insert_with(|| {
                                    start.elapsed().as_secs_f64() * 1000.
                                });
                            }
                        }
                    }
                }
                let total_ms = start.elapsed().as_secs_f64() * 1000.;
                assert_eq!(
                    collections_tab_mut(&mut state).summaries.len(),
                    150
                );
                println!(
                    "FIRST_DISPLAY collections delay_ms={delay_ms} run={run} first_ms={:.2} complete_ms={total_ms:.2}",
                    first_ms.unwrap()
                );
            }
        }
    }

    async fn editor_fixture() -> (State, CollectionDetail) {
        let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
        let summary = api
            .list_collections(ListCollectionsRequest::default())
            .await
            .unwrap()
            .collections
            .remove(0);
        let detail = api
            .get_collection_detail(
                summary.identity.id,
                GetCollectionDetailRequest::default(),
            )
            .await
            .unwrap()
            .collection;
        let mut state = State::new("http://127.0.0.1:9".into());
        let user_id = api.fetch_current_user().await.unwrap().id;
        state.api_service = api;
        state.is_authenticated = true;
        state.domains.auth.state.is_authenticated = true;
        state.domains.auth.state.auth_flow =
            AuthenticationFlow::Authenticated {
                user: ferrex_core::domain::users::user::User {
                    id: user_id,
                    username: "collection_editor_test".into(),
                    display_name: "Test".into(),
                    avatar_url: None,
                    created_at: chrono::Utc::now(),
                    updated_at: chrono::Utc::now(),
                    last_login: None,
                    is_active: true,
                    email: None,
                    preferences: Default::default(),
                },
                mode: ferrex_player_auth::types::AuthenticationMode::Online,
            };
        crate::connection::testing::bind(&mut state);
        sync_collection_account(&mut state);
        let tab = collections_tab_mut(&mut state);
        tab.summaries.push(summary);
        tab.mark_detail_loaded(detail.clone());
        (state, detail)
    }

    fn completed(
        request: CollectionRequest,
        completion: CollectionsMessage,
    ) -> CollectionsMessage {
        CollectionsMessage::RequestCompleted {
            request,
            completion: Box::new(completion),
        }
    }

    #[tokio::test]
    async fn superseded_reads_and_duplicate_mutation_replies_cannot_roll_back_editor()
     {
        let (mut state, mut detail) = editor_fixture().await;
        let id = detail.summary.identity.id;
        let old_read = begin_collection_request(
            &mut state,
            CollectionOperation::Detail(id),
        );
        let current_read = begin_collection_request(
            &mut state,
            CollectionOperation::Detail(id),
        );
        detail.summary.title = "Latest read".into();
        let _ = update_collections_ui(
            &mut state,
            completed(
                current_read,
                CollectionsMessage::DetailLoaded {
                    collection_id: id,
                    result: Ok(detail.clone()),
                },
            ),
        );
        let _ = update_collections_ui(
            &mut state,
            completed(
                old_read,
                CollectionsMessage::DetailLoaded {
                    collection_id: id,
                    result: Err("stale read".into()),
                },
            ),
        );
        assert_eq!(
            collections_tab(&state).unwrap().summary(id).unwrap().title,
            "Latest read"
        );
        assert!(matches!(
            collections_tab(&state).unwrap().detail_state(id),
            CollectionDetailLoadState::Loaded(_)
        ));

        let mutation = begin_collection_request(
            &mut state,
            CollectionOperation::Mutation(id),
        );
        collections_tab_mut(&mut state).ensure_edit_form(id).saving = true;
        let _ = update_collections_ui(
            &mut state,
            completed(
                mutation.clone(),
                CollectionsMessage::MetadataSaved {
                    collection_id: id,
                    result: Err("revision conflict".into()),
                },
            ),
        );
        let form = collections_tab_mut(&mut state).ensure_edit_form(id);
        form.title = "A newer local draft".into();
        form.is_dirty = true;
        let before = form.clone();
        let _ = update_collections_ui(
            &mut state,
            completed(
                mutation,
                CollectionsMessage::MetadataSaved {
                    collection_id: id,
                    result: Ok(UpdateCollectionResponse { collection: detail }),
                },
            ),
        );
        assert_eq!(collections_tab(&state).unwrap().edit_forms[&id], before);
    }

    fn current_page_request(state: &State) -> CollectionRequest {
        let tab = collections_tab(state).unwrap();
        CollectionRequest {
            operation: CollectionOperation::List,
            generation: tab.async_state.requests[&CollectionOperation::List],
            account: collection_account(state),
        }
    }

    fn respond_page(
        state: &mut State,
        request: CollectionRequest,
        row: CollectionSummary,
        next: Option<&str>,
    ) {
        drop(update_collections_ui(
            state,
            completed(
                request,
                CollectionsMessage::Loaded(Ok(CollectionListPayload {
                    summaries: vec![row],
                    page: CollectionPageInfo {
                        total: 2,
                        limit: 1,
                        next_cursor: next.map(str::to_owned),
                    },
                })),
            ),
        ));
    }

    #[tokio::test]
    async fn first_collection_page_is_usable_while_a_late_page_or_retry_cannot_roll_it_back()
     {
        let (mut state, detail) = editor_fixture().await;
        let first = detail.summary;
        let mut second = first.clone();
        second.identity.id = CollectionId(Uuid::new_v4());
        second.title = "Second shelf".into();
        collections_tab_mut(&mut state).summaries.clear();
        drop(start_collections_refresh(&mut state));
        let a = current_page_request(&state);
        respond_page(&mut state, a.clone(), first.clone(), Some("next"));
        let tab = collections_tab(&state).unwrap();
        assert!(tab.load_state.is_loading());
        assert_eq!(tab.summaries, std::slice::from_ref(&first));
        let b = current_page_request(&state);
        respond_page(&mut state, a, second.clone(), None);
        assert_eq!(
            collections_tab(&state).unwrap().summaries,
            std::slice::from_ref(&first)
        );
        respond_page(&mut state, b, second.clone(), Some("next"));
        let tab = collections_tab(&state).unwrap();
        assert!(matches!(tab.load_state, CollectionsLoadState::Error(_)));
        assert_eq!(tab.summaries, std::slice::from_ref(&first));
        drop(start_collections_refresh(&mut state));
        let a = current_page_request(&state);
        respond_page(&mut state, a, second.clone(), Some("next"));
        assert_eq!(
            collections_tab(&state).unwrap().summaries,
            std::slice::from_ref(&first)
        );
        let b = current_page_request(&state);
        respond_page(&mut state, b, first.clone(), None);
        assert_eq!(
            collections_tab(&state).unwrap().summaries,
            vec![second, first]
        );
        assert!(matches!(
            collections_tab(&state).unwrap().load_state,
            CollectionsLoadState::Loaded
        ));
    }

    #[tokio::test]
    async fn a_retired_directory_cannot_publish_a_late_page_into_another_session()
     {
        let (mut state, detail) = editor_fixture().await;
        collections_tab_mut(&mut state).summaries.clear();
        drop(start_collections_refresh(&mut state));
        let a = current_page_request(&state);
        respond_page(&mut state, a, detail.summary.clone(), Some("last"));
        let last = current_page_request(&state);
        reset_collection_session(&mut state);
        drop(start_collections_refresh(&mut state));
        let current = current_page_request(&state);
        respond_page(&mut state, last, detail.summary, None);
        assert!(collections_tab(&state).unwrap().summaries.is_empty());
        assert_eq!(current_page_request(&state).generation, current.generation);
    }

    #[tokio::test]
    async fn acknowledged_metadata_fences_reads_started_before_the_write() {
        let (mut state, mut detail) = editor_fixture().await;
        let id = detail.summary.identity.id;
        let old_detail = begin_collection_request(
            &mut state,
            CollectionOperation::Detail(id),
        );
        let old_list =
            begin_collection_request(&mut state, CollectionOperation::List);
        collections_tab_mut(&mut state).load_state =
            CollectionsLoadState::Loading;
        let mutation = begin_collection_request(
            &mut state,
            CollectionOperation::Mutation(id),
        );
        collections_tab_mut(&mut state).ensure_edit_form(id).saving = true;
        detail.summary.title = "Acknowledged rename".into();
        let _ = update_collections_ui(
            &mut state,
            completed(
                mutation,
                CollectionsMessage::MetadataSaved {
                    collection_id: id,
                    result: Ok(UpdateCollectionResponse { collection: detail }),
                },
            ),
        );
        let _ = update_collections_ui(
            &mut state,
            completed(
                old_detail,
                CollectionsMessage::DetailLoaded {
                    collection_id: id,
                    result: Err("old detail failed".into()),
                },
            ),
        );
        let _ = update_collections_ui(
            &mut state,
            completed(
                old_list,
                CollectionsMessage::Loaded(Err("old list failed".into())),
            ),
        );
        let tab = collections_tab(&state).unwrap();
        assert_eq!(tab.edit_forms[&id].title, "Acknowledged rename");
        assert!(matches!(
            tab.detail_state(id),
            CollectionDetailLoadState::Loaded(_)
        ));
        assert!(
            matches!(tab.load_state, CollectionsLoadState::NotLoaded),
            "invalidated list can be loaded on revisit"
        );
        assert!(
            tab.async_state
                .requests
                .contains_key(&CollectionOperation::Items(id)),
            "scope changes refresh members with fresh authority"
        );
    }

    #[tokio::test]
    async fn logout_server_and_api_changes_reject_old_editor_callbacks() {
        for change in 0..4 {
            let (mut state, detail) = editor_fixture().await;
            let id = detail.summary.identity.id;
            let request = begin_collection_request(
                &mut state,
                CollectionOperation::Detail(id),
            );
            match change {
                // Exercise the production synchronous logout reset, then relogin
                // before the old callback arrives, with exactly the same identity.
                0 => {
                    let _ = crate::common::messages::cross_domain::handle_event(
                        &mut state, crate::common::messages::CrossDomainEvent::UserLoggedOut);
                    state.is_authenticated = true;
                    state.domains.auth.state.is_authenticated = true;
                }
                1 => state.server_url = "http://other-server.invalid".into(),
                2 => {
                    state.api_service =
                        Arc::new(TestApiService::new("http://127.0.0.1:9"))
                }
                _ => {
                    if let AuthenticationFlow::Authenticated { user, .. } =
                        &mut state.domains.auth.state.auth_flow
                    {
                        user.id = Uuid::new_v4();
                    }
                }
            }
            let _ = update_collections_ui(
                &mut state,
                completed(
                    request,
                    CollectionsMessage::DetailLoaded {
                        collection_id: id,
                        result: Ok(detail),
                    },
                ),
            );
            let tab = collections_tab(&state).unwrap();
            assert!(tab.detail_states.is_empty());
            assert!(tab.edit_forms.is_empty());
            assert!(tab.summaries.is_empty());
        }
    }

    #[tokio::test]
    async fn reload_during_each_pending_mutation_preserves_busy_state_and_draft()
     {
        for pending in 0..4 {
            let (mut state, detail) = editor_fixture().await;
            let id = detail.summary.identity.id;
            let tab = collections_tab_mut(&mut state);
            let form = tab.ensure_edit_form(id);
            form.title = "Unrelated draft".into();
            form.is_dirty = true;
            form.conflict = true;
            form.saving = pending == 0;
            form.archiving = pending == 1;
            let before = form.clone();
            if pending == 2 {
                tab.picker_state_mut(id).adding =
                    Some(MediaID::Movie(uuid::Uuid::new_v4().into()));
            }
            if pending == 3 {
                tab.item_action_state_mut(id).in_flight =
                    Some(CollectionItemMutationKind::Removing(
                        CollectionMemberKey::new("pending"),
                    ));
            }
            for message in [
                CollectionsMessage::ReloadAfterConflict(id),
                CollectionsMessage::SaveMetadata(id),
                CollectionsMessage::Archive(id),
            ] {
                let _ = update_collections_ui(&mut state, message);
            }
            let tab = collections_tab(&state).unwrap();
            assert_eq!(tab.edit_forms[&id], before);
            assert!(
                tab.async_state.requests.is_empty(),
                "blocked Reload must not start reads"
            );
            assert!(collection_mutation_pending(&state, id));
            // Even an older ordinary read cannot replace a dirty or pending form.
            let _ = update_collections_ui(
                &mut state,
                CollectionsMessage::DetailLoaded {
                    collection_id: id,
                    result: Ok(detail),
                },
            );
            assert_eq!(
                collections_tab(&state).unwrap().edit_forms[&id],
                before
            );
        }
    }

    #[tokio::test]
    async fn membership_reload_keeps_metadata_draft_and_failed_metadata_reload_keeps_rejection()
     {
        let (mut state, mut detail) = editor_fixture().await;
        let id = detail.summary.identity.id;
        let form = collections_tab_mut(&mut state).ensure_edit_form(id);
        form.title = "Unrelated metadata draft".into();
        form.is_dirty = true;
        let before = form.clone();
        collections_tab_mut(&mut state)
            .picker_state_mut(id)
            .conflict = true;
        let _ = update_collections_ui(
            &mut state,
            CollectionsMessage::ReloadAfterConflict(id),
        );
        detail.summary.title = "Fresh server metadata".into();
        let _ = update_collections_ui(
            &mut state,
            CollectionsMessage::DetailLoaded {
                collection_id: id,
                result: Ok(detail.clone()),
            },
        );
        assert_eq!(collections_tab(&state).unwrap().edit_forms[&id], before);

        let form = collections_tab_mut(&mut state).ensure_edit_form(id);
        form.conflict = true;
        form.error = Some("revision conflict".into());
        let rejected = form.clone();
        let _ = update_collections_ui(
            &mut state,
            CollectionsMessage::ReloadAfterConflict(id),
        );
        let _ = update_collections_ui(
            &mut state,
            CollectionsMessage::DetailLoaded {
                collection_id: id,
                result: Err("offline".into()),
            },
        );
        assert_eq!(collections_tab(&state).unwrap().edit_forms[&id], rejected);
        let _ = update_collections_ui(
            &mut state,
            CollectionsMessage::ReloadAfterConflict(id),
        );
        let _ = update_collections_ui(
            &mut state,
            CollectionsMessage::DetailLoaded {
                collection_id: id,
                result: Ok(detail),
            },
        );
        let form = &collections_tab(&state).unwrap().edit_forms[&id];
        assert_eq!(form.title, "Fresh server metadata");
        assert!(!form.is_dirty && !form.conflict);
    }

    #[tokio::test]
    async fn changed_picker_query_rejects_late_results_without_clearing_new_search()
     {
        let (mut state, detail) = editor_fixture().await;
        let id = detail.summary.identity.id;
        let old = begin_collection_request(
            &mut state,
            CollectionOperation::Picker(id),
        );
        let _ = update_collections_ui(
            &mut state,
            CollectionsMessage::PickerQueryChanged(id, "New query".into()),
        );
        let fresh = begin_collection_request(
            &mut state,
            CollectionOperation::Picker(id),
        );
        collections_tab_mut(&mut state)
            .picker_state_mut(id)
            .searching = true;
        let _ = update_collections_ui(
            &mut state,
            completed(
                old,
                CollectionsMessage::PickerSearchLoaded {
                    collection_id: id,
                    result: Err("old search failed".into()),
                },
            ),
        );
        assert!(collections_tab(&state).unwrap().picker_states[&id].searching);
        assert!(
            collections_tab(&state).unwrap().picker_states[&id]
                .error
                .is_none()
        );
        let _ = update_collections_ui(
            &mut state,
            completed(
                fresh,
                CollectionsMessage::PickerSearchLoaded {
                    collection_id: id,
                    result: Ok(vec![]),
                },
            ),
        );
        assert!(!collections_tab(&state).unwrap().picker_states[&id].searching);
    }

    #[test]
    fn production_revision_conflict_is_recoverable() {
        assert!(is_version_conflict(
            "Server error: collection 00000000-0000-0000-0000-000000000123 revision conflict: expected 2, current 3"
        ));
        assert!(!is_version_conflict("collection title cannot be empty"));
    }

    #[tokio::test]
    async fn pending_metadata_rejects_edits_and_duplicate_submit() {
        let api = TestApiService::new("http://127.0.0.1:9");
        let summary = api
            .list_collections(ListCollectionsRequest::default())
            .await
            .unwrap()
            .collections
            .remove(0);
        let id = summary.identity.id;
        let mut state = State::new("http://127.0.0.1:9".into());
        collections_tab_mut(&mut state).summaries.push(summary);
        for archiving in [false, true] {
            let form = collections_tab_mut(&mut state).ensure_edit_form(id);
            form.title = "Submitted title".into();
            form.description = "Submitted description".into();
            form.is_dirty = true;
            form.saving = !archiving;
            form.archiving = archiving;
            form.error = Some("Retained status".into());
            let before = form.clone();
            for message in [
                CollectionsMessage::EditTitleChanged(id, "Late title".into()),
                CollectionsMessage::EditDescriptionChanged(
                    id,
                    "Late description".into(),
                ),
                CollectionsMessage::EditScopeChanged(
                    id,
                    CollectionMediaScopeChoice::Episodes,
                ),
                CollectionsMessage::SaveMetadata(id),
            ] {
                let _ = update_collections_ui(&mut state, message);
                assert_eq!(
                    collections_tab(&state).unwrap().edit_forms[&id],
                    before
                );
            }
        }
        let form = collections_tab_mut(&mut state).ensure_edit_form(id);
        form.saving = false;
        form.archiving = false;
        form.is_dirty = false;
        form.title.clear();
        form.error = None;
        let before = form.clone();
        let _ = update_collections_ui(
            &mut state,
            CollectionsMessage::SaveMetadata(id),
        );
        assert_eq!(collections_tab(&state).unwrap().edit_forms[&id], before);
    }
}

/// Shows a collection's titles again where they were left.
pub fn restore_collection_detail_scroll(
    state: &State,
    id: CollectionId,
) -> Task<DomainMessage> {
    use crate::domains::ui::views::library_surface::{SurfaceId, retained};
    let Some(titles) = retained(state).surfaces.get(&SurfaceId::Collection(id))
    else {
        return Task::none();
    };
    iced::widget::operation::scroll_to(
        titles.scroll_id.clone(),
        AbsoluteOffset {
            x: 0.0,
            y: titles.scroll_y,
        },
    )
}

pub fn collection_occurrence_focus_id(
    id: CollectionId,
    key: &CollectionMemberKey,
) -> iced::widget::Id {
    iced::widget::Id::from(format!("collection-focus-collection:{id}:{key}"))
}
pub fn collection_action_focus_id(
    id: CollectionId,
    key: &CollectionMemberKey,
    play: bool,
) -> iced::widget::Id {
    iced::widget::Id::from(format!(
        "collection-action-{id}:{key}:{}",
        if play { "play" } else { "details" }
    ))
}
pub fn collection_member_focus_id(
    id: CollectionId,
    media: ferrex_model::MediaID,
) -> iced::widget::Id {
    iced::widget::Id::from(format!("collection-member-{id}-{media:?}"))
}
pub fn remember_collection_member_focus(
    state: &mut State,
    id: CollectionId,
    media: ferrex_model::MediaID,
) {
    collections_tab_mut(state).detail_focus.insert(id, media);
}
pub fn restore_collection_member_focus(
    state: &State,
    id: CollectionId,
) -> Task<DomainMessage> {
    if let Some((key, play)) = collections_tab(state)
        .and_then(|tab| tab.workspaces.get(&id))
        .and_then(|workspace| workspace.return_action.as_ref())
    {
        return iced::advanced::widget::operate(FocusCollectionMember {
            target: collection_action_focus_id(id, key, *play),
            entering: false,
            inside: false,
            focused: false,
        })
        .map(|_| DomainMessage::NoOp);
    }
    let occurrence = crate::domains::ui::views::library_surface::retained(
        state,
    )
    .surfaces
    .get(&crate::domains::ui::views::library_surface::SurfaceId::Collection(id))
    .and_then(|surface| surface.focused.as_ref());
    if let Some(key) = occurrence {
        return iced::advanced::widget::operate(FocusCollectionMember {
            target: iced::widget::Id::from(format!(
                "collection-focus-{}",
                key.0
            )),
            entering: false,
            inside: false,
            focused: false,
        })
        .map(|_| DomainMessage::NoOp);
    }
    collections_tab(state)
        .and_then(|t| t.detail_focus.get(&id))
        .map(|media| {
            iced::advanced::widget::operate(FocusCollectionMember {
                target: collection_member_focus_id(id, *media),
                entering: false,
                inside: false,
                focused: false,
            })
            .map(|_| DomainMessage::NoOp)
        })
        .unwrap_or_else(Task::none)
}

/// Wide actions carry their own ID. A poster groups its pointer targets
/// around a single keyboard stop, so its IDs are on enclosing containers.
struct FocusCollectionMember {
    target: iced::widget::Id,
    entering: bool,
    inside: bool,
    focused: bool,
}
impl iced::advanced::widget::Operation for FocusCollectionMember {
    fn container(&mut self, id: Option<&iced::widget::Id>, _: iced::Rectangle) {
        self.entering = id == Some(&self.target);
    }
    fn scrollable(
        &mut self,
        id: Option<&iced::widget::Id>,
        _: iced::Rectangle,
        _: iced::Rectangle,
        _: iced::Vector,
        _: &mut dyn iced::advanced::widget::operation::Scrollable,
    ) {
        self.entering = id == Some(&self.target);
    }
    fn traverse(
        &mut self,
        operate: &mut dyn FnMut(&mut dyn iced::advanced::widget::Operation),
    ) {
        let previous = self.inside;
        self.inside |= std::mem::take(&mut self.entering);
        operate(self);
        self.inside = previous;
    }
    fn focusable(
        &mut self,
        id: Option<&iced::widget::Id>,
        _: iced::Rectangle,
        state: &mut dyn iced::advanced::widget::operation::Focusable,
    ) {
        if !self.focused && (self.inside || id == Some(&self.target)) {
            self.focused = true;
            state.focus()
        } else {
            state.unfocus()
        }
    }
}

/// A click, Escape and a completed choice all return focus to the control
/// that opened the menu. Nothing moves when the edit came from the row.
fn close_toolbar(
    workspace: &mut state::CollectionWorkspace,
    mode: crate::domains::ui::views::library_surface::ViewMode,
) -> Task<DomainMessage> {
    let Some(panel) = workspace.toolbar_panel.take() else {
        return Task::none();
    };
    let origin = workspace.toolbar_origin.take().unwrap_or(panel);
    let mut preferred = origin.triggers(mode);
    preferred.extend([
        "collection-toolbar-query",
        "collection-title-filter",
        "collection-toolbar-edit",
        "collection-toolbar-details",
    ]);
    iced::advanced::widget::operate(ReturnToolbarFocus {
        preferred: preferred.into_iter().map(iced::widget::Id::new).collect(),
        available: vec![],
    })
    .map(|_| DomainMessage::NoOp)
}

struct ReturnToolbarFocus {
    preferred: Vec<iced::widget::Id>,
    available: Vec<iced::widget::Id>,
}
impl iced::advanced::widget::Operation for ReturnToolbarFocus {
    fn traverse(
        &mut self,
        children: &mut dyn FnMut(&mut dyn iced::advanced::widget::Operation),
    ) {
        children(self);
    }
    fn focusable(
        &mut self,
        id: Option<&iced::widget::Id>,
        _: iced::Rectangle,
        _: &mut dyn iced::advanced::widget::operation::Focusable,
    ) {
        if let Some(id) = id {
            self.available.push(id.clone());
        }
    }
    fn finish(&self) -> iced::advanced::widget::operation::Outcome<()> {
        self.preferred
            .iter()
            .find(|id| self.available.contains(id))
            .map_or(iced::advanced::widget::operation::Outcome::None, |id| {
                iced::advanced::widget::operation::Outcome::Chain(Box::new(
                    iced::advanced::widget::operation::focusable::focus(
                        id.clone(),
                    ),
                ))
            })
    }
}
