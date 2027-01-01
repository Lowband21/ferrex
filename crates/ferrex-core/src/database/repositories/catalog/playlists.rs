//! Stored playlist order is independent of the volatile output queue.
//! Read the current library grant and account on every edit and continuation.
use super::*;
use uuid::Uuid;

mod collection_order;
pub(super) mod group;
mod sharing;
use sharing::access;

impl PostgresCatalogRepository {
    /// Project the authorized station in the same snapshot as the order.
    /// Never infer listening policy from the collection presentation.
    pub(crate) async fn playlist_access_on(
        tx: &mut PgConnection,
        library: LibraryId,
        family: LibraryFamily,
        account: Uuid,
        id: Uuid,
        revision: i64,
    ) -> Result<Option<PlaylistAccess>> {
        let row = sqlx::query!(
            r#"SELECT owner_id, revision AS "revision!", name AS "name!", rule,visibility AS "visibility!",shared_progress AS "shared_progress!",record_listens AS "record_listens!", station AS "station!"
                       FROM ferrex.readable_playlists($3,$1)
                      WHERE id=$2 AND ($4 OR (visibility='private' AND record_listens))"#, library.0, id, account, true
        ).fetch_optional(tx).await?.ok_or_else(missing)?;
        if row.revision != revision {
            return Err(conflict());
        }
        access(
            family,
            account,
            row.owner_id,
            &row.visibility,
            row.shared_progress,
            row.record_listens,
            row.rule.is_some(),
            row.station,
        )
    }

    pub async fn playlists(
        &self,
        corpus: &AuthorizedCorpus,
        library: LibraryId,
        action: &PlaylistAction,
    ) -> Result<PlaylistPage> {
        self.playlist_update(corpus, library, action, true)
            .await
            .map(|(page, _)| page)
    }

    /// A removed station is reported only to the authenticated actor so the
    /// live hub can release its screens immediately after commit.
    pub async fn playlist_update(
        &self,
        corpus: &AuthorizedCorpus,
        library: LibraryId,
        action: &PlaylistAction,
        listening: bool,
    ) -> Result<(PlaylistPage, Vec<Uuid>)> {
        let mut retired = vec![];
        if !action.valid() {
            return Err(invalid());
        }
        let deleting = matches!(action, PlaylistAction::Delete { .. });
        let mut tx = if deleting {
            self.publishing(corpus, library).await?
        } else {
            self.authorized(corpus, library).await?
        };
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
                    r#"SELECT id AS "id!", revision AS "revision!", name AS "name!", rule, source_key, owner_id,visibility AS "visibility!",shared_progress AS "shared_progress!",record_listens AS "record_listens!", station AS "station!"
                       FROM ferrex.readable_playlists($2,$1)
                      WHERE ($3::uuid IS NULL OR id>$3)
                         AND ($5 OR (visibility='private' AND record_listens))
                       ORDER BY id LIMIT $4"#,
                    library.0, account, *after, i64::from(PAGE_LIMIT)+1,listening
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
                        access: access(
                            family,
                            account,
                            row.owner_id,
                            &row.visibility,
                            row.shared_progress,
                            row.record_listens,
                            row.rule.is_some(),
                            row.station,
                        )?,
                        rule: row
                            .rule
                            .filter(|_| row.owner_id == Some(account))
                            .map(serde_json::from_value)
                            .transpose()?,
                    });
                }
            }
            PlaylistAction::Create { name, items, rule } => {
                let json =
                    rule.as_ref().map(serde_json::to_value).transpose()?;
                let created=sqlx::query!(
                    "INSERT INTO ferrex.catalog_playlists(library_id,owner_id,name,rule)
                     VALUES ($1,$2,$3,$4) RETURNING id,station",
                    library.0, account, name.trim(), json
                ).fetch_one(&mut *tx).await?;
                let id = created.id;
                append(&mut tx, library.0, id, items).await?;
                page.lists.push(Playlist {
                    key: PlaylistKey { id, revision: 1 },
                    name: name.trim().to_owned(),
                    rule: rule.clone(),
                    imported: false,
                    access: access(
                        family,
                        account,
                        Some(account),
                        "private",
                        false,
                        true,
                        rule.is_some(),
                        created.station,
                    )?,
                });
            }
            _ => {
                let key = action.key().ok_or_else(invalid)?;
                let row = sqlx::query!(
                    r#"SELECT owner_id, revision AS "revision!", name AS "name!", rule,visibility AS "visibility!",shared_progress AS "shared_progress!",record_listens AS "record_listens!", station AS "station!"
                       FROM ferrex.readable_playlists($3,$1)
                      WHERE id=$2 AND ($4 OR (visibility='private' AND record_listens))"#, library.0, key.id, account,listening
                ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
                if row.owner_id != Some(account) && !action.read_only() {
                    return Err(missing());
                }
                if row.revision != key.revision {
                    return Err(conflict());
                }
                let mut list = Playlist {
                    key: key.clone(),
                    name: row.name,
                    imported: row.owner_id.is_none(),
                    access: access(
                        family,
                        account,
                        row.owner_id,
                        &row.visibility,
                        row.shared_progress,
                        row.record_listens,
                        row.rule.is_some(),
                        row.station,
                    )?,
                    rule: row.rule.map(serde_json::from_value).transpose()?,
                };
                if let PlaylistAction::Read { cursor, .. } = action {
                    load(
                        &mut tx,
                        row.owner_id.unwrap_or(account),
                        revision,
                        &list,
                        cursor.as_ref(),
                        &mut page,
                    )
                    .await?;
                    // The order can be shared, never the search, private
                    // rating threshold, or the owner's account identifier.
                    if row.owner_id != Some(account) {
                        list.rule = None;
                    }
                    page.lists.push(list);
                } else if let PlaylistAction::ReviseRule {
                    name, rule, ..
                } = action
                {
                    if list.rule.is_none() {
                        return Err(invalid());
                    }
                    // A live room has its own frozen tracks. Change only the
                    // next evaluation, preserving access, station and history.
                    let json = serde_json::to_value(rule)?;
                    list.name = name.trim().to_owned();
                    list.key.revision = sqlx::query_scalar!(
                        "UPDATE ferrex.catalog_playlists SET name=$5,rule=$6,revision=revision+1,changed_at=clock_timestamp()
                          WHERE library_id=$1 AND id=$2 AND revision=$3 AND owner_id=$4 AND rule IS NOT NULL
                          RETURNING revision",
                        library.0, key.id, key.revision, account, list.name, json
                    ).fetch_optional(&mut *tx).await?.ok_or_else(conflict)?;
                    list.rule = Some(rule.clone());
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
                    if family == LibraryFamily::Music {
                        retired =
                            sharing::retire(&mut tx, row.station, &[]).await?;
                        retired.push(row.station);
                    }
                    Self::ensure_current(
                        &mut tx,
                        corpus,
                        library,
                        self.features,
                    )
                    .await?;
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
        Ok((page, retired))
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
             SELECT m.item,m.item,m.priority,m.label
               FROM ferrex.playlist_rule_matches($1,$3,$4,$5,$6,$7,$8,$11) m
              WHERE $4::text IS NOT NULL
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
