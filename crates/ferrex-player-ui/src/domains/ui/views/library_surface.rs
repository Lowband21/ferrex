//! Shared library/collection presentation. No membership or playback decisions.
pub mod catalogue;
pub mod index;
pub mod model;
pub(crate) mod preferences;
#[cfg(test)]
mod tests;
pub mod view;
pub use model::*;

use crate::{domains::ui::shell_ui::Scope, state::State};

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
    let retained = retained_mut(state);
    if retained.preferences_requested {
        return iced::Task::none();
    }
    retained.preferences_requested = true;
    let generation = retained.preference_generation;
    iced::Task::perform(preferences::load(), move |result| {
        DomainMessage::Ui(
            LibraryUiMessage::ViewPreferencesLoaded(generation, result).into(),
        )
    })
}

pub fn restore_scroll(
    state: &State,
) -> iced::Task<crate::common::messages::DomainMessage> {
    use iced::widget::{operation::scroll_to, scrollable::AbsoluteOffset};
    let Some(id) = current_surface(state) else {
        return iced::Task::none();
    };
    if matches!(id, SurfaceId::Library(_))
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
    use ferrex_core::player_prelude::{MediaID, MediaIDLike};
    use iced::widget::{operation::scroll_to, scrollable::AbsoluteOffset};
    if !matches!(id, SurfaceId::BrowseAll | SurfaceId::Library(_)) {
        retained_mut(state).preferences.set(id, mode);
        return iced::Task::none();
    }
    let old_mode = retained(state).preferences.mode(id);
    if old_mode == mode {
        return iced::Task::none();
    }
    if id == SurfaceId::BrowseAll {
        return change_all_libraries_mode(state, mode);
    }
    let mut cards = super::library::catalogue_cards(state).unwrap_or_default();
    if let SurfaceId::Library(library) = id {
        cards.retain(|c| c.media.is_some_and(|m| m.library_id == library));
        if let Some(TabState::Library(tab)) =
            state.tab_manager.get_tab(TabId::Library(library))
        {
            let order: std::collections::HashMap<_, _> = tab
                .cached_index_ids
                .iter()
                .enumerate()
                .map(|(i, id)| (*id, i))
                .collect();
            cards.retain(|c| {
                c.media
                    .is_some_and(|m| order.contains_key(&m.media_id.to_uuid()))
            });
            cards.sort_by_key(|c| order[&c.media.unwrap().media_id.to_uuid()]);
        }
    }
    let layout = &state.domains.ui.state.scaled_layout;
    let old = SurfaceGeometry::new(
        old_mode,
        state.window_size.width,
        layout.scale,
        layout.container_width,
        layout.poster_total_height + 2.0 * layout.v_animation_padding,
    );
    let new = SurfaceGeometry::new(
        mode,
        state.window_size.width,
        layout.scale,
        layout.container_width,
        layout.poster_total_height + 2.0 * layout.v_animation_padding,
    );
    let previous = retained(state)
        .surfaces
        .get(&id)
        .cloned()
        .unwrap_or_default();
    let movies: Vec<_> = cards
        .iter()
        .filter(|c| {
            c.media
                .is_some_and(|m| matches!(m.media_id, MediaID::Movie(_)))
        })
        .cloned()
        .collect();
    let series: Vec<_> = cards
        .iter()
        .filter(|c| {
            c.media
                .is_some_and(|m| matches!(m.media_id, MediaID::Series(_)))
        })
        .cloned()
        .collect();
    let anchor = if id == SurfaceId::BrowseAll {
        old.section_anchor(&[&movies, &series], previous.scroll_y)
    } else if let SurfaceId::Library(library) = id {
        if old_mode == ViewMode::Posters {
            state
                .tab_manager
                .get_tab(TabId::Library(library))
                .and_then(|t| t.grid_state())
                .and_then(|g| {
                    cards.get(
                        (g.scroll_position / g.row_height).floor() as usize
                            * g.columns,
                    )
                })
                .map(|c| c.key.clone())
        } else {
            cards
                .get(
                    (previous.scroll_y / old.row_height).floor() as usize
                        * old.columns,
                )
                .map(|c| c.key.clone())
        }
    } else {
        previous.anchor.clone()
    };
    let offset = if id == SurfaceId::BrowseAll {
        new.section_offset(&[&movies, &series], anchor.as_ref())
    } else {
        new.offset_for(anchor.as_ref(), &cards)
    };
    let surfaces = retained_mut(state);
    surfaces.preferences.set(id, mode);
    let surface = surfaces.surface_mut(id);
    surface.anchor = anchor.clone();
    surface.scroll_y = offset;
    let mut scroll_id = surface.scroll_id.clone();
    let mut offset = offset;
    if let SurfaceId::Library(library) = id
        && mode == ViewMode::Posters
    {
        if let Some(TabState::Library(tab)) =
            state.tab_manager.get_tab_mut(TabId::Library(library))
        {
            let index = anchor
                .and_then(|key| cards.iter().position(|i| i.key == key))
                .unwrap_or(0);
            offset = (index / tab.grid_state.columns.max(1)) as f32
                * tab.grid_state.row_height;
            tab.grid_state.scroll_position = offset;
            tab.grid_state.calculate_visible_range();
            scroll_id = tab.grid_state.scrollable_id.clone();
        }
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
    let layout = &state.domains.ui.state.scaled_layout;
    let geometry = |mode| {
        SurfaceGeometry::new(
            mode,
            state.window_size.width,
            layout.scale,
            layout.container_width,
            layout.poster_total_height + 2.0 * layout.v_animation_padding,
        )
    };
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
                applied.index.offset(geometry(mode), anchor),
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
