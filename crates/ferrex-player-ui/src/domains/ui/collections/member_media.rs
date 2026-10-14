//! Collection occurrence metadata is resolved by typed identity in the visible
//! window; saved membership never depends on a complete local catalogue.
use super::{collection_summary_for, collections_tab};
use crate::{common::messages::ContentTaskAuthority, state::State};
use ferrex_core::api::types::collections::{
    CollectionId, CollectionMediaScope,
};
use ferrex_model::MediaID;
use ferrex_player_repository::{QualifiedMediaQuery, QualifiedMediaRecord};

/// Passive presentation uses shared bounded summaries. Only an explicit old
/// server capability permits full-reference fallback; unknown support is inert.
pub(crate) fn ensure_presentation(
    state: &mut State,
    collection: CollectionId,
) -> iced::Task<crate::common::messages::DomainMessage> {
    use crate::domains::ui::views::library_surface::{
        self, SurfaceGeometry, SurfaceId, card_summaries,
    };
    if !matches!(state.domains.ui.state.view, crate::domains::ui::types::ViewState::CollectionDetail { collection_id } if collection_id == collection)
    {
        return iced::Task::none();
    }
    match card_summaries::support(state) {
        Some(false) => {
            return super::hydration::start_passive(state, collection);
        }
        None => return iced::Task::none(),
        Some(true) => {}
    }
    let Some(input) = collections_tab(state)
        .and_then(|t| t.workspaces.get(&collection))
        .and_then(|w| w.library_input())
    else {
        return iced::Task::none();
    };
    let id = SurfaceId::Collection(collection);
    let retained = library_surface::retained(state);
    let mut surface = retained.surfaces.get(&id).cloned().unwrap_or_default();
    if state.interface_mode.is_tenfoot() {
        surface.viewport_height =
            crate::domains::ui::views::tenfoot::collections::viewport_height(
                state, id,
            );
    }
    let layout = &state.domains.ui.state.scaled_layout;
    let geometry = if state.interface_mode.is_tenfoot() {
        crate::domains::ui::views::tenfoot::collections::geometry(
            state,
            retained.preferences.mode(id),
            state.window_size.width,
        )
    } else {
        SurfaceGeometry::new(
            retained.preferences.mode(id),
            state.window_size.width - 32.0,
            layout.scale,
            layout.container_width,
            layout.poster_total_height + 2.0 * layout.v_animation_padding,
        )
    };
    let ids = input.rows.window(geometry.visible(input.rows.len(), &surface))
        .filter(|member| member.availability.status == ferrex_core::api::types::collections::CollectionMemberAvailabilityStatus::Available)
        .map(|member| member.media_id)
        .take(ferrex_core::api::types::media_cards::MEDIA_CARDS_LIMIT).collect();
    card_summaries::ensure(state, ids)
}

pub(crate) fn resolve(
    state: &State,
    collection: CollectionId,
    media_id: MediaID,
) -> Option<QualifiedMediaRecord> {
    let authority =
        ContentTaskAuthority::capture(state).filter(|a| a.is_current(state))?;
    let grant = authority.snapshot.as_ref()?;
    let expected_library = expected_library(state, collection);
    state
        .domains
        .ui
        .state
        .repo_accessor
        .qualified_media(
            grant,
            None,
            &[QualifiedMediaQuery {
                media_id,
                expected_library,
            }],
        )
        .ok()?
        .records
        .remove(0)
}

pub(crate) fn expected_library(
    state: &State,
    collection: CollectionId,
) -> Option<ferrex_model::LibraryId> {
    collections_tab(state)
        .and_then(|tab| collection_summary_for(tab, collection))
        .and_then(|summary| match summary.media_scope {
            CollectionMediaScope::Library { library_id, .. } => {
                Some(library_id)
            }
            _ => None,
        })
}
