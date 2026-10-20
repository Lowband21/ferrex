//! Retained navigation for a return whose caller has validated its authority.

use super::Scope;
use crate::domains::ui::{
    UIDomainState,
    tabs::{TabId, TabManager},
    types::ViewState,
};

/// In-memory return data, not active routing state or permission to navigate.
/// The caller owns account/attempt checks and any focus or scroll restoration.
#[derive(Debug, Clone)]
pub(crate) struct NavigationReturnPoint {
    view: ViewState,
    history: Vec<ViewState>,
    scope: Scope,
    tab: TabId,
    current_library: Option<ferrex_core::player_prelude::LibraryId>,
}

impl NavigationReturnPoint {
    pub(crate) fn capture(ui: &UIDomainState, tabs: &TabManager) -> Self {
        Self {
            view: ui.view.clone(),
            history: ui.navigation_history.clone(),
            scope: ui.scope,
            tab: tabs.active_tab_id(),
            current_library: ui.current_library_id,
        }
    }

    pub(crate) fn restore(self, ui: &mut UIDomainState, tabs: &mut TabManager) {
        tabs.set_active_tab(self.tab);
        ui.view = self.view;
        ui.scope = self.scope;
        ui.current_library_id = self.current_library;
        ui.navigation_history = self.history;
    }
}

/// Library focus/viewport only. The caller validates account/content authority;
/// current filters, indices, membership, pending operations and runtime remain.
#[derive(Debug, Clone)]
pub(crate) struct LibraryPresentationReturn {
    surface: Option<(
        super::super::views::library_surface::SurfaceId,
        super::super::views::library_surface::SurfaceState,
    )>,
    focus: super::super::views::tenfoot::components::navigation::State,
}
impl LibraryPresentationReturn {
    pub(crate) fn capture(state: &crate::state::State) -> Self {
        let surface = super::super::views::tenfoot::library_surface_id(state)
            .and_then(|id| {
                super::super::views::library_surface::retained(state)
                    .surfaces
                    .get(&id)
                    .cloned()
                    .map(|surface| (id, surface))
            });
        Self {
            surface,
            focus: state.domains.ui.state.tenfoot_library.clone(),
        }
    }
    pub(crate) fn viewport(&self) -> Option<(iced::widget::Id, f32)> {
        self.surface
            .as_ref()
            .map(|(_, surface)| (surface.scroll_id.clone(), surface.scroll_y))
    }
    pub(crate) fn restore(
        &self,
        state: &mut crate::state::State,
    ) -> iced::Task<crate::common::messages::DomainMessage> {
        if let Some((id, saved)) = &self.surface {
            let current =
                super::super::views::library_surface::retained_mut(state)
                    .surface_mut(*id);
            current.scroll_id = saved.scroll_id.clone();
            current.scroll_y = saved.scroll_y;
            current.anchor = saved.anchor.clone();
            current.focused = saved.focused.clone();
        }
        state.domains.ui.state.tenfoot_library = self.focus.clone();
        let scroll =
            self.viewport().map_or_else(iced::Task::none, |(id, y)| {
                iced::widget::operation::scroll_to(
                    id,
                    iced::widget::scrollable::AbsoluteOffset { x: 0.0, y },
                )
            });
        iced::Task::batch([
            scroll,
            super::super::views::tenfoot::prepare_library(state),
        ])
    }
}

/// One owned child journey. Content/session authority is checked before restore.
#[derive(Debug)]
pub(crate) struct CollectionReturn {
    collection: ferrex_core::api::types::collections::CollectionId,
    authority: crate::common::messages::ContentTaskAuthority,
    origin: crate::domains::ui::collection_save::OriginContext,
    search_generation: u64,
    depth: usize,
}

/// Feature owners open a collection through the shell so Collections owns its
/// content while Back retains the exact Discovery/Home/Browse caller.
pub fn open_collection(
    state: &mut crate::state::State,
    id: ferrex_core::api::types::collections::CollectionId,
) -> crate::common::messages::DomainUpdateResult {
    let Some(origin) =
        crate::domains::ui::collection_save::capture_origin(state, None)
    else {
        return crate::common::messages::DomainUpdateResult::task(
            iced::Task::none(),
        );
    };
    enter_collection(state, id, origin, true)
}

/// Authored collections use the ordinary guarded collection reads while keeping
/// the exact Browse caller captured before naming and commit.
pub(crate) fn open_collection_from_origin(
    state: &mut crate::state::State,
    id: ferrex_core::api::types::collections::CollectionId,
    origin: crate::domains::ui::collection_save::OriginContext,
) -> crate::common::messages::DomainUpdateResult {
    enter_collection(state, id, origin, true)
}

