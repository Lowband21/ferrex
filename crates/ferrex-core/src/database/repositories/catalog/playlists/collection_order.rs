//! Write through the existing playlist authority. A running group holds
//! its own immutable order. Positions in a saved playlist refer to entry
//! IDs, so even identical songs must retain separate rows when moved.
use super::*;

impl PostgresCatalogRepository {
    pub(crate) async fn commit_playlist_order_on(
        tx: &mut PgConnection,
        account: Uuid,
        library: LibraryId,
        id: Uuid,
        revision: u64,
        entries: &[(Uuid, ItemId)],
        added: &[Uuid],
    ) -> Result<()> {
        if entries.len() > PLAYLIST_LIMIT {
            return Err(invalid());
        }
        let revision = i64::try_from(revision).map_err(|_| invalid())?;
        let shelf = library.0;
        let current = sqlx::query_scalar!(
            r#"UPDATE ferrex.catalog_playlists
            SET revision=revision+1,changed_at=clock_timestamp()
            WHERE library_id=$1 AND id=$2 AND owner_id=$3 AND revision=$4
              AND rule IS NULL AND source_key IS NULL AND missing_since IS NULL
              AND ferrex.playlist_collection_matches($3,$1,$2,$4)
            RETURNING revision"#,
            shelf,
            id,
            account,
            revision
        )
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(conflict)?;
        let keys = entries.iter().map(|(key, _)| *key).collect::<Vec<_>>();
        let items = entries.iter().map(|(_, item)| item.0).collect::<Vec<_>>();
        sqlx::query!(r#"DELETE FROM ferrex.catalog_playlist_entries
             WHERE library_id=$1 AND playlist_id=$2 AND NOT (id=ANY($3::uuid[]))"#,
             shelf,id,&keys).execute(&mut *tx).await?;
        sqlx::query!(r#"UPDATE ferrex.catalog_playlist_entries e SET position=(s.ord-1)::integer
            FROM unnest($3::uuid[]) WITH ORDINALITY AS s(id,ord)
            WHERE e.library_id=$1 AND e.playlist_id=$2 AND e.id=s.id
              AND e.position<>s.ord-1"#,shelf,id,&keys).execute(&mut *tx).await?;
        let inserted=sqlx::query!(r#"INSERT INTO ferrex.catalog_playlist_entries(library_id,playlist_id,id,item_id,position)
            SELECT $1,$2,r.entry,r.item,(r.n-1)::integer
              FROM unnest($3::uuid[],$4::uuid[]) WITH ORDINALITY AS r(entry,item,n)
              JOIN ferrex.catalog_items i ON i.library_id=$1 AND i.id=r.item
             WHERE r.entry=ANY($5::uuid[]) AND i.kind IN ('music.recording','film.movie','tv.episode')"#,
              shelf,id,&keys,&items,added).execute(&mut *tx).await?;
        if inserted.rows_affected() != added.len() as u64 {
            return Err(invalid());
        }
        // Reconcile the entire order before publishing the receipt. Do
        // not rely solely on row counts or on the legacy reader's first page.
        let verified=sqlx::query_scalar!(r#"SELECT (
            ferrex.playlist_collection_matches($1,$2,$3,$4)
            AND NOT EXISTS (
                SELECT FROM unnest($5::uuid[],$6::uuid[]) WITH ORDINALITY AS r(entry,item,n)
                FULL JOIN (SELECT id,item_id,position FROM ferrex.playlist_collection_entries
                             WHERE library_id=$2 AND collection_id=$3) p
                       ON p.id=r.entry AND p.item_id=r.item AND p.position=r.n-1
                WHERE p.id IS NULL OR r.entry IS NULL
            )
        ) AS "verified!""#,account,shelf,id,current,&keys,&items).fetch_one(tx).await?;
        if !verified {
            return Err(conflict());
        }
        Ok(())
    }
}
