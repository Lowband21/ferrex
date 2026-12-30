//! Authorization to keep a local copy is separate from the online lease.
//! A device cannot renew by presenting a stale permit. Re-open the exact
//! edition and obtain current permission again.
use super::*;
use chrono::Utc;

impl PostgresCatalogRepository {
    pub async fn offline_permit(
        &self,
        corpus: &AuthorizedCorpus,
        request: &OfflineRequest,
        days: u8,
        byte_len: u64,
        media_type: &str,
    ) -> Result<OfflinePermit> {
        let r = &request.resource;
        let t = r.target;
        if request.installation.is_nil()
            || !(1..=30).contains(&days)
            || !(1..=64 * 1024 * 1024 * 1024_u64).contains(&byte_len)
            || !matches!(request.audio_kbps, None | Some(128 | 256))
            || !(media_type.starts_with("audio/")
                || media_type.starts_with("video/"))
            || media_type.len() > 128
            || !media_type.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(invalid());
        }
        let mut tx = self.authorized(corpus, t.library).await?;
        let account = corpus.account_id();
        sqlx::query!("DELETE FROM ferrex.catalog_offline_permits
                      WHERE account_id=$1 AND expires_at<now()-interval '30 days'", account)
            .execute(&mut *tx).await?;
        let row = sqlx::query!(
            "INSERT INTO ferrex.catalog_offline_permits(account_id,installation,library_id,
                item_id,edition_id,rendition_id,part_id,manifest_revision,asset_revision,audio_kbps,expires_at)
             SELECT s.account_id,$1,s.library_id,s.item_id,s.edition_id,s.rendition_id,
                p.part_id,p.manifest_revision,p.asset_revision,$2,now()+make_interval(days => $3)
               FROM (SELECT * FROM ferrex.catalog_leases WHERE playlist_station IS NULL) s
               JOIN ferrex.libraries l ON l.id=s.library_id AND l.enabled
                 AND l.library_type IN ('music','mixed_video')
               JOIN ferrex.catalog_manifest_parts p
                 ON p.library_id=s.library_id AND p.item_id=s.item_id
                AND p.edition_id=s.edition_id AND p.rendition_id=s.rendition_id
                AND p.manifest_revision=s.manifest_revision AND p.available AND NOT p.film_file
              WHERE s.id=$4 AND s.account_id=$5 AND s.policy_revision=$6 AND s.corpus_revision=$7
                AND s.library_id=$8 AND s.item_id=$9 AND s.edition_id=$10 AND s.rendition_id=$11
                AND s.manifest_revision=$12 AND p.part_id=$13 AND p.asset_revision=$14
                AND s.expires_at>clock_timestamp()
                AND ($2::smallint IS NULL OR l.library_type='music')
             RETURNING id,issued_at,expires_at",
            request.installation,request.audio_kbps.map(|n|n as i16),i32::from(days),r.lease_id,
            account,corpus.policy_revision(),corpus.corpus_revision(),t.library.0,t.item.0,
            r.edition.0,r.rendition.0,r.manifest_revision,r.part.0,r.asset_revision
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        tx.commit().await?;
        Ok(OfflinePermit {
            id: row.id,
            installation: request.installation,
            target: t,
            issued_ms: row.issued_at.timestamp_millis(),
            expires_ms: row.expires_at.timestamp_millis(),
            byte_len,
            media_type: media_type.into(),
            audio_kbps: request.audio_kbps,
        })
    }

