//! Collection-owned candidate search and exact return within the shared library.
use super::{
    CollectionOperation, CollectionsMessage as M, collections_tab,
    collections_tab_mut, guarded_collection_task,
};
use crate::{
    common::messages::{
        ContentTaskAuthority, DomainMessage, DomainUpdateResult,
    },
    domains::ui::{
        tabs::CollectionPickerItem,
        views::library_surface::{self, SurfaceId, SurfaceState, ViewMode},
    },
    state::State,
};
use ferrex_core::api::types::collections::{
    CollectionId, CollectionMediaKind, CollectionMediaScope, CollectionMember,
    CollectionMemberAvailabilityStatus, CollectionMemberKey,
};
use iced::Task;
use std::{collections::HashSet, sync::Arc};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub(crate) struct CandidateState {
    pub generation: Uuid,
    pub authority: ContentTaskAuthority,
    pub query: String,
    pub order: super::model::CollectionViewOrder,
    pub media_type: CandidateMediaType,
    pub rows: Vec<CollectionMember>,
    pub items: Vec<CollectionPickerItem>,
    pub visit: Uuid,
    pub revision: u64,
    pub selected: HashSet<CollectionMemberKey>,
    pub searching: bool,
    pub error: Option<String>,
    pub staged: bool,
    pub restore_surface: SurfaceState,
    pub restore_mode: ViewMode,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CandidateMediaType {
    #[default]
    AllAllowed,
    Movies,
    Series,
}
impl CandidateMediaType {
    pub(crate) fn kind(self) -> Option<CollectionMediaKind> {
        match self {
            Self::AllAllowed => None,
            Self::Movies => Some(CollectionMediaKind::Movie),
            Self::Series => Some(CollectionMediaKind::Series),
        }
    }
    pub(crate) fn allows(self, media: &ferrex_model::MediaID) -> bool {
        self.kind().is_none_or(|kind| kind == media.into())
    }
    pub(crate) fn allowed_in(self, scope: &CollectionMediaScope) -> bool {
        let Some(kind) = self.kind() else {
            return true;
        };
        match scope {
            CollectionMediaScope::All => true,
            CollectionMediaScope::Types { media_types } => {
                media_types.contains(&kind)
            }
            CollectionMediaScope::Library { media_types, .. } => {
                media_types.is_empty() || media_types.contains(&kind)
            }
            CollectionMediaScope::ExplicitItems { item_keys } => {
                let prefix = match self {
                    Self::Movies => "movie:",
                    Self::Series => "series:",
                    Self::AllAllowed => unreachable!(),
                };
                item_keys.iter().any(|key| key.as_str().starts_with(prefix))
            }
        }
    }
}
#[derive(Debug, Clone)]
pub enum CandidateAction {
    Open,
    Back,
    StageSelected,
}

fn rows(items: &[CollectionPickerItem]) -> Vec<CollectionMember> {
    items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let mut row = CollectionMember::new(
                item.media_id,
                item.title.clone(),
                i as u32,
            );
            row.item_key = CollectionMemberKey::new(format!(
                "candidate:{}",
                CollectionMemberKey::for_media(&item.media_id)
            ));
            // Search discloses an identity; it does not establish playback availability.
            row.availability.status =
                CollectionMemberAvailabilityStatus::Pending;
            row
        })
        .collect()
}
fn permitted(
    state: &State,
    id: CollectionId,
    items: Vec<CollectionPickerItem>,
) -> Vec<CollectionPickerItem> {
    let Some(workspace) =
        collections_tab(state).and_then(|t| t.workspaces.get(&id))
    else {
        return vec![];
    };
    let Some(draft) = workspace.draft.as_ref() else {
        return vec![];
    };
    let Some(grant) = state
        .content_access
        .as_ref()
        .filter(|grant| grant.is_current(crate::host_now()))
    else {
        return vec![];
    };
    let mut seen = HashSet::new();
    let media_type = workspace
        .candidates
        .as_ref()
        .map_or(CandidateMediaType::AllAllowed, |c| c.media_type);
    items.into_iter().filter(|item|{
        item.library_id.is_some_and(|owner| grant.permitted_library_ids.contains(&owner))
            && item.media_kind == (&item.media_id).into()
            && !item.media_id.as_uuid().is_nil()
            && media_type.allows(&item.media_id)
            && (!draft.is_live() || matches!(item.media_id,ferrex_model::MediaID::Movie(_)|ferrex_model::MediaID::Series(_)))
            && super::validate_media_scope_for_picker(&draft.definition.summary,item).is_ok()
            && (!matches!(&draft.definition.summary.media_scope,CollectionMediaScope::Library {library_id,..} if item.library_id!=Some(*library_id)))
            && seen.insert(item.media_id)
    }).collect()
}
pub(crate) fn update(
    state: &mut State,
    id: CollectionId,
    action: CandidateAction,
) -> DomainUpdateResult {
    if !matches!(action, CandidateAction::Back)
        && (!matches!(state.domains.ui.state.view, crate::domains::ui::types::ViewState::CollectionDetail { collection_id } if collection_id == id)
            || !collections_tab(state)
                .and_then(|t| t.workspaces.get(&id))
                .and_then(|w| w.published.as_ref())
                .is_some_and(|p| {
                    super::can_edit_collection(state, &p.detail.summary)
                }))
    {
        return DomainUpdateResult::task(Task::none());
    }
    let task = match action {
        CandidateAction::Open => {
            let Some(authority) = ContentTaskAuthority::capture(state)
                .filter(|a| a.is_current(state))
            else {
                return DomainUpdateResult::task(Task::none());
            };
            if !collections_tab(state)
                .and_then(|t| t.workspaces.get(&id))
                .is_some_and(|w| {
                    w.require_mutable().is_ok() && w.candidates.is_none()
                })
            {
                return DomainUpdateResult::task(Task::none());
            }
            let surface_id = SurfaceId::Collection(id);
            let mode = library_surface::retained(state)
                .preferences
                .mode(surface_id);
            let surface = library_surface::retained_mut(state)
                .surface_mut(surface_id)
                .clone();
            let scroll_id = surface.scroll_id.clone();
            let w = collections_tab_mut(state).workspaces.get_mut(&id).unwrap();
            w.candidates = Some(CandidateState {
                generation: Uuid::new_v4(),
                authority,
                query: String::new(),
                order: Default::default(),
                media_type: Default::default(),
                rows: Vec::new(),
                items: Vec::new(),
                visit: w.media_hydration.visit,
                revision: w
                    .draft
                    .as_ref()
                    .unwrap()
                    .definition
                    .summary
                    .version
                    .revision,
                selected: HashSet::new(),
                searching: true,
                error: None,
                staged: false,
                restore_surface: surface,
                restore_mode: mode,
            });
            w.invalidate_projection();
            w.toolbar_panel = None;
            w.toolbar_origin = None;
            let surface =
                library_surface::retained_mut(state).surface_mut(surface_id);
            surface.scroll_y = 0.;
            surface.anchor = None;
            surface.focused = None;
            let seed = search(state, id);
            Task::batch([
                seed,
                iced::widget::operation::scroll_to(
                    scroll_id,
                    iced::widget::scrollable::AbsoluteOffset { x: 0., y: 0. },
                ),
                iced::widget::operation::focus(iced::widget::Id::new(
                    "collection-toolbar-actions",
                )),
            ])
        }
        CandidateAction::Back => {
            let Some(w) = collections_tab_mut(state).workspaces.get_mut(&id)
            else {
                return DomainUpdateResult::task(Task::none());
            };
            let Some(c) = w.candidates.take() else {
                return DomainUpdateResult::task(Task::none());
            };
            w.invalidate_projection();
            w.toolbar_panel = None;
            w.toolbar_origin = None;
            let surface_id = SurfaceId::Collection(id);
            let scroll = iced::widget::operation::scroll_to(
                c.restore_surface.scroll_id.clone(),
                iced::widget::scrollable::AbsoluteOffset {
                    x: 0.,
                    y: c.restore_surface.scroll_y,
                },
            );
            *library_surface::retained_mut(state).surface_mut(surface_id) =
                c.restore_surface;
            let mode = crate::domains::ui::library_ui::update_library_ui(
                state,
                crate::domains::ui::library_ui::LibraryUiMessage::SetViewMode(
                    surface_id,
                    c.restore_mode,
                ),
            );
            Task::batch([
                scroll,
                mode.task,
                iced::widget::operation::focus(iced::widget::Id::new(
                    "collection-toolbar-actions",
                )),
            ])
        }
        CandidateAction::StageSelected => {
            let valid = collections_tab(state)
                .and_then(|t| t.workspaces.get(&id))
                .is_some_and(|w| {
                    w.require_mutable().is_ok()
                        && w.candidates.as_ref().is_some_and(|c| {
                            c.authority.is_current(state)
                                && c.visit == w.media_hydration.visit
                                && w.draft.as_ref().is_some_and(|d| {
                                    c.revision
                                        == d.definition.summary.version.revision
                                })
                                && !c.searching
                        })
                });
            if !valid {
                return DomainUpdateResult::task(Task::none());
            }
            let w = collections_tab_mut(state).workspaces.get_mut(&id).unwrap();
            let c = w.candidates.as_ref().unwrap();
            let members = w
                .library_input()
                .unwrap()
                .rows
                .iter()
                .filter(|m| c.selected.contains(&m.item_key))
                .map(|m| {
                    let mut member = m.clone();
                    member.item_key =
                        format!("added:{}", Uuid::new_v4()).into();
                    member
                })
                .collect();
            w.error = w.stage_add_many(members).err().map(str::to_owned);
            if w.error.is_none() {
                w.candidates.as_mut().unwrap().staged = true;
            }
            Task::none()
        }
    };
    DomainUpdateResult::task(task)
}
pub(crate) fn search(
    state: &mut State,
    id: CollectionId,
) -> Task<DomainMessage> {
    search_with_selection(state, id, false)
}
pub(crate) fn search_preserving_selection(
    state: &mut State,
    id: CollectionId,
) -> Task<DomainMessage> {
    search_with_selection(state, id, true)
}
fn search_with_selection(
    state: &mut State,
    id: CollectionId,
    preserve_selection: bool,
) -> Task<DomainMessage> {
    if !matches!(state.domains.ui.state.view, crate::domains::ui::types::ViewState::CollectionDetail { collection_id } if collection_id == id)
    {
        return Task::none();
    }
    if !collections_tab(state)
        .and_then(|t| t.workspaces.get(&id))
        .is_some_and(|w| {
            w.require_mutable().is_ok()
                && w.candidates.as_ref().is_some_and(|c| {
                    c.authority.is_current(state)
                        && c.visit == w.media_hydration.visit
                        && w.draft.as_ref().is_some_and(|d| {
                            c.revision == d.definition.summary.version.revision
                        })
                })
        })
    {
        return Task::none();
    }
    // Use this collection session's API, independent of visible Browse scope or
    // the search route's retained service/cache.
    let service = Arc::new(ferrex_player_search::SearchService::new(
        Some(state.api_service.clone()),
        None,
    ));
    let Some(w) = collections_tab_mut(state).workspaces.get_mut(&id) else {
        return Task::none();
    };
    let scope = w
        .draft
        .as_ref()
        .map(|d| d.definition.summary.media_scope.clone());
    let Some(c) = w.candidates.as_mut() else {
        return Task::none();
    };
    let query = c.query.trim().to_owned();
    c.generation = Uuid::new_v4();
    let generation = c.generation;
    if !preserve_selection {
        c.selected.clear();
    }
    let media_type = c.media_type;
    c.error = None;
    c.searching = true;
    if !preserve_selection {
        c.rows.clear();
        c.items.clear();
    }
    w.invalidate_projection();
    if query.is_empty() {
        return seed(state, id, generation);
    }
    guarded_collection_task(
        state,
        CollectionOperation::Picker(id),
        Task::perform(
            super::search_collection_picker_filtered(
                service,
                query.clone(),
                scope.unwrap_or(CollectionMediaScope::All),
                media_type,
            ),
            move |result| {
                DomainMessage::Ui(
                    M::CandidatesLoaded {
                        collection_id: id,
                        generation,
                        query: query.clone(),
                        result,
                    }
                    .into(),
                )
            },
        ),
    )
}
pub(crate) fn loaded(
    state: &mut State,
    id: CollectionId,
    generation: Uuid,
    query: String,
    result: Result<Vec<CollectionPickerItem>, String>,
) -> DomainUpdateResult {
    let current = matches!(state.domains.ui.state.view, crate::domains::ui::types::ViewState::CollectionDetail { collection_id } if collection_id == id)
        && collections_tab(state)
            .and_then(|t| t.workspaces.get(&id))
            .filter(|w| w.require_mutable().is_ok())
            .and_then(|w| {
                w.candidates.as_ref().filter(|c| {
                    c.visit == w.media_hydration.visit
                        && c.revision
                            == w.draft
                                .as_ref()
                                .unwrap()
                                .definition
                                .summary
                                .version
                                .revision
                })
            })
            .is_some_and(|c| {
                c.generation == generation
                    && c.query.trim() == query
                    && c.authority.is_current(state)
            });
    if current {
        let result = result.map(|items| permitted(state, id, items));
        let w = collections_tab_mut(state).workspaces.get_mut(&id).unwrap();
        let c = w.candidates.as_mut().unwrap();
        c.searching = false;
        match result {
            Ok(items) => {
                c.rows = rows(&items);
                c.items = items;
                let keys: HashSet<_> =
                    c.rows.iter().map(|row| row.item_key.clone()).collect();
                c.selected.retain(|key| keys.contains(key));
                c.error = None;
            }
            Err(error) => {
                c.rows.clear();
                c.items.clear();
                c.selected.clear();
                c.error = Some(error);
            }
        }
        w.invalidate_projection();
    }
    DomainUpdateResult::task(Task::none())
}