/// Post-Save owns fenced detail/items reads; retain shell Search effects while
/// replacing only the legacy collection-read task.
pub(crate) fn open_saved_collection(
    state: &mut crate::state::State,
    id: ferrex_core::api::types::collections::CollectionId,
    origin: crate::domains::ui::collection_save::OriginContext,
) -> crate::common::messages::DomainUpdateResult {
    enter_collection(state, id, origin, false)
}

fn enter_collection(
    state: &mut crate::state::State,
    id: ferrex_core::api::types::collections::CollectionId,
    origin: crate::domains::ui::collection_save::OriginContext,
    use_collection_reads: bool,
) -> crate::common::messages::DomainUpdateResult {
    use crate::{
        common::messages::{ContentTaskAuthority, DomainUpdateResult},
        domains::ui::{collections, search_sessions, search_surface},
    };
    use iced::Task;
    if matches!(state.domains.ui.state.view,ViewState::CollectionDetail { collection_id } if collection_id==id)
    {
        return DomainUpdateResult::task(Task::none());
    }
    let Some(authority) =
        ContentTaskAuthority::capture(state).filter(|a| a.is_current(state))
    else {
        return DomainUpdateResult::task(Task::none());
    };
    let retained = if state.domains.search.state.presentation.is_open() {
        search_sessions::remember(state)
    } else {
        Task::none()
    };
    let suspend = search_surface::suspend_for_child(state);
    let mut result = collections::open_collection_detail(state, id);
    if !use_collection_reads {
        result.task = Task::none();
    }
    state.domains.ui.state.collection_return = Some(CollectionReturn {
        collection: id,
        authority,
        origin,
        search_generation: state.domains.search.state.generation,
        depth: state.domains.ui.state.navigation_history.len(),
    });
    state.domains.ui.state.scope = Scope::Collections;
    state.domains.ui.state.current_library_id = None;
    state.tab_manager.set_active_tab(TabId::Collections);
    result.task = Task::batch([retained, suspend, result.task]);
    result
}

pub(crate) fn return_from_collection(
    state: &mut crate::state::State,
) -> Option<crate::common::messages::DomainUpdateResult> {
    use crate::{
        common::messages::DomainUpdateResult,
        domains::ui::views::library_surface,
    };
    let context = state.domains.ui.state.collection_return.as_ref()?;
    if !matches!(state.domains.ui.state.view,ViewState::CollectionDetail { collection_id } if collection_id==context.collection)
        || state.domains.ui.state.scope != Scope::Collections
        || state.domains.ui.state.navigation_history.len() != context.depth
        || !context.origin.is_collection_child(state)
    {
        return None;
    }
    if !context.authority.is_current(state)
        || context.search_generation != state.domains.search.state.generation
    {
        state.domains.ui.state.collection_return = None;
        return Some(super::destinations::select(
            state,
            super::Destination::Collections,
        ));
    }
    let context = state.domains.ui.state.collection_return.take().unwrap();
    let directory_focus =
        context.origin.is_collections_directory().then(|| {
            iced::widget::Id::from(format!(
                "collection-directory:{}",
                context.collection
            ))
        });
    let restored = context.origin.return_to_origin(state);
    let scroll = library_surface::restore_scroll(state);
    let restore = iced::Task::batch([restored, scroll]);
    Some(DomainUpdateResult::task(
        if let Some(id) = directory_focus {
            restore.chain(iced::widget::operation::focus(id))
        } else {
            restore
        },
    ))
}

/// Restore the original occurrence/action only after nested detail has returned
/// to the same shell-owned collection child under its captured authority.
pub(super) fn restore_collection_child(
    state: &mut crate::state::State,
) -> Option<crate::common::messages::DomainUpdateResult> {
    use crate::{
        common::messages::DomainUpdateResult, domains::ui::collections,
    };
    let ViewState::CollectionDetail { collection_id } =
        state.domains.ui.state.view
    else {
        return None;
    };
    let context = state.domains.ui.state.collection_return.as_ref()?;
    if context.collection != collection_id
        || !context.authority.is_current(state)
        || context.search_generation != state.domains.search.state.generation
        || state.domains.ui.state.navigation_history.len() != context.depth
        || !context.origin.is_collection_child(state)
    {
        state.domains.ui.state.collection_return = None;
        return Some(super::destinations::select(
            state,
            super::Destination::Collections,
        ));
    }
    Some(DomainUpdateResult::task(
        collections::restore_collection_detail_scroll(state, collection_id)
            .chain(collections::restore_collection_member_focus(
                state,
                collection_id,
            )),
    ))
}
