//! Rebuild derived album and series metadata from actual members. A
//! persistent bit marks a changed group, so a cancelled scan cannot leave
//! the last imported file in charge of the group's metadata.
use super::*;
use futures::TryStreamExt;
use serde_json::json;
use std::collections::BTreeMap;

const BATCH: i64 = 64;

fn merge(to: &mut Vec<String>, from: Vec<String>, max: usize) {
    for name in from {
        if to.len() >= max {
            break;
        }
        if !to.contains(&name) {
            to.push(name);
        }
    }
}

#[derive(Default)]
struct Summary {
    notes: MediaNotes,
    // Only infer the album artist when all credited tracks agree.
    shared_artists: Option<(Vec<String>, Vec<Uuid>)>,
    has_audio: bool,
}

impl Summary {
    fn song(&mut self, m: MusicTags) {
        if m.video && self.has_audio {
            return;
        }
        self.has_audio |= !m.video;
        let release = self.notes.music.get_or_insert_with(MusicTags::default);
        release.album = release.album.take().or(m.album);
        release.year = release.year.or(m.year);
        release.original_year = release.original_year.or(m.original_year);
        release.release_id = release.release_id.or(m.release_id);
        release.release_group_id =
            release.release_group_id.or(m.release_group_id);
        release.edition = release.edition.take().or(m.edition);
        release.label = release.label.take().or(m.label);
        release.country = release.country.take().or(m.country);
        release.catalog_number =
            release.catalog_number.take().or(m.catalog_number);
        release.total_discs =
            release.total_discs.max(m.total_discs).max(m.disc);
        release.compilation |= m.compilation;
        if release.album_artists.is_empty() && !m.album_artists.is_empty() {
            release.album_artists = m.album_artists;
            release.album_artist_ids = m.album_artist_ids;
        }
        if !m.artists.is_empty() {
            match &mut self.shared_artists {
                None => self.shared_artists = Some((m.artists, m.artist_ids)),
                Some((names, ids)) => {
                    if *names != m.artists {
                        names.clear();
                    }
                    if names.is_empty() || *ids != m.artist_ids {
                        ids.clear();
                    }
                }
            }
        }
        merge(&mut release.genres, m.genres, 32);
        merge(&mut release.composers, m.composers, 32);
        merge(&mut release.conductors, m.conductors, 12);
    }

    fn episode(&mut self, a: AnimeTags, franchise: bool) {
        let show = self.notes.anime.get_or_insert_with(AnimeTags::default);
        show.franchise = show.franchise.take().or(a.franchise);
        if franchise {
            show.series.clone_from(&show.franchise);
        } else if show.series.is_none() {
            show.series.clone_from(&a.series);
        }
        if let Some(series) = a.series
            && Some(&series) != show.series.as_ref()
        {
            merge(&mut show.aliases, vec![series], 32);
        }
        if !franchise {
            show.series_key = show.series_key.take().or(a.series_key);
        }
        show.format = show.format.take().or(a.format);
        if let Some(year) = a.year {
            show.year = Some(show.year.map_or(year, |old| old.min(year)));
        }
        if let Some(date) = a.released {
            show.released =
                Some(show.released.map_or(date, |old| old.min(date)));
        }
        merge(&mut show.aliases, a.aliases, 32);
        merge(&mut show.studios, a.studios, 16);
        merge(&mut show.genres, a.genres, 24);
        merge(&mut show.cast, a.cast, 32);
        merge(&mut show.directors, a.directors, 12);
        merge(&mut show.writers, a.writers, 12);
        merge(&mut show.languages, a.languages, 32);
        merge(&mut show.subtitles, a.subtitles, 32);
    }

    fn finish(mut self) -> MediaNotes {
        if let Some(m) = &mut self.notes.music
            && m.album_artists.is_empty()
        {
            if m.compilation {
                m.album_artists.push("Various Artists".into());
            } else if let Some((names, ids)) = self.shared_artists {
                m.album_artists = names;
                m.album_artist_ids = ids;
            }
        }
        self.notes
    }
}

impl PostgresCatalogRepository {
    pub(super) async fn anime_credits(
        tx: &mut PgConnection,
        item: ItemRef,
        tags: &AnimeTags,
    ) -> Result<()> {
        let mut credits = Vec::new();
        for (role, names) in [
            ("studio", &tags.studios),
            ("director", &tags.directors),
            ("writer", &tags.writers),
            ("cast", &tags.cast),
        ] {
            for (position, name) in names.iter().enumerate() {
                credits
                    .push(json!({"role":role,"position":position,"name":name}));
            }
        }
        Self::local_credits(tx, item, credits).await
    }

