//! The set of audio items visible to a library-scoped music reader. Every
//! query also checks the current account policy and the immutable family.
use super::*;
use chrono::{DateTime, Utc};
use uuid::Uuid;

#[derive(Default, Debug)]
pub struct MusicIndexQuery<'a> {
    pub id: Option<Uuid>,
    pub parent: Option<Uuid>,
    pub scheme: Option<&'a str>,
    pub search: Option<&'a str>,
    pub newest: bool,
    pub by_artist: bool,
    pub random: bool,
    pub offset: u32,
    pub count: u32,
    pub ids: Option<&'a [Uuid]>,
}

#[derive(Debug)]
pub struct MusicRow {
    pub id: Uuid,
    pub title: String,
    pub kind: ItemKind,
    pub tags: MusicTags,
    pub recorded: DateTime<Utc>,
    pub artist: Option<Uuid>,
    pub artists: Vec<(Uuid, String)>,
    pub album: Option<Uuid>,
    pub cover: Option<i64>,
    pub duration_ms: Option<i64>,
    pub media_type: Option<String>,
    pub byte_len: Option<i64>,
    pub count: i64,
}

impl PostgresCatalogRepository {
    /// Providers can request lyrics individually for every track during an import.
    /// Select only the lyric payload, with the same playable-audio and grant checks.
    pub async fn music_lyrics(
        &self,
        corpus: &AuthorizedCorpus,
        library: LibraryId,
        track: Uuid,
    ) -> Result<Vec<LyricTrack>> {
        let mut tx = self.authorized(corpus, library).await?;
        let row = sqlx::query!(
            r#"SELECT n.notes->'lyrics' AS "lyrics?",n.notes->>'lyric_language' AS "language?",
                       n.notes->'lyric_tracks' AS "tracks?"
                 FROM ferrex.catalog_music_audio r
                 JOIN ferrex.libraries l ON l.id=r.library_id AND l.enabled AND l.private_owner_id IS NULL
                 LEFT JOIN ferrex.catalog_media_notes n ON n.library_id=r.library_id AND n.item_id=r.id
                WHERE r.library_id=$1 AND r.id=$2"#,
            library.0, track
        ).fetch_optional(&mut *tx).await?.ok_or_else(invalid)?;
        tx.commit().await?;
        let mut result = Vec::new();
        if let Some(sheet) = row.lyrics.filter(|v| !v.is_null()) {
            result.push(LyricTrack {
                language: row.language.unwrap_or_else(|| "und".into()),
                sheet: serde_json::from_value(sheet)?,
            });
        }
        if let Some(tracks) = row.tracks.filter(|v| !v.is_null()) {
            result.extend(serde_json::from_value::<Vec<LyricTrack>>(tracks)?);
        }
        Ok(result)
    }

