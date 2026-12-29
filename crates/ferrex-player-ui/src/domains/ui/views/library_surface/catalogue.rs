//! Bounded, grant-checked hydration for server-indexed visible cards.
use super::{
    LibraryCard, MediaKey, SurfaceGeometry, ViewMode, index::BrowseIndex,
};
use crate::{domains::ui::messages::UiMessage, state::State};
use ferrex_core::player_prelude::{MediaID, MediaIDLike};
use ferrex_player_api::content_access::ContentAccessReceipt;
use ferrex_player_repository::{QualifiedMedia, QualifiedMediaQuery};
use iced::Element;
use std::sync::Arc;

/// Hold the same slot through loading, retry and success. The virtual
/// grid already reserves the row. Match its inner size before art arrives.
fn unavailable_card(
    state: &State,
    media: MediaKey,
    geometry: SurfaceGeometry,
    label: &'static str,
    retry: Option<crate::domains::ui::library_ui::LibraryUiMessage>,
) -> Element<'static, UiMessage> {
    use crate::domains::ui::theme;
    use iced::widget::{column, container, text};
    let sizes = &state.domains.ui.state.size_provider;
    let mut body = column![
        text(label)
            .size(sizes.font.small)
            .color(ferrex_player_kit::word::soft())
            .center()
    ]
    .align_x(iced::Alignment::Center)
    .spacing(sizes.spacing.sm);
    if let Some(message) = retry {
        let id =
            format!("retry-title:{}:{:?}", media.library_id, media.media_id);
        body = body.push(
            ferrex_player_kit::action(&sizes.kit(), "Try again")
                .bare()
                .icon(ferrex_player_kit::Icon::RefreshCw)
                .id(id)
                .on_press(UiMessage::from(message)),
        );
    }
    container(body)
        .padding(sizes.spacing.sm)
        .center_x(geometry.card_width)
        .center_y(geometry.card_height)
        .clip(true)
        .style(theme::cover(super::view::corner(state)))
        .into()
}

pub(crate) fn visible_card<'a>(
    state: &'a State,
    grant: &ContentAccessReceipt,
    media: MediaKey,
    geometry: SurfaceGeometry,
    mode: ViewMode,
    priority: ferrex_core::player_prelude::Priority,
    cursor: Option<(super::cursor::View<'_>, usize)>,
) -> Element<'a, UiMessage> {
    use crate::domains::ui::library_ui::LibraryUiMessage;
    let sweep = cursor.map(|(c, position)| c.sweep(position));
    let decorate = |placeholder| {
        super::cursor::artwork(placeholder, sweep, super::view::corner(state))
    };
    let missing = || {
        decorate(unavailable_card(
            state,
            media,
            geometry,
            "Title unavailable",
            None,
        ))
    };
    // Qualified summaries can also be projected from a local record. Keep
    // the same card identity throughout the pulse, including during warmup.
    if mode == ViewMode::Wide
        || cursor.is_some()
        || super::card_summaries::indexed_browse(state)
    {
        if let Some(card) = super::card_summaries::lookup(
            state,
            media.media_id,
            Some(media.library_id),
        ) {
            let Some(summary) = card
                .summary
                .filter(|_| card.library_id == Some(media.library_id))
            else {
                return missing();
            };
            if mode == ViewMode::Posters {
                return super::super::grid::summary_poster(
                    state, media, summary, priority, sweep,
                );
            }
            return super::super::library::card_with_priority(
                state,
                LibraryCard {
                    key: BrowseIndex::key(media),
                    media: Some(media),
                    title: summary.title,
                    metadata: match (summary.year, media.media_id) {
                        (Some(year), MediaID::Movie(_)) => {
                            format!("{year} · Movie")
                        }
                        (Some(year), _) => format!("{year} · Series"),
                        (None, MediaID::Movie(_)) => "Movie".into(),
                        _ => "Series".into(),
                    },
                    synopsis: summary.synopsis,
                    backdrop: summary.backdrop_iid,
                },
                geometry,
                mode,
                priority,
                sweep,
            );
        }
        let error = super::card_summaries::capability_error(state)
            .or_else(|| super::card_summaries::error(state));
        return decorate(if error.is_some() {
            unavailable_card(
                state,
                media,
                geometry,
                "Couldn’t load title",
                Some(LibraryUiMessage::CardSummaries(
                    super::card_summaries::Message::Retry,
                )),
            )
        } else {
            super::super::placeholders::card(state, mode, geometry)
        });
    }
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
        use crate::domains::ui::library_ui::all_libraries::hydration;
        return if hydration::failed(state, media) {
            unavailable_card(
                state,
                media,
                geometry,
                "Couldn’t load details",
                Some(LibraryUiMessage::RetryAllLibraryReference(media)),
            )
        } else {
            super::super::placeholders::card(state, mode, geometry)
        };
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
        return missing();
    }
    let mut card = LibraryCard {
        key: BrowseIndex::key(media),
        media: Some(media),
        title: String::new(),
        metadata: String::new(),
        synopsis: None,
        backdrop: None,
    };
    match record.media {
        QualifiedMedia::Movie(yoke) => {
            if mode == ViewMode::Wide {
                let movie = yoke.get();
                card.title = movie.title.to_string();
                card.metadata = movie
                    .details
                    .release_date
                    .as_ref()
                    .and_then(|date| date.as_str().get(..4))
                    .map_or("Movie".into(), |year| format!("{year} · Movie"));
                card.synopsis =
                    movie.details.overview.as_ref().map(|overview| {
                        overview.as_str().chars().take(200).collect()
                    });
                card.backdrop =
                    movie.details.primary_backdrop_iid.as_ref().copied();
            }
            let cache = &state.domains.ui.state.movie_yoke_cache;
            if cache.peek_ref(&media.media_id.to_uuid()).is_none_or(|old| {
                !Arc::ptr_eq(old.backing_cart(), yoke.backing_cart())
                    || !std::ptr::eq(old.get(), yoke.get())
            }) {
                cache.insert(media.media_id.to_uuid(), Arc::new(yoke));
            }
        }
        QualifiedMedia::Series(yoke) => {
            if mode == ViewMode::Wide {
                let series = yoke.get();
                card.title = series.title.to_string();
                card.metadata = "Series".into();
                card.synopsis =
                    series.details.overview.as_ref().map(|overview| {
                        overview.as_str().chars().take(200).collect()
                    });
                card.backdrop =
                    series.details.primary_backdrop_iid.as_ref().copied();
            }
            let cache = &state.domains.ui.state.series_yoke_cache;
            if cache.peek_ref(&media.media_id.to_uuid()).is_none_or(|old| {
                !Arc::ptr_eq(old.backing_cart(), yoke.backing_cart())
                    || !std::ptr::eq(old.get(), yoke.get())
            }) {
                cache.insert(media.media_id.to_uuid(), Arc::new(yoke));
            }
        }
        _ => return missing(),
    }
    super::super::library::card_with_priority(
        state, card, geometry, mode, priority, sweep,
    )
}