    pub(super) async fn refresh_groups(
        tx: &mut PgConnection,
        library: LibraryId,
    ) -> Result<bool> {
        let ids = sqlx::query_scalar!(
            "SELECT item_id FROM ferrex.catalog_groups WHERE library_id=$1 AND needs_summary
             ORDER BY item_id LIMIT $2 FOR UPDATE", library.0,BATCH
        ).fetch_all(&mut *tx).await?;
        if ids.is_empty() {
            return Ok(false);
        }
        let mut summaries = BTreeMap::<Uuid, Summary>::new();
        {
            // One occurrence per file even if multiple watch orders contain
            // it. Prefer audio over video, then use the local presentation
            // order. Do not materialize an album's lyrics or artwork.
            let mut rows = sqlx::query!(
                r#"WITH members AS (
                     SELECT DISTINCT ON (parent_id,child_id) parent_id,child_id,scheme,local_sort
                       FROM ferrex.catalog_placements
                      WHERE library_id=$1 AND parent_id=ANY($2) AND local_sort IS NOT NULL
                        AND scheme IN ('album','videos','story','extras','broadcast','disc','release','chronological')
                      ORDER BY parent_id,child_id,CASE WHEN scheme IN ('album','story') THEN 0 ELSE 1 END,scheme
                   )
                   SELECT p.parent_id AS "parent!",
                          (i.kind='tv.franchise') AS "franchise!",
                          ((n.notes->'music')-'cue_tracks') AS "song?",
                          (n.notes->'anime') AS "episode?"
                     FROM members p
                     JOIN ferrex.catalog_items i ON i.library_id=$1 AND i.id=p.parent_id
                     JOIN ferrex.catalog_media_notes n
                       ON n.library_id=$1 AND n.item_id=p.child_id
                    ORDER BY p.parent_id,CASE WHEN p.scheme IN ('album','story') THEN 0 ELSE 1 END,
                             p.local_sort COLLATE "C",p.child_id"#,library.0,&ids
            ).fetch(&mut *tx);
            while let Some(row) = rows.try_next().await? {
                let record = summaries.entry(row.parent).or_default();
                if let Some(m) = row.song {
                    record.song(serde_json::from_value(m)?);
                }
                if let Some(a) = row.episode {
                    record.episode(serde_json::from_value(a)?, row.franchise);
                }
            }
        }
        // Read at most one verified show description for each parent.
        // Avoid repeating the cast and series plot on every episode.
        if summaries.values().any(|s| s.notes.anime.is_some()) {
            let cards=sqlx::query!(
                r#"SELECT i.id,card.details AS "details!" FROM ferrex.catalog_items i
                    JOIN LATERAL (
                         SELECT r.correction->'catalog_details' AS details
                           FROM ferrex.catalog_placements p JOIN ferrex.catalog_review_sources r
                             ON r.library_id=p.library_id AND r.item_id=p.child_id
                          WHERE p.library_id=i.library_id AND p.parent_id=i.id AND p.local_sort IS NOT NULL
                            AND r.correction#>>'{catalog_match,source}'='tmdb_episode'
                            AND jsonb_typeof(r.correction->'catalog_details')='object'
                          ORDER BY p.scheme,p.position,p.child_id LIMIT 1
                    ) card ON true
                  WHERE i.library_id=$1 AND i.id=ANY($2) AND i.kind='tv.series'"#,
                library.0,&ids
            ).fetch_all(&mut *tx).await?;
            for card in cards {
                let data: VideoDescription =
                    serde_json::from_value(card.details)?;
                if let Some(show) = summaries
                    .get_mut(&card.id)
                    .and_then(|s| s.notes.anime.as_mut())
                {
                    show.synopsis = data.overview;
                    merge(&mut show.cast, data.cast, 48);
                    if let Some(premiere) = data.premiered {
                        show.released = Some(premiere);
                        show.year =
                            u16::try_from(chrono::Datelike::year(&premiere))
                                .ok();
                    }
                }
            }
        }
        for (id, summary) in summaries {
            let target = ItemRef {
                library,
                item: ItemId(id),
            };
            let mut notes = summary.finish();
            if let Some(m) = &notes.music {
                Self::song_credits(tx, target, m, true).await?;
            }
            if let Some(a) = &notes.anime {
                Self::anime_credits(tx, target, a).await?;
            }
            // Very long combined credits remain available through the
            // paged credit reader. Keep the detail response bounded.
            if serde_json::to_vec(&notes)?.len() > MAX_NOTES_BYTES {
                if let Some(a) = &mut notes.anime {
                    a.cast.clear();
                    a.writers.clear();
                    a.directors.clear();
                    a.aliases.truncate(12);
                    a.studios.truncate(8);
                    a.genres.truncate(8);
                }
                if let Some(m) = &mut notes.music {
                    m.composers.clear();
                    m.conductors.clear();
                    m.genres.truncate(8);
                }
            }
            if Self::save_notes(tx, target, &notes, None, false).await? {
                let title = notes
                    .music
                    .as_ref()
                    .and_then(|m| m.album.as_deref())
                    .or_else(|| notes.anime.as_ref()?.series.as_deref());
                // Publish a revision even if only a secondary credit changed.
                sqlx::query!(
                    "UPDATE ferrex.catalog_items SET title=CASE WHEN title_pinned THEN title
                       ELSE coalesce($3,title) END WHERE library_id=$1 AND id=$2",
                    library.0,id,title
                ).execute(&mut *tx).await?;
            }
        }
        sqlx::query!(
            "UPDATE ferrex.catalog_groups SET needs_summary=false WHERE library_id=$1 AND item_id=ANY($2)",
            library.0,&ids
        ).execute(&mut *tx).await?;
        // A release cover change can schedule an artist even in a short batch.
        Ok(true)
    }
}
