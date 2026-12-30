//! Small, requester-only pages for touch, keyboard and remote-control pickers.
use super::*;
use ferrex_core::{api::types::search::GlobalSearchRequest, types::SeriesID};
use ferrex_remote_core::party::{
    PARTY_PAGE_SIZE, PartyCatalog, PartyChoice, PartyPage, PartyResult,
};

pub(super) async fn page(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    catalog: &PartyCatalog,
    offset: u32,
) -> Option<PartyPage> {
    let mut page = PartyPage {
        catalog: catalog.clone(),
        offset,
        more: false,
        results: vec![],
    };
    let uow = state.unit_of_work();
    let offset = offset as usize;
    let mut ids = match catalog {
        PartyCatalog::Playlist {
            channel,
            occurrence,
        } => {
            if !crate::infra::config::catalog_features(state.config()).music
                || crate::infra::demo_mode::is_demo_mode(state)
            {
                return None;
            }
            let (first, more, rows) =
                crate::handlers::catalog::repository(state)
                    .playlist_order_page(
                        corpus,
                        *channel,
                        *occurrence,
                        page.offset,
                        PARTY_PAGE_SIZE as u32,
                    )
                    .await
                    .ok()?;
            page.offset = first;
            page.more = more;
            for (entry, title) in rows {
                page.results.push(PartyResult {
                    choice: PartyChoice::Queued { entry },
                    title: label(title)?,
                });
            }
            return Some(page);
        }
        PartyCatalog::Channels => {
            let choices = channels::list(state, corpus.account_id()).await?;
            page.more = choices.len() > offset + PARTY_PAGE_SIZE;
            page.results = choices
                .into_iter()
                .skip(offset)
                .take(PARTY_PAGE_SIZE)
                .collect();
            return Some(page);
        }
        PartyCatalog::Titles { query } => {
            let text = query.as_str().trim();
            if text.is_empty() || text.chars().count() > 256 {
                return None;
            }
            uow.query
                .global_search_media_ids(
                    &GlobalSearchRequest::new(text),
                    corpus,
                    offset,
                    PARTY_PAGE_SIZE + 1,
                )
                .await
                .ok()?
        }
        PartyCatalog::Episodes { series } => {
            let id = SeriesID(*series);
            let (_, Media::Series(parent)) = uow
                .media_refs
                .get_media_reference_authorized(corpus, &MediaID::Series(id))
                .await
                .ok()??
            else {
                return None;
            };
            let mut episodes =
                uow.media_refs.get_series_episodes(&id).await.ok()?;
            episodes.retain(|e| {
                e.series_id == id && e.library_id == parent.library_id
            });
            episodes
                .sort_by_key(|e| (e.season_number, e.episode_number, e.id.0));
            episodes
                .into_iter()
                .skip(offset)
                .take(PARTY_PAGE_SIZE + 1)
                .map(|e| MediaID::Episode(e.id))
                .collect()
        }
    };
    page.more = ids.len() > PARTY_PAGE_SIZE;
    ids.truncate(PARTY_PAGE_SIZE);
    for id in ids {
        let Some((_, reference)) = uow
            .media_refs
            .get_media_reference_authorized(corpus, &id)
            .await
            .ok()?
        else {
            continue;
        };
        let result = match reference {
            Media::Series(series) => PartyResult {
                choice: PartyChoice::Series {
                    series: series.id.0,
                },
                title: label(series.title.to_string())?,
            },
            other => {
                let Some(media) = playable(other) else {
                    continue;
                };
                PartyResult {
                    choice: PartyChoice::Item {
                        target: media.target(),
                    },
                    title: media.title,
                }
            }
        };
        page.results.push(result);
    }
    Some(page)
}
