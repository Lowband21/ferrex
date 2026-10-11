//! Bounded Wide artwork demand through the ordinary image planner and cache.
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
use ferrex_player_repository::{QualifiedMedia, QualifiedMediaQuery};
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
    let width = 76.0 * scale * pixel_ratio(state);
    let sizes = PosterSize::ALL;
    let preferred = sizes
        .iter()
        .copied()
        .find(|s| s.width().is_some_and(|w| w as f32 >= width))
        .unwrap_or(PosterSize::Original(None));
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
    let width = width * pixel_ratio(state);
    let sizes = BackdropSize::ALL;
    let preferred = sizes
        .iter()
        .copied()
        .find(|s| s.width().is_some_and(|w| w as f32 >= width))
        .unwrap_or(BackdropSize::Original(None));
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

/// Current authorized IID demand only. No HTTP, model decode, or private cache.
pub fn demand(state: &State, now: Instant) -> Option<DemandSnapshot> {
    if !super::super::browse_controls::active(state) {
        return None;
    }
    let id = super::current_surface(state)?;
    if super::retained(state).preferences.mode(id) != ViewMode::Wide {
        return None;
    }
    let authority =
        ContentTaskAuthority::capture(state).filter(|a| a.is_current(state))?;
    let grant = authority.snapshot.as_ref()?;
    let fallback = SurfaceState::default();
    let surface = super::retained(state)
        .surfaces
        .get(&id)
        .unwrap_or(&fallback);
    let geometry = super::super::library::geometry(
        state,
        ViewMode::Wide,
        state.window_size.width,
    );
    let mut keys = Vec::new();
    match state.domains.ui.state.scope {
        Scope::BrowseAll => {
            let applied =
                crate::domains::ui::library_ui::all_libraries::applied(state)?;
            let mut top = 0.0;
            for group in applied.index.groups() {
                top += 48.0;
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
                    48.0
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
                .visible(tab.cached_index_ids.len(), surface)
                .take(48)
            {
                let uuid = tab.cached_index_ids[index];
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
    let queries = keys
        .iter()
        .map(|(key, _)| QualifiedMediaQuery {
            media_id: key.media_id,
            expected_library: Some(key.library_id),
        })
        .collect::<Vec<_>>();
    let records = state
        .domains
        .ui
        .state
        .repo_accessor
        .qualified_media(grant, None, &queries)
        .ok()?;
    let mut context = DemandContext::default();
    let mut visible_ids = Vec::new();
    let mut prefetch_ids = Vec::new();
    for ((_, priority), record) in keys.into_iter().zip(records.records) {
        let Some(record) = record else {
            continue;
        };
        let (poster, backdrop) = match record.media {
            QualifiedMedia::Movie(y) => {
                let d = &y.get().details;
                (
                    d.primary_poster_iid.as_ref().copied(),
                    d.primary_backdrop_iid.as_ref().copied(),
                )
            }
            QualifiedMedia::Series(y) => {
                let d = &y.get().details;
                (
                    d.primary_poster_iid.as_ref().copied(),
                    d.primary_backdrop_iid.as_ref().copied(),
                )
            }
            _ => continue,
        };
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
