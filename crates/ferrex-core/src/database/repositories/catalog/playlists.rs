//! Stored playlist order is independent of the volatile output queue.
//! Read the current library grant and account on every edit and continuation.
use super::*;
use uuid::Uuid;

impl PostgresCatalogRepository {
    pub async fn playlists(
        &self,
        corpus: &AuthorizedCorpus,
        library: LibraryId,
        action: &PlaylistAction,
    ) -> Result<PlaylistPage> {
        if !action.valid() {
            return Err(invalid());
        }
        let mut tx = self.authorized(corpus, library).await?;
        let (revision, family) = Self::snapshot_on(&mut tx, library).await?;
        if !matches!(family, LibraryFamily::Music | LibraryFamily::MixedVideo) {
            return Err(missing());
        }
        let account = corpus.account_id();
        let mut page = PlaylistPage {
            library,
            lists: vec![],
            entries: vec![],
            next: None,
        };
        match action {
            PlaylistAction::Index { after } => {
                let rows = sqlx::query!(
                    "SELECT id, revision, name, rule, source_key FROM ferrex.catalog_playlists
                      WHERE library_id=$1 AND (owner_id=$2 OR owner_id IS NULL)
                        AND ($3::uuid IS NULL OR id>$3) ORDER BY id LIMIT $4",
                    library.0, account, *after, i64::from(PAGE_LIMIT)+1
                ).fetch_all(&mut *tx).await?;
                for row in rows {
                    if page.lists.len() == usize::from(PAGE_LIMIT) {
                        page.next = Some(PlaylistCursor {
                            after: page
                                .lists
                                .last()
                                .ok_or_else(invalid)?
                                .key
                                .id,
                            revision,
                            viewer: 0,
                        });
                        break;
                    }
                    page.lists.push(Playlist {
                        key: PlaylistKey {
                            id: row.id,
                            revision: row.revision,
                        },
                        name: row.name,
                        imported: row.source_key.is_some(),
                        rule: row
                            .rule
                            .map(serde_json::from_value)
                            .transpose()?,
                    });
                }
            }
            PlaylistAction::Create { name, items, rule } => {
                let json =
                    rule.as_ref().map(serde_json::to_value).transpose()?;
                let id = sqlx::query_scalar!(
                    "INSERT INTO ferrex.catalog_playlists(library_id,owner_id,name,rule)
                     VALUES ($1,$2,$3,$4) RETURNING id",
                    library.0, account, name.trim(), json
                ).fetch_one(&mut *tx).await?;
                append(&mut tx, library.0, id, items).await?;
                page.lists.push(Playlist {
                    key: PlaylistKey { id, revision: 1 },
                    name: name.trim().to_owned(),
                    rule: rule.clone(),
                    imported: false,
                });
            }
            _ => {
                let key = action.key().ok_or_else(invalid)?;
                let row = sqlx::query!(
                    "SELECT owner_id, revision, name, rule FROM ferrex.catalog_playlists
                      WHERE library_id=$1 AND id=$2 AND (owner_id=$3 OR owner_id IS NULL)",
                    library.0, key.id, account
                ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
                if row.owner_id.is_none() && !action.read_only() {
                    return Err(missing());
                }
                if row.revision != key.revision {
                    return Err(conflict());
                }
                let mut list = Playlist {
                    key: key.clone(),
                    name: row.name,
                    imported: row.owner_id.is_none(),
                    rule: row.rule.map(serde_json::from_value).transpose()?,
                };
                if let PlaylistAction::Read { cursor, .. } = action {
                    load(
                        &mut tx,
                        account,
                        revision,
                        &list,
                        cursor.as_ref(),
                        &mut page,
                    )
                    .await?;
                    page.lists.push(list);
                } else if matches!(action, PlaylistAction::Delete { .. }) {
                    let removed = sqlx::query!(
                        "DELETE FROM ferrex.catalog_playlists
                          WHERE library_id=$1 AND id=$2 AND revision=$3 AND owner_id=$4",
                        library.0, key.id, key.revision, account
                    ).execute(&mut *tx).await?;
                    if removed.rows_affected() != 1 {
                        return Err(conflict());
                    }
                } else {
                    if let PlaylistAction::Rename { name, .. } = action {
                        list.name = name.trim().to_owned();
                    } else if list.rule.is_some() {
                        return Err(invalid());
                    }
                    list.key.revision = sqlx::query_scalar!(
                        "UPDATE ferrex.catalog_playlists SET name=$5, revision=revision+1,changed_at=clock_timestamp()
                          WHERE library_id=$1 AND id=$2 AND revision=$3 AND owner_id=$4
                          RETURNING revision",
                        library.0, key.id, key.revision, account, list.name
                    ).fetch_optional(&mut *tx).await?.ok_or_else(conflict)?;
                    match action {
                        PlaylistAction::Append { items, .. } => {
                            append(&mut tx, library.0, key.id, items).await?
                        }
                        PlaylistAction::Remove { entry, .. } => {
                            let deleted = sqlx::query!(
                                "DELETE FROM ferrex.catalog_playlist_entries
                                  WHERE library_id=$1 AND playlist_id=$2 AND id=$3",
                                library.0, key.id, *entry
                            ).execute(&mut *tx).await?;
                            if deleted.rows_affected() != 1 {
                                return Err(missing());
                            }
                        }
                        PlaylistAction::Move { entry, before, .. } => {
                            reorder(&mut tx, library.0, key.id, *entry, *before)
                                .await?
                        }
                        PlaylistAction::Rename { .. } => {}
                        _ => return Err(invalid()),
                    }
                    page.lists.push(list);
                }
            }
        }
        if family == LibraryFamily::MixedVideo {
            Self::hide_titles_on(
                &mut tx,
                account,
                page.entries.iter_mut().map(|r| &mut r.title),
            )
            .await?;
        } else {
            Self::describe_music_on(
                &mut tx,
                page.entries.iter_mut().map(|r| &mut r.title),
            )
            .await?;
        }
        tx.commit().await?;
        Ok(page)
    }
}

/// Join each supplied occurrence independently. A foreign or unknown ID fails
/// the transaction even when every other row is valid.
async fn append(
    tx: &mut PgConnection,
    library: Uuid,
    list: Uuid,
    items: &[ItemId],
) -> Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    let ids = items.iter().map(|item| item.0).collect::<Vec<_>>();
    let added = sqlx::query!(
        "WITH current AS (
           SELECT count(*) AS n, coalesce(max(position)::bigint,-1) AS last
             FROM ferrex.catalog_playlist_entries WHERE library_id=$1 AND playlist_id=$2
         )
         INSERT INTO ferrex.catalog_playlist_entries(library_id,playlist_id,item_id,position)
           SELECT $1,$2,i.id,(c.last + input.ord)::integer
             FROM unnest($3::uuid[]) WITH ORDINALITY AS input(id,ord)
             JOIN ferrex.catalog_items i ON i.library_id=$1 AND i.id=input.id
             CROSS JOIN current c
            WHERE i.kind IN ('music.recording','film.movie','tv.episode')
              AND c.n + cardinality($3) <= $4",
        library, list, &ids, PLAYLIST_LIMIT as i64
    ).execute(tx).await?;
    if added.rows_affected() != ids.len() as u64 {
        return Err(invalid());
    }
    Ok(())
}