    pub async fn offline_event(
        &self,
        corpus: &AuthorizedCorpus,
        event: &OfflineEvent,
    ) -> Result<OfflineReceipt> {
        let operation_id = event.operation_id;
        let target = event.target;
        let account = corpus.account_id();
        let library = target.library.0;
        let item = target.item.0;
        if operation_id.is_nil()
            || event.installation.is_nil()
            || event.permit.is_nil()
            || !(0..i64::MAX).contains(&event.expected_revision)
            || (event.finished && event.source_ms != 0)
            || event.source_ms > i64::MAX as u64
        {
            return Err(invalid());
        }
        let mut tx = self.authorized(corpus, target.library).await?;
        let raw = serde_json::to_value(event)?;
        if let Some(old) =
            sqlx::query!(
            "SELECT offline_event, offline_revision FROM ferrex.catalog_history
              WHERE account_id=$1 AND session_id=$2",account,operation_id
        )
            .fetch_optional(&mut *tx)
            .await?
        {
            if old.offline_event.as_ref() != Some(&raw) {
                return Err(conflict());
            }
            return Ok(OfflineReceipt {
                operation_id,
                revision: old.offline_revision,
            });
        }
        let grant=sqlx::query!(
            "SELECT g.edition_id,g.rendition_id,g.part_id,g.manifest_revision,g.issued_at,g.expires_at,l.library_type
               FROM ferrex.catalog_offline_permits g
               JOIN ferrex.libraries l ON l.id=g.library_id AND l.enabled
                AND l.library_type IN ('music','mixed_video')
               JOIN ferrex.catalog_manifest_parts p ON p.library_id=g.library_id AND p.item_id=g.item_id
                AND p.edition_id=g.edition_id AND p.rendition_id=g.rendition_id
                AND p.part_id=g.part_id AND p.asset_revision=g.asset_revision
                AND p.manifest_revision=g.manifest_revision AND p.available AND NOT p.film_file
              WHERE g.id=$1 AND g.account_id=$2 AND g.installation=$3 AND g.library_id=$4 AND g.item_id=$5
                AND g.expires_at>now()-interval '30 days'",
            event.permit,account,event.installation,library,item
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        let time = chrono::DateTime::from_timestamp_millis(event.observed_ms)
            .ok_or_else(invalid)?;
        if event.observed_ms < grant.issued_at.timestamp_millis()
            || event.observed_ms >= grant.expires_at.timestamp_millis()
            || time > Utc::now() + chrono::Duration::minutes(5)
            || event.played_ms
                > event
                    .observed_ms
                    .saturating_sub(grant.issued_at.timestamp_millis())
                    as u64
        {
            return Err(invalid());
        }
        let edition = EditionId(grant.edition_id);
        let rendition = RenditionId(grant.rendition_id);
        let (manifest, delivery) =
            Self::manifest_on(&mut tx, target, edition, rendition).await?;
        let bookmark = Bookmark {
            target,
            edition,
            manifest_revision: grant.manifest_revision,
            location: Locator::Time {
                part: PartId(grant.part_id),
                offset_ms: event.source_ms,
            },
        };
        if delivery != Delivery::CatalogResource
            || manifest.resolve(&bookmark).is_none()
        {
            return Err(conflict());
        }
        let played = event.played_ms as i64;
        let earned = Self::earned(
            &grant.library_type,
            &manifest,
            played,
            event.finished,
        );
        let original = Self::position_on(&mut tx, account, target, edition)
            .await?
            .map_or(0, |v| v.revision);
        let revision =
            if event.write_position && original == event.expected_revision {
                let command = SavePosition {
                    operation_id,
                    expected_revision: original,
                    rendition,
                    bookmark,
                };
                Some(
                    Self::save_on(
                        &mut tx,
                        corpus,
                        &command,
                        self.features,
                        None,
                        None,
                    )
                    .await?
                    .revision,
                )
            } else {
                None
            };
        sqlx::query!(
            "INSERT INTO ferrex.catalog_history(account_id,library_id,item_id,session_id,
                first_play,last_play,finished,played_ms,counted_at,offline_event,offline_revision)
             VALUES($1,$2,$3,$4,$5,$5,$6,$7,CASE WHEN $8 THEN $5::timestamptz ELSE NULL END,$9,$10)",
            account,library,item,operation_id,time,event.finished,played,earned,raw,revision
        ).execute(&mut *tx).await?;
        let accepted = revision.is_some();
        sqlx::query!(
            "INSERT INTO ferrex.catalog_viewers AS v
                (account_id,library_id,item_id,plays,last_play,position_ms,finished)
             VALUES($1,$2,$3,$4,$5,$6,$7)
             ON CONFLICT(account_id,library_id,item_id) DO UPDATE SET
                plays=v.plays+excluded.plays,last_play=greatest(v.last_play,excluded.last_play),
                position_ms=CASE WHEN $8 THEN excluded.position_ms ELSE v.position_ms END,
                finished=CASE WHEN $8 THEN excluded.finished ELSE v.finished END",
            account,library,item,i64::from(earned),time,accepted.then_some(event.source_ms as i64),
            accepted && event.finished,accepted
        ).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(OfflineReceipt {
            operation_id,
            revision,
        })
    }
}
