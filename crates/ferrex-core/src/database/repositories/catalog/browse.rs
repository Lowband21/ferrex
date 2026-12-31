//! Snapshot paging and invalidation for a single authorized library.
use super::*;

impl PostgresCatalogRepository {
    pub(super) async fn snapshot_on(
        tx: &mut PgConnection,
        library: LibraryId,
    ) -> Result<(i64, LibraryFamily)> {
        let row=sqlx::query!(
            r#"SELECT revision AS "revision!",library_type AS "family!" FROM ferrex.catalog_directory
                WHERE library_id=$1 AND enabled"#,library.0
        ).fetch_optional(tx).await?.ok_or_else(missing)?;
        Ok((
            row.revision,
            LibraryFamily::from_code(&row.family).ok_or_else(invalid)?,
        ))
    }

    pub async fn page(
        &self,
        corpus: &AuthorizedCorpus,
        request: &PageRequest,
    ) -> Result<Page> {
        if !request.valid() {
            return Err(invalid());
        }
        let library = request.library;
        let mut tx = self.authorized(corpus, library).await?;
        let (revision, family) = Self::snapshot_on(&mut tx, library).await?;
        if request
            .cursor
            .as_ref()
            .is_some_and(|c| c.revision != revision)
        {
            return Err(conflict());
        }
        let view = request.filter.as_ref().map_or("all", |f| f.view.as_str());
        let query = request.filter.as_ref().map_or("", |f| f.query.trim());
        if view == "radio" {
            // A station is one short, freshly sampled queue. Do not offer a
            // continuation which would re-sample songs already in the mix.
            if request.cursor.is_some() {
                return Err(invalid());
            }
            let seed = query.parse::<uuid::Uuid>().map_err(|_| invalid())?;
            let result = Self::station(
                &mut tx,
                corpus.account_id(),
                library,
                revision,
                seed,
                request.limit,
            )
            .await?;
            tx.commit().await?;
            return Ok(result);
        }
        let viewer_revision = if matches!(
            view,
            "favorites" | "recent" | "unplayed" | "top" | "rated" | "resume"
        ) {
            Some(sqlx::query_scalar!(
                "SELECT revision FROM ferrex.catalog_viewer_heads WHERE account_id=$1 AND library_id=$2",
                corpus.account_id(),library.0
            ).fetch_optional(&mut *tx).await?.unwrap_or(0))
        } else {
            None
        };
        if request
            .cursor
            .as_ref()
            .is_some_and(|c| c.viewer_revision != viewer_revision)
        {
            return Err(conflict());
        }
        let regular =
            matches!(family, LibraryFamily::Music | LibraryFamily::MixedVideo);
        if regular {
            // A title lookup, a library home and a favorites list have
            // very different selectivity. Prevent a generic statement plan
            // from keeping every branch and ordering the entire collection.
            sqlx::query!("SET LOCAL plan_cache_mode = force_custom_plan")
                .execute(&mut *tx)
                .await?;
        }
        let topic = regular
            && request.filter.as_ref().is_some_and(|f| {
                f.is_topic(family == LibraryFamily::MixedVideo)
            });
        let mut exact = false;
        let mut terms = Vec::new();
        if topic {
            // Only offer names from the authorized current library. Prefer
            // an exact choice over a substring (e.g. Ann and Anna).
            for row in sqlx::query!(
                r#"SELECT min(label) AS "term!", lower(label)=lower($3) AS "exact!"
                     FROM ferrex.catalog_visible_topics
                    WHERE library_id=$1 AND axis=$2
                      AND ($3='' OR strpos(lower(label),lower($3))>0)
                    GROUP BY lower(label)
                    ORDER BY (lower(label)=lower($3)) DESC,count(*) DESC,lower(label) LIMIT 36"#,
                library.0,view,query
            ).fetch_all(&mut *tx).await? {
                exact |= row.exact;
                terms.push(row.term);
            }
        }
        let rows = sqlx::query!(
            r#"WITH eligible AS NOT MATERIALIZED (
                SELECT i.library_id,i.id,i.kind,i.title,i.revision
                  FROM ferrex.catalog_items i
                 WHERE $7::boolean AND ($8::boolean OR $5::text='') AND i.library_id=$1
                UNION ALL
                SELECT i.library_id,i.id,i.kind,i.title,i.revision
                  FROM ferrex.catalog_local_matches(ARRAY[$1]::uuid[],$5) m
                  JOIN ferrex.catalog_items i ON i.library_id=m.library_id AND i.id=m.item_id
                 WHERE $7 AND NOT $8 AND $5<>'' AND m.library_id=$1
            ), labels AS NOT MATERIALIZED (
                SELECT i.library_id,i.id,i.kind,i.title,i.revision
                  FROM eligible i
                 WHERE NOT EXISTS (SELECT FROM ferrex.catalog_inactive_ranges s
                        WHERE s.library_id=i.library_id AND s.item_id=i.id)
                   AND (NOT EXISTS (SELECT FROM ferrex.catalog_groups g
                            WHERE g.library_id=i.library_id AND g.item_id=i.id)
                        OR EXISTS (SELECT FROM ferrex.catalog_placements p
                            WHERE p.library_id=i.library_id AND p.parent_id=i.id))
                   AND (NOT $8 OR EXISTS (
                         SELECT FROM ferrex.catalog_topics t
                          WHERE t.library_id=i.library_id AND t.item_id=i.id AND t.axis=$4
                            AND (CASE WHEN $9::boolean THEN lower(t.label)=lower($5::text)
                                      ELSE $5='' OR strpos(lower(t.label),lower($5))>0 END)))
                UNION ALL
                SELECT i.library_id,i.id,i.kind,i.title,i.revision
                  FROM ferrex.catalog_entries i
                 WHERE NOT $7 AND i.library_id=$1
                   AND ($5='' OR strpos(lower(i.title),lower($5))>0
                     OR (i.kind='film.movie' AND i.id IN (
                         SELECT a.movie_id FROM ferrex.profile_film_aliases a
                          WHERE a.library_id=$1 AND strpos(lower(a.title),lower($5))>0))
                     OR (i.kind='tv.series' AND i.id IN (
                         SELECT a.series_id FROM ferrex.profile_series_aliases a
                          WHERE a.library_id=$1 AND strpos(lower(a.title),lower($5))>0)))
            ), results AS NOT MATERIALIZED (
                   SELECT e.id, e.kind, e.title, e.revision,
                        CASE WHEN $4::text IN ('recent','resume') THEN -(extract(epoch FROM v.last_play)*1000000)::bigint
                             WHEN $4='top' THEN -v.plays
                             WHEN $4='rated' THEN -v.rating::bigint ELSE 0 END AS priority
                 FROM labels e
                 LEFT JOIN ferrex.catalog_viewers v
                       ON v.account_id=$6 AND v.library_id=e.library_id AND v.item_id=e.id
                          AND $4 IN ('favorites','recent','unplayed','top','rated','resume')
                WHERE e.library_id=$1
                  AND ($4 NOT IN ('episodes','unplayed') OR $5<>'' OR NOT EXISTS (
                      SELECT FROM ferrex.catalog_episode_cuts c WHERE c.library_id=$1 AND c.item_id=e.id
                        AND c.primary_item<>c.item_id AND c.variants<=17))
                  AND ($8 OR CASE $4::text
                    WHEN 'all' THEN e.kind<>'music.folder'
                    WHEN 'library' THEN ($5<>'' AND e.kind NOT IN ('tv.season','music.folder')) OR e.kind NOT IN ('tv.episode','tv.season','tv.franchise','music.artist','music.genre','music.folder')
                         AND (e.kind<>'music.recording' OR NOT EXISTS (
                              SELECT FROM ferrex.catalog_placements p
                              WHERE p.library_id=e.library_id AND p.child_id=e.id
                                AND p.scheme IN ('album','videos')))
                    WHEN 'albums' THEN e.kind='music.release'
                    WHEN 'artists' THEN e.kind='music.artist'
                    WHEN 'genres' THEN e.kind='music.genre'
                    WHEN 'folders' THEN e.kind='music.folder' AND ($5<>'' OR EXISTS (
                          SELECT FROM ferrex.catalog_groups g WHERE g.library_id=e.library_id
                             AND g.item_id=e.id AND g.folder_depth=0))
                    WHEN 'songs' THEN e.kind='music.recording' AND NOT EXISTS (
                         SELECT FROM ferrex.catalog_media_notes n WHERE n.library_id=e.library_id
                             AND n.item_id=e.id AND n.notes#>>'{music,video}'='true')
                    WHEN 'videos' THEN e.kind='music.recording' AND EXISTS (
                         SELECT FROM ferrex.catalog_media_notes n WHERE n.library_id=e.library_id
                             AND n.item_id=e.id AND n.notes#>>'{music,video}'='true')
                    WHEN 'series' THEN e.kind='tv.series'
                    WHEN 'franchises' THEN e.kind='tv.franchise'
                    WHEN 'films' THEN e.kind='film.movie'
                    WHEN 'episodes' THEN e.kind='tv.episode'
                    WHEN 'favorites' THEN v.favorite
                    WHEN 'recent' THEN v.last_play IS NOT NULL
                    WHEN 'resume' THEN v.last_play IS NOT NULL AND NOT v.finished AND v.position_ms>0
                          AND (e.kind NOT IN ('tv.episode','film.movie') OR NOT EXISTS (
                              SELECT FROM ferrex.catalog_watch_peers p
                                JOIN ferrex.catalog_video_decisions d ON d.library_id=p.library_id AND d.item_id=p.peer_id
                                JOIN ferrex.shared_catalog_completions g ON g.library_id=p.library_id AND g.item_id=p.item_id
                                   AND g.account_id=d.account_id AND g.is_watched
                               WHERE p.library_id=$1 AND p.item_id=e.id AND d.account_id=$6
                                 AND d.watched AND d.created_at>=v.last_play))
                    WHEN 'top' THEN v.plays>0
                    WHEN 'rated' THEN v.rating>0
                    WHEN 'unplayed' THEN e.kind IN ('tv.episode','film.movie','music.recording') AND NOT coalesce(
                           (SELECT w.is_watched FROM ferrex.shared_catalog_completions w
                               WHERE w.account_id=$6 AND w.library_id=$1 AND w.item_id=e.id),
                           v.plays>0 OR EXISTS (SELECT FROM ferrex.catalog_episode_cuts here
                            JOIN ferrex.catalog_episode_cuts peer ON peer.library_id=here.library_id AND peer.work=here.work
                            JOIN ferrex.catalog_viewers seen ON seen.account_id=$6 AND seen.library_id=peer.library_id
                              AND seen.item_id=peer.item_id AND seen.plays>0
                            WHERE here.library_id=$1 AND here.item_id=e.id AND peer.item_id<>here.item_id),false)
                    ELSE false
                  END)
            ), chosen AS MATERIALIZED (
               (SELECT e.* FROM results e
                 WHERE NOT ($7 AND $4='songs' AND $5='') AND ($2::uuid IS NULL OR
                    (e.priority,lower(e.title),e.id) > (SELECT p.priority,lower(p.title),p.id FROM results p WHERE p.id=$2))
                 ORDER BY e.priority,lower(e.title),e.id LIMIT $3)
               UNION ALL
               -- No viewer priority or text query. Walk the recording index
               -- from the last visible title and stop at a single window.
               (SELECT i.id,i.kind,i.title,i.revision,0::bigint AS priority
                  FROM ferrex.catalog_items i
                 WHERE $7 AND $4='songs' AND $5='' AND i.library_id=$1 AND i.kind='music.recording'
                   AND ($2 IS NULL OR (lower(i.title),i.id) >
                         (SELECT lower(p.title),p.id FROM results p WHERE p.id=$2))
                   AND NOT EXISTS (SELECT FROM ferrex.catalog_media_notes n
                        WHERE n.library_id=i.library_id AND n.item_id=i.id AND n.notes#>>'{music,video}'='true')
                   AND NOT EXISTS (SELECT FROM ferrex.catalog_inactive_ranges s
                        WHERE s.library_id=i.library_id AND s.item_id=i.id)
                   AND (NOT EXISTS (SELECT FROM ferrex.catalog_groups g
                        WHERE g.library_id=i.library_id AND g.item_id=i.id)
                        OR EXISTS (SELECT FROM ferrex.catalog_placements p
                        WHERE p.library_id=i.library_id AND p.parent_id=i.id))
                 ORDER BY lower(i.title),i.id LIMIT $3)
            )
            SELECT e.id AS "id!", e.kind AS "kind!", e.title AS "title!",
                   e.revision AS "revision!", status.available AS "available!",
                   a.revision AS "cover_revision?"
              FROM chosen e
              JOIN LATERAL (
                   SELECT available FROM ferrex.catalog_entries r
                    WHERE r.library_id=$1 AND r.id=e.id LIMIT 1
              ) status ON true
              LEFT JOIN ferrex.catalog_artwork a ON a.library_id=$1 AND a.item_id=e.id AND a.slot='cover'
             ORDER BY e.priority,lower(e.title),e.id"#,
            library.0,request.cursor.as_ref().map(|c|c.after.0),i64::from(request.limit)+1,view,query,corpus.account_id(),regular,topic,exact
        ).fetch_all(&mut *tx).await?;
        if rows.is_empty() && request.cursor.is_some() {
            return Err(conflict());
        }
        let more = rows.len() > usize::from(request.limit);
        let mut entries: Vec<_> = rows
            .into_iter()
            .take(usize::from(request.limit))
            .map(|r| Summary {
                target: ItemRef {
                    library,
                    item: ItemId(r.id),
                },
                kind: r.kind,
                title: r.title,
                revision: r.revision,
                available: r.available,
                cover_revision: r.cover_revision,
                byline: None,
                gap_from: None,
            })
            .collect();
        let next = entries.last().filter(|_| more).map(|item| Cursor {
            library,
            viewer_revision,
            filter: request.filter.clone(),
            revision,
            after: item.target.item,
        });
        if family == LibraryFamily::MixedVideo {
            Self::hide_titles_on(&mut tx, corpus.account_id(), &mut entries)
                .await?;
        } else if family == LibraryFamily::Music {
            Self::describe_music_on(&mut tx, &mut entries).await?;
        }
        tx.commit().await?;
        let mut page = Page {
            library,
            revision,
            entries,
            terms,
            next,
        };
        // Reserve space for the version, verified scope and success envelope.
        const ENVELOPE_BUDGET: usize = 1024;
        while serde_json::to_vec(&page)?.len()
            > MAX_PAGE_BYTES - ENVELOPE_BUDGET
        {
            page.entries.pop();
            let last = page.entries.last().ok_or_else(invalid)?;
            page.next = Some(Cursor {
                library,
                viewer_revision,
                filter: request.filter.clone(),
                revision,
                after: last.target.item,
            });
        }
        Ok(page)
    }

    pub async fn changes(
        &self,
        corpus: &AuthorizedCorpus,
        request: &ChangesRequest,
    ) -> Result<Changes> {
        if request.after < 0 || !(1..=PAGE_LIMIT).contains(&request.limit) {
            return Err(invalid());
        }
        let library = request.library;
        let mut tx = self.authorized(corpus, library).await?;
        let (head, family) = Self::snapshot_on(&mut tx, library).await?;
        if request.after > head {
            return Err(conflict());
        }
        // Film projections have a snapshot generation only. The existing
        // archive reader handles fine-grained catch-up for those families.
        let reset = family.projects_video() && head != request.after;
        let mut entries = Vec::new();
        if !reset && request.after < head {
            entries=sqlx::query!(
                "SELECT item_id,revision,removed FROM ferrex.catalog_changes
                  WHERE library_id=$1 AND revision>$2 ORDER BY revision LIMIT $3",
                library.0,request.after,i64::from(request.limit)
            ).fetch_all(&mut *tx).await?.into_iter().map(|r|Change {
                target:ItemRef {library,item:ItemId(r.item_id)}, revision:r.revision,removed:r.removed,
            }).collect();
            if entries.is_empty() {
                return Err(conflict());
            }
        }
        let through = entries.last().map_or(head, |c| c.revision);
        // The inexpensive idle poll also invalidates a grid when this
        // account changed a favorite or finished an episode on another device.
        let viewer_revision = if head == request.after
            && matches!(
                family,
                LibraryFamily::Music | LibraryFamily::MixedVideo
            ) {
            Some(
                Self::grid_viewer_revision_on(
                    &mut tx,
                    corpus.account_id(),
                    library,
                    family == LibraryFamily::MixedVideo,
                )
                .await?,
            )
        } else {
            None
        };
        tx.commit().await?;
        Ok(Changes {
            library,
            viewer_revision,
            head,
            through,
            reset,
            entries,
        })
    }

    pub async fn children(
        &self,
        corpus: &AuthorizedCorpus,
        request: &ChildrenRequest,
    ) -> Result<Children> {
        if !request.valid() {
            return Err(invalid());
        }
        let parent = request.parent;
        let library = parent.library;
        let mut tx = self.authorized(corpus, library).await?;
        let (revision, family) = Self::snapshot_on(&mut tx, library).await?;
        if request
            .cursor
            .as_ref()
            .is_some_and(|c| c.revision != revision)
        {
            return Err(conflict());
        }
        let kind=sqlx::query_scalar!(
            r#"SELECT kind AS "kind!" FROM ferrex.catalog_entries WHERE library_id=$1 AND id=$2"#,
            library.0,parent.item.0
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        let parent_kind = ItemKind::from_code(&kind).ok_or_else(invalid)?;
        let rows=sqlx::query!(
            r#"SELECT o.id AS "id!",o.child_id AS "child!",e.kind AS "kind!",
                      o.edition_id AS "edition?",o.position AS "position!",
                      e.title AS "title!",e.revision AS "revision!",e.available AS "available!",
                      a.revision AS "cover_revision?",
                      CASE WHEN e.kind='tv.episode' AND $3 IN ('story','broadcast','episode','absolute')
                           THEN ferrex.catalog_gap_from(e.library_id,e.id) END AS "gap_from?"
                 FROM ferrex.catalog_play_order o JOIN ferrex.catalog_entries e
                   ON o.library_id=e.library_id AND o.child_id=e.id
                 LEFT JOIN ferrex.catalog_artwork a ON a.library_id=e.library_id AND a.item_id=e.id AND a.slot='cover'
                WHERE o.library_id=$1 AND o.parent_id=$2 AND o.scheme=$3 AND o.position>$4
                ORDER BY o.position LIMIT $5"#,
            library.0,parent.item.0,request.scheme,
            request.cursor.as_ref().map_or(-1,|c|c.after as i32),i64::from(request.limit)+1
        ).fetch_all(&mut *tx).await?;
        let more = rows.len() > usize::from(request.limit);
        let mut entries = Vec::with_capacity(rows.len());
        let mut titles = Vec::with_capacity(rows.len());
        for r in rows.into_iter().take(usize::from(request.limit)) {
            let entry = Placement {
                id: PlacementId(r.id),
                parent,
                child: ItemRef {
                    library,
                    item: ItemId(r.child),
                },
                edition: r.edition.map(EditionId),
                scheme: request.scheme.clone(),
                position: u32::try_from(r.position).map_err(|_| invalid())?,
            };
            if !entry.valid_for(
                parent_kind,
                ItemKind::from_code(&r.kind).ok_or_else(invalid)?,
            ) {
                return Err(invalid());
            }
            titles.push(Summary {
                target: entry.child,
                kind: r.kind,
                title: r.title,
                revision: r.revision,
                available: r.available,
                cover_revision: r.cover_revision,
                byline: None,
                gap_from: r.gap_from.map(ItemId),
            });
            entries.push(entry);
        }
        let next = entries.last().filter(|_| more).map(|p| OrderCursor {
            parent,
            scheme: request.scheme.clone(),
            revision,
            after: p.position,
        });
        let hidden = if family == LibraryFamily::MixedVideo {
            Self::redact_titles_on(&mut tx, corpus.account_id(), &mut titles)
                .await?
        } else {
            if family == LibraryFamily::Music {
                Self::describe_music_on(&mut tx, &mut titles).await?;
            }
            Default::default()
        };
        let cards = if matches!(
            family,
            LibraryFamily::MixedVideo | LibraryFamily::Music
        ) {
            Self::cards_on(
                &mut tx,
                corpus.account_id(),
                &hidden,
                titles.iter().zip(&entries).map(|(t, e)| (t, e.edition)),
            )
            .await?
        } else {
            Vec::new()
        };
        tx.commit().await?;
        let mut children = Children {
            parent,
            cards,
            revision,
            entries,
            titles,
            next,
        };
        while serde_json::to_vec(&children)?.len() > MAX_PAGE_BYTES - 1024 {
            children.entries.pop();
            children.titles.pop();
            children.cards.pop();
            let last = children.entries.last().ok_or_else(invalid)?;
            children.next = Some(OrderCursor {
                parent,
                scheme: request.scheme.clone(),
                revision,
                after: last.position,
            });
        }
        Ok(children)
    }
}
