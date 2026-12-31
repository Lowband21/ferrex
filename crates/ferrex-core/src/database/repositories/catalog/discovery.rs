//! Local music and mixed video keep their own qualified references when
//! presented on Home or Search. The same grants protect rows and counts.
use super::*;

impl PostgresCatalogRepository {
    pub async fn discover(
        &self,
        corpus: &AuthorizedCorpus,
        request: &CatalogDiscoveryRequest,
    ) -> Result<Vec<CatalogDiscoveryEntry>> {
        if !request.valid() {
            return Err(invalid());
        }
        if request.expected.account_id != corpus.account_id()
            || request.expected.server_id != corpus.server_id()
            || request.expected.policy_revision != corpus.policy_revision()
            || request.expected.corpus_revision != corpus.corpus_revision()
            || request
                .libraries
                .iter()
                .any(|lib| !corpus.permits_library(*lib))
        {
            return Err(missing());
        }
        let mut tx = self.authorized(corpus, request.libraries[0]).await?;
        let ids = request.libraries.iter().map(|l| l.0).collect::<Vec<_>>();
        let allowed = sqlx::query!(
            "SELECT library_type FROM ferrex.libraries
              WHERE id = ANY($1) AND enabled AND private_owner_id IS NULL
                AND library_type IN ('music','mixed_video')",
            &ids
        )
        .fetch_all(&mut *tx)
        .await?;
        if allowed.len() != ids.len()
            || allowed.iter().any(|row| {
                LibraryFamily::from_code(&row.library_type).is_none_or(|f| {
                    self.features.is_some_and(|features| !features.permits(f))
                })
            })
        {
            return Err(missing());
        }
        let query = request.query.as_deref().map(str::trim);
        // The newest activity in a story is the only one that can advance it.
        // A newer unfinished occurrence belongs in Resume and suppresses Next.
        let rows = sqlx::query!(
            r#"WITH completions AS MATERIALIZED (
                SELECT library_id,item_id,is_watched FROM ferrex.shared_catalog_completions
                 WHERE $3::text IS NULL AND account_id=$1 AND library_id=ANY($2)
            ), watched AS (
                SELECT v.*,coalesce(c.primary_item,v.item_id) AS chapter,
                   row_number() OVER (PARTITION BY v.library_id,coalesce(c.primary_item,v.item_id)
                                      ORDER BY v.last_play DESC,v.item_id) AS priority
                  FROM ferrex.catalog_viewers v
                  LEFT JOIN ferrex.catalog_episode_cuts c ON c.library_id=v.library_id AND c.item_id=v.item_id
                 WHERE $3::text IS NULL AND v.account_id=$1 AND v.library_id=ANY($2) AND v.last_play IS NOT NULL
            ), activity AS (
                -- Keep Resume tied to actual playback. A manual completion can
                -- advance a story without adding a fictitious play to Recent.
                SELECT v.library_id,v.chapter,v.finished,v.last_play
                  FROM watched v LEFT JOIN completions g USING(library_id,item_id)
                 WHERE v.priority=1 AND (NOT v.finished OR g.is_watched IS DISTINCT FROM false)
                UNION ALL
                SELECT d.library_id,coalesce(c.primary_item,d.item_id),true,max(d.created_at)
                  FROM ferrex.catalog_video_decisions d JOIN completions g USING(library_id,item_id)
                  LEFT JOIN ferrex.catalog_episode_cuts c ON c.library_id=d.library_id AND c.item_id=d.item_id
                 WHERE $3 IS NULL AND d.account_id=$1 AND d.library_id=ANY($2) AND d.watched AND g.is_watched
                 GROUP BY d.library_id,coalesce(c.primary_item,d.item_id)
            ), contexts AS (
                SELECT DISTINCT ON (p.library_id, p.child_id)
                    p.library_id, p.parent_id, p.scheme, p.position,v.finished,v.last_play
                FROM activity v JOIN ferrex.catalog_placements p
                  ON p.library_id=v.library_id AND p.child_id=v.chapter
                JOIN ferrex.catalog_items parent ON parent.library_id=p.library_id AND parent.id=p.parent_id
                LEFT JOIN ferrex.catalog_viewers pref ON pref.library_id=p.library_id
                    AND pref.account_id=$1 AND pref.item_id=p.parent_id
                WHERE $3::text IS NULL
                    AND p.scheme=CASE WHEN pref.watch_order IS NOT NULL AND EXISTS (
                        SELECT FROM ferrex.catalog_placements selected
                         WHERE selected.library_id=p.library_id AND selected.parent_id=p.parent_id
                           AND selected.scheme=pref.watch_order
                    ) THEN pref.watch_order ELSE 'story' END
                ORDER BY p.library_id,p.child_id,v.last_play DESC,pref.order_chosen_at DESC NULLS LAST,
                         (parent.kind='tv.franchise'),p.parent_id,p.position DESC
            ), recent AS (
                SELECT DISTINCT ON (library_id,parent_id) *
                  FROM contexts
                 ORDER BY library_id,parent_id,last_play DESC,position DESC
            ), candidates AS (
                SELECT i.library_id,i.id,
                       CASE WHEN i.family='music' THEN 'listening' ELSE 'watching' END AS section,
                       v.last_play AS activity, 0 AS weight
                  FROM watched v JOIN ferrex.catalog_items i
                    ON i.library_id=v.library_id AND i.id=v.item_id AND v.priority=1
                  LEFT JOIN ferrex.catalog_media_notes n ON n.library_id=i.library_id AND n.item_id=i.id
                 WHERE $3 IS NULL AND v.account_id=$1 AND v.library_id=ANY($2)
                   AND v.position_ms>0 AND NOT v.finished AND v.last_play IS NOT NULL
                   AND NOT EXISTS (SELECT FROM activity done
                       WHERE done.library_id=v.library_id AND done.chapter=v.chapter
                         AND done.finished AND done.last_play>=v.last_play)
                   AND CASE WHEN i.family='music' THEN coalesce(n.notes#>>'{music,video}','false')='false'
                            ELSE i.kind IN ('tv.episode','film.movie') END
                UNION ALL
                SELECT r.library_id, next_item.child_id,'next',r.last_play,0
                  FROM recent r JOIN LATERAL (
                     SELECT p.child_id FROM ferrex.catalog_play_order p
                       CROSS JOIN LATERAL (
                          SELECT FROM ferrex.catalog_entries
                           WHERE library_id=p.library_id AND id=p.child_id AND available
                           LIMIT 1
                       ) ready
                      WHERE p.library_id=r.library_id AND p.parent_id=r.parent_id
                        AND p.scheme=r.scheme AND p.position>r.position
                        AND NOT EXISTS (SELECT FROM completions g
                             WHERE g.library_id=p.library_id AND g.item_id=p.child_id AND g.is_watched)
                        AND NOT EXISTS (SELECT FROM activity a
                             WHERE a.library_id=p.library_id AND a.chapter=p.child_id AND a.finished)
                      ORDER BY p.position,p.id LIMIT 1
                  ) next_item ON r.finished
                 WHERE NOT EXISTS (
                    SELECT FROM activity v WHERE v.library_id=r.library_id AND v.chapter=next_item.child_id)
                UNION ALL
                SELECT i.library_id,i.id,CASE WHEN i.family='music' THEN 'albums' ELSE 'anime' END,i.created_at,0
                  FROM ferrex.catalog_items i
                 WHERE $3 IS NULL AND i.library_id=ANY($2)
                   AND i.kind IN ('music.release','tv.series','film.movie')
                UNION ALL
                SELECT i.library_id,i.id,CASE WHEN i.family='music' THEN 'music_matches' ELSE 'anime_matches' END,
                    NULL::timestamptz,
                    CASE WHEN lower(i.title)=lower($3) THEN 0 WHEN starts_with(lower(i.title),lower($3)) THEN 1
                         WHEN strpos(lower(i.title),lower($3))>0 THEN 2 ELSE 3 END
                  FROM ferrex.catalog_local_matches($2,$3) m
                  JOIN ferrex.catalog_items i ON i.library_id=m.library_id AND i.id=m.item_id
                 WHERE $3 IS NOT NULL AND i.library_id=ANY($2) AND i.kind<>'tv.season' 
            ), recordings AS MATERIALIZED (
                -- Keep album songs on the album shelf. Include videos even
                -- when the viewer can also reach one from its audio release.
                SELECT i.library_id,i.id,i.created_at,lower(i.title) AS sort,
                       CASE WHEN video.item_id IS NULL THEN 'songs' ELSE 'videos' END AS section
                  FROM ferrex.catalog_items i
                  LEFT JOIN ferrex.catalog_media_notes video
                    ON video.library_id=i.library_id AND video.item_id=i.id
                   AND video.notes#>>'{music,video}'='true'
                  LEFT JOIN ferrex.catalog_placements p ON video.item_id IS NULL
                    AND p.library_id=i.library_id AND p.child_id=i.id AND p.scheme='album'
                 WHERE $5::boolean AND $3 IS NULL AND i.library_id=ANY($2)
                   AND i.kind='music.recording' AND p.child_id IS NULL
                   -- Skip recording walks on unmounted shares. This is only
                   -- a prefilter. Each result still has to pass catalog_entries.
                   AND i.library_id IN (
                       SELECT l.id FROM ferrex.libraries l WHERE l.id=ANY($2)
                         AND EXISTS(SELECT FROM ferrex.catalog_assets a
                             WHERE a.library_id=l.id AND a.available AND a.root_path=ANY(l.paths)
                               AND a.content IN ('audio','audio_video'))
                   )
            ), eligible AS (
                SELECT DISTINCT ON (c.section,c.library_id,c.id) c.*,e.title,e.kind,e.revision,
                    a.revision AS cover
                  FROM candidates c CROSS JOIN LATERAL (
                    -- Check the requested key only. A hash join over the
                    -- whole view opens each song's manifest to find albums.
                    SELECT library_id,id,title,kind,revision FROM ferrex.catalog_entries
                     WHERE library_id=c.library_id AND id=c.id AND available
                     LIMIT 1
                  ) e
                  LEFT JOIN ferrex.catalog_artwork a ON a.library_id=e.library_id AND a.item_id=e.id AND a.slot='cover'
                 ORDER BY c.section,c.library_id,c.id,c.activity DESC
            ), presented AS (
                SELECT * FROM eligible
                UNION ALL
                -- Walk newest first. Check rendition availability until the
                -- shelf is full instead of opening every song in the library.
                SELECT item.library_id,item.id,shelf.section,item.created_at,0,
                       item.title,item.kind,item.revision,a.revision
                  FROM (VALUES ('songs'),('videos')) AS shelf(section)
                  CROSS JOIN LATERAL (
                      SELECT r.*,e.title,e.kind,e.revision
                        FROM (
                            SELECT * FROM recordings WHERE section=shelf.section
                             ORDER BY created_at DESC,sort,library_id,id OFFSET 0
                        ) r
                        CROSS JOIN LATERAL (
                            SELECT title,kind,revision FROM ferrex.catalog_entries e
                             WHERE e.library_id=r.library_id AND e.id=r.id AND e.available
                             LIMIT 1
                        ) e
                       ORDER BY r.created_at DESC,r.sort,r.library_id,r.id LIMIT 10
                  ) item
                  LEFT JOIN ferrex.catalog_artwork a
                    ON a.library_id=item.library_id AND a.item_id=item.id AND a.slot='cover'
                 WHERE $5 AND $3 IS NULL
            ), ranked AS (
                SELECT *,row_number() OVER (PARTITION BY section
                    ORDER BY weight,activity DESC,lower(title),library_id,id) AS rank
                  FROM presented
            )
            SELECT section AS "section!",library_id AS "library_id!",id AS "id!",title AS "title!",
                   kind AS "kind!",revision AS "revision!",cover AS "cover?",
                   CASE WHEN section='next' AND kind='tv.episode' THEN ferrex.catalog_gap_from(library_id,id) END AS "gap_from?"
              FROM ranked WHERE rank <= CASE WHEN $3 IS NULL THEN 10 ELSE 24 END
             ORDER BY rank,section LIMIT $4"#,
            corpus.account_id(),&ids,query,DISCOVERY_LIMIT as i64,request.recording_shelves
        ).fetch_all(&mut *tx).await?;
        let mut entries = rows
            .into_iter()
            .map(|r| CatalogDiscoveryEntry {
                section: r.section,
                card: None,
                entry: Summary {
                    target: ItemRef {
                        library: LibraryId(r.library_id),
                        item: ItemId(r.id),
                    },
                    title: r.title,
                    kind: r.kind,
                    revision: r.revision,
                    available: true,
                    cover_revision: r.cover,
                    byline: None,
                    gap_from: r.gap_from.map(ItemId),
                },
            })
            .collect::<Vec<_>>();
        Self::describe_music_on(
            &mut tx,
            entries.iter_mut().map(|s| &mut s.entry),
        )
        .await?;
        let hidden = Self::redact_titles_on(
            &mut tx,
            corpus.account_id(),
            entries.iter_mut().map(|s| &mut s.entry),
        )
        .await?;
        let cards = Self::cards_on(
            &mut tx,
            corpus.account_id(),
            &hidden,
            entries.iter().map(|e| (&e.entry, None)),
        )
        .await?;
        for (row, card) in entries.iter_mut().zip(cards) {
            row.card = Some(card);
        }
        tx.commit().await?;
        Ok(entries)
    }
}