/// Only scalar title/owner rows are retained; card art remains in the shared cache.
#[derive(Debug, Clone)]
pub struct CandidateSeed {
    items: Vec<CollectionPickerItem>,
    fence: Option<ferrex_player_api::media_cards::CardSessionFence>,
}
fn seed(
    state: &mut State,
    id: CollectionId,
    generation: Uuid,
) -> Task<DomainMessage> {
    use crate::domains::ui::library_ui::all_libraries;
    use ferrex_core::{
        api::types::{
            FilterIndicesRequest, catalog_indices::*, media_cards::*,
        },
        query::types::{MediaTypeFilter, SortBy, SortOrder},
    };
    use ferrex_player_api::media_cards::CardSummaryRequest;
    let Some(authority) =
        ContentTaskAuthority::capture(state).filter(|a| a.is_current(state))
    else {
        return Task::none();
    };
    let Some(grant) = authority.snapshot.clone() else {
        return Task::none();
    };
    let Some((scope, selected_type)) = collections_tab(state)
        .and_then(|t| t.workspaces.get(&id))
        .and_then(|w| w.draft.as_ref().zip(w.candidates.as_ref()))
        .map(|(d, c)| (d.definition.summary.media_scope.clone(), c.media_type))
    else {
        return Task::none();
    };
    let (library_id, kinds) = match scope.clone() {
        CollectionMediaScope::All => (None, Vec::new()),
        CollectionMediaScope::ExplicitItems { .. } => (None, Vec::new()),
        CollectionMediaScope::Types { media_types } => (None, media_types),
        CollectionMediaScope::Library {
            library_id,
            media_types,
        } => (Some(library_id), media_types),
    };
    let kinds = selected_type.kind().map_or(kinds, |kind| vec![kind]);
    let media_type = match kinds.as_slice() {
        [ferrex_core::api::types::collections::CollectionMediaKind::Movie] => {
            Some(MediaTypeFilter::Movie)
        }
        [ferrex_core::api::types::collections::CollectionMediaKind::Series] => {
            Some(MediaTypeFilter::Series)
        }
        _ => None,
    };
    let filters = FilterIndicesRequest {
        media_type,
        content_ratings: Vec::new(),
        genres: Vec::new(),
        year_range: None,
        rating_range: None,
        resolution_range: None,
        watch_status: None,
        search: None,
        sort: Some(SortBy::Title),
        order: Some(SortOrder::Ascending),
    };
    let request = AllLibraryIndicesRequest {
        schema_version: ALL_LIBRARY_INDEX_VERSION,
        request_id: Uuid::new_v4(),
        library_id,
        filters: filters.clone(),
        expected: None,
    };
    let api = state.api_service.clone();
    // Both futures capture native login before queueing. Keep that capability
    // fence across the second summary read and its publication.
    let caps = api.card_capabilities();
    let read = api.catalog_index(request.clone());
    guarded_collection_task(
        state,
        CollectionOperation::Picker(id),
        Task::perform(
            async move {
                let caps = caps.await.map_err(|e| e.to_string())?;
                if !caps.supported || !caps.is_current() {
                    return Err(
                        "Search for a title to add it on this server.".into()
                    );
                }
                let response = read.await.map_err(|e| e.to_string())?;
                if response.request_id != request.request_id
                    || !caps.is_current()
                {
                    return Err("Library titles changed. Search again.".into());
                }
                let applied = all_libraries::validate(
                    response, &authority, &filters, library_id,
                )?;
                // Interleave partition prefixes for Mixed; never hide Series behind a
                // first-page run of Movies or present this bounded prefix as complete.
                let mut keys = Vec::new();
                let mut seen = HashSet::new();
                let partitions = applied.index.groups();
                let prefix_len =
                    partitions.iter().map(|p| p.len()).max().unwrap_or(0);
                for i in 0..prefix_len {
                    for partition in applied.index.groups() {
                        if let Some(key) = partition.get(i) {
                            if scope.allows_media(&key.media_id)
                                && selected_type.allows(&key.media_id)
                                && seen.insert(key.media_id)
                                && !key.media_id.as_uuid().is_nil()
                            {
                                keys.push(*key);
                                if keys.len() == MEDIA_CARDS_LIMIT {
                                    break;
                                }
                            }
                        }
                    }
                    if keys.len() == MEDIA_CARDS_LIMIT {
                        break;
                    }
                }
                if keys.is_empty() {
                    return Ok(CandidateSeed {
                        items: Vec::new(),
                        fence: caps.session_fence,
                    });
                }
                if !caps.is_current() {
                    return Err("Your session changed. Search again.".into());
                }
                let summary = CardSummaryRequest {
                    authority: grant,
                    wire: ResolveMediaCardsRequest {
                        schema_version: MEDIA_CARDS_VERSION,
                        request_id: Uuid::new_v4(),
                        media_ids: keys
                            .iter()
                            .map(|key| key.media_id)
                            .collect(),
                        expected: Some(applied.stamp),
                    },
                };
                let response = api
                    .resolve_media_cards(summary.clone())
                    .await
                    .map_err(|e| e.to_string())?;
                summary
                    .validate_response(&response)
                    .map_err(|e| e.to_string())?;
                if !caps.is_current() {
                    return Err("Your session changed. Search again.".into());
                }
                let items = response
                    .wire
                    .items
                    .into_iter()
                    .zip(keys)
                    .filter_map(|(card, key)| {
                        let title = card.summary?.title;
                        (card.library_id == Some(key.library_id)
                            && card.media_id == key.media_id)
                            .then(|| CollectionPickerItem {
                                media_id: key.media_id,
                                library_id: Some(key.library_id),
                                media_kind: (&key.media_id).into(),
                                title,
                                subtitle: None,
                            })
                    })
                    .collect();
                Ok(CandidateSeed {
                    items,
                    fence: response.session_fence.or(caps.session_fence),
                })
            },
            move |result| {
                DomainMessage::Ui(
                    M::CandidateSeedLoaded {
                        collection_id: id,
                        generation,
                        result,
                    }
                    .into(),
                )
            },
        ),
    )
}
pub(crate) fn seed_loaded(
    state: &mut State,
    id: CollectionId,
    generation: Uuid,
    result: Result<CandidateSeed, String>,
) -> DomainUpdateResult {
    let result = result.and_then(|seed| {
        if seed.fence.as_ref().is_some_and(|f| !f.is_current()) {
            return Err("Your session changed. Search again.".into());
        }
        Ok(seed.items)
    });
    loaded(state, id, generation, String::new(), result)
}

#[cfg(test)]
#[path = "candidates_tests.rs"]
mod tests;
