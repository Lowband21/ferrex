//! Cross the legacy typed video boundary without materializing a shadow
//! movie or episode. A collection reference grants neither metadata nor a lease.
use super::*;
use crate::database::repositories::collections::channel_source::{
    ProgrammingMedia, media_id,
};
use crate::types::MediaID;
use uuid::Uuid;

impl PostgresCatalogRepository {
    pub async fn collection_video(
        &self,
        corpus: &AuthorizedCorpus,
        id: MediaID,
    ) -> Result<Option<ItemRef>> {
        if self.features.is_some_and(|f| !f.anime) {
            return Ok(None);
        }
        let mut tx = self.pool.begin().await?;
        let rows =
            Self::collection_videos_on(&mut tx, corpus, &[*id.as_uuid()])
                .await?;
        let Some((_, entry)) = rows
            .into_iter()
            .find(|(media, _)| media.media_id == id && media.available)
        else {
            return Ok(None);
        };
        Self::ensure_current(
            &mut tx,
            corpus,
            entry.target.library,
            self.features,
        )
        .await?;
        tx.commit().await?;
        Ok(Some(entry.target))
    }

    pub(crate) async fn collection_videos_on(
        tx: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        ids: &[Uuid],
    ) -> Result<Vec<(ProgrammingMedia, Summary)>> {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let libraries =
            corpus.library_ids().iter().map(|l| l.0).collect::<Vec<_>>();
        let rows=sqlx::query!(
            r#"SELECT m.id AS "alias!",m.library_id AS "library!",m.item_id AS "item!",
                      m.kind AS "media_type!",e.kind AS "kind!",e.title AS "title!",
                      e.available AS "available!",e.revision AS "revision!",
                      v.position_ms AS "position?",d.length AS "length?"
                 FROM ferrex.catalog_collection_media m
                 JOIN ferrex.catalog_entries e ON e.library_id=m.library_id AND e.id=m.item_id
                 LEFT JOIN ferrex.catalog_viewers v ON v.account_id=$3
                    AND v.library_id=m.library_id AND v.item_id=m.item_id AND NOT v.finished
                 LEFT JOIN LATERAL (
                    SELECT CASE WHEN p.start_ms IS NULL THEN p.duration_ms
                         ELSE p.end_ms - p.start_ms END AS length
                      FROM ferrex.catalog_manifest_parts p
                     WHERE p.library_id=m.library_id AND p.item_id=m.item_id AND p.position=0 AND p.available
                       AND NOT p.film_file AND p.shared_ordinal IS NULL
                     ORDER BY p.preference,p.edition_id,p.rendition_id LIMIT 1
                 ) d ON e.kind IN ('film.movie','tv.episode')
                WHERE m.id=ANY($1) AND m.library_id=ANY($2) AND m.enabled
                  AND ferrex.content_account_can_read_library($3,m.library_id)
                  AND EXISTS (SELECT FROM ferrex.account_content_policies policy
                       CROSS JOIN ferrex.content_access_server srv
                       WHERE policy.account_id=$3 AND policy.revision=$4
                         AND srv.server_id=$5 AND srv.corpus_revision=$6)"#,
                ids,&libraries,corpus.account_id(),corpus.policy_revision(),corpus.server_id(),corpus.corpus_revision()
        ).fetch_all(&mut *tx).await?;
        let mut videos = rows
            .into_iter()
            .map(|r| {
                let target = ItemRef {
                    library: LibraryId(r.library),
                    item: ItemId(r.item),
                };
                Ok((
                    ProgrammingMedia {
                        media_id: media_id(&r.media_type, r.alias)?,
                        library_id: target.library,
                        title: String::new(),
                        available: r.available,
                        duration_ms: r.length.and_then(|n| n.try_into().ok()),
                        resume_position_ms: r
                            .position
                            .and_then(|n| n.try_into().ok())
                            .unwrap_or(0),
                    },
                    Summary {
                        kind: r.kind,
                        title: r.title,
                        revision: r.revision,
                        available: r.available,
                        cover_revision: None,
                        byline: None,
                        gap_from: None,
                        target,
                    },
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        Self::hide_titles_on(
            tx,
            corpus.account_id(),
            videos.iter_mut().map(|(_, s)| s),
        )
        .await?;
        for (entry, s) in &mut videos {
            entry.title.clone_from(&s.title);
        }
        Ok(videos)
    }
}
