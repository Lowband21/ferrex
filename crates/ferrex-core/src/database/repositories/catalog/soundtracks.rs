//! Song credits are resolved only in a current viewer snapshot. Omit missing
//! and ambiguous matches. The caller has already checked the video grant.
use super::*;

impl PostgresCatalogRepository {
    pub(super) async fn themes_on(
        tx: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        target: ItemRef,
    ) -> Result<Vec<ThemeSong>> {
        let ids = corpus
            .library_ids()
            .iter()
            .map(|id| id.0)
            .collect::<Vec<_>>();
        let rows=sqlx::query!(
            r#"SELECT credit.ordinal,credit.role,
                      entry.library_id AS "library!",entry.id AS "item!",
                      entry.title AS "title!",entry.revision AS "revision!",
                      entry.available AS "available!",a.revision AS "cover?"
                 FROM ferrex.catalog_soundtracks credit
                 JOIN LATERAL (
                    SELECT s.library_id,s.item_id
                      FROM ferrex.catalog_media_notes s
                      JOIN ferrex.libraries l ON l.id=s.library_id AND l.enabled AND l.library_type='music'
                      JOIN ferrex.catalog_items i ON i.library_id=s.library_id AND i.id=s.item_id
                        AND i.kind='music.recording' AND i.family='music'
                     WHERE s.library_id=ANY($3::uuid[]) AND s.link_key=credit.recording
                       AND s.notes#>>'{music,video}'='false'
                       AND (credit.release_track_id IS NULL OR
                            s.notes#>>'{music,release_track_id}'=credit.release_track_id::text)
                     LIMIT 2
                 ) linked ON true
                 JOIN ferrex.catalog_entries entry ON entry.library_id=linked.library_id AND entry.id=linked.item_id
                 LEFT JOIN ferrex.catalog_artwork a ON a.library_id=entry.library_id AND a.item_id=entry.id AND a.slot='cover'
                WHERE credit.library_id=$1 AND credit.item_id=$2
                ORDER BY credit.ordinal"#,
                target.library.0,target.item.0,&ids
        ).fetch_all(&mut *tx).await?;
        let mut links = Vec::new();
        for choices in rows.chunk_by(|a, b| a.ordinal == b.ordinal) {
            let [row] = choices else {
                continue;
            };
            let library = LibraryId(row.library);
            if !corpus.permits_library(library)
                || library == target.library
                || !row.available
            {
                continue;
            }
            links.push(ThemeSong {
                role: row.role.clone(),
                song: Summary {
                    target: ItemRef {
                        library,
                        item: ItemId(row.item),
                    },
                    title: row.title.clone(),
                    kind: ItemKind::Recording.code().into(),
                    revision: row.revision,
                    available: true,
                    cover_revision: row.cover,
                    byline: None,
                    gap_from: None,
                },
            });
        }
        Self::describe_music_on(tx, links.iter_mut().map(|t| &mut t.song))
            .await?;
        Ok(links)
    }
}
