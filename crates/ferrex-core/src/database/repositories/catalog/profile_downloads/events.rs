//! One compare-and-set against the ordinary watch ledger, under its
//! existing per-account write lock. An acknowledged conflict keeps the
//! other device's position. No catalog-history row is created.
use super::*;
use crate::domain::watch::{WatchProgressInput, WatchProgressValidation};
use ferrex_model::VideoMediaType;

pub(super) struct WatchSnapshot {
    pub(super) key: String,
    pub(super) snapshot: Value,
    pub(super) offset_ms: Option<u64>,
}

pub(super) async fn watch_snapshot(
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
    target: ItemRef,
    kind: ItemKind,
) -> Result<WatchSnapshot> {
    let media = match kind {
        ItemKind::Movie => MediaID::Movie(MovieID(target.item.0)),
        ItemKind::Episode => MediaID::Episode(EpisodeID(target.item.0)),
        _ => return Err(missing()),
    };
    let (resolved, key) = ledger::resolve_on(tx, corpus, media).await?;
    if *resolved.as_uuid() != target.item.0 {
        return Err(missing());
    }
    let key = key.storage_key();
    // Include the concrete progress rows as well as the canonical mutation
    // counter. This also detects older clients, bulk edits and undo.
    let row=sqlx::query!(
        r#"SELECT jsonb_build_array(w.revision,g.revision,p.position,p.duration,p.updated_at,
                   c.completed_at,o.position,o.duration,o.is_completed,o.last_watched)
                   AS "stamp!",
             (CASE WHEN o.is_completed THEN NULL ELSE coalesce(o.position,p.position) END)::double precision AS "position?"
           FROM (SELECT $1::uuid AS account, $2::uuid AS item, $3::text AS key) a
           LEFT JOIN ferrex.watch_ordinary_mutations w ON w.owner_id=a.account AND w.canonical_media_key=a.key
           LEFT JOIN ferrex.user_global_watch_state g ON g.owner_id=a.account AND g.canonical_media_key=a.key
           LEFT JOIN ferrex.user_watch_progress p ON p.user_id=a.account AND p.media_uuid=a.item
           LEFT JOIN ferrex.user_completed_media c ON c.user_id=a.account AND c.media_uuid=a.item
           LEFT JOIN ferrex.episode_references e ON e.id=a.item
           LEFT JOIN ferrex.user_episode_state o ON o.user_id=a.account AND o.tmdb_series_id=e.tmdb_series_id
                AND o.season_number=e.season_number AND o.episode_number=e.episode_number"#,
        corpus.account_id(),target.item.0,key
    ).fetch_one(&mut **tx).await?;
    let offset_ms = row
        .position
        .filter(|n| n.is_finite() && *n > 0.0)
        .map(|n| (n * 1000.0).round() as u64);
    Ok(WatchSnapshot {
        key,
        snapshot: row.stamp,
        offset_ms,
    })
}

impl PostgresCatalogRepository {
    pub async fn profile_event(
        &self,
        corpus: &AuthorizedCorpus,
        event: &OfflineEvent,
    ) -> Result<OfflineReceipt> {
        self.require_profile_download()?;
        let account = corpus.account_id();
        let target = event.target;
        let operation_id = event.operation_id;
        if operation_id.is_nil()
            || event.installation.is_nil()
            || event.permit.is_nil()
            || !(0..i64::MAX).contains(&event.expected_revision)
            || event.finished && event.source_ms != 0
        {
            return Err(invalid());
        }
        let mut tx = self.pool.begin().await?;
        Watch::lock_watch_account(&mut tx, account).await?;
        crate::database::repositories::indices::catalog::lock_authority_on(
            &mut tx, corpus,
        )
        .await?;
        Self::ensure_current(&mut tx, corpus, target.library, self.features)
            .await?;
        let raw = serde_json::to_value(event)?;
        if let Some(previous)=sqlx::query!(
            "SELECT event,revision FROM ferrex.profile_video_receipts WHERE account_id=$1 AND operation_id=$2",
            account,operation_id
        ).fetch_optional(&mut *tx).await?{
            if previous.event!=raw{return Err(conflict())}
            return Ok(OfflineReceipt{operation_id,revision:previous.revision})
        }
        let grant=sqlx::query!(
            r#"SELECT t.id AS "id!",t.issued_at AS "issued!",t.offline_until AS "until!",t.duration_ms AS "duration!",
                      t.watch_key AS "key!",t.last_watch AS "snapshot!",t.device_revision AS "revision!",
                      (f.media_type='episode') AS "episode!"
                 FROM ferrex.current_profile_transfers t
                 JOIN ferrex.media_files f ON f.id=t.file_id AND f.library_id=t.library_id
                WHERE t.account_id=$1 AND t.permit=$2 AND t.installation=$3 AND t.library_id=$4 AND t.item_id=$5
                  AND t.offline_until>now()-interval '30 days'"#,
            account,event.permit,event.installation,target.library.0,target.item.0
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        let issued = grant.issued.timestamp_millis();
        if !(issued..grant.until.timestamp_millis())
            .contains(&event.observed_ms)
            || event.observed_ms > Utc::now().timestamp_millis() + 300_000
            || event.played_ms > event.observed_ms.saturating_sub(issued) as u64
            || event.source_ms > grant.duration as u64
        {
            return Err(invalid());
        }
        let (kind, media_type) = if grant.episode {
            (ItemKind::Episode, VideoMediaType::Episode)
        } else {
            (ItemKind::Movie, VideoMediaType::Movie)
        };
        let view = watch_snapshot(&mut tx, corpus, target, kind).await?;
        if view.key != grant.key {
            return Err(missing());
        }
        let revision = if event.write_position
            && event.expected_revision == grant.revision
            && grant.snapshot == view.snapshot
        {
            let progress = WatchProgressInput {
                media_id: target.item.0,
                media_type: Some(media_type),
                position: (if event.finished {
                    grant.duration as f32
                } else {
                    event.source_ms as f32
                }) / 1000.0,
                duration: grant.duration as f32 / 1000.0,
                last_media_uuid: None,
                validation: WatchProgressValidation::JsonBounds,
            };
            Watch::new(self.pool.clone())
                .update_authorized_progress_on(&mut tx, corpus, &progress)
                .await?;
            let after = watch_snapshot(&mut tx, corpus, target, kind).await?;
            if after.key != view.key {
                return Err(conflict());
            }
            let next=sqlx::query_scalar!(
                "UPDATE ferrex.profile_video_transfers SET last_watch=$2,device_revision=device_revision+1
                  WHERE id=$1 AND device_revision=$3 RETURNING device_revision",grant.id,after.snapshot,grant.revision
            ).fetch_optional(&mut *tx).await?.ok_or_else(conflict)?;
            Some(next)
        } else {
            None
        };
        sqlx::query!(
            "INSERT INTO ferrex.profile_video_receipts(account_id,operation_id,event,revision) VALUES($1,$2,$3,$4)",
            account,operation_id,raw,revision
        ).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(OfflineReceipt {
            operation_id,
            revision,
        })
    }
}
