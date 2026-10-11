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
    CollectionId, CollectionMediaScope, CollectionMember,
    CollectionMemberAvailabilityStatus, CollectionMemberKey,
};
use iced::Task;
use std::collections::HashSet;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub(crate) struct CandidateState {
    pub generation: Uuid,
    pub authority: ContentTaskAuthority,
    pub query: String,
    pub order: super::model::CollectionViewOrder,
    pub rows: Vec<CollectionMember>,
    pub items: Vec<CollectionPickerItem>,
    pub seed_items: Vec<CollectionPickerItem>,
    pub selected: HashSet<CollectionMemberKey>,
    pub searching: bool,
    pub error: Option<String>,
    pub staged: bool,
    pub restore_surface: SurfaceState,
    pub restore_mode: ViewMode,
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
    let mut seen = HashSet::new();
    items.into_iter().filter(|item|{
        (!draft.is_live() || matches!(item.media_id,ferrex_model::MediaID::Movie(_)|ferrex_model::MediaID::Episode(_)))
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
        && !collections_tab(state)
            .and_then(|t| t.workspaces.get(&id))
            .and_then(|w| w.published.as_ref())
            .is_some_and(|p| {
                super::can_edit_collection(state, &p.detail.summary)
            })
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
            let items =
                crate::domains::ui::views::library::catalogue_cards(state)
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|card| {
                        card.media.map(|m| CollectionPickerItem {
                            media_id: m.media_id,
                            title: card.title,
                            subtitle: Some(card.metadata),
                            media_kind: (&m.media_id).into(),
                            library_id: Some(m.library_id),
                        })
                    })
                    .collect();
            let items = permitted(state, id, items);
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
                rows: rows(&items),
                seed_items: items.clone(),
                items,
                selected: HashSet::new(),
                searching: false,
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
            Task::batch([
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
                .and_then(|w| w.candidates.as_ref())
                .is_some_and(|c| c.authority.is_current(state) && !c.searching);
            if !valid {
                return DomainUpdateResult::task(Task::none());
            }
            let w = collections_tab_mut(state).workspaces.get_mut(&id).unwrap();
            let c = w.candidates.as_ref().unwrap();
            let members = c
                .rows
                .iter()
                .filter(|m| {
                    c.selected.contains(&m.item_key)
                        && m.title
                            .to_lowercase()
                            .contains(&c.query.trim().to_lowercase())
                })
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
    let service = state.domains.search.service.clone();
    let Some(w) = collections_tab_mut(state).workspaces.get_mut(&id) else {
        return Task::none();
    };
    let Some(c) = w.candidates.as_mut() else {
        return Task::none();
    };
    let query = c.query.trim().to_owned();
    c.generation = Uuid::new_v4();
    let generation = c.generation;
    c.selected.clear();
    c.error = None;
    if query.is_empty() {
        c.searching = false;
        c.items = c.seed_items.clone();
        c.rows = rows(&c.items);
        w.invalidate_projection();
        return Task::none();
    }
    c.searching = true;
    w.invalidate_selection();
    guarded_collection_task(
        state,
        CollectionOperation::Picker(id),
        Task::perform(
            super::search_collection_picker(service, query.clone()),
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
    let current = collections_tab(state)
        .and_then(|t| t.workspaces.get(&id))
        .and_then(|w| w.candidates.as_ref())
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
                c.error = None;
            }
            Err(error) => c.error = Some(error),
        }
        w.invalidate_projection();
    }
    DomainUpdateResult::task(Task::none())
}
