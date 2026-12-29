//! Existing Series libraries keep their playback and watch repositories.
//! Episode order and language choices belong to the viewer.
use super::*;
use uuid::Uuid;

impl PostgresCatalogRepository {
    pub(super) async fn profile_viewer(
        tx: &mut PgConnection,
        account: Uuid,
        target: ItemRef,
    ) -> Result<Option<ViewerFacts>> {
        let row = sqlx::query!(
            r#"SELECT o.revision AS "revision?",o.scheme AS "scheme?",o.dialogue AS "dialogue?"
                 FROM ferrex.series s
                 JOIN ferrex.libraries l ON l.id=s.library_id AND l.enabled
                    AND l.anime_profile AND l.library_type='tvshows' AND l.private_owner_id IS NULL
                 LEFT JOIN ferrex.profile_series_orders o ON o.series_id=s.id AND o.account_id=$1
                WHERE s.library_id=$2 AND s.id=$3 AND current_setting('ferrex.catalog_anime',true)='on'"#,
            account,target.library.0,target.item.0
        ).fetch_optional(tx).await?;
        Ok(row.map(|r| ViewerFacts {
            revision: r.revision.unwrap_or(0),
            watch_order: r.scheme,
            dialogue: r.dialogue,
            ..Default::default()
        }))
    }

    pub(super) async fn save_profile(
        tx: &mut PgConnection,
        account: Uuid,
        edit: &ViewerEdit,
    ) -> Result<()> {
        let scheme = edit.watch_order.as_deref();
        if edit.favorite
            || edit.rating != 0
            || edit.lyric_offset_ms != 0
            || edit.hide_episode_titles.is_some()
            || (scheme.is_some() && edit.dialogue.is_some())
        {
            return Err(invalid());
        }
        let target = edit.target;
        // Order and audio actions are independent. In particular the
        // absence of a language on a new order never means "Automatic".
        let changed = sqlx::query!(
            "INSERT INTO ferrex.profile_series_orders AS o (account_id,series_id,scheme,dialogue)
             SELECT $1,$2,$3::text,$6::text WHERE ($3::text IS NULL OR EXISTS(
                 SELECT FROM ferrex.profile_placements WHERE parent_id=$2 AND scheme=$3 AND library_id=$5))
               AND ($4::bigint=0 OR EXISTS(
                 SELECT FROM ferrex.profile_series_orders WHERE account_id=$1 AND series_id=$2))
             ON CONFLICT (account_id,series_id) DO UPDATE SET revision=o.revision+1,
                  scheme=coalesce(excluded.scheme,o.scheme),
                  dialogue=CASE WHEN excluded.scheme IS NULL THEN excluded.dialogue ELSE o.dialogue END
              WHERE o.revision=$4",
             account,target.item.0,scheme,edit.revision,target.library.0,edit.dialogue.as_deref()
        ).execute(&mut *tx).await?.rows_affected();
        if changed == 0 {
            let saved = Self::profile_viewer(tx, account, target)
                .await?
                .ok_or_else(missing)?;
            let same = match scheme {
                Some(order) => saved.watch_order.as_deref() == Some(order),
                None => saved.dialogue == edit.dialogue,
            };
            if saved.revision != edit.revision + 1 || !same {
                return Err(conflict());
            }
        } else if scheme.is_some() {
            sqlx::query!("UPDATE ferrex.catalog_index_watch_sequence SET sequence=sequence+1 WHERE account_id=$1",account)
                .execute(&mut *tx).await?;
        }
        Ok(())
    }
}

