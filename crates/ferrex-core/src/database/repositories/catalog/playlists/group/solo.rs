use super::*;

impl PostgresCatalogRepository {
    pub(in crate::database::repositories::catalog) async fn bind_personal(
        tx: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        source: PersonalPlaylist,
        manifest: &Manifest,
        lease: &Lease,
    ) -> Result<()> {
        if manifest.kind != ItemKind::Recording || source.station.is_nil() {
            return Err(missing());
        }
        sharing::lock_publication(tx, source.station, manifest.target.library)
            .await?;
        // A personal queue can include edits and linked videos. The ordinary
        // open already proved this exact item is playable by this viewer.
        let written=sqlx::query!(
            "UPDATE ferrex.catalog_leases s SET playlist_station=p.station,playlist_listens=p.record_listens
               FROM ferrex.readable_playlists($1,$2) p
              WHERE s.id=$3 AND p.station=$4 AND p.record_listens=$5 AND p.owner_id IS NOT NULL
                AND s.account_id=$1 AND s.library_id=$2 AND s.playlist_occurrence IS NULL",
            corpus.account_id(),manifest.target.library.0,lease.id,source.station,source.record_listens
        ).execute(tx).await?;
        if written.rows_affected() != 1 {
            return Err(missing());
        }
        Ok(())
    }

    pub(super) async fn personal_sample(
        tx: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        command: &SavePosition,
        evidence: &PlaybackEvidence,
        manifest: &Manifest,
    ) -> Result<bool> {
        let account = corpus.account_id();
        let context=sqlx::query!(
            "SELECT playlist_station,playlist_occurrence,progress_revision FROM ferrex.catalog_leases WHERE id=$1 AND account_id=$2",
            evidence.lease,account
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        if context.playlist_occurrence.is_some() {
            return Err(missing());
        }
        let Some(station) = context.playlist_station else {
            if context.progress_revision.is_some() {
                Self::solo_checkpoint(tx, corpus, command, evidence, manifest)
                    .await?;
                return Ok(true);
            }
            // The short-lived grant predates per-playback receipts.
            return Ok(false);
        };
        let b = &command.bookmark;
        let Locator::Time { offset_ms, .. } = b.location else {
            return Err(invalid());
        };
        if evidence.finished && offset_ms != 0 {
            return Err(invalid());
        }
        let position = i64::try_from(offset_ms).map_err(|_| invalid())?;
        let listen=sqlx::query_scalar!(
            "UPDATE ferrex.catalog_leases s SET playlist_revision=playlist_revision+1
               FROM ferrex.readable_playlists($2,$3) p
              WHERE s.id=$1 AND s.account_id=$2 AND s.library_id=$3 AND s.item_id=$4
                AND s.edition_id=$5 AND s.rendition_id=$6 AND s.manifest_revision=$7
                AND s.playlist_station=$8 AND s.playlist_occurrence IS NULL
                AND s.policy_revision=$9 AND s.corpus_revision=$10 AND s.playlist_revision=$11
                AND s.expires_at>clock_timestamp() AND p.station=s.playlist_station
                AND p.record_listens=s.playlist_listens
              RETURNING s.playlist_listens",
            evidence.lease,account,b.target.library.0,b.target.item.0,b.edition.0,command.rendition.0,
            b.manifest_revision,station,corpus.policy_revision(),corpus.corpus_revision(),command.expected_revision
        ).fetch_optional(&mut *tx).await?.ok_or_else(conflict)?;
        if listen {
            Self::history_on(tx, corpus, command, evidence, manifest).await?;
        } else {
            sqlx::query!(
                "UPDATE ferrex.catalog_play_queues SET position_ms=$5,finished=$6,updated_at=clock_timestamp()
                 WHERE account_id=$1 AND library_id=$2 AND active_item=$3 AND lease_id=$4 AND playlist_station=$7",
                account,b.target.library.0,b.target.item.0,evidence.lease,position,evidence.finished,station
            ).execute(tx).await?;
        }
        Ok(true)
    }
}
