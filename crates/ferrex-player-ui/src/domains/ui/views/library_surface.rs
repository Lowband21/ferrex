//! Shared library/collection presentation. No membership or playback decisions.
pub(crate) mod captions;
pub mod card_summaries;
pub(crate) mod card_text;
pub mod catalogue;
pub mod catalogue_bootstrap;
pub mod cursor;
pub mod index;
pub mod model;
pub(crate) mod preferences;
#[cfg(test)]
mod tests;
pub mod view;
pub mod wide_images;
pub use model::*;

use crate::{domains::ui::shell_ui::Scope, state::State};

pub fn wide_text_profile(state: &State) -> card_text::Profile {
    retained(state).card_text.profile()
}

pub fn retained(state: &State) -> &LibrarySurfaces {
    &state.domains.ui.state.library_surfaces
}
pub fn retained_mut(state: &mut State) -> &mut LibrarySurfaces {
    &mut state.domains.ui.state.library_surfaces
}
pub fn current_surface(state: &State) -> Option<SurfaceId> {
    use crate::domains::ui::types::ViewState;
    match state.domains.ui.state.view {
        ViewState::CollectionDetail { collection_id } => {
            Some(SurfaceId::Collection(collection_id))
        }
        ViewState::Channels => Some(SurfaceId::Channels),
        ViewState::Library
            if state.domains.ui.state.scope == Scope::Collections =>
        {
            Some(SurfaceId::Collections)
        }
        _ => match state.domains.ui.state.scope {
            Scope::BrowseAll => Some(SurfaceId::BrowseAll),
            Scope::Library(id) => Some(SurfaceId::Library(id)),
            _ => None,
        },
    }
}

pub(crate) fn load_preferences(
    state: &mut State,
) -> iced::Task<crate::common::messages::DomainMessage> {
    use crate::{
        common::messages::DomainMessage,
        domains::ui::library_ui::LibraryUiMessage,
    };
    let folder = state.domains.settings.folder.clone();
    let retained = retained_mut(state);
    if !matches!(retained.preference_load, PreferenceLoadState::Idle) {
        return iced::Task::none();
    }
    let generation = retained.preference_generation;
    let request = uuid::Uuid::new_v4();
    retained.preference_load = PreferenceLoadState::Pending {
        request,
        generation,
    };
    iced::Task::perform(preferences::load(folder), move |result| {
        DomainMessage::Ui(
            LibraryUiMessage::ViewPreferencesLoaded(
                request, generation, result,
            )
            .into(),
        )
    })
}

/// Save all local layout choices in the same generation. A late preference
/// read or an older write cannot undo a more recent tab or view change.
pub(crate) fn save_preferences(
    state: &mut State,
) -> iced::Task<crate::common::messages::DomainMessage> {
    use crate::{
        common::messages::DomainMessage,
        domains::ui::library_ui::LibraryUiMessage,
    };
    let folder = state.domains.settings.folder.clone();
    let surfaces = retained_mut(state);
    surfaces.preference_load = PreferenceLoadState::Ready;
    surfaces.preference_generation += 1;
    let generation = surfaces.preference_generation;
    let choices = surfaces.preferences.clone();
    let sequence = preferences::next_write();
    iced::Task::perform(
        preferences::save(folder, choices, sequence),
        move |result| {
            DomainMessage::Ui(
                LibraryUiMessage::ViewPreferencesSaved(generation, result)
                    .into(),
            )
        },
    )
}

pub fn restore_scroll(
    state: &State,
) -> iced::Task<crate::common::messages::DomainMessage> {
    use iced::widget::{operation::scroll_to, scrollable::AbsoluteOffset};
    let Some(id) = current_surface(state) else {
        return iced::Task::none();
    };
    if !state.interface_mode.is_tenfoot()
        && matches!(id, SurfaceId::Library(_))
        && !card_summaries::indexed_browse(state)
        && retained(state).preferences.mode(id) == ViewMode::Posters
    {
        return iced::Task::none();
    }
    retained(state)
        .surfaces
        .get(&id)
        .map_or_else(iced::Task::none, |surface| {
            scroll_to(
                surface.scroll_id.clone(),
                AbsoluteOffset {
                    x: 0.0,
                    y: surface.scroll_y,
                },
            )
        })
}

