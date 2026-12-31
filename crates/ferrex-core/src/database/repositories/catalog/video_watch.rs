//! Personal marks participate in reviewed watch groups without inventing a
//! playback session or changing a bookmark, preference or play queue.
use super::*;
use crate::database::repositories::{
    transaction_retry::{TransactionIsolation, retry_transaction},
    watch_status::{PostgresWatchStatusRepository, ledger},
};
use sha2::{Digest, Sha256};
use uuid::Uuid;

impl PostgresCatalogRepository {
    /// Resolve the current viewer's selection, or apply a matching preview.
    pub async fn video_watch(
        &self,
        corpus: &AuthorizedCorpus,
        request: &VideoWatchRequest,
    ) -> Result<VideoWatchResult> {
        self.require_family(LibraryFamily::MixedVideo)?;
        let expected = &request.expected;
        if expected.account_id != corpus.account_id()
            || expected.server_id != corpus.server_id()
            || expected.policy_revision != corpus.policy_revision()
            || expected.corpus_revision != corpus.corpus_revision()
        {
            return Err(conflict());
        }
        let features = self.features;
        retry_transaction(
            &self.pool,
            TransactionIsolation::RepeatableRead,
            "catalog_watch_retry",
            |tx| {
                let corpus = corpus.clone();
                let request = request.clone();
                Box::pin(async move {
                    Self::video_watch_on(tx, &corpus, request, features).await
                })
            },
        )
        .await
    }

    async fn video_watch_on(
        tx: &mut Transaction<'_, Postgres>,
        corpus: &AuthorizedCorpus,
        request: VideoWatchRequest,
        features: Option<CatalogFeatures>,
    ) -> Result<VideoWatchResult> {
        let VideoWatchRequest {
            expected,
            target,
            watched,
            confirmation,
        } = request;
        let account = corpus.account_id();
        let library = target.library.0;
        Self::ensure_current(tx, corpus, target.library, features).await?;
        // Order against publication, ordinary playback, link review, and other
        // devices. A concurrent change restarts the whole snapshot.
        let publication = sqlx::query_scalar!(
            "SELECT p.revision FROM ferrex.catalog_publications p
              JOIN ferrex.libraries l ON l.id=p.library_id
             WHERE p.library_id=$1 AND l.enabled AND l.library_type='mixed_video'
               AND l.private_owner_id IS NULL FOR SHARE OF l,p",
            library
        ).fetch_optional(&mut **tx).await?.ok_or_else(missing)?;
        PostgresWatchStatusRepository::lock_watch_account(tx, account).await?;
        ledger::require_ready_on(tx, account).await?;
        let revision = ledger::watch_revision_on(tx, account).await?;
        let rows = sqlx::query_file!(
            "src/database/repositories/catalog/video_watch_targets.sql",
            account,
            library,
            target.item.0
        )
        .fetch_all(&mut **tx)
        .await?;
        if rows.is_empty() {
            return Err(missing());
        }
        // Bind the exact identities as well as totals. This is an optimistic
        // concurrency check. Authorization is repeated on both requests.
        let mut digest = Sha256::new();
        digest.update(serde_json::to_vec(&(
            expected,
            target,
            watched,
            publication,
            revision,
        ))?);
        let mut changes = Vec::new();
        for row in &rows {
            digest.update(serde_json::to_vec(&(
                row.id,
                &row.identity,
                row.watched,
            ))?);
            if row.watched != watched {
                changes.push(row.id);
            }
        }
        let token = format!("{:x}", digest.finalize());
        let result = VideoWatchResult {
            target,
            watched,
            resolved: u32::try_from(rows.len()).map_err(|_| invalid())?,
            changed: changes.len() as u32,
            confirmation: confirmation.is_none().then(|| token.clone()),
        };
        let Some(reviewed) = confirmation else {
            return Ok(result);
        };
        if reviewed != token {
            return Err(conflict());
        }
        if changes.is_empty() {
            return Ok(result);
        }

        // Use the same non-undoable ledger entries as ordinary bulk marks.
        // Store one contribution on one release per resolved identity. A
        // later split can then recover the original decisions on both sides.
        sqlx::query!(
            "INSERT INTO ferrex.watch_events
                (owner_id,event_id,canonical_media_key,media_id,kind,
                 count_contribution,status_contribution,command_id,created_at)
             SELECT $1,gen_random_uuid(),ferrex.catalog_video_watch_key($2,id),
                    jsonb_build_object('library',$2::uuid,'item',id),
                    CASE WHEN $4 THEN 'legacy_watched' ELSE 'legacy_unwatched' END,
                    CASE WHEN $4 THEN 1 ELSE 0 END,$4,$5,statement_timestamp()
               FROM unnest($3::uuid[]) selected(id)",
            account, library, &changes, watched, Uuid::now_v7()
        ).execute(&mut **tx).await?;
        sqlx::query!(
            "SELECT ferrex.refresh_watch_groups(ARRAY(
                SELECT DISTINCT target_key FROM ferrex.reviewed_watch_versions
                 WHERE library_id=$2 AND item_id=ANY($3)), $1)",
            account,
            library,
            &changes
        )
        .execute(&mut **tx)
        .await?;
        sqlx::query!(
            "UPDATE ferrex.catalog_index_watch_sequence SET sequence=sequence+1 WHERE account_id=$1",
            account
        )
        .execute(&mut **tx)
        .await?;
        sqlx::query!(
            "INSERT INTO ferrex.catalog_viewer_heads AS h(account_id,library_id)
             SELECT $1::uuid,$2::uuid UNION
             SELECT $1,peer.library_id FROM ferrex.reviewed_watch_versions v
               JOIN ferrex.reviewed_watch_versions peer USING(target_key)
              WHERE v.library_id=$2 AND v.item_id=ANY($3) AND starts_with(peer.source_key,'mixed:')
             ON CONFLICT(account_id,library_id) DO UPDATE SET revision=h.revision+1",
            account, library, &changes
        ).execute(&mut **tx).await?;
        Ok(result)
    }
}
