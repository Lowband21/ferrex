//! A device group can adopt an acknowledged personal queue without
//! creating a saved playlist, publishing a rule or disclosing a lease.
use super::*;

impl Published {
    pub(super) async fn personal_start(
        &self,
        tx: &mut PgConnection,
        q: PersonalOrder,
    ) -> Result<(Turn, Uuid, Uuid, usize)> {
        let row=sqlx::query!(
            r#"SELECT l.edition_id,l.rendition_id,l.manifest_revision,
                      coalesce(l.continued_session,l.id) AS "session!",
                      greatest(l.played_before_ms,coalesce(h.played_ms,0)) AS "earned!",
                      q.cursor_index,q.items,q.active_item
                 FROM ferrex.catalog_play_queues q
                 JOIN ferrex.catalog_leases l ON l.id=q.lease_id AND l.account_id=q.account_id
                    AND l.library_id=q.library_id AND l.item_id=q.active_item AND l.manifest_revision=q.manifest_revision
                    AND l.playlist_station IS NOT DISTINCT FROM q.playlist_station
                    AND l.playlist_listens=q.playlist_listens AND l.playlist_occurrence IS NULL
                 LEFT JOIN ferrex.catalog_history h ON h.account_id=q.account_id AND h.session_id=coalesce(l.continued_session,l.id)
                WHERE q.queue_key=$1 AND q.listening_station=$2 AND q.account_id=$3
                  AND NOT q.synchronized AND NOT q.finished AND l.expires_at>clock_timestamp()
                  AND l.policy_revision=$4 AND l.corpus_revision=$5
                FOR SHARE OF q,l"#,
            q.key,self.station,self.owner,q.policy,q.corpus
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        let turn = self
            .exact(
                tx,
                row.cursor_index as usize,
                row.active_item,
                row.edition_id,
                row.rendition_id,
            )
            .await?;
        if turn.manifest.revision != row.manifest_revision {
            return Err(conflict());
        }
        let entries: Vec<Uuid> =
            row.items.iter().map(|_| Uuid::new_v4()).collect();
        let occurrence = Uuid::new_v4();
        // A failed admission must leave the solo queue usable. Only
        // binding the first playback lease takes over its saved place.
        sqlx::query!("DELETE FROM ferrex.catalog_playlist_runs
            WHERE queue_key=$1 AND touched_at<transaction_timestamp()-interval '1 minute'",q.key)
            .execute(&mut *tx).await?;
        sqlx::query!("INSERT INTO ferrex.catalog_playlist_runs(station,starter,shared,record_listens,
            entries,tracks,slot,occurrence,media,queue_key,prior_session,prior_ms,launch_edition,launch_rendition)
            VALUES ($1,$2,false,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)",
            self.station,self.owner,self.listens,&entries,&row.items,row.cursor_index+1,occurrence,
            turn.file,q.key,row.session,row.earned,row.edition_id,row.rendition_id)
            .execute(&mut *tx).await?;
        Ok((
            turn,
            entries[row.cursor_index as usize],
            occurrence,
            row.items.len(),
        ))
    }

    pub(super) async fn exact(
        &self,
        tx: &mut PgConnection,
        index: usize,
        item: Uuid,
        edition: Uuid,
        rendition: Uuid,
    ) -> Result<Turn> {
        let target = ItemRef {
            library: self.library,
            item: ItemId(item),
        };
        let (manifest, delivery) = PostgresCatalogRepository::manifest_on(
            tx,
            target,
            EditionId(edition),
            RenditionId(rendition),
        )
        .await?;
        if delivery != Delivery::CatalogResource
            || manifest.kind != ItemKind::Recording
        {
            return Err(missing());
        }
        let file = playlist_file(&manifest).ok_or_else(missing)?;
        let title = sqlx::query_scalar!(
            r#"SELECT title AS "title!" FROM ferrex.catalog_entries
             WHERE library_id=$1 AND id=$2 AND available"#,
            self.library.0,
            item
        )
        .fetch_optional(tx)
        .await?
        .ok_or_else(missing)?;
        Ok(Turn {
            index,
            manifest,
            file,
            title,
        })
    }
}
