//! Random access to the same local catalog as cursor browsing. Keep both
//! clocks, eligibility, personal facts and redaction in one authorized read.
use super::*;

pub(super) fn compact(value: &str, max: usize) -> Option<String> {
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

/// Convert 1-based run boundaries from the database to compact counts. A
/// locale may split a letter into more than one run. Coalesce adjacent
/// digit and punctuation ranges without changing their actual ordering.
fn runs(
    labels: &[String],
    starts: &[i64],
    total: u32,
    initial: bool,
) -> Vec<(String, u32)> {
    if starts.first() != Some(&1)
        || labels.len() != starts.len()
        || labels.len() > 1024
    {
        return vec![];
    }
    let mut groups: Vec<(String, u32)> = Vec::with_capacity(labels.len());
    for (n, value) in labels.iter().enumerate() {
        let end = starts.get(n + 1).copied().unwrap_or(i64::from(total) + 1);
        let Ok(count) = u32::try_from(end - starts[n]) else {
            return vec![];
        };
        if count == 0 || end > i64::from(total) + 1 {
            return vec![];
        }
        let label = if !initial || value == "Unknown" {
            value.clone()
        } else {
            match value.chars().next() {
                Some(c) if c.is_numeric() => "0–9".to_owned(),
                Some(c) if c.is_alphabetic() => c.to_uppercase().collect(),
                _ => "#".to_owned(),
            }
        };
        if let Some((previous, length)) = groups.last_mut()
            && previous == &label
        {
            *length += count;
        } else {
            groups.push((label, count));
        }
    }
    groups
}

pub(super) fn still(
    revision: Option<i64>,
    width: Option<i32>,
    height: Option<i32>,
) -> Option<ArtworkInfo> {
    Some(ArtworkInfo {
        slot: ArtSlot::Thumbnail,
        revision: revision?,
        width: width?.try_into().ok()?,
        height: height?.try_into().ok()?,
    })
}

impl PostgresCatalogRepository {
    pub(super) async fn grid_viewer_revision_on(
        tx: &mut PgConnection,
        account: uuid::Uuid,
        library: LibraryId,
        anime: bool,
    ) -> Result<i64> {
        // Both clocks are monotonic. Reviewed watch links can change the
        // status of an Anime item without a local playback or viewer edit.
        let viewer_revision = sqlx::query_scalar!(
            r#"SELECT coalesce((SELECT revision FROM ferrex.catalog_viewer_heads
                                 WHERE account_id=$1 AND library_id=$2),0)
                    + coalesce((SELECT sequence FROM ferrex.catalog_index_watch_sequence
                                 WHERE $3::boolean AND account_id=$1),0) AS "revision!""#,
            account, library.0, anime
        )
        .fetch_one(tx)
        .await?;
        Ok(viewer_revision)
    }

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
        let viewer_revision =
            Self::grid_viewer_revision_on(&mut tx, account, library, anime)
                .await?;
        if q.revision.is_some_and(|r| r != revision)
            || q.viewer_revision.is_some_and(|r| r != viewer_revision)
        {
            return Err(conflict());
        }
        sqlx::query!("SET LOCAL plan_cache_mode = force_custom_plan")
            .execute(&mut *tx)
            .await?;
        let art = q
            .filters
            .iter()
            .find(|(key, _)| key == "artwork")
            .map(|(_, value)| value.as_str());
        let (axes, labels): (Vec<_>, Vec<_>) = q
            .filters
            .iter()
            .filter(|(key, _)| key != "artwork")
            .cloned()
            .unzip();
        // Never reveal the initials of episode names behind spoiler protection.
        let episode_titles = anime
            && q.sort == "title"
            && (matches!(q.view.as_str(), "all" | "episodes")
                || q.view == "library" && !q.query.trim().is_empty());
        let picker = q.offset == 0 && q.revision.is_none() && !episode_titles;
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
            art,
            picker,
        )
        .fetch_all(&mut *tx)
        .await?;
        let total = u32::try_from(rows.first().ok_or_else(invalid)?.total)
            .map_err(|_| invalid())?;
        let groups = match rows.first() {
            Some(first) if picker => runs(
                first.labels.as_deref().unwrap_or_default(),
                first.starts.as_deref().unwrap_or_default(),
                total,
                matches!(q.sort.as_str(), "title" | "artist" | "album"),
            ),
            _ => Vec::new(),
        };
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
                still: still(row.still, row.sw, row.sh),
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
                    card.still = None;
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
                groups,
            },
        };
        // Do not silently shorten a window. Trim optional text if even
        // bounded labels expand beyond the JSON budget after escaping.
        if serde_json::to_vec(&page)?.len() > MAX_PAGE_BYTES - 1024 {
            page.grid.groups.clear();
            for (entry, card) in
                page.entries.iter_mut().zip(&mut page.grid.cards)
            {
                entry.title = compact(&entry.title, 512).ok_or_else(invalid)?;
                entry.byline = None;
                card.synopsis = None;
                card.genres.truncate(2);
                card.still = None;
            }
        }
        Ok(page)
    }
}
