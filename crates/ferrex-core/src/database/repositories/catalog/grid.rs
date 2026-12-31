//! Random access to the same local catalog as cursor browsing. Keep both
//! clocks, eligibility, personal facts and redaction in one authorized read.
use super::*;

fn compact(value: &str, max: usize) -> Option<String> {
    let mut label = String::new();
    for ch in value.trim().chars() {
        if label.len() + ch.len_utf8() > max {
            break;
        }
        label.push(if ch.is_control() { ' ' } else { ch });
    }
    (!label.trim().is_empty()).then_some(label)
}

fn label(value: Option<String>) -> Option<String> {
    compact(&value?, 192)
}

impl PostgresCatalogRepository {
    /// A grid always carries personal data, even without activity filters.
    pub async fn grid(
        &self,
        corpus: &AuthorizedCorpus,
        request: &GridRequest,
    ) -> Result<GridPage> {
        let library = request.library;
        let account = corpus.account_id();
        let q = &request.query;
        let mut tx = self.authorized(corpus, library).await?;
        let (revision, family) = Self::snapshot_on(&mut tx, library).await?;
        if !q.valid_for(family) {
            return Err(invalid());
        }
        let anime = family == LibraryFamily::MixedVideo;
        // Both clocks are monotonic. Reviewed watch links can change the
        // status of an Anime item without a local playback or viewer edit.
        let viewer_revision = sqlx::query_scalar!(
            r#"SELECT coalesce((SELECT revision FROM ferrex.catalog_viewer_heads
                                 WHERE account_id=$1 AND library_id=$2),0)
                    + coalesce((SELECT sequence FROM ferrex.catalog_index_watch_sequence
                                 WHERE $3::boolean AND account_id=$1),0) AS "revision!""#,
            account, library.0, anime
        )
        .fetch_one(&mut *tx)
        .await?;
        if q.revision.is_some_and(|r| r != revision)
            || q.viewer_revision.is_some_and(|r| r != viewer_revision)
        {
            return Err(conflict());
        }
        sqlx::query!("SET LOCAL plan_cache_mode = force_custom_plan")
            .execute(&mut *tx)
            .await?;
        let (axes, labels): (Vec<_>, Vec<_>) =
            q.filters.iter().cloned().unzip();
        let tags =
            matches!(q.sort.as_str(), "year" | "artist" | "album" | "duration");
        let rows = sqlx::query_file!(
            "src/database/repositories/catalog/grid/window.sql",
            library.0,
            account,
            q.view,
            q.query.trim(),
            q.activity.as_deref().unwrap_or(""),
            &axes,
            &labels,
            q.sort,
            q.descending,
            i64::from(q.limit),
            i64::from(q.offset),
            anime,
            q.personal_order(),
            tags,
        )
        .fetch_all(&mut *tx)
        .await?;
        let total = u32::try_from(rows.first().ok_or_else(invalid)?.total)
            .map_err(|_| invalid())?;
        let mut entries = Vec::with_capacity(rows.len());
        let mut cards = Vec::with_capacity(rows.len());
        for row in rows {
            let Some(id) = row.id else { continue };
            let kind = row.kind.ok_or_else(invalid)?;
            let mut quality = Vec::new();
            if let Some(codec) = row.codec {
                quality.push(codec.to_uppercase());
            }
            if let Some(bits) = row.bits.and_then(|v| v.parse::<u16>().ok()) {
                quality.push(format!("{bits}-bit"));
            }
            if let Some(rate) = row.rate.and_then(|v| v.parse::<u32>().ok()) {
                quality.push(format!("{} kHz", f64::from(rate) / 1000.0));
            }
            cards.push(CatalogCard {
                year: row.year,
                artist: label(row.artist),
                album: label(row.album),
                disc: row.disc.and_then(|n| n.try_into().ok()),
                track: row.track.and_then(|n| n.try_into().ok()),
                video: row.video.unwrap_or(false)
                    || matches!(kind.as_str(), "tv.episode" | "film.movie"),
                duration_ms: row.duration.and_then(|n| n.try_into().ok()),
                series: label(row.series),
                season: row.season.and_then(|n| n.parse().ok()),
                episode: row
                    .episode
                    .into_iter()
                    .chain(row.absolute)
                    .find(|n| CatalogCard::episode_number(n)),
                synopsis: row.synopsis.and_then(|s| compact(&s, 512)),
                genres: row
                    .genres
                    .iter()
                    .filter_map(|s| compact(s, 96))
                    .collect(),
                quality: compact(&quality.join(" · "), 192),
                plays: row.plays.unwrap_or_default() as u64,
                position_ms: row.position.and_then(|n| n.try_into().ok()),
                finished: row.finished.unwrap_or(false),
                favorite: row.favorite.unwrap_or(false),
                rating: row.rating.unwrap_or_default() as u8,
            });
            entries.push(Summary {
                target: ItemRef {
                    library,
                    item: ItemId(id),
                },
                kind,
                title: row.title.ok_or_else(invalid)?,
                revision: row.revision.ok_or_else(invalid)?,
                available: row.available.ok_or_else(invalid)?,
                cover_revision: row.cover,
                byline: None,
                gap_from: None,
            });
        }
        if anime {
            let hidden =
                Self::redact_titles_on(&mut tx, account, &mut entries).await?;
            for (entry, card) in entries.iter().zip(&mut cards) {
                if hidden.contains(&(library.0, entry.target.item.0)) {
                    card.synopsis = None;
                }
            }
        } else {
            Self::describe_music_on(&mut tx, &mut entries).await?;
        }
        tx.commit().await?;
        let mut page = GridPage {
            library,
            revision,
            entries,
            grid: CatalogGrid {
                offset: q.offset,
                total,
                viewer_revision: Some(viewer_revision),
                cards,
            },
        };
        // Do not silently shorten a window. Trim optional text if even
        // bounded labels expand beyond the JSON budget after escaping.
        if serde_json::to_vec(&page)?.len() > MAX_PAGE_BYTES - 1024 {
            for (entry, card) in
                page.entries.iter_mut().zip(&mut page.grid.cards)
            {
                entry.title = compact(&entry.title, 512).ok_or_else(invalid)?;
                entry.byline = None;
                card.synopsis = None;
                card.genres.truncate(2);
            }
        }
        Ok(page)
    }
}
