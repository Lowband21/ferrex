//! Bind a card to the applied order, independently of scroll position or
//! whether the list is long enough to have a cursor.
use super::{ViewMode, cursor};
use crate::domains::ui::library_ui::all_libraries::AppliedIndex;
use ferrex_client_core::catalog_index::{
    CatalogCardCaption, CatalogCardFacts, CatalogCardSort, catalog_card_caption,
};
use ferrex_core::{
    api::types::media_cards::MediaCardSummary, player_prelude::MediaID,
};

#[derive(Clone, Copy)]
pub(crate) struct Position {
    pub(super) sort: Option<CatalogCardSort>,
    pub sweep: Option<cursor::Sweep>,
}

impl Position {
    pub fn new(
        order: Option<&AppliedIndex>,
        cursor: Option<cursor::View<'_>>,
        index: usize,
    ) -> Self {
        Self {
            sort: order.and_then(|order| {
                CatalogCardSort::new(
                    order.filters.sort?,
                    *order.sort_values.get(index)?,
                )
            }),
            sweep: cursor.map(|c| c.sweep(index)),
        }
    }

    pub fn caption(
        self,
        media: MediaID,
        card: &MediaCardSummary,
        mode: ViewMode,
    ) -> CatalogCardCaption {
        let facts = &card.facts;
        let mut caption = catalog_card_caption(
            self.sort,
            CatalogCardFacts {
                series: matches!(media, MediaID::Series(_)),
                year: card.year,
                available_seasons: card.available_seasons,
                number_of_seasons: card.number_of_seasons,
                runtime_minutes: facts.runtime_minutes,
                rating_tenths: facts.rating_tenths,
                content_rating: facts.content_rating.clone(),
                resolution: facts.resolution,
                file_size: facts.file_size,
                bitrate: facts.bitrate,
            },
            mode == ViewMode::Wide,
        );
        if mode == ViewMode::Wide {
            for name in facts.genres.iter().take(2).map(|genre| genre.trim()) {
                if name.is_empty()
                    || name.len() > 48
                    || name.contains('·')
                    || name.chars().any(char::is_control)
                {
                    continue;
                }
                let line = caption.technical.get_or_insert_with(String::new);
                if !line.is_empty() {
                    line.push_str(" · ");
                }
                line.push_str(name);
            }
        }
        caption
    }
}
