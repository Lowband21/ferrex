//! Bounded, grant-checked hydration for server-indexed visible cards.
use super::{
    LibraryCard, MediaKey, SurfaceGeometry, ViewMode, index::BrowseIndex,
};
use crate::{domains::ui::messages::UiMessage, state::State};
use ferrex_core::{
    domain::content_access::ContentAccessSnapshot,
    player_prelude::{ArchivedModel, Media, MediaID, MediaIDLike},
};
use ferrex_player_repository::{QualifiedMedia, QualifiedMediaQuery};
use iced::Element;
use std::sync::Arc;

pub fn visible_card<'a>(
    state: &'a State,
    grant: &ContentAccessSnapshot,
    media: MediaKey,
    geometry: SurfaceGeometry,
    mode: ViewMode,
) -> Element<'a, UiMessage> {
    let access = &state.domains.ui.state.repo_accessor;
    let record = access
        .qualified_media(
            grant,
            None,
            &[QualifiedMediaQuery {
                media_id: media.media_id,
                expected_library: Some(media.library_id),
            }],
        )
        .ok()
        .and_then(|mut lookup| lookup.records.pop().flatten());
    let Some(record) = record else {
        return if crate::domains::ui::library_ui::all_libraries::hydration::failed(state,media) {
            iced::widget::column![iced::widget::text("Title details unavailable"),iced::widget::button("Retry details").on_press(crate::domains::ui::library_ui::LibraryUiMessage::RetryAllLibraryReference(media).into())].spacing(8).into()
        }else{iced::widget::text("Loading title details…").into()};
    };
    // Detail/play/flip adapters still resolve a typed ID. Preserve the existing
    // fail-closed owner check when the legacy API cannot express a collision.
    let legacy_owner = match media.media_id {
        MediaID::Movie(id) => access
            .get_movie_yoke(&id)
            .ok()
            .map(|y| y.get().library_id.as_uuid()),
        MediaID::Series(id) => access
            .get_series_yoke(&id)
            .ok()
            .map(|y| y.get().library_id.as_uuid()),
        _ => None,
    };
    if legacy_owner != Some(media.library_id.0) {
        return iced::widget::text("Title unavailable").into();
    }
    let model = match record.media {
        QualifiedMedia::Movie(yoke) => {
            let model = if mode == ViewMode::Wide {
                yoke.get()
                    .try_to_model()
                    .ok()
                    .map(|m| Media::Movie(Box::new(m)))
            } else {
                None
            };
            let cache = &state.domains.ui.state.movie_yoke_cache;
            if cache.peek_ref(&media.media_id.to_uuid()).is_none_or(|old| {
                !Arc::ptr_eq(old.backing_cart(), yoke.backing_cart())
                    || !std::ptr::eq(old.get(), yoke.get())
            }) {
                cache.insert(media.media_id.to_uuid(), Arc::new(yoke));
            }
            model
        }
        QualifiedMedia::Series(yoke) => {
            let model = if mode == ViewMode::Wide {
                yoke.get()
                    .try_to_model()
                    .ok()
                    .map(|m| Media::Series(Box::new(m)))
            } else {
                None
            };
            let cache = &state.domains.ui.state.series_yoke_cache;
            if cache.peek_ref(&media.media_id.to_uuid()).is_none_or(|old| {
                !Arc::ptr_eq(old.backing_cart(), yoke.backing_cart())
                    || !std::ptr::eq(old.get(), yoke.get())
            }) {
                cache.insert(media.media_id.to_uuid(), Arc::new(yoke));
            }
            model
        }
        _ => return iced::widget::text("Title unavailable").into(),
    };
    let mut card = LibraryCard {
        key: BrowseIndex::key(media),
        media: Some(media),
        title: String::new(),
        metadata: String::new(),
        synopsis: None,
        backdrop: None,
    };
    if mode == ViewMode::Wide {
        match model {
            Some(Media::Movie(m)) => {
                card.title = m.title.to_string();
                card.metadata = m
                    .details
                    .release_date
                    .as_deref()
                    .and_then(|d| d.get(..4))
                    .map_or("Movie".into(), |y| format!("{y} · Movie"));
                card.synopsis = m.details.overview;
                card.backdrop = m.details.primary_backdrop_iid;
            }
            Some(Media::Series(m)) => {
                card.title = m.title.to_string();
                card.metadata = "Series".into();
                card.synopsis = m.details.overview;
                card.backdrop = m.details.primary_backdrop_iid;
            }
            _ => {
                return iced::widget::text("Title is loading or unavailable")
                    .into();
            }
        }
    }
    super::super::library::card(state, card, geometry, mode)
}