async fn reorder(
    tx: &mut PgConnection,
    library: Uuid,
    list: Uuid,
    entry: Uuid,
    before: Option<Uuid>,
) -> Result<()> {
    let mut order = sqlx::query_scalar!(
        "SELECT id FROM ferrex.catalog_playlist_entries
          WHERE library_id=$1 AND playlist_id=$2 ORDER BY position",
        library,
        list
    )
    .fetch_all(&mut *tx)
    .await?;
    let index = order.iter().position(|v| *v == entry).ok_or_else(missing)?;
    order.remove(index);
    let insert = match before {
        Some(id) => order.iter().position(|v| *v == id).ok_or_else(missing)?,
        None => order.len(),
    };
    order.insert(insert, entry);
    sqlx::query!(
        "UPDATE ferrex.catalog_playlist_entries e SET position=(s.ord-1)::integer
           FROM unnest($3::uuid[]) WITH ORDINALITY AS s(id,ord)
          WHERE e.library_id=$1 AND e.playlist_id=$2 AND e.id=s.id
            AND e.position<>s.ord-1",
        library, list, &order
    ).execute(tx).await?;
    Ok(())
}

async fn load(
    tx: &mut PgConnection,
    account: Uuid,
    revision: i64,
    list: &Playlist,
    cursor: Option<&PlaylistCursor>,
    page: &mut PlaylistPage,
) -> Result<()> {
    let library = page.library;
    let viewer = if list.rule.is_some() {
        sqlx::query_scalar!(
            "SELECT revision FROM ferrex.catalog_viewer_heads WHERE account_id=$1 AND library_id=$2",
            account, library.0
        ).fetch_optional(&mut *tx).await?.unwrap_or(0)
    } else {
        0
    };
    if cursor.is_some_and(|c| c.revision != revision || c.viewer != viewer) {
        return Err(conflict());
    }
    let after = cursor.map(|v| v.after);
    let rule = list.rule.as_ref();
    let view = rule.map(|r| r.filter.view.as_str());
    let query = rule.map_or("", |r| r.filter.query.as_str());
    let topic = rule
        .is_some_and(|r| r.filter.is_topic(true) || r.filter.is_topic(false));
    sqlx::query!("SET LOCAL plan_cache_mode = force_custom_plan")
        .execute(&mut *tx)
        .await?;
    let rows = sqlx::query!(
        r#"WITH choices AS NOT MATERIALIZED (
             SELECT p.id AS entry, p.item_id, p.position::bigint AS priority, '' AS name
               FROM ferrex.catalog_playlist_entries p
              WHERE $4::text IS NULL AND p.library_id=$1 AND p.playlist_id=$2
             UNION ALL
             SELECT i.id, i.id,
                    CASE WHEN $4 IN ('recent','resume') THEN -(extract(epoch FROM v.last_play)*1000000)::bigint
                         WHEN $4='top' THEN -v.plays WHEN $4='rated' THEN -v.rating::bigint ELSE 0 END,
                    lower(i.title)
               FROM ferrex.catalog_items i
               LEFT JOIN ferrex.catalog_media_notes n ON n.library_id=i.library_id AND n.item_id=i.id
               LEFT JOIN ferrex.catalog_viewers v ON v.account_id=$3 AND v.library_id=i.library_id AND v.item_id=i.id
              WHERE $4 IS NOT NULL AND i.library_id=$1 AND i.kind IN ('music.recording','film.movie','tv.episode')
                AND coalesce(v.rating,0)>=$6::smallint AND (NOT $7 OR v.favorite)
                AND (NOT $8 OR coalesce(v.plays,0)=0)
                AND NOT EXISTS (SELECT FROM ferrex.catalog_inactive_ranges s
                                 WHERE s.library_id=i.library_id AND s.item_id=i.id)
                AND CASE WHEN $11::boolean THEN i.id IN (
                    SELECT item_id FROM ferrex.catalog_playlist_topic($1,$4,$5::text))
                    ELSE $5='' OR i.id IN
                    (SELECT item_id FROM ferrex.catalog_local_matches(ARRAY[$1]::uuid[],$5)) END
                AND CASE $4
                  WHEN 'songs' THEN i.kind='music.recording' AND coalesce(n.notes#>>'{music,video}','false')='false'
                  WHEN 'videos' THEN i.kind='music.recording' AND n.notes#>>'{music,video}'='true'
                  WHEN 'episodes' THEN i.kind='tv.episode'
                  WHEN 'films' THEN i.kind='film.movie'
                  WHEN 'top' THEN v.plays>0
                  WHEN 'rated' THEN v.rating>0
                  WHEN 'favorites' THEN v.favorite
                  WHEN 'unplayed' THEN coalesce(v.plays,0)=0
                  WHEN 'recent' THEN v.last_play IS NOT NULL
                  WHEN 'resume' THEN v.last_play IS NOT NULL AND NOT v.finished AND v.position_ms>0
                  ELSE $11 OR $4='all' END
           ), selection AS (
             SELECT c.* FROM choices c WHERE $9::uuid IS NULL OR
               (c.priority,c.name,c.entry) > (SELECT priority,name,entry FROM choices WHERE entry=$9)
              ORDER BY c.priority,c.name,c.entry LIMIT $10
           )
           SELECT s.entry AS "entry!", e.id AS "id!", e.kind AS "kind!", e.title AS "title!",
                  e.revision AS "revision!", e.available AS "available!", a.revision AS "cover_revision?"
             FROM selection s
             JOIN ferrex.catalog_entries e ON e.library_id=$1 AND e.id=s.item_id
             LEFT JOIN ferrex.catalog_artwork a ON a.library_id=e.library_id AND a.item_id=e.id AND a.slot='cover'
            ORDER BY s.priority,s.name,s.entry"#,
        library.0, list.key.id, account, view, query, rule.map_or(0, |r| i16::from(r.minimum_rating)),
        rule.is_some_and(|r| r.favorites_only), rule.is_some_and(|r| r.unplayed_only),
        after, i64::from(PAGE_LIMIT)+1,topic
    ).fetch_all(tx).await?;
    if rows.is_empty() && after.is_some() {
        return Err(conflict());
    }
    for row in rows {
        if page.entries.len() == usize::from(PAGE_LIMIT) {
            page.next = Some(PlaylistCursor {
                after: page.entries.last().ok_or_else(invalid)?.id,
                revision,
                viewer,
            });
            break;
        }
        page.entries.push(PlaylistEntry {
            id: row.entry,
            title: Summary {
                target: ItemRef {
                    library,
                    item: ItemId(row.id),
                },
                kind: row.kind,
                title: row.title,
                revision: row.revision,
                available: row.available,
                byline: None,
                gap_from: None,
                cover_revision: row.cover_revision,
            },
        });
    }
    Ok(())
}
