use super::*;

impl PostgresCatalogRepository {
    /// What this login listens with already. A server that restarted does not
    /// know it, and has to count the track for the same group.
    pub async fn playlist_lease(
        &self,
        account: Uuid,
        login: Uuid,
        station: Uuid,
        occurrence: Uuid,
    ) -> Result<Option<Uuid>> {
        Ok(sqlx::query_scalar!(
            "SELECT id FROM ferrex.catalog_leases
              WHERE account_id=$1 AND playlist_login=$2 AND playlist_station=$3
                AND playlist_occurrence=$4 AND expires_at>clock_timestamp()
              ORDER BY expires_at DESC LIMIT 1",
            account,
            login,
            station,
            occurrence
        )
        .fetch_optional(&self.pool)
        .await?)
    }

    pub(in crate::database::repositories::catalog) async fn bind_playlist(
        tx: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        group: &PlaylistOpen,
        seat: PlaylistSeat,
        manifest: &Manifest,
        lease: &mut Lease,
    ) -> Result<()> {
        let target = manifest.target;
        let login = seat.login;
        if let Some(order) = seat.order {
            if playlist_file(manifest).or_else(|| {
                VideoSelection::from_manifest(manifest).map(|v| v.file)
            }) != Some(order.file)
            {
                return Err(conflict());
            }
            let session = order.prior_session.unwrap_or(seat.occurrence);
            let written=sqlx::query!(
                "UPDATE ferrex.catalog_leases s SET group_order=true,
                    playlist_station=$3,playlist_occurrence=$4,playlist_login=$5,
                    playlist_listens=$6,continued_session=$7,
                    played_before_ms=coalesce((SELECT played_ms FROM ferrex.catalog_history
                        WHERE account_id=$1 AND session_id=$7),0)
                  WHERE s.account_id=$1 AND s.id=$2 AND s.playlist_station IS NULL",
                corpus.account_id(),lease.id,seat.station,seat.occurrence,login,order.record_history,session
            ).execute(tx).await?;
            if written.rows_affected() != 1 {
                return Err(missing());
            }
            lease.linked_listening = false;
            return Ok(());
        }
        if playlist_file(manifest) != Some(group.file) {
            return Err(conflict());
        }
        sharing::lock_publication(tx, group.station, target.library).await?;
        // Snapshot this account's earned time as the renderer opens.
        // Samples are cumulative per lease. Taking their maximum in
        // history_on avoids adding overlapping devices, while a later
        // Move or reconnect can finish qualifying the same listen.
        let changed=sqlx::query!(
            "UPDATE ferrex.catalog_leases s
                SET playlist_station=p.station,playlist_occurrence=r.occurrence,playlist_login=$8,
                    playlist_listens=p.record_listens,continued_session=coalesce(r.prior_session,r.occurrence),
                    played_before_ms=greatest(r.prior_ms,coalesce(h.played_ms,0))
               FROM ferrex.listening_sources($1,$2) p
               JOIN ferrex.catalog_playlist_runs r ON r.station=p.station
                  AND r.shared=p.shared_progress AND r.record_listens=p.record_listens
               LEFT JOIN ferrex.catalog_history h ON h.account_id=$1
                  AND h.session_id=coalesce(r.prior_session,r.occurrence)
              WHERE s.id=$3 AND p.station=$4 AND p.owner_id IS NOT NULL AND r.occurrence=$5
                AND r.media=$6 AND r.current_item=$7 AND s.account_id=$1 RETURNING r.queue_key",
            corpus.account_id(),target.library.0,lease.id,group.station,group.occurrence,group.file,target.item.0,login
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        if let Some(queue) = changed.queue_key {
            // A live queue belongs to its current occurrence, not to one
            // member's lease. Only the appointed renderer writes its clock.
            let accepted=sqlx::query!(
                "UPDATE ferrex.catalog_play_queues q
                    SET synchronized=true,lease_id=r.occurrence,
                        sequence=q.sequence+CASE WHEN q.synchronized THEN 0 ELSE 1 END,
                        updated_at=clock_timestamp()
                   FROM ferrex.catalog_playlist_runs r
                  WHERE q.queue_key=$1 AND q.account_id=$2 AND q.library_id=$3
                    AND q.listening_station=$4 AND r.station=q.listening_station AND r.queue_key=q.queue_key
                    AND r.occurrence=$5 AND q.cursor_index=r.slot-1 AND q.active_item=r.current_item
                    AND NOT q.finished AND (NOT q.synchronized OR q.lease_id=r.occurrence)",
                queue,corpus.account_id(),target.library.0,group.station,group.occurrence
            ).execute(&mut *tx).await?;
            if accepted.rows_affected() != 1 {
                return Err(conflict());
            }
        }
        // The group owns this clock. An individual screen cannot detach the
        // lease with a queue move or an independent switch to a video cut.
        lease.linked_listening = false;
        Ok(())
    }

    /// Keep the receipt sequence local to this renderer. Two screens on one
    /// account may have different sample counts and must never race on the
    /// user's private bookmark. They can earn one listen between them.
    pub(in crate::database::repositories::catalog) async fn playlist_sample(
        tx: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        command: &SavePosition,
        evidence: &PlaybackEvidence,
        manifest: &Manifest,
        seat: Option<PlaylistSeat>,
    ) -> Result<bool> {
        let account = corpus.account_id();
        let Some(seat) = seat else {
            // No renderer can fall back to a personal write after leaving.
            return Self::personal_sample(
                tx, corpus, command, evidence, manifest,
            )
            .await;
        };
        let b = &command.bookmark;
        let Locator::Time { offset_ms, .. } = b.location else {
            return Err(invalid());
        };
        if evidence.finished && offset_ms != 0 {
            return Err(invalid());
        }
        let ms = i64::try_from(offset_ms).map_err(|_| invalid())?;
        if let Some(order) = seat.order {
            if order.target != b.target || order.rendition != command.rendition
            {
                return Err(conflict());
            }
            let updated=sqlx::query!(
                "UPDATE ferrex.catalog_leases s SET playlist_revision=playlist_revision+1
                  WHERE s.id=$1 AND s.account_id=$2 AND s.library_id=$3 AND s.item_id=$4
                    AND s.edition_id=$5 AND s.rendition_id=$6 AND s.manifest_revision=$7
                    AND s.playlist_station=$8 AND s.playlist_occurrence=$9 AND s.group_order
                    AND s.policy_revision=$10 AND s.corpus_revision=$11 AND s.playlist_revision=$12
                    AND s.playlist_login=$13 AND s.playlist_listens=$14 AND s.expires_at>clock_timestamp()",
                evidence.lease,account,b.target.library.0,b.target.item.0,b.edition.0,command.rendition.0,
                b.manifest_revision,seat.station,seat.occurrence,corpus.policy_revision(),corpus.corpus_revision(),
                command.expected_revision,seat.login,order.record_history
            ).execute(&mut *tx).await?;
            if updated.rows_affected() != 1 {
                return Err(conflict());
            }
            if order.record_history {
                Self::history_on(tx, corpus, command, evidence, manifest)
                    .await?;
            }
            return Ok(true);
        }
        let bound=sqlx::query!(
            "UPDATE ferrex.catalog_leases s SET playlist_revision=playlist_revision+1
               FROM ferrex.listening_sources($2,$3) p
              WHERE s.id=$1 AND s.account_id=$2 AND s.library_id=$3 AND s.item_id=$4
                AND s.edition_id=$5 AND s.rendition_id=$6 AND s.manifest_revision=$7
                AND s.playlist_station=$8 AND s.playlist_occurrence=$9
                AND s.policy_revision=$10 AND s.corpus_revision=$11 AND s.playlist_revision=$12 AND s.playlist_login=$13
                AND s.expires_at>clock_timestamp() AND p.station=s.playlist_station
                AND p.record_listens=s.playlist_listens AND p.owner_id IS NOT NULL
              RETURNING s.playlist_listens",
            evidence.lease,account,b.target.library.0,b.target.item.0,b.edition.0,command.rendition.0,
            b.manifest_revision,seat.station,seat.occurrence,corpus.policy_revision(),corpus.corpus_revision(),command.expected_revision,seat.login
        ).fetch_optional(&mut *tx).await?.ok_or_else(conflict)?;
        if seat.checkpoint && !evidence.finished {
            sqlx::query!(
                "UPDATE ferrex.catalog_play_queues SET position_ms=$1,updated_at=clock_timestamp()
                  WHERE listening_station=$2 AND account_id=$3 AND library_id=$4 AND synchronized AND lease_id=$5",
                ms,seat.station,account,b.target.library.0,seat.occurrence
            ).execute(&mut *tx).await?;
            sqlx::query!(
                "INSERT INTO ferrex.catalog_playlist_places AS b(station,viewer,entry,media,position_ms,started_at)
                 SELECT station,CASE WHEN shared THEN NULL ELSE starter END,current_entry,media,$3,started_at
                   FROM ferrex.catalog_playlist_runs
                  WHERE station=$1 AND occurrence=$2 AND queue_key IS NULL AND (shared OR starter=$4)
                 ON CONFLICT(station,viewer) DO UPDATE SET entry=excluded.entry,media=excluded.media,
                    position_ms=excluded.position_ms,started_at=excluded.started_at
                  WHERE b.started_at<=excluded.started_at",
                seat.station,seat.occurrence,ms,account
            ).execute(&mut *tx).await?;
        }
        if bound.playlist_listens {
            Self::history_on(tx, corpus, command, evidence, manifest).await?;
        }
        Ok(true)
    }
}