    pub async fn music_rows(
        &self,
        corpus: &AuthorizedCorpus,
        library: LibraryId,
        kind: ItemKind,
        q: &MusicIndexQuery<'_>,
    ) -> Result<Vec<MusicRow>> {
        if !matches!(
            kind,
            ItemKind::Recording | ItemKind::Release | ItemKind::Artist
        ) || q.count > 2000
            || q.search.is_some_and(|s| s.len() > 1024)
            || q.ids.is_some_and(|ids| ids.len() > 2000)
            || q.parent.is_some() != q.scheme.is_some()
            || q.scheme
                .is_some_and(|s| !matches!(s, "songs" | "album" | "albums"))
        {
            return Err(invalid());
        }
        if q.count == 0 {
            return Ok(Vec::new());
        }
        let mut tx = self.authorized(corpus, library).await?;
        let rows = sqlx::query!(
            r#"WITH wanted AS MATERIALIZED (
                SELECT i.id,i.library_id,i.title,i.created_at,member.position,
                       CASE WHEN $11::boolean THEN lower(search.notes#>>'{music,album_artists,0}') END AS artist_key,
                       CASE WHEN $12::boolean THEN random() END AS shuffle
                  FROM ferrex.catalog_items i
                  JOIN ferrex.libraries l ON l.id=i.library_id AND l.enabled AND l.private_owner_id IS NULL
                  LEFT JOIN ferrex.catalog_placements member
                    ON member.library_id=i.library_id AND member.child_id=i.id
                   AND member.parent_id=$4 AND member.scheme=$5
                  LEFT JOIN ferrex.catalog_media_notes search
                    ON search.library_id=i.library_id AND search.item_id=i.id AND ($6::text IS NOT NULL OR $11)
                 WHERE i.library_id=$1 AND i.family='music' AND i.kind=$2
                   AND ($3::uuid IS NULL OR i.id=$3)
                   AND ($4::uuid IS NULL OR member.id IS NOT NULL)
                   AND ($6 IS NULL OR strpos(lower(i.title),lower($6))>0 OR strpos(lower(search.search_text),lower($6))>0)
                   AND ($10::uuid[] IS NULL OR i.id=ANY($10))
                   AND CASE WHEN i.kind='music.recording' THEN EXISTS (
                       SELECT FROM ferrex.catalog_music_audio r WHERE r.library_id=i.library_id AND r.id=i.id)
                     ELSE EXISTS (
                       SELECT FROM ferrex.catalog_placements c JOIN ferrex.catalog_music_audio r
                         ON r.library_id=c.library_id AND r.id=c.child_id
                        WHERE c.library_id=i.library_id AND c.parent_id=i.id AND c.scheme IN ('album','songs')) END
                 ORDER BY shuffle,artist_key,CASE WHEN $7 THEN i.created_at END DESC,
                          CASE WHEN $5='album' THEN member.position END, lower(i.title), i.id
                 LIMIT $8 OFFSET $9
            )
            SELECT w.id AS "id!",w.title AS "title!",w.created_at AS "recorded!",
                   ((n.notes->'music') - 'cue_tracks') AS "tags?", r.media_type AS "media_type?",
                   r.byte_len AS "size?", coalesce(r.duration_ms,children.duration) AS "duration?",
                   art.revision AS "cover?", album.parent_id AS "album?", performer.people AS "people?",
                   coalesce(children.total,0) AS "total!"
              FROM wanted w
              LEFT JOIN ferrex.catalog_display_notes n ON n.library_id=w.library_id AND n.item_id=w.id
              LEFT JOIN ferrex.catalog_music_audio r ON r.library_id=w.library_id AND r.id=w.id
              LEFT JOIN ferrex.catalog_artwork art ON art.library_id=w.library_id AND art.item_id=w.id AND art.slot='cover'
              LEFT JOIN LATERAL (
                SELECT p.parent_id FROM ferrex.catalog_placements p
                 WHERE p.library_id=w.library_id AND p.child_id=w.id AND p.scheme='album'
                 ORDER BY p.parent_id LIMIT 1
              ) album ON true
              LEFT JOIN LATERAL (
                SELECT jsonb_agg(jsonb_build_array(p.parent_id,person.title) ORDER BY p.parent_id) AS people
                  FROM ferrex.catalog_placements p
                  JOIN ferrex.catalog_items person ON person.library_id=p.library_id AND person.id=p.parent_id
                 WHERE p.library_id=w.library_id AND p.child_id=w.id AND p.scheme IN ('songs','albums')
                   AND person.kind='music.artist' 
              ) performer ON true
              LEFT JOIN LATERAL (
                SELECT count(*) AS total, sum(child.duration_ms)::bigint AS duration
                  FROM ferrex.catalog_placements p
                  LEFT JOIN ferrex.catalog_music_audio child ON child.library_id=p.library_id AND child.id=p.child_id
                 WHERE p.library_id=w.library_id AND p.parent_id=w.id
                   AND (($2='music.release' AND p.scheme='album' AND child.id IS NOT NULL)
                     OR ($2='music.artist' AND p.scheme='albums'))
              ) children ON $2<>'music.recording'
             ORDER BY w.shuffle,w.artist_key,CASE WHEN $7 THEN w.created_at END DESC,
                      CASE WHEN $5='album' THEN w.position END,lower(w.title), w.id"#,
            library.0, kind.code(), q.id, q.parent, q.scheme, q.search, q.newest,
            i64::from(q.count),i64::from(q.offset),q.ids,q.by_artist,q.random
        ).fetch_all(&mut *tx).await?;
        tx.commit().await?;
        rows.into_iter()
            .map(|r| {
                let tags: MusicTags = r
                    .tags
                    .filter(|v| !v.is_null())
                    .map(serde_json::from_value)
                    .transpose()?
                    .unwrap_or_default();
                let artists: Vec<(Uuid, String)> = r
                    .people
                    .map(serde_json::from_value)
                    .transpose()?
                    .unwrap_or_default();
                let first =
                    tags.artists.first().or_else(|| tags.album_artists.first());
                let artist = first
                    .and_then(|name| {
                        artists
                            .iter()
                            .find(|(_, n)| n.eq_ignore_ascii_case(name))
                    })
                    .map(|(id, _)| *id);
                Ok(MusicRow {
                    id: r.id,
                    title: r.title,
                    kind,
                    tags,
                    artists,
                    artist,
                    recorded: r.recorded,
                    album: r.album,
                    cover: r.cover,
                    duration_ms: r.duration,
                    media_type: r.media_type,
                    byte_len: r.size,
                    count: r.total,
                })
            })
            .collect()
    }
}