/// Presentation-only mode/anchor change. Collection owners may supply their
/// ordered occurrence cards via the pure geometry helpers instead.
pub(crate) fn change_browse_mode(
    state: &mut State,
    id: SurfaceId,
    mode: ViewMode,
) -> iced::Task<crate::common::messages::DomainMessage> {
    use crate::domains::ui::tabs::{TabId, TabState};
    use ferrex_core::player_prelude::{MediaID, MovieID, SeriesID};
    use iced::widget::{operation::scroll_to, scrollable::AbsoluteOffset};
    let old_mode = retained(state).preferences.mode(id);
    if old_mode == mode {
        return iced::Task::none();
    }
    if !state.interface_mode.is_tenfoot()
        && old_mode == ViewMode::Posters
        && current_surface(state) == Some(id)
    {
        crate::domains::ui::menu::update::leave_grid(state, id);
    }
    if let Some(task) =
        crate::domains::ui::catalog::desktop::change_mode(state, id, mode)
    {
        return task;
    }
    if !matches!(id, SurfaceId::BrowseAll | SurfaceId::Library(_)) {
        retained_mut(state).preferences.set(id, mode);
        return iced::Task::none();
    }
    if let Some(task) = cursor::reflow(state, id, mode) {
        return task;
    }
    if id == SurfaceId::BrowseAll {
        return change_all_libraries_mode(state, mode);
    }
    let SurfaceId::Library(library) = id else {
        unreachable!()
    };
    let Some(TabState::Library(tab)) =
        state.tab_manager.get_tab(TabId::Library(library))
    else {
        return iced::Task::none();
    };
    let tenfoot = state.interface_mode.is_tenfoot();
    let geometry = |mode| {
        if tenfoot {
            super::tenfoot::browse::geometry(
                state,
                mode,
                super::tenfoot::content_width(state),
            )
        } else {
            super::library::geometry(state, mode, state.window_size.width)
        }
    };
    let old = geometry(old_mode);
    let new = geometry(mode);
    let previous_y = retained(state)
        .surfaces
        .get(&id)
        .map_or(0.0, |surface| surface.scroll_y);
    // Indexed poster and Wide layouts now share the same surface. The
    // local grid remains the scroll owner only on the legacy poster path.
    let legacy_grid = !tenfoot && !card_summaries::indexed_browse(state);
    let first = if legacy_grid && old_mode == ViewMode::Posters {
        (tab.grid_state.scroll_position / tab.grid_state.row_height).floor()
            as usize
            * tab.grid_state.columns
    } else {
        (previous_y / old.row_height).floor() as usize * old.columns
    };
    let scoped_anchor =
        crate::domains::ui::library_ui::scoped_indices::keys(state, library)
            .and_then(|keys| keys.get(first))
            .copied();
    let anchor = scoped_anchor.map(index::BrowseIndex::key).or_else(|| {
        tab.cached_index_ids.get(first).map(|uuid| {
            index::BrowseIndex::key(MediaKey {
                library_id: library,
                media_id: match tab.library_type {
                    ferrex_core::player_prelude::LibraryType::Movies => {
                        MediaID::Movie(MovieID(*uuid))
                    }
                    ferrex_core::player_prelude::LibraryType::Series => {
                        MediaID::Series(SeriesID(*uuid))
                    }
                },
            })
        })
    });
    let offset = if anchor.is_none() {
        0.0
    } else if legacy_grid && mode == ViewMode::Posters {
        (first / tab.grid_state.columns.max(1)) as f32
            * tab.grid_state.row_height
    } else {
        (first / new.columns) as f32 * new.row_height
    };
    let surfaces = retained_mut(state);
    surfaces.preferences.set(id, mode);
    let surface = surfaces.surface_mut(id);
    surface.anchor = anchor;
    surface.scroll_y = offset;
    let mut scroll_id = surface.scroll_id.clone();
    if legacy_grid
        && mode == ViewMode::Posters
        && let Some(TabState::Library(tab)) =
            state.tab_manager.get_tab_mut(TabId::Library(library))
    {
        tab.grid_state.scroll_position = offset;
        tab.grid_state.calculate_visible_range();
        scroll_id = tab.grid_state.scrollable_id.clone();
    }
    scroll_to(scroll_id, AbsoluteOffset { x: 0.0, y: offset })
}

fn change_all_libraries_mode(
    state: &mut State,
    mode: ViewMode,
) -> iced::Task<crate::common::messages::DomainMessage> {
    use crate::domains::ui::library_ui::all_libraries;
    use iced::widget::{operation::scroll_to, scrollable::AbsoluteOffset};
    let id = SurfaceId::BrowseAll;
    let old_mode = retained(state).preferences.mode(id);
    let geometry =
        |mode| super::library::geometry(state, mode, state.window_size.width);
    let previous = retained(state)
        .surfaces
        .get(&id)
        .cloned()
        .unwrap_or_default();
    let (anchor, offset) =
        all_libraries::applied(state).map_or((None, 0.0), |applied| {
            let anchor =
                applied.index.anchor(geometry(old_mode), previous.scroll_y);
            (
                anchor.map(index::BrowseIndex::key),
                if previous.scroll_y <= 0.0 {
                    0.0
                } else {
                    applied.index.offset(geometry(mode), anchor)
                },
            )
        });
    let surfaces = retained_mut(state);
    surfaces.preferences.set(id, mode);
    let surface = surfaces.surface_mut(id);
    surface.anchor = anchor;
    surface.scroll_y = offset;
    scroll_to(
        surface.scroll_id.clone(),
        AbsoluteOffset { x: 0.0, y: offset },
    )
}
