use super::*;

impl PostgresCatalogRepository {
    /// Read only one slice of a frozen order. Access is checked both by the
    /// party hub (exact room and occurrence) and the caller's library grant.
    pub async fn playlist_order_page(
        &self,
        actor: &AuthorizedCorpus,
        station: Uuid,
        occurrence: Uuid,
        offset: u32,
        limit: u32,
    ) -> Result<(u32, bool, Vec<(Uuid, String)>)> {
        self.require_family(LibraryFamily::Music)?;
        if limit == 0 || limit > 100 {
            return Err(invalid());
        }
        let shelves = actor
            .library_ids()
            .iter()
            .map(|id| id.0)
            .collect::<Vec<_>>();
        let library=LibraryId(sqlx::query_scalar!(
            "SELECT library_id AS \"library_id!\" FROM ferrex.catalog_playlists WHERE station=$1 AND library_id=ANY($2::uuid[]) AND owner_id IS NOT NULL
            UNION ALL SELECT library_id FROM ferrex.catalog_play_queues WHERE listening_station=$1 AND library_id=ANY($2::uuid[]) AND account_id=$3",
            station,&shelves,actor.account_id()
        ).fetch_optional(&self.pool).await?.ok_or_else(missing)?);
        let mut tx = self.authorized(actor, library).await?;
        let state=sqlx::query!(
            r#"SELECT r.slot,r.track_count AS "length!"
                 FROM ferrex.listening_sources($1,$2) p JOIN ferrex.catalog_playlist_runs r ON r.station=p.station
                WHERE p.station=$3 AND r.occurrence=$4
                  AND p.shared_progress=r.shared AND p.record_listens=r.record_listens"#,
            actor.account_id(),library.0,station,occurrence
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        let first = if offset == u32::MAX {
            (state.slot as u32 - 1) / limit * limit
        } else {
            offset
        };
        let last = first.saturating_add(limit).min(state.length as u32);
        if first >= last {
            return Err(invalid());
        }
        let rows=sqlx::query!(
            // The ordinal is assigned before filtering unavailable tracks.
            // It identifies the same repeat in the picker and confirmation.
            r#"SELECT s.entry AS "entry!",
                  concat_ws(' · ', s.ord+$3::integer-1, e.title,
                      coalesce(nullif(n.notes#>>'{music,artists,0}',''),
                               nullif(n.notes#>>'{music,album_artists,0}',''))) AS "title!"
                 FROM ferrex.catalog_playlist_runs r
                 CROSS JOIN LATERAL unnest(coalesce(r.entries[$3:$4],r.tracks[$3:$4]),r.tracks[$3:$4]) WITH ORDINALITY s(entry,item,ord)
                 JOIN ferrex.catalog_entries e ON e.id=s.item AND e.library_id=$1
                LEFT JOIN ferrex.catalog_media_notes n ON n.library_id=e.library_id AND n.item_id=e.id
                 WHERE r.occurrence=$2 AND e.available AND e.kind='music.recording'
                ORDER BY s.ord"#,
            library.0,occurrence,first as i32+1,last as i32
        ).fetch_all(&mut *tx).await?;
        tx.commit().await?;
        Ok((
            first,
            last < state.length as u32,
            rows.into_iter().map(|row| (row.entry, row.title)).collect(),
        ))
    }
}