/// Household connections may enumerate scanner imports and deliberately
/// exported public lists. They never receive a user's ID or rule.
#[derive(Debug)]
pub struct MusicImport {
    pub id: Uuid,
    pub revision: i64,
    pub created: DateTime<Utc>,
    pub changed: DateTime<Utc>,
    pub name: String,
    pub count: i64,
    pub duration_ms: i64,
    pub ids: Vec<Uuid>,
}

impl PostgresCatalogRepository {
    pub async fn music_imports(
        &self,
        corpus: &AuthorizedCorpus,
        library: LibraryId,
        id: Option<Uuid>,
    ) -> Result<Vec<MusicImport>> {
        let mut tx = self.authorized(corpus, library).await?;
        if Self::snapshot_on(&mut tx, library).await?.1 != LibraryFamily::Music
        {
            return Err(missing());
        }
        let rows = sqlx::query!(
            r#"WITH legacy AS MATERIALIZED (
                  SELECT p.id,p.name,p.library_id,p.owner_id,p.created_at,p.revision,
                         CASE WHEN p.rule IS NULL THEN p.changed_at ELSE statement_timestamp() END AS changed_at,
                         p.rule, p.rule#>>'{filter,view}' AS mode
                    FROM ferrex.readable_playlists($3,$1) p
                   WHERE ($2::uuid IS NULL OR p.id=$2)
                     AND ((p.source_key IS NOT NULL AND p.owner_id IS NULL)
                       OR (p.visibility='public' AND p.music_assistant AND p.owner_id IS NOT NULL
                           AND ferrex.content_account_can_read_library(p.owner_id,$1)))
                   ORDER BY lower(p.name),p.id LIMIT 4096
                ), eligible AS MATERIALIZED (
                  SELECT * FROM (
                     SELECT l.*, false AS native FROM legacy l
                     UNION ALL
                     SELECT c.id,c.title,$1::uuid,NULL::uuid,c.created_at,c.revision,
                            c.updated_at,NULL::jsonb,NULL::text,true
                       FROM ferrex.public_audio_collections($3,$1) c
                      WHERE $2::uuid IS NULL OR c.id=$2
                  ) choices ORDER BY lower(name),id LIMIT 4096
                ), ordered AS (
                  SELECT p.id,e.item_id,e.position::bigint AS position
                    FROM eligible p JOIN ferrex.catalog_playlist_entries e
                      ON e.library_id=p.library_id AND e.playlist_id=p.id
                   WHERE p.rule IS NULL AND NOT p.native
                  UNION ALL
                  SELECT p.id,m.item,m.n::bigint
                    FROM (SELECT * FROM eligible WHERE native) p
                    CROSS JOIN LATERAL ferrex.collection_audio_members(p.id,$1)
                        WITH ORDINALITY m(member,item,position_key,track,duration_ms,n)
                  UNION ALL
                  SELECT p.id,m.item,CASE WHEN $2::uuid IS NOT NULL
                        THEN row_number() OVER (ORDER BY
                                CASE WHEN $2 IS NOT NULL THEN m.priority END,
                                CASE WHEN $2 IS NOT NULL THEN m.label END,
                                CASE WHEN $2 IS NOT NULL THEN m.item END) END
                    FROM (SELECT * FROM eligible WHERE rule IS NOT NULL) p
                    CROSS JOIN LATERAL ferrex.playlist_rule_matches(
                        p.library_id,p.owner_id,p.mode,p.rule#>>'{filter,query}',
                        (p.rule->>'minimum_rating')::smallint,(p.rule->>'favorites_only')::boolean,
                        (p.rule->>'unplayed_only')::boolean,
                        p.mode IN ('genres','studios','cast','staff','languages','subtitles','premieres','formats',
                                   'composers','conductors','performers','works','labels','codecs','years')
                    ) m
                )
                SELECT p.id AS "id!",p.name AS "name!",p.revision AS "revision!",count(*) AS "count!",
                       p.created_at AS "created!",p.changed_at AS "changed!",
                       coalesce(sum(a.duration_ms),0)::bigint AS "duration!",
                       CASE WHEN $2 IS NOT NULL THEN array_agg(e.item_id ORDER BY e.position) FILTER(WHERE $2 IS NOT NULL) ELSE '{}'::uuid[] END AS "ids!"
                  FROM eligible p JOIN ordered e ON e.id=p.id
                  JOIN ferrex.catalog_music_audio a ON a.library_id=p.library_id AND a.id=e.item_id
                 GROUP BY p.id,p.name,p.created_at,p.changed_at,p.revision,p.native
                HAVING NOT p.native OR count(*)<=32768
                 ORDER BY lower(p.name),p.id"#,
            library.0, id, corpus.account_id()
        ).fetch_all(&mut *tx).await?;
        tx.commit().await?;
        Ok(rows
            .into_iter()
            .map(|row| MusicImport {
                id: row.id,
                revision: row.revision,
                name: row.name,
                created: row.created,
                changed: row.changed,
                count: row.count,
                duration_ms: row.duration,
                ids: row.ids,
            })
            .collect())
    }
}

