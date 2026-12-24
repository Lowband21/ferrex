//! Bounded desktop artwork windows and Wide presentation demand.
use super::{MediaKey, SurfaceGeometry, SurfaceState, ViewMode};
use crate::{
    common::messages::ContentTaskAuthority,
    domains::{
        metadata::demand_planner::{
            DemandContext, DemandRequestKind, DemandSnapshot,
        },
        ui::{
            shell_ui::Scope,
            tabs::{TabId, TabState},
        },
    },
    state::State,
};
use ferrex_core::player_prelude::{
    BackdropSize, ImageRequest, ImageSize, LibraryType, MediaID, MovieID,
    PosterSize, Priority, SeriesID,
};
use std::time::{Duration, Instant};

/// Select standard variants for the actual rendered physical width. Logical
/// card geometry already includes user scale; window pixel ratio is applied once.
/// Reuse a sufficient loaded tier, including ordinary Poster-grid art.
pub fn pixel_ratio(state: &State) -> f32 {
    super::retained(state).display_pixel_ratio.unwrap_or(1.0)
}
pub fn poster_size(
    state: &State,
    iid: Option<uuid::Uuid>,
    scale: f32,
) -> PosterSize {
    let width = (76.0 * scale * pixel_ratio(state)).min(780.0);
    let sizes = PosterSize::ALL;
    let preferred = sizes
        .iter()
        .copied()
        .find(|s| s.width().is_some_and(|w| w as f32 >= width))
        .unwrap_or(PosterSize::W780);
    iid.and_then(|iid| {
        sizes
            .into_iter()
            .filter(|s| s.width().is_some_and(|w| w as f32 >= width))
            .find(|s| {
                state
                    .image_service
                    .is_loaded(&ImageRequest::new(iid, ImageSize::Poster(*s)))
            })
    })
    .unwrap_or(preferred)
}
pub fn backdrop_size(
    state: &State,
    iid: uuid::Uuid,
    width: f32,
) -> BackdropSize {
    let width = (width * pixel_ratio(state)).min(1280.0);
    let sizes = BackdropSize::ALL;
    let preferred = sizes
        .iter()
        .copied()
        .find(|s| s.width().is_some_and(|w| w as f32 >= width))
        .unwrap_or(BackdropSize::W1280);
    sizes
        .into_iter()
        .filter(|s| s.width().is_some_and(|w| w as f32 >= width))
        .find(|s| {
            state
                .image_service
                .is_loaded(&ImageRequest::new(iid, ImageSize::Backdrop(*s)))
        })
        .unwrap_or(preferred)
}
pub fn row_priority(
    surface: &SurfaceState,
    geometry: SurfaceGeometry,
    row: usize,
    top: f32,
) -> Priority {
    let top = top + row as f32 * geometry.row_height;
    if top + geometry.row_height > surface.scroll_y
        && top < surface.scroll_y + surface.viewport_height
    {
        Priority::Visible
    } else {
        Priority::Preload
    }
}

