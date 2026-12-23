//! Retained navigation for a return whose caller has validated its authority.

use super::Scope;
use crate::domains::ui::{tabs::TabId, types::ViewState};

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
        use super::super::views::{
            library_surface::{self, SurfaceId, ViewMode},
            tenfoot,
        };
        let surface = tenfoot::library_surface_id(state)
            .or_else(|| {
                if state.interface_mode.is_tenfoot()
                    || !matches!(
                        state.domains.ui.state.view,
                        ViewState::Library
                    )
                {
                    return None;
                }
                match library_surface::current_surface(state)? {
                    SurfaceId::BrowseAll => Some(SurfaceId::BrowseAll),
                    id @ SurfaceId::Library(_)
                        if library_surface::card_summaries::indexed_browse(
                            state,
                        ) || library_surface::retained(state)
                            .preferences
                            .mode(id)
                            == ViewMode::Wide =>
                    {
                        Some(id)
                    }
                    _ => None,
                }
            })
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

/// Feature owners open a collection through the shell so Collections owns its
/// content while Back returns to the exact Discovery/Home/Browse caller frame.
pub fn open_collection(
    state: &mut crate::state::State,
    id: ferrex_core::api::types::collections::CollectionId,
) -> crate::common::messages::DomainUpdateResult {
    crate::domains::ui::collection_save::capture_origin(state, None)
        .and_then(|origin| enter_collection(state, id, origin, true))
        .unwrap_or_else(|| {
            crate::common::messages::DomainUpdateResult::task(
                iced::Task::none(),
            )
        })
}

/// Authored collections use the ordinary guarded collection reads while keeping
/// the exact Browse caller captured before naming and commit.
pub(crate) fn open_collection_from_origin(
    state: &mut crate::state::State,
    id: ferrex_core::api::types::collections::CollectionId,
    origin: crate::domains::ui::collection_save::OriginContext,
) -> crate::common::messages::DomainUpdateResult {
    enter_collection(state, id, origin, true).unwrap_or_else(|| {
        crate::common::messages::DomainUpdateResult::task(iced::Task::none())
    })
}

/// Post-Save owns fenced detail/items reads; retain shell Search effects while
/// replacing only the legacy collection-read task. `None` when the
/// navigation controller dropped the open because its caller moved on.
pub(crate) fn open_saved_collection(
    state: &mut crate::state::State,
    id: ferrex_core::api::types::collections::CollectionId,
    origin: crate::domains::ui::collection_save::OriginContext,
) -> Option<crate::common::messages::DomainUpdateResult> {
    enter_collection(state, id, origin, false)
}

/// Open the collection as a child of the caller frame `origin` names, shown
/// under Collections; Back returns to that frame with its presentation. A
/// search overlay showing over the caller becomes the frame Back returns to.
fn enter_collection(
    state: &mut crate::state::State,
    id: ferrex_core::api::types::collections::CollectionId,
    origin: crate::domains::ui::collection_save::OriginContext,
    use_collection_reads: bool,
) -> Option<crate::common::messages::DomainUpdateResult> {
    use crate::{
        common::messages::DomainUpdateResult,
        domains::ui::{collections, search_sessions, search_surface},
    };
    use ferrex_presentation::navigation::NavDestination;
    use iced::Task;
    if matches!(state.domains.ui.state.view,ViewState::CollectionDetail { collection_id } if collection_id==id)
    {
        return Some(DomainUpdateResult::task(Task::none()));
    }
    let searching = state.domains.search.state.presentation.is_open();
    let (caller, kept) = if searching {
        (
            super::navigation::open_search_frame(state, origin.caller, origin)?,
            None,
        )
    } else {
        (origin.caller, Some(origin))
    };
    let opened = super::navigation::open_from(
        state,
        caller,
        ViewState::CollectionDetail { collection_id: id },
        Some(NavDestination::Collections),
    )?;
    if let Some(origin) = kept {
        super::navigation::keep_origin_below(state, origin);
    }
    let retained = if searching {
        search_sessions::remember(state)
    } else {
        Task::none()
    };
    let suspend = search_surface::suspend_for_child(state);
    let mut result = collections::open_collection_detail(state, id);
    if !use_collection_reads {
        result.task = Task::none();
    }
    state.domains.ui.state.scope = Scope::Collections;
    state.domains.ui.state.current_library_id = None;
    state.tab_manager.set_active_tab(TabId::Collections);
    result.task = Task::batch([opened, retained, suspend, result.task]);
    Some(result)
}