impl PostgresCatalogRepository {
    /// Draw a short audio-only station from the selected item, its artists
    /// and genres. Include some discovery picks and demote recent repeats.
    /// A library-local seed and the caller's account are both mandatory.
    pub(super) async fn station(
        tx: &mut PgConnection,
        account: Uuid,
        library: LibraryId,
        revision: i64,
        seed: Uuid,
        limit: u16,
    ) -> Result<Page> {
        let rows = sqlx::query!(
            r#"WITH seed AS MATERIALIZED (
                  SELECT i.id,i.kind FROM ferrex.catalog_items i JOIN ferrex.libraries l ON l.id=i.library_id
                   WHERE i.library_id=$1 AND i.id=$2 AND i.family='music' AND l.enabled
                     AND i.kind IN ('music.recording','music.artist','music.genre','music.release')
                     AND l.private_owner_id IS NULL
                ), neighbors AS MATERIALIZED (
                  SELECT p.parent_id AS id FROM seed s JOIN ferrex.catalog_placements p
                    ON p.library_id=$1 AND p.child_id=s.id
                   WHERE p.scheme IN ('albums','songs','album','music_videos')
                  UNION SELECT id FROM seed
                ), roots AS MATERIALIZED (
                  SELECT p.child_id AS id,max(CASE WHEN p.parent_id=$2 THEN 2 ELSE 1 END) AS weight
                    FROM neighbors n JOIN ferrex.catalog_placements p ON p.library_id=$1 AND p.parent_id=n.id
                   WHERE p.scheme IN ('songs','album') GROUP BY p.child_id
                ), candidates AS MATERIALIZED (
                  SELECT i.id,i.title,i.revision,art.revision AS cover,
                         CASE WHEN i.id=$2 THEN 100.0 ELSE
                             random()*3 + coalesce(r.weight,0)*1.8 +
                             CASE WHEN v.favorite OR v.rating>=4 THEN 0.5 ELSE 0 END -
                             CASE WHEN v.last_play>now()-interval '24 hours' THEN 1.5 ELSE 0 END END AS rank
                    FROM ferrex.catalog_items i
                    LEFT JOIN roots r ON r.id=i.id
                    LEFT JOIN ferrex.catalog_viewers v ON v.account_id=$3 AND v.library_id=$1 AND v.item_id=i.id
                    LEFT JOIN ferrex.catalog_artwork art ON art.library_id=$1 AND art.item_id=i.id AND art.slot='cover'
                   WHERE i.library_id=$1 AND i.kind='music.recording' AND EXISTS (SELECT FROM seed)
                     AND EXISTS (SELECT FROM ferrex.catalog_music_audio a WHERE a.library_id=$1 AND a.id=i.id)
                )
                SELECT id AS "id!",title AS "title!",revision AS "revision!",cover AS "cover?"
                  FROM candidates ORDER BY rank DESC,id LIMIT $4"#,
            library.0,seed,account,i64::from(limit.min(32))
        ).fetch_all(&mut *tx).await?;
        if rows.is_empty() {
            return Err(missing());
        }
        let entries = rows
            .into_iter()
            .map(|r| Summary {
                target: ItemRef {
                    library,
                    item: ItemId(r.id),
                },
                kind: ItemKind::Recording.code().into(),
                title: r.title,
                revision: r.revision,
                available: true,
                byline: None,
                gap_from: None,
                cover_revision: r.cover,
            })
            .collect();
        let mut page = Page {
            library,
            revision,
            entries,
            terms: Vec::new(),
            next: None,
        };
        Self::describe_music_on(tx, &mut page.entries).await?;
        while serde_json::to_vec(&page)?.len() > MAX_PAGE_BYTES - 1024 {
            page.entries.pop().ok_or_else(invalid)?;
        }
        Ok(page)
    }
}

impl PostgresCatalogRepository {
    pub async fn music_list_available(
        &self,
        corpus: &AuthorizedCorpus,
        library: LibraryId,
        id: Uuid,
        revision: i64,
    ) -> Result<bool> {
        let mut tx = self.authorized(corpus, library).await?;
        let found=sqlx::query_scalar!(r#"SELECT EXISTS(
            SELECT FROM ferrex.readable_playlists($1,$2) p WHERE p.id=$3 AND p.revision=$4 AND ((p.source_key IS NOT NULL AND p.owner_id IS NULL)
                    OR (p.visibility='public' AND p.music_assistant AND p.owner_id IS NOT NULL
                        AND ferrex.content_account_can_read_library(p.owner_id,$2)))
            UNION ALL
            SELECT FROM ferrex.public_audio_collections($1,$2) c WHERE c.id=$3 AND c.revision=$4
        ) AS "found!""#,corpus.account_id(),library.0,id,revision).fetch_one(&mut *tx).await?;
        tx.commit().await?;
        Ok(found)
    }
}