/// The same geometry, order and one-window bound for both card layouts.
pub(super) fn window(
    state: &State,
    mode: ViewMode,
) -> Option<(SurfaceGeometry, Vec<(MediaKey, Priority)>)> {
    if !super::super::browse_controls::active(state) {
        return None;
    }
    let id = super::current_surface(state)?;
    if super::retained(state).preferences.mode(id) != mode {
        return None;
    }
    let authority =
        ContentTaskAuthority::capture(state).filter(|a| a.is_current(state))?;
    authority.snapshot.as_ref()?;
    let fallback = SurfaceState::default();
    let surface = super::retained(state)
        .surfaces
        .get(&id)
        .unwrap_or(&fallback);
    let geometry =
        super::super::library::geometry(state, mode, state.window_size.width);
    let mut keys = Vec::new();
    match state.domains.ui.state.scope {
        Scope::BrowseAll => {
            let applied =
                crate::domains::ui::library_ui::all_libraries::applied(state)?;
            let mut top = 0.0;
            for group in applied.index.groups() {
                top += SurfaceGeometry::SECTION_HEIGHT;
                for row in geometry.section_rows(group.len(), top, surface) {
                    if keys.len() >= 48 {
                        break;
                    }
                    let priority = row_priority(surface, geometry, row, top);
                    for media in group
                        .iter()
                        .skip(row * geometry.columns)
                        .take(geometry.columns.min(48 - keys.len()))
                    {
                        keys.push((*media, priority));
                    }
                }
                top += if group.is_empty() {
                    SurfaceGeometry::SECTION_HEIGHT
                } else {
                    group.len().div_ceil(geometry.columns) as f32
                        * geometry.row_height
                };
            }
        }
        Scope::Library(library) => {
            let TabState::Library(tab) =
                state.tab_manager.get_tab(TabId::Library(library))?
            else {
                return None;
            };
            for index in geometry
                .visible(
                    crate::domains::ui::library_ui::scoped_indices::keys(
                        state, library,
                    )
                    .map_or(tab.cached_index_ids.len(), <[_]>::len),
                    surface,
                )
                .take(48)
            {
                let scoped =
                    crate::domains::ui::library_ui::scoped_indices::keys(
                        state, library,
                    );
                let uuid = scoped
                    .and_then(|keys| keys.get(index))
                    .map(|m| match m.media_id {
                        MediaID::Movie(id) => id.0,
                        MediaID::Series(id) => id.0,
                        _ => unreachable!(),
                    })
                    .unwrap_or_else(|| tab.cached_index_ids[index]);
                let media_id = match tab.library_type {
                    LibraryType::Movies => MediaID::Movie(MovieID(uuid)),
                    LibraryType::Series => MediaID::Series(SeriesID(uuid)),
                };
                keys.push((
                    MediaKey {
                        library_id: library,
                        media_id,
                    },
                    row_priority(
                        surface,
                        geometry,
                        index / geometry.columns,
                        0.0,
                    ),
                ));
            }
        }
        _ => return None,
    }
    // The view's bounded overscan is the ahead-of-viewport image window. Cap even
    // unusually large native windows; no catalogue-wide image scan is permitted.
    keys.truncate(48);
    if keys.is_empty() {
        return None;
    }
    Some((geometry, keys))
}

/// Current authorized IID demand only. No HTTP, model decode, or private cache.
pub fn demand(state: &State, now: Instant) -> Option<DemandSnapshot> {
    let (geometry, keys) = window(state, ViewMode::Wide)?;
    let mut context = DemandContext::default();
    let mut visible_ids = Vec::new();
    let mut prefetch_ids = Vec::new();
    for (key, priority) in keys {
        let Some(summary) = super::card_summaries::lookup(
            state,
            key.media_id,
            Some(key.library_id),
        )
        .and_then(|c| c.summary) else {
            continue;
        };
        let (poster, backdrop) = (summary.poster_iid, summary.backdrop_iid);
        let bucket = if priority == Priority::Visible {
            &mut visible_ids
        } else {
            &mut prefetch_ids
        };
        if let Some(iid) = poster {
            bucket.push(iid);
            context.override_request(
                iid,
                DemandRequestKind::Poster {
                    size: poster_size(
                        state,
                        Some(iid),
                        state.domains.ui.state.size_provider.scale,
                    ),
                },
            );
        }
        if let Some(iid) = backdrop {
            bucket.push(iid);
            context.override_request(
                iid,
                DemandRequestKind::Backdrop {
                    size: backdrop_size(state, iid, geometry.card_width),
                },
            );
        }
    }
    Some(DemandSnapshot {
        visible_ids,
        prefetch_ids,
        background_ids: vec![],
        timestamp: now,
        context: Some(context),
        poster_size: PosterSize::W154,
    })
}
pub(crate) fn prefetch(state: &mut State, now: Instant) {
    if !super::super::browse_controls::active(state)
        || super::current_surface(state).is_none_or(|id| {
            super::retained(state).preferences.mode(id) != ViewMode::Wide
        })
    {
        return;
    }
    if super::retained(state)
        .wide_image_demand_at
        .is_some_and(|last| {
            now.saturating_duration_since(last) < Duration::from_millis(33)
        })
    {
        return;
    }
    let Some(handle) = state.domains.metadata.state.planner_handle.clone()
    else {
        return;
    };
    super::retained_mut(state).wide_image_demand_at = Some(now);
    if let Some(snapshot) = demand(state, now) {
        handle.send(snapshot);
    }
}