impl PostgresCatalogRepository {
    /// Project the viewer's order only for files in an enabled profile.
    /// A ticket belongs to one file. If several episodes use that file,
    /// the active logical episode on the player selects the position.
    pub async fn playback_sequence(
        &self,
        corpus: &AuthorizedCorpus,
        file: Uuid,
    ) -> Result<Option<EpisodeSequence>> {
        if self.features.is_some_and(|f| !f.anime) {
            return Ok(None);
        }
        let mut tx = self.pool.begin().await?;
        sqlx::query!("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *tx)
            .await?;
        let sources = sqlx::query!(
            r#"SELECT DISTINCT s.library_id AS "library!",s.id AS "series!",v.dialogue AS "dialogue?",
                       CASE WHEN ferrex.catalog_index_number(f.technical_metadata->>'duration') BETWEEN 0.001 AND 86400
                            THEN round(ferrex.catalog_index_number(f.technical_metadata->>'duration')*1000)::bigint END AS "duration?",
                       -- An old ticket cannot bypass suppression or use superseded
                       -- sidecar times. Preserve the existing ticket vocabulary.
                       CASE WHEN NOT coalesce((ms.policy->>'offers')::boolean,true)
                                 OR pm.stale OR pm.sidecar_pending
                                 OR pm.edited IS NOT NULL OR pm.media_id<>f.media_id THEN NULL
                            WHEN pm.file_id IS NOT NULL THEN
                              (SELECT jsonb_agg(CASE WHEN v->>'kind'='extra_scene'
                                          THEN jsonb_set(v,'{kind}','"post_credits"') ELSE v END ORDER BY n)
                               FROM jsonb_array_elements(pm.sidecar->'segments') WITH ORDINALITY AS items(v,n))
                            ELSE (SELECT jsonb_agg(m.source#>'{sidecar,anime,candidate_markers}' ORDER BY m.position)->0
                          FROM ferrex.episode_file_memberships m WHERE m.file_id=f.id
                        HAVING count(DISTINCT coalesce(m.source#>'{sidecar,anime,candidate_markers}','[]'::jsonb))=1) END AS "candidates?"
                 FROM ferrex.media_files f
                 JOIN ferrex.libraries l ON l.id=f.library_id
                    AND l.enabled AND l.anime_profile
                    AND l.library_type='tvshows' AND l.private_owner_id IS NULL
                 JOIN ferrex.episode_references e ON e.file_id=f.id
                 JOIN ferrex.series s ON s.id=e.series_id AND s.library_id=l.id AND (s.tmdb_id=e.tmdb_series_id OR
                        (s.local_watch_id IS NOT NULL AND s.tmdb_id IS NULL AND e.tmdb_series_id IS NULL))
                 LEFT JOIN ferrex.profile_series_orders v ON v.series_id=s.id AND v.account_id=$2
                 LEFT JOIN ferrex.playback_marker_settings ms ON ms.library_id=f.library_id
                 LEFT JOIN ferrex.playback_markers pm ON pm.file_id=f.id
                WHERE f.id=$1 AND f.media_type='episode' AND f.is_available AND f.tombstoned_at IS NULL
                  AND current_setting('ferrex.catalog_anime',true)='on'
                  AND (f.media_id=e.id OR EXISTS (
                      SELECT FROM ferrex.episode_file_memberships m WHERE m.episode_id=e.id AND m.file_id=f.id))
                LIMIT 2"#,
            file,corpus.account_id()
        ).fetch_all(&mut *tx).await?;
        let [source] = sources.as_slice() else {
            return Ok(None);
        };
        Self::ensure_current(
            &mut tx,
            corpus,
            LibraryId(source.library),
            self.features,
        )
        .await?;
        let rows = sqlx::query!(
            r#"SELECT e.id AS "episode!", e.file_id AS "file!", e.season_number AS "season!", e.episode_number AS "number!",
                      (r.priority IS NULL) AS "aired!"
                 FROM ferrex.episode_references e
                 JOIN ferrex.profile_ranks($1) r ON r.id=e.id AND r.included
                WHERE e.series_id=$2
                ORDER BY r.priority NULLS LAST,e.season_number,e.episode_number,e.id
                LIMIT 8193"#,
            corpus.account_id(),source.series
        ).fetch_all(&mut *tx).await?;
        tx.commit().await?;
        // File-relative times from the exact membership. A missing clock,
        // disagreement between members or a bad interval drops the set.
        let markers = source
            .candidates
            .as_ref()
            .filter(|value| {
                value.as_array().is_some_and(|rows| rows.len() <= 64)
            })
            .and_then(|value| {
                serde_json::from_value::<Vec<Marker>>(value.clone()).ok()
            })
            .filter(|markers| {
                markers.iter().all(|m| {
                    m.start_ms < m.end_ms
                        && source
                            .duration
                            .is_some_and(|ms| m.end_ms <= ms as u64)
                }) && markers.windows(2).all(|p| p[0].end_ms <= p[1].start_ms)
            })
            .unwrap_or_default();
        let mut order = EpisodeSequence {
            markers,
            dialogue: source.dialogue.clone(),
            ..Default::default()
        };
        if rows.len() <= 8192 {
            order.episodes.extend(rows.iter().map(|e| e.episode));
            for pair in rows.windows(2) {
                let (a, b) = (&pair[0], &pair[1]);
                if a.file == b.file
                    || (a.aired
                        && b.aired
                        && a.season > 0
                        && a.season == b.season
                        && b.number > a.number.saturating_add(1))
                {
                    order.stop_after.push(a.episode);
                }
            }
        }
        // Empty is an explicit single-item admission. Falling back to
        // canonical sorting would silently skip the viewer's preference.
        Ok(Some(order))
    }
}
